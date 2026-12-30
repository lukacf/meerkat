//! Prepare a new team's startup reads from a host-reviewed destination.
//! This is offline discovery. Only the destination operator can authorize
//! the new bindings. No previous grant, session or account login is copied.

use super::{Destination, DestinationError, Id, Object, ReadRequirement, Route};
use crate::portable::{local::ReviewedFile, selection::ContentDigest};
use serde_json::Value;
use std::collections::BTreeSet;

/// A private index of live startup reads. Source excerpts, optional reads
/// and hosted discovery settings are never candidates for startup.
pub struct StartupCatalog {
    project: Id,
    digest: ContentDigest,
    routes: Vec<Route>,
}

/// A match is a proposal for trusted local review only. The route contains
/// the original private URL or hosted pin and the account subject. Keep
/// this value away from members, model inputs, browser responses and logs.
pub enum StartupMatch<'a> {
    Missing,
    Ambiguous,
    Unique {
        source_project: &'a Id,
        source_member: &'a Id,
        route: Value,
    },
}

impl StartupCatalog {
    /// Verify the original host-supplied bytes before considering any row.
    /// Use a previous startup.json or a private destination of the same
    /// shape. The digest must come from an independent operator review.
    pub fn parse(bytes: &[u8], approved: &ContentDigest) -> Result<Self, DestinationError> {
        ReviewedFile::new(bytes, approved).map_err(|_| DestinationError::Document)?;
        let input = Destination::decode(bytes, false)?;
        let mut routes = Vec::new();
        let mut names = BTreeSet::new();
        let mut servers = BTreeSet::new();
        for Object(row) in input.startup_http_reads.unwrap_or_default() {
            if !names.insert(row.tool.clone()) {
                return Err(DestinationError::ToolConflict);
            }
            if !servers.insert(row.server.clone()) {
                return Err(DestinationError::ServerConflict);
            }
            row.clone().reviewed()?;
            // Never carry a private client file locator into another team's draft.
            #[cfg(feature = "colony-host")]
            if row.slack_registration()?.is_some() {
                continue;
            }
            routes.push(row);
        }
        Ok(Self {
            project: input.project,
            digest: approved.clone(),
            routes,
        })
    }

    /// Identify the exact source of a proposed route during host review.
    pub fn digest(&self) -> &ContentDigest {
        &self.digest
    }

