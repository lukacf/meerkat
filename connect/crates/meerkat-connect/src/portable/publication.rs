//! A proposed local delivery is separate from a session's tool surface.
//! Only a host can present the exact artifact and settle its operator review.
use super::{PortableTeam, PortableTeamError};
use crate::embedded::{Id, ReadPlan, WriteRequest};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PublicationRequest {
    pub member: Id,
    pub resource: Id,
    pub purpose: Id,
}

impl PublicationRequest {
    pub fn review_line(&self) -> String {
        format!(
            "Please review build.publish on {} for {} ({}).",
            self.resource, self.purpose, self.member
        )
    }

    /// Parse a complete, untruncated text reply from the named member.
    /// The entire HTML document is untrusted. Never execute it for review.
    pub fn proposed_html<'a>(&self, member: &str, reply: &'a str) -> Option<&'a str> {
        let (body, line) = reply
            .strip_suffix('\n')
            .unwrap_or(reply)
            .rsplit_once('\n')?;
        (member == self.member.as_str()
            && line == self.review_line()
            && body.len() <= 128 * 1024
            && body.starts_with("<!doctype html>")
            && body.ends_with("</html>")
            && !body
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t')))
        .then_some(body)
    }
}

impl PortableTeam {
    /// The operator receives these declarations separately. They install
    /// no agent tool, MCP server or standing write grant.
    pub fn publication_requests(&self) -> &[PublicationRequest] {
        &self.publications
    }
}

pub(super) fn partition(
    version: u32,
    plan: ReadPlan,
) -> Result<(ReadPlan, Vec<PublicationRequest>), PortableTeamError> {
    if version == 1 {
        plan.validate_reads()?;
        return Ok((plan, vec![]));
    }
    let (plan, writes) = plan.into_reads_and_write_requests()?;
    if writes.is_empty() {
        return Err(PortableTeamError::Document);
    }
    let requests = writes
        .into_iter()
        .map(
            |WriteRequest {
                 member,
                 access,
                 purpose,
             }| {
                if access.operation.as_str() != "build.publish" {
                    return Err(PortableTeamError::Document);
                }
                Ok(PublicationRequest {
                    member,
                    resource: access.resource,
                    purpose,
                })
            },
        )
        .collect::<Result<Vec<_>, _>>()?;
    Ok((plan, requests))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    const TEAM: &[u8] = include_bytes!("../../tests/fixtures/portable/studio.json");
    fn parse(data: &Value) -> Result<PortableTeam, PortableTeamError> {
        PortableTeam::parse("daily-arcade", &serde_json::to_vec(data).unwrap())
    }

    #[test]
    fn publisher_has_no_session_write_and_must_use_its_own_exact_scope() {
        let team = PortableTeam::parse("daily-arcade", TEAM).unwrap();
        assert_eq!(team.plan.requirements().unwrap().count(), 1);
        assert!(
            team.definition
                .profiles
                .values()
                .all(|p| p.as_inline().unwrap().tools.read_only)
        );
        let [request] = team.publication_requests() else {
            panic!("expected one request")
        };
        let html = "<!doctype html><html>test</html>";
        let message = format!("{html}\n{}", request.review_line());
        assert_eq!(request.proposed_html("producer:main", &message), Some(html));
        assert!(request.proposed_html("tester:main", &message).is_none());
        for bad in [
            format!("{message}\nextra"),
            message.replace("studio-daily", "another"),
            message.replace("test", "\x1b[2J"),
            message.replace("test", &"x".repeat(131072)),
            message.replace("<!doctype html>", ""),
        ] {
            assert!(request.proposed_html("producer:main", &bad).is_none());
        }
    }

    #[test]
    fn only_explicit_operator_publication_proposals_enter_v2() {
        let original: Value = serde_json::from_slice(TEAM).unwrap();
        for (path, value) in [
            ("/schema_version", json!(1)),
            ("/requirements/may_request/0/member", json!("stranger:main")),
            (
                "/requirements/may_request/0/operation",
                json!("build.delete"),
            ),
            ("/requirements/may_request/0/effect", json!("destructive")),
            ("/requirements/may_request/0/effect", json!("read")),
            ("/requirements/may_request/0/review", json!("auto")),
            ("/requirements/needs/0/effect", json!("write")),
            ("/requirements/may_request", json!([])),
        ] {
            let mut team = original.clone();
            *team.pointer_mut(path).unwrap() = value;
            assert!(parse(&team).is_err(), "{path}");
        }
        let mut team = original.clone();
        team["definition_toml"] = json!(
            team["definition_toml"]
                .as_str()
                .unwrap()
                .replace("read_only = true", "read_only = false")
        );
        assert!(parse(&team).is_err());
        let mut team = original;
        team["requirements"]["needs"] = json!([]);
        let parsed = parse(&team).unwrap();
        assert!(parsed.plan.members().next().is_none());
        assert_eq!(parsed.publication_requests().len(), 1);
    }
}
