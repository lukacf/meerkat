//! Local read declarations live only in the ordered destination pins. The
//! selected Forge export and its digest remain unchanged for the generation.

use super::{PortableTeam, Result};
use crate::portable::{
    Object,
    destination::{DestinationError, LocalRead, addition_scopes},
};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Extension<'a> {
    local_read_v1: Object<LocalRead>,
    #[serde(borrow)]
    source: &'a RawValue,
}

/// Rebuild the effective team and the corresponding destination file slices.
/// Pass the slices, in order, to [super::DestinationReads::parse_with_public_reads]
/// with the original base destination. Review and pin the whole addition file,
/// including its wrapper. Parsing cannot authorize a deployment or a grant.
pub fn local_plan<'a>(
    project: &str,
    team_bytes: &[u8],
    additions: impl IntoIterator<Item = &'a [u8]>,
) -> Result<(PortableTeam, Vec<&'a [u8]>)> {
    let resolved = resolve(project, team_bytes, additions, None)?;
    Ok((resolved.team, resolved.sources))
}

/// Preview one proposed scope before the operator selects a binding. Supply
/// only the inner object with member, operation, resource and purpose. Check
/// key uniqueness before parsing untrusted input into a Value. This preview
/// cannot be used as an addition. Deployment requires a paired source.
pub fn local_read_preview<'a>(
    project: &str,
    team_bytes: &[u8],
    additions: impl IntoIterator<Item = &'a [u8]>,
    scope: &Value,
) -> Result<PortableTeam> {
    let Object(scope): Object<LocalRead> = serde_json::from_slice(&serde_json::to_vec(scope)?)
        .map_err(|_| DestinationError::InvalidAddition)?;
    Ok(resolve(project, team_bytes, additions, Some(scope))?.team)
}

/// A read-only snapshot for filtering unsolicited member suggestions.
/// Contains only the effective declarations and original team, never local
/// bindings, excerpts or accounts. Do not use this as deployment approval.
#[derive(Clone)]
pub struct LocalReadProposals {
    project: String,
    team: Vec<u8>,
}

impl LocalReadProposals {
    /// Reconstruct the reviewed scope set from the same ordered pins used
    /// by the stopped destination. Do not retain the pin contents.
    pub fn new<'a>(
        project: &str,
        team_bytes: &[u8],
        additions: impl IntoIterator<Item = &'a [u8]>,
    ) -> Result<Self> {
        let resolved = resolve(project, team_bytes, additions, None)?;
        Ok(Self {
            project: project.to_owned(),
            team: resolved
                .extended_document
                .unwrap_or_else(|| team_bytes.to_vec()),
        })
    }

    /// Check the full importer before inviting the operator to stop a team.
    /// The stopped host still has to review the current files and epoch.
    pub fn accepts(&self, scope: &Value) -> bool {
        local_read_preview(&self.project, &self.team, [], scope).is_ok()
    }
}

pub(super) struct Resolved<'a> {
    pub team: PortableTeam,
    pub sources: Vec<&'a [u8]>,
    pub extended_document: Option<Vec<u8>>,
}

