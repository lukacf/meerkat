//! A proposed local delivery is separate from a session's tool surface.
//! Only a host can present the exact artifact and settle its operator review.
use super::{PortableTeam, PortableTeamError};
use crate::embedded::{Id, ReadPlan, WriteRequest};
use serde::Serialize;

/// A workflow member may propose this logical write. Only a destination can
/// bind the service, choose the account and authorize an individual call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ServiceWriteRequest {
    pub member: Id,
    pub operation: Id,
    pub resource: Id,
    pub purpose: Id,
}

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

    pub fn write_requests(&self) -> &[ServiceWriteRequest] {
        &self.writes
    }
}

pub(super) fn partition(
    version: u32,
    plan: ReadPlan,
) -> Result<(ReadPlan, Vec<PublicationRequest>, Vec<ServiceWriteRequest>), PortableTeamError> {
    if version == 1 {
        plan.validate_reads()?;
        return Ok((plan, vec![], vec![]));
    }
    let (plan, writes) = plan.into_reads_and_write_requests()?;
    let mut publications = Vec::new();
    let mut services = Vec::new();
    for WriteRequest {
        member,
        access,
        purpose,
    } in writes
    {
        if access.operation.as_str() == "build.publish" {
            publications.push(PublicationRequest {
                member,
                resource: access.resource,
                purpose,
            });
        } else {
            services.push(ServiceWriteRequest {
                member,
                operation: access.operation,
                resource: access.resource,
                purpose,
            });
        }
    }
    // Existing v2 approvals always mean local publication only.
    if version == 2 && (publications.is_empty() || !services.is_empty())
        || version == 3
            && (services.is_empty()
                || plan
                    .requirements()?
                    .any(|row| row.access.operation.as_str() == "build.publish"))
    {
        return Err(PortableTeamError::Document);
    }
    Ok((plan, publications, services))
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
    fn service_writes_need_v3_and_a_workflow_member_and_never_enter_the_read_plan() {
        let mut data: Value = serde_json::from_slice(TEAM).unwrap();
        data["schema_version"] = json!(3);
        assert!(parse(&data).is_err());
        let mut write = data["requirements"]["may_request"][0].clone();
        write["operation"] = json!("issues.create");
        data["requirements"]["may_request"]
            .as_array_mut()
            .unwrap()
            .push(write);
        let team = parse(&data).unwrap();
        assert_eq!(team.publication_requests().len(), 1);
        let [scope] = team.write_requests() else {
            panic!("missing write declaration")
        };
        assert_eq!(scope.member.as_str(), "producer:main");
        assert_eq!(scope.operation.as_str(), "issues.create");
        assert_eq!(team.plan.requirements().unwrap().count(), 1);
        assert!(
            team.definition
                .profiles
                .values()
                .all(|p| p.as_inline().unwrap().tools.read_only)
        );
        data["requirements"]["may_request"]
            .as_array_mut()
            .unwrap()
            .remove(0);
        assert!(parse(&data).unwrap().publication_requests().is_empty());
        let mut invalid = data.clone();
        invalid["requirements"]["needs"][0]["operation"] = json!("build.publish");
        assert!(parse(&invalid).is_err());
        for version in [1, 2] {
            data["schema_version"] = json!(version);
            assert!(parse(&data).is_err());
        }
        data["schema_version"] = json!(3);
        data["definition_toml"] = json!(
            data["definition_toml"]
                .as_str()
                .unwrap()
                .split("[flows.")
                .next()
                .unwrap()
        );
        assert!(parse(&data).is_err());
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
