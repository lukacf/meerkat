//! An operator can recognize the installed sources on restart without
//! receiving the private destination or fetching any of the underlying data.
use super::{Id, PortableTeam, Result, Serialize};
use crate::DestinationReads;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Serialize)]
pub(super) struct SavedSource {
    member: Id,
    operation: Id,
    resource: Id,
    purpose: Id,
    operator_reviewed: bool,
    tool: String,
    #[serde(flatten)]
    source: Source,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Source {
    Excerpt,
    Installed {
        raw_operation: Id,
        receipt_sha256: super::ContentDigest,
    },
    Report {
        max_age_seconds: u64,
    },
    Public {
        origin: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        public_result_kib: Option<super::PublicResultLimit>,
        #[serde(skip_serializing_if = "Option::is_none")]
        public_search_count: Option<usize>,
    },
    Account {
        origin: String,
    },
}

fn origin(url: &str) -> Result<String> {
    Ok(url::Url::parse(url)?.origin().ascii_serialization())
}

fn installed_source(read: &Value) -> Result<Source> {
    Ok(Source::Installed {
        raw_operation: serde_json::from_value(read["raw_operation"].clone())?,
        receipt_sha256: serde_json::from_value(read["receipt_sha256"].clone())?,
    })
}

fn public_source(public: &Value) -> Result<Source> {
    Ok(Source::Public {
        public_search_count: public
            .get("public_search")
            .map(|search| {
                search["phrases"]
                    .as_array()
                    .map(Vec::len)
                    .ok_or("Missing approved search phrases.")
            })
            .transpose()?,
        public_result_kib: public
            .get("public_result_kib")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?,
        origin: origin(
            public["url"]
                .as_str()
                .ok_or("Missing public service URL.")?,
        )?,
    })
}

impl SavedSource {
    /// The live replay has validated the binding. Retain only the same
    /// operator-visible fields as an approved file-backed read.
    pub(super) fn live(row: &Value) -> Result<Self> {
        let binding = &row["source"];
        let source = if binding.get("account").is_some() {
            Source::Account {
                origin: origin(&super::account_url(binding)?)?,
            }
        } else if binding.get("receipt_sha256").is_some() {
            if binding.as_object().is_none_or(|fields| fields.len() != 3)
                || !binding["public_arguments"].is_object()
            {
                return Err("Expected a fixed installed read.".into());
            }
            installed_source(binding)?
        } else {
            public_source(binding)?
        };
        Ok(Self {
            member: serde_json::from_value(row["member"].clone())?,
            operation: serde_json::from_value(row["operation"].clone())?,
            resource: serde_json::from_value(row["resource"].clone())?,
            purpose: serde_json::from_value(row["purpose"].clone())?,
            operator_reviewed: true,
            tool: serde_json::from_value(row["tool"].clone())?,
            source,
        })
    }

