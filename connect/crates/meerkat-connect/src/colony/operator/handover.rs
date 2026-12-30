//! Operator observations. Grant listing retains Core expiry and audit behavior. A tool inventory, an access
//! decision and a successful invocation are three different facts.
use super::{Client, PortableTeam, Review, active_grant, complete_listing, gated};
use crate::{DestinationReads, Result};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io,
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
pub(crate) struct Roster(BTreeMap<String, Member>);

#[derive(Clone)]
struct Member {
    profile: String,
    required: Vec<String>,
}

impl Roster {
    fn matches(&self, current: &BTreeMap<String, String>) -> bool {
        self.0
            .iter()
            .map(|(name, member)| (name, &member.profile))
            .eq(current)
    }

    pub(super) fn contains(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    pub(crate) fn required_tools(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().flat_map(|(identity, member)| {
            member
                .required
                .iter()
                .map(move |name| (identity.as_str(), name.as_str()))
        })
    }

    pub(crate) fn reviewed(team: &PortableTeam, destination: &DestinationReads) -> Result<Self> {
        let mut members = BTreeMap::new();
        for member in &team.roster {
            members.insert(
                member.identity.as_str().to_owned(),
                Member {
                    profile: member.profile.as_str().to_owned(),
                    required: Vec::new(),
                },
            );
        }
        for row in team.plan.requirements()?.filter(|r| !r.operator_reviewed) {
            let tool = if let Some(binding) = destination.startup_http_read(&row) {
                binding.read.request().tool.to_string()
            } else {
                destination
                    .snapshots()
                    .tool_name(&row)
                    .ok_or("Missing required read")?
                    .to_string()
            };
            members
                .get_mut(row.member.as_str())
                .ok_or("Missing reviewed member")?
                .required
                .push(tool);
        }
        Ok(Self(members))
    }
}

struct Observation<'a> {
    source: &'static str,
    tools: &'a [Value],
}

fn observation<'a>(name: &str, status: &Value, tools: &'a Value) -> Option<Observation<'a>> {
    let session = status["current_session_id"].as_str()?;
    if session.is_empty() || tools["identity"] != name || tools["session_id"] != session {
        return None;
    }
    let names = tools["tools"].as_array()?;
    if names.iter().any(|t| t.as_str().is_none_or(str::is_empty)) {
        return None;
    }
    let source = match tools["tools_source"].as_str()? {
        "live" if status["status"] == "active" => "live",
        "recorded" => "recorded",
        "no_build_recorded" if names.is_empty() => "no build recorded",
        _ => return None,
    };
    Some(Observation {
        source,
        tools: names,
    })
}

impl Member {
    fn report_required(&self, observed: Option<&Observation<'_>>) {
        for tool in &self.required {
            let visible = match observed {
                Some(view) if view.source == "live" && view.tools.iter().any(|t| t == tool) => {
                    "visible"
                }
                Some(view) if view.source == "live" => "not visible",
                _ => "unverified",
            };
            println!("  Required read {tool}   {visible}");
        }
    }
}

// A warm may answer from a record while the member is busy. Require a
// separate live view on the same session before reporting visibility.
fn warmed<'a>(
    name: &str,
    before: &Value,
    receipt: &Value,
    tools: &'a Value,
    after: &Value,
) -> Option<Observation<'a>> {
    let view = observation(name, after, tools)?;
    (view.source == "live"
        && receipt["identity"] == name
        && receipt["session_id"] == before["current_session_id"]
        && receipt["session_id"] == tools["session_id"]
        && receipt["record_revision"].is_u64())
    .then_some(view)
}

