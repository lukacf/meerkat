//! An operator can recognize the installed sources on restart without
//! receiving the private destination or fetching any of the underlying data.
use super::{Id, PortableTeam, Result, Serialize};
use crate::DestinationReads;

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
                Source::Installed {
                    raw_operation: serde_json::from_value(read["raw_operation"].clone())?,
                    receipt_sha256: serde_json::from_value(read["receipt_sha256"].clone())?,
                }
            } else if let Some(public) = records.public_read(name) {
                Source::Public {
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
                }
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