pub(super) fn resolve<'a>(
    project: &str,
    team_bytes: &[u8],
    additions: impl IntoIterator<Item = &'a [u8]>,
    preview: Option<LocalRead>,
) -> Result<Resolved<'a>> {
    // Always validate original bytes before any Value conversion. A malformed
    // export must not become a valid team through JSON normalization.
    let mut team = PortableTeam::parse(project, team_bytes)?;
    // Only the original optional declarations are available to ordinary
    // additions. Each new declaration consumes its own sole binding at once.
    let mut available = team
        .plan
        .requirements()?
        .filter(|row| row.operator_reviewed)
        .map(|row| LocalRead {
            member: row.member.clone(),
            operation: row.access.operation.clone(),
            resource: row.access.resource.clone(),
            purpose: row.purpose.clone(),
        })
        .collect::<BTreeSet<_>>();
    let mut sources = Vec::new();
    let mut extra = Vec::new();
    for bytes in additions {
        if let Ok(Object(wrapper)) = serde_json::from_slice::<Object<Extension<'_>>>(bytes) {
            let Object(scope) = wrapper.local_read_v1;
            let source = wrapper.source.get().as_bytes();
            if addition_scopes(project, source, true)?.as_slice() != std::slice::from_ref(&scope) {
                return Err(DestinationError::Scope.into());
            }
            extra.push(scope);
            sources.push(source);
        } else {
            // A malformed wrapper cannot fall through as an ordinary file.
            // The destination decoder accepts neither wrapper field.
            for scope in addition_scopes(project, bytes, false)? {
                if !available.remove(&scope) {
                    return Err(DestinationError::Scope.into());
                }
            }
            sources.push(bytes);
        }
    }
    drop(available);
    extra.extend(preview);
    let mut extended_document = None;
    if !extra.is_empty() {
        let mut document: Value = serde_json::from_slice(team_bytes)?;
        let requests = document["requirements"]["may_request"]
            .as_array_mut()
            .ok_or(DestinationError::Document)?;
        requests.extend(extra.into_iter().map(|row| {
            json!({
                "member": row.member, "operation": row.operation,
                "resource": row.resource, "purpose": row.purpose,
                "role": "service_connector", "effect": "read", "review": "operator"
            })
        }));
        // Replay the complete importer, including per-member limits, conflicting
        // scopes/effects, roster checks and v2 publication partitioning.
        let bytes = serde_json::to_vec(&document)?;
        team = PortableTeam::parse(project, &bytes)?;
        extended_document = Some(bytes);
    }
    Ok(Resolved {
        team,
        sources,
        extended_document,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portable::destination::DestinationReads;

    const TEAM: &str = include_str!("../../../tests/fixtures/portable/team.json");
    const BASE: &[u8] = include_bytes!("../../../examples/portable_team/launch-brief.history.json");
    const EXTRA: &str = include_str!("../../../examples/portable_team/launch-brief.decision.json");
    const PROJECT: &str = "launch-brief";
    const SCOPE: &str = r#"{"member":"researcher:main","operation":"documents.read","resource":"learn-docs","purpose":"fact-check"}"#;

    fn source() -> String {
        EXTRA
            .trim()
            .replace("project-documents", "learn-docs")
            .replace("decision-context", "fact-check")
            .replace("launch_decision", "learn_docs")
    }

    fn extension() -> String {
        format!(r#"{{"local_read_v1":{SCOPE},"source":{}}}"#, source())
    }

    #[test]
    fn ordinary_bindings_cannot_borrow_a_declaration_from_an_extension() -> Result<()> {
        let source = source();
        let file = extension();
        for invalid in [
            [source.as_bytes(), file.as_bytes()],
            [file.as_bytes(), source.as_bytes()],
            [file.as_bytes(), file.as_bytes()],
        ] {
            assert!(local_plan(PROJECT, TEAM.as_bytes(), invalid).is_err());
        }
        let (team, files) = local_plan(
            PROJECT,
            TEAM.as_bytes(),
            [EXTRA.as_bytes(), file.as_bytes()],
        )?;
        assert_eq!(files, [EXTRA.as_bytes(), source.as_bytes()]);
        assert!(DestinationReads::parse(&team, Some(file.as_bytes()), [], |_, _| false).is_err());
        assert!(
            DestinationReads::parse(&team, Some(BASE), [file.as_bytes()], |_, _| false).is_err()
        );
        let records = DestinationReads::parse(&team, Some(BASE), files, |_, _| false)?;
        let host = team.prepare_meta(Some(records.host_reads(None)?))?;
        assert_eq!(host.optional_reads.len(), 2);
        let read = host
            .optional_reads
            .iter()
            .find(|row| row.resource.as_str() == "learn-docs")
            .unwrap();
        assert_eq!(read.name.as_str(), "learn_docs");
        assert_eq!(read.identity.as_str(), "researcher:main");
        assert_eq!(read.purpose.as_str(), "fact-check");
        assert!(
            !host
                .definition
                .profiles
                .values()
                .next()
                .unwrap()
                .as_inline()
                .unwrap()
                .tools
                .grant_gated
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn wrapped_http_route_remains_optional_and_requires_host_authority() -> Result<()> {
        let scope: Value = serde_json::from_str(SCOPE)?;
        let mut route = scope.clone();
        route["server"] = json!("reference");
        route["tool"] = json!("read_reference");
        route["url"] = json!("https://documents.example.invalid/mcp");
        route["raw_operation"] = json!("read_document");
        route["account"] = json!("verified-account");
        let file = serde_json::to_vec(&json!({
            "local_read_v1":scope, "source":{"project":PROJECT,"http_reads":[route]}
        }))?;
        let (team, sources) = local_plan(PROJECT, TEAM.as_bytes(), [file.as_slice()])?;
        let records = DestinationReads::parse(&team, Some(BASE), sources, |_, _| false)?;
        let row = team
            .plan
            .requirements()?
            .find(|r| r.access.resource.as_str() == "learn-docs")
            .unwrap();
        assert!(row.operator_reviewed);
        assert!(records.startup_servers().is_empty());
        assert!(records.startup_http_read(&row).is_none());
        assert!(records.http_read(&row).is_some());
        assert!(matches!(
            records.host_reads(None),
            Err(DestinationError::MissingResolver)
        ));
        Ok(())
    }

    #[test]
    fn extension_and_source_are_strict_objects_with_one_matching_optional_read() {
        let file = extension();
        let mut extra: Value = serde_json::from_str(&file).unwrap();
        let row = extra["source"]["snapshots"][0].clone();
        extra["source"]["snapshots"]
            .as_array_mut()
            .unwrap()
            .push(row);
        for invalid in [
            extra.to_string(),
            format!(r#"[{SCOPE},{}]"#, source()),
            format!(r#"{{"local_read_v1":{SCOPE}}}"#),
            format!(r#"{{"source":{}}}"#, source()),
            file.replace(
                SCOPE,
                r#"["researcher:main","documents.read","learn-docs","fact-check"]"#,
            ),
            file.replace(&source(), r#"["launch-brief",[],[]]"#),
            file.replace(SCOPE, r#"{}"#),
            file.replace("researcher:main", "other:main"),
            file.replace("researcher:main", "researcher"),
            file.replace("learn-docs", "project-documents"),
            file.replacen("fact-check", "different", 1),
            file.replace(
                r#""operator_reviewed": true"#,
                r#""operator_reviewed": false"#,
            ),
            file.replace(r#""snapshots":"#, r#""startup_reports":[],"snapshots":"#),
            file.replace(r#""snapshots":"#, r#""startup_http_reads":[],"snapshots":"#),
            file.replace(r#""snapshots":"#, r#""hosted_discovery":[],"snapshots":"#),
            file.replace(r#""source":"#, r#""other":null,"source":"#),
            file.replace(r#""source":"#, r#""source":{}, "source":"#),
            file.replace(r#""member":"#, r#""effect":"write","member":"#),
            file.replacen(r#""member":"#, r#""review":"auto","member":"#, 1),
            file.replacen(r#""member":"#, r#""m\u0065mber":"other:main","member":"#, 1),
            file.replace(r#""decision":"#, r#""decision":true, "decision":"#),
        ] {
            assert_ne!(invalid, file);
            assert!(
                local_plan(PROJECT, TEAM.as_bytes(), [invalid.as_bytes()]).is_err(),
                "{invalid}"
            );
        }
        let duplicate = TEAM.replace(r#""effect": "read""#, r#""effect":"write","effect":"read""#);
        assert!(local_plan(PROJECT, duplicate.as_bytes(), [file.as_bytes()]).is_err());
    }

    #[test]
    fn preview_preserves_publication_partition_and_checks_existing_effects_and_limits() -> Result<()>
    {
        let studio = include_bytes!("../../../tests/fixtures/portable/studio.json");
        let scope: Value = serde_json::from_str(&SCOPE.replace("researcher:main", "tester:main"))?;
        let preview = local_read_preview("daily-arcade", studio, [], &scope)?;
        assert_eq!(
            preview.publication_requests(),
            PortableTeam::parse("daily-arcade", studio)?.publication_requests()
        );
        assert_eq!(preview.plan.requirements()?.count(), 2);
        let mut conflict = scope;
        conflict["operation"] = json!("build.publish");
        assert!(local_read_preview("daily-arcade", studio, [], &conflict).is_err());

        let scope: Value = serde_json::from_str(SCOPE)?;
        assert!(
            local_read_preview(PROJECT, TEAM.as_bytes(), [extension().as_bytes()], &scope).is_err()
        );
        let mut full: Value = serde_json::from_str(TEAM)?;
        let row = full["requirements"]["may_request"][0].clone();
        full["requirements"]["may_request"] = Value::Array(
            (0..128)
                .map(|i| {
                    let mut row = row.clone();
                    row["resource"] = json!(format!("docs-{i}"));
                    row
                })
                .collect(),
        );
        let full = serde_json::to_vec(&full)?;
        PortableTeam::parse(PROJECT, &full)?;
        assert!(local_read_preview(PROJECT, &full, [], &scope).is_err());
        assert!(!LocalReadProposals::new(PROJECT, &full, [])?.accepts(&scope));
        assert!(LocalReadProposals::new(PROJECT, TEAM.as_bytes(), [])?.accepts(&scope));
        let previous = LocalReadProposals::new(PROJECT, TEAM.as_bytes(), [extension().as_bytes()])?;
        assert!(!previous.accepts(&scope));
        Ok(())
    }
}