pub(crate) fn warm(review: &Review, name: &str, send: impl Fn(String) -> io::Result<String>) {
    let Some(member) = review.roster.0.get(name) else {
        return;
    };
    let client = Client(send);
    let check = || -> io::Result<()> {
        if !review.roster.matches(&client.members()?) {
            println!("Current roster differs from the reviewed team. No warm requested.");
            return Ok(());
        }
        let status = || client.call("meta/member_status", json!({"member_id":name}));
        let before = status()?;
        if before["current_session_id"]
            .as_str()
            .is_none_or(str::is_empty)
        {
            println!("Member session unavailable. No warm requested.");
            return Ok(());
        }
        let receipt = client.call("meta/identity/warm", json!({"identity":name}))?;
        let tools = client.call("meta/identity/resolved_tools", json!({"identity":name}))?;
        let after = status()?;
        let view = warmed(name, &before, &receipt, &tools, &after)
            .ok_or_else(|| io::Error::other("Unverified live inventory"))?;
        println!(
            "Member {name}   Live inventory verified on the same session   {} tools",
            view.tools.len()
        );
        member.report_required(Some(&view));
        for row in review
            .available
            .iter()
            .filter(|row| row.identity.as_str() == name)
        {
            let visibility = if view
                .tools
                .iter()
                .any(|tool| tool.as_str() == Some(row.name.as_str()))
            {
                "visible"
            } else {
                "not visible"
            };
            println!("  Optional read {}   {visibility}", row.name);
        }
        println!("Check /reads for grants. Warming does not test model or service responses.");
        Ok(())
    };
    if check().is_err() {
        println!(
            "Member warm unconfirmed. Check /handover and the reviewed files before retrying."
        );
    }
}