    // A different purpose cannot bind a second source to the same access.
    pub(super) fn binds(&self, member: &Id, operation: &Id, resource: &Id) -> bool {
        &self.member == member && &self.operation == operation && &self.resource == resource
    }
}

// Replay supplies only active, validated bindings in approval order. A live
// binding can fill an existing optional read or introduce its own scope.
// Only the latter needs a separate declaration alongside the committed plan.
pub(super) fn additional_live_reads(
    team: &PortableTeam,
    live: &[SavedSource],
) -> Result<Vec<Value>> {
    if live.is_empty() {
        return Ok(Vec::new());
    }
    let declared = team
        .plan
        .requirements()?
        .map(|r| (r.member, &r.access.operation, &r.access.resource, r.purpose))
        .collect::<BTreeSet<_>>();
    Ok(live
        .iter()
        .filter(|r| !declared.contains(&(&r.member, &r.operation, &r.resource, &r.purpose)))
        .map(|r| {
            json!({
                "member":r.member, "operation":r.operation, "resource":r.resource,
                "purpose":r.purpose, "tool":r.tool,
            })
        })
        .collect())
}

pub(super) fn inventory(
    team: &PortableTeam,
    records: &DestinationReads,
) -> Result<Vec<SavedSource>> {
    let mut rows = Vec::new();
    for scope in team.plan.requirements()? {
        // Names for later additions depend on previously reserved tools.
        // Read the actual binding instead of allocating a second name.
        let (tool, source) = if let Some(binding) = records.http_read(&scope) {
            let origin = origin(binding.read.identity().server_url())?;
            (binding.read.request().tool, Source::Account { origin })
        } else if let Some(name) = records.snapshots().tool_name(&scope) {
            let name = name.as_str();
            let source = if let Some(max_age_seconds) = records.report_max_age(name) {
                Source::Report { max_age_seconds }
            } else if let Some(read) = records.installed_read(name) {
                installed_source(&read)?
            } else if let Some(public) = records.public_read(name) {
                public_source(&public)?
            } else {
                Source::Excerpt
            };
            (name.to_owned(), source)
        } else if scope.operator_reviewed {
            continue;
        } else {
            return Err("A required source is missing from the reviewed destination.".into());
        };
        rows.push(SavedSource {
            member: scope.member.clone(),
            operation: scope.access.operation.clone(),
            resource: scope.access.resource.clone(),
            purpose: scope.purpose.clone(),
            operator_reviewed: scope.operator_reviewed,
            tool,
            source,
        });
    }
    Ok(rows)
}

#[cfg(test)]
#[test]
fn live_installation_shows_the_receipt_and_operation_without_call_arguments() -> Result<()> {
    let receipt = super::ContentDigest::of_bytes(b"installed service");
    let mut row = json!({
        "member":"researcher:main", "operation":"documents.read",
        "resource":"meeting-notes", "purpose":"research", "tool":"read_notes",
        "source":{"receipt_sha256":receipt, "raw_operation":"get_notes",
                  "public_arguments":{"topic":"private-topic"}}
    });
    let saved = serde_json::to_value(SavedSource::live(&row)?)?;
    assert_eq!(
        saved,
        json!({
            "member":"researcher:main", "operation":"documents.read",
            "resource":"meeting-notes", "purpose":"research", "tool":"read_notes",
            "operator_reviewed":true, "kind":"installed", "raw_operation":"get_notes",
            "receipt_sha256":receipt,
        })
    );
    row["source"]["url"] = json!("https://docs.example.org/mcp");
    assert!(SavedSource::live(&row).is_err());
    row["source"].as_object_mut().unwrap().remove("url");
    row["source"]
        .as_object_mut()
        .unwrap()
        .remove("public_arguments");
    assert!(SavedSource::live(&row).is_err());
    Ok(())
}

#[cfg(test)]
#[test]
fn live_account_inventory_discloses_only_the_approved_origin_and_read_scope() -> Result<()> {
    let mut row = json!({
        "member":"researcher:main", "operation":"documents.read",
        "resource":"meeting-notes", "purpose":"research", "tool":"read_notes",
        "source":{"server":"service", "account":"operator", "raw_operation":"get_notes",
                  "url":"https://docs.example.org/private/mcp",
                  "public_arguments":{"topic":"private-topic"}}
    });
    let mut expected = json!({
        "member":"researcher:main", "operation":"documents.read",
        "resource":"meeting-notes", "purpose":"research", "tool":"read_notes",
        "operator_reviewed":true, "kind":"account", "origin":"https://docs.example.org"
    });
    assert_eq!(serde_json::to_value(SavedSource::live(&row)?)?, expected);
    let hosted = crate::http::candidates()?.into_iter().next().unwrap();
    row["source"]["hosted"] = hosted["hosted"].clone();
    assert!(SavedSource::live(&row).is_err());
    row["source"].as_object_mut().unwrap().remove("url");
    expected["origin"] = json!(origin(hosted["endpoint"].as_str().unwrap())?);
    assert_eq!(serde_json::to_value(SavedSource::live(&row)?)?, expected);
    Ok(())
}