    /// Match operation, resource and purpose exactly. Never promote an
    /// optional requirement or break a tie by catalog order. Validate the
    /// assembled destination with [super::DestinationReads::parse] and
    /// obtain fresh authorization before starting the new team.
    pub fn suggest(&self, need: ReadRequirement<'_>) -> Result<StartupMatch<'_>, DestinationError> {
        if need.operator_reviewed {
            return Ok(StartupMatch::Missing);
        }
        let mut matches = self.routes.iter().filter(|row| {
            row.operation == need.access.operation
                && row.resource == need.access.resource
                && &row.purpose == need.purpose
        });
        let Some(source) = matches.next() else {
            return Ok(StartupMatch::Missing);
        };
        if matches.next().is_some() {
            return Ok(StartupMatch::Ambiguous);
        }
        let mut row = source.clone();
        row.member = need.member.clone();
        Ok(StartupMatch::Unique {
            source_project: &self.project,
            source_member: &source.member,
            route: serde_json::to_value(row).map_err(|_| DestinationError::Document)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portable::{PortableTeam, destination::DestinationReads};
    use serde_json::json;

    fn team() -> PortableTeam {
        PortableTeam::parse(
            "launch-brief",
            include_bytes!("../../../tests/fixtures/portable/team.json"),
        )
        .unwrap()
    }

    fn previous() -> Value {
        json!({
            "project": "winter-team",
            "startup_http_reads": [{
                "member":"prior:main", "operation":"messages.history",
                "resource":"launch-channel","purpose":"weekly-summary",
                "server":"history","tool":"launch_history","raw_operation":"channel_history",
                "url":"https://messages.example.invalid/mcp","account":"test-reader",
                "public_arguments":{"channel":"launch"}
            }]
        })
    }

    fn load(file: &Value) -> Result<StartupCatalog, DestinationError> {
        let bytes = serde_json::to_vec(file).unwrap();
        StartupCatalog::parse(&bytes, &ContentDigest::of_bytes(&bytes))
    }

    #[test]
    fn exact_live_candidate_preserves_every_binding_field_and_reassigns_member_only() {
        let team = team();
        let mut file = previous();
        let plan = team
            .plan
            .requirements()
            .unwrap()
            .find(|row| !row.operator_reviewed)
            .unwrap();
        let mut hosted = file.clone();
        let row = &mut hosted["startup_http_reads"][0];
        row.as_object_mut().unwrap().remove("url");
        row["hosted"] = json!(crate::hosted_read::candidates().unwrap()[0]);
        for source in [&mut file, &mut hosted] {
            let catalog = load(source).unwrap();
            let StartupMatch::Unique {
                source_project,
                source_member,
                route,
            } = catalog.suggest(plan).unwrap()
            else {
                panic!("expected one match")
            };
            assert_eq!(source_project.as_str(), "winter-team");
            assert_eq!(source_member.as_str(), "prior:main");
            source["startup_http_reads"][0]["member"] = json!("researcher:main");
            assert_eq!(route, source["startup_http_reads"][0]);
            let draft = json!({"project":"launch-brief","startup_http_reads":[route]});
            let raw = serde_json::to_vec(&draft).unwrap();
            let reads = DestinationReads::parse(&team, Some(&raw), [], |_, _| false).unwrap();
            assert!(reads.startup_http_read(&plan).is_some());
        }
    }

    #[test]
    fn ties_and_scope_drift_never_propose_a_route() {
        let team = team();
        let need = team
            .plan
            .requirements()
            .unwrap()
            .find(|row| !row.operator_reviewed)
            .unwrap();
        for key in ["operation", "resource", "purpose"] {
            let mut file = previous();
            file["startup_http_reads"][0][key] = json!("other");
            assert!(matches!(
                load(&file).unwrap().suggest(need).unwrap(),
                StartupMatch::Missing
            ));
        }
        let mut file = previous();
        let mut other = file["startup_http_reads"][0].clone();
        other["member"] = json!("backup:main");
        other["server"] = json!("alternate");
        other["tool"] = json!("backup_tool");
        file["startup_http_reads"]
            .as_array_mut()
            .unwrap()
            .push(other);
        assert!(matches!(
            load(&file).unwrap().suggest(need).unwrap(),
            StartupMatch::Ambiguous
        ));
        file["startup_http_reads"][1]["tool"] = json!("launch_history");
        assert!(matches!(load(&file), Err(DestinationError::ToolConflict)));
    }

    #[test]
    fn no_snapshots_or_optional_reads_in_either_direction() {
        let team = team();
        let file: Value = serde_json::from_str(include_str!(
            "../../../examples/portable_team/launch-brief.destination.json"
        ))
        .unwrap();
        let catalog = load(&file).unwrap();
        for row in team.plan.requirements().unwrap() {
            assert!(matches!(
                catalog.suggest(row).unwrap(),
                StartupMatch::Missing
            ));
        }
        let mut optional = previous();
        optional["http_reads"] = optional
            .as_object_mut()
            .unwrap()
            .remove("startup_http_reads")
            .unwrap();
        let catalog = load(&optional).unwrap();
        let required = team
            .plan
            .requirements()
            .unwrap()
            .find(|row| !row.operator_reviewed)
            .unwrap();
        assert!(matches!(
            catalog.suggest(required).unwrap(),
            StartupMatch::Missing
        ));
        let catalog =
            load(&json!({"project":"original","startup_http_reads":file["http_reads"]})).unwrap();
        let optional = team
            .plan
            .requirements()
            .unwrap()
            .find(|row| row.operator_reviewed)
            .unwrap();
        assert!(matches!(
            catalog.suggest(optional).unwrap(),
            StartupMatch::Missing
        ));
    }

    #[test]
    fn check_pin_and_reject_ambiguous_documents_before_lookup() {
        let raw = previous().to_string();
        let approved = ContentDigest::of_bytes(raw.as_bytes());
        assert!(StartupCatalog::parse(format!("{raw} ").as_bytes(), &approved).is_err());
        for invalid in [
            raw.replace("\"launch\"", "\"launch\",\"channel\":\"other\""),
            raw.replace("mcp\"", "mcp?unknown=true\""),
            raw.replace("\"history\"", "\"history\",\"hosted\":null"),
        ] {
            assert_ne!(invalid, raw);
            let bytes = invalid.as_bytes();
            assert!(StartupCatalog::parse(bytes, &ContentDigest::of_bytes(bytes)).is_err());
        }
    }
}