impl<F: Fn(String) -> io::Result<String>> Client<F> {
    pub(super) fn handover(&self, review: &Review) {
        println!(
            "Project {}   Deployment {}",
            review.flows.project, review.flows.binding
        );
        println!(
            "Operator snapshot. No model test or delivery verification. Recorded tools may be stale."
        );
        let roster = &review.roster.0;
        let Ok(current) = self.members() else {
            println!("Roster unavailable. No member checks performed.");
            return;
        };
        if !review.roster.matches(&current) {
            println!("Current roster differs from the reviewed team. No member checks performed.");
            return;
        }
        // Stop starting new member checks after the soft budget. In-flight
        // RPCs keep Meta's own deadlines and can finish later.
        let until = Instant::now() + Duration::from_secs(10);
        for (name, member) in roster {
            if Instant::now() >= until {
                println!("Member checks incomplete. Time limit reached.");
                break;
            }
            println!("Member {name}   Reviewed profile {}", member.profile);
            let tools = self
                .call("meta/identity/resolved_tools", json!({"identity":name}))
                .ok();
            let status = self
                .call("meta/member_status", json!({"member_id":name}))
                .ok();
            let observed = status
                .as_ref()
                .zip(tools.as_ref())
                .and_then(|(s, t)| observation(name, s, t));
            if let Some(view) = &observed {
                println!(
                    "  Tool inventory   {}   {} tools",
                    view.source,
                    view.tools.len()
                );
            } else {
                println!("  Tool inventory   unverified");
            }
            member.report_required(observed.as_ref());
            for (i, row) in review
                .missing
                .iter()
                .enumerate()
                .filter(|(_, r)| r.identity.as_str() == name)
            {
                println!(
                    "  Needs setup {}   {} on {} for {}",
                    i + 1,
                    row.operation,
                    row.resource,
                    row.purpose
                );
            }
            let mut reads = review
                .available
                .iter()
                .enumerate()
                .filter(|(_, r)| r.identity.as_str() == name)
                .peekable();
            if reads.peek().is_some() {
                let list = self
                    .call("meta/tool_grants/list", json!({"identity":name}))
                    .ok();
                for (i, row) in reads {
                    let count = list
                        .as_ref()
                        .filter(|v| complete_listing(v) && gated(row, &v["gate"]))
                        .and_then(|v| v["grants"].as_array())
                        .map(|grants| grants.iter().filter(|g| active_grant(row, g)).count());
                    match count {
                        Some(n) => println!(
                            "  Optional read {}   {}   Active direct grants {n}",
                            i + 1,
                            row.name
                        ),
                        None => println!(
                            "  Optional read {}   {}   Access unverified",
                            i + 1,
                            row.name
                        ),
                    }
                }
            }
        }
        println!("Use /reads for access details. A grant does not prove the tool has run.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roster_checks_all_pages_and_profiles_and_rejects_stalled_listings() {
        let first = json!({"agents":[{"name":"a","profile":"one"}],"next":"opaque"});
        let list = |last: Value| {
            Client(|line: String| {
                let request: Value = serde_json::from_str(&line)?;
                assert_eq!(request["method"], "meta/identity/list");
                let page = match request["params"]["after"].as_str() {
                    None => &first,
                    Some("opaque") => &last,
                    _ => panic!("unexpected cursor"),
                };
                Ok(json!({"id":1,"result":page}).to_string())
            })
            .members()
        };
        let mut current = list(json!({"agents":[{"name":"b","profile":"two"}]})).unwrap();
        let mut roster = Roster::default();
        for (name, profile) in [("a", "one"), ("b", "two")] {
            assert!(!roster.matches(&current));
            roster.0.insert(
                name.into(),
                Member {
                    profile: profile.into(),
                    required: vec![],
                },
            );
        }
        assert!(roster.matches(&current));
        current.insert("b".into(), "other".into());
        assert!(!roster.matches(&current));
        assert!(list(first.clone()).is_err());
        assert!(list(json!({"agents":[],"next":"opaque"})).is_err());
        assert!(list(json!({"agents":[{"name":"b","profile":"two"}],"next":"opaque"})).is_err());
    }

    #[test]
    fn warm_needs_one_session_and_live_evidence() {
        let name = "editor:main";
        let status = json!({"status":"active","current_session_id":"first"});
        let changed = json!({"status":"active","current_session_id":"next"});
        let receipt = json!({"identity":name,"session_id":"first","record_revision":7});
        let mut tools = json!({"identity":name,"session_id":"first",
            "tools_source":"live","tools":["docs"]});
        assert!(warmed(name, &status, &receipt, &tools, &status).is_some());
        assert!(warmed(name, &changed, &receipt, &tools, &status).is_none());
        assert!(warmed(name, &status, &receipt, &tools, &changed).is_none());
        for (key, value) in [
            ("identity", json!("other:main")),
            ("session_id", json!("next")),
            ("record_revision", json!(null)),
        ] {
            let mut wrong = receipt.clone();
            wrong[key] = value;
            assert!(warmed(name, &status, &wrong, &tools, &status).is_none());
        }
        tools["tools_source"] = json!("recorded");
        assert!(warmed(name, &status, &receipt, &tools, &status).is_none());
    }

    #[test]
    fn warm_stops_before_build_on_unknown_member_or_changed_roster() {
        let mut review = Review::default();
        review.roster.0.insert(
            "editor:main".into(),
            Member {
                profile: "editor".into(),
                required: vec![],
            },
        );
        warm(&review, "other:main", |_| panic!("unexpected RPC"));
        warm(&review, "editor:main", |line| {
            let rpc: Value = serde_json::from_str(&line)?;
            assert_eq!(rpc["method"], "meta/identity/list");
            Ok(
                json!({"id":1,"result":{"agents":[{"name":"other:main","profile":"editor"}]}})
                    .to_string(),
            )
        });
    }

    #[test]
    fn partial_grant_lists_cannot_prove_zero() {
        for rows in [json!(null), json!({}), json!([{"unreadable":true}])] {
            assert!(!complete_listing(&json!({"grants":[],"unreadable":rows})));
        }
        assert!(!complete_listing(&json!({})));
        assert!(complete_listing(&json!({"grants":[]})));
        assert!(complete_listing(&json!({"grants":[],"unreadable":[]})));
    }

    #[test]
    fn inventory_must_match_identity_session_and_provenance() {
        let current = json!({"status":"active","current_session_id":"first"});
        let mut tools = json!({"identity":"editor:main","session_id":"first",
            "tools_source":"live","tools":["docs"]});
        let observe =
            |data: &Value| observation("editor:main", &current, data).map(|row| row.source);
        assert_eq!(observe(&tools), Some("live"));
        assert!(observation("other:main", &current, &tools).is_none());
        let changed = json!({"status":"active","current_session_id":"next"});
        assert!(observation("editor:main", &changed, &tools).is_none());
        let inactive = json!({"status":"retired","current_session_id":"first"});
        assert!(observation("editor:main", &inactive, &tools).is_none());
        tools["tools_source"] = json!("recorded");
        assert_eq!(observe(&tools), Some("recorded"));
        tools["tools_source"] = json!("no_build_recorded");
        assert_eq!(observe(&tools), None);
        tools["tools"] = json!([]);
        assert_eq!(observe(&tools), Some("no build recorded"));
        tools["tools_source"] = json!("unknown");
        assert_eq!(observe(&tools), None);
    }
}
