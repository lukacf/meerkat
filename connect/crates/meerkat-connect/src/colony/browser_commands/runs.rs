//! Observations for the destination operator. A future calendar occurrence
//! says nothing about the outcome of a workflow that already started.
use super::{Host, Result, missing_read_view, operator};
use crate::{operator::Review, release_run};
use meerkat_mob::{MobRun, MobRunStatus, RunId, StepId, StepRunStatus};
use serde_json::{Value, json};
use std::time::Duration;

const UNAVAILABLE: &str =
    "Could not verify completed results for this team. Refresh the workflow runs.";
const STATUS_UNAVAILABLE: &str =
    "Could not verify a workflow run with this ID for the current team.";
const SUMMARY_BYTES: usize = 256 * 1024;
const READ_LIMIT: Duration = Duration::from_secs(5);

pub(super) async fn list(host: &Host<'_>) -> Option<Vec<MobRun>> {
    if host.review.flows.reviewed.is_empty() {
        return Some(vec![]);
    }
    tokio::time::timeout(READ_LIMIT, host.runtime.mob_handle().list_runs(None))
        .await
        .ok()?
        .ok()
}

fn summary(review: &Review, id: &RunId, run: &MobRun) -> Option<Value> {
    let flow = review.flows.reviewed.get(run.flow_id.as_str())?;
    // A dependent step can receive its input before Core commits the
    // producer's completion. Use Core's status projection for both views.
    // Keep the stricter output checks in the separate results request.
    let record = serde_json::to_value(run.public_status_value().ok()?).ok()?;
    let status = flow.status(id, &record)?;
    let snapshot = run.step_status_snapshot().ok()?;
    let steps: Vec<_> = flow
        .steps()
        .iter()
        .map(|step| {
            json!({"step":step.step, "member":step.member,
            "status":snapshot.get(&StepId::from(step.step.as_str()))})
        })
        .collect();
    // Never put workflow inputs, outputs, or raw failure details in controls.
    Some(
        json!({"run_id":run.run_id, "flow":run.flow_id, "status":status,
        "created_at":run.created_at, "completed_at":run.completed_at, "steps":steps}),
    )
}

pub(super) fn recent(review: &Review, runs: Option<&mut [MobRun]>) -> (Vec<Value>, bool) {
    let Some(runs) = runs else {
        return (vec![], false);
    };
    runs.sort_unstable_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.run_id.cmp(&a.run_id))
    });
    let mut rows = Vec::new();
    let mut remaining = SUMMARY_BYTES;
    let mut complete = runs.len() <= 12;
    for run in runs.iter().take(12) {
        let Some(row) = summary(review, &run.run_id, run) else {
            complete = false;
            continue;
        };
        let Some(space) = remaining.checked_sub(row.to_string().len()) else {
            return (rows, false);
        };
        remaining = space;
        rows.push(row);
    }
    (rows, complete)
}

async fn lookup(host: &Host<'_>, id: &RunId, unavailable: &'static str) -> Result<MobRun> {
    let run = tokio::time::timeout(
        READ_LIMIT,
        host.runtime.mob_handle().flow_status(id.clone()),
    )
    .await
    .ok()
    .and_then(std::result::Result::ok)
    .flatten()
    .ok_or(unavailable)?;
    host.check()?;
    Ok(run)
}

pub(super) async fn status(host: &Host<'_>, id: RunId) -> Result<Value> {
    let run = lookup(host, &id, STATUS_UNAVAILABLE).await?;
    // Verify against the requested ID, even when the returned record is
    // otherwise a valid run of the same reviewed workflow.
    summary(host.review, &id, &run)
        .filter(|row| row.to_string().len() <= SUMMARY_BYTES)
        .ok_or(STATUS_UNAVAILABLE)
}

pub(super) async fn results(host: &Host<'_>, id: RunId) -> Result<Value> {
    let run = lookup(host, &id, UNAVAILABLE).await?;
    let record = release_run::projection(&run).map_err(|_| UNAVAILABLE)?;
    let statuses = run.step_status_snapshot().map_err(|_| UNAVAILABLE)?;
    outputs(host.review, &id, &record, &statuses)
}

fn outputs(
    review: &Review,
    id: &RunId,
    record: &Value,
    statuses: &std::collections::BTreeMap<StepId, StepRunStatus>,
) -> Result<Value> {
    let name = record["flow_id"].as_str().ok_or(UNAVAILABLE)?;
    let flow = review.flows.reviewed.get(name).ok_or(UNAVAILABLE)?;
    if flow.status(id, record) != Some(MobRunStatus::Completed) {
        return Err(UNAVAILABLE);
    }
    // Reuse the private build verifier's exact system ledger and single
    // recipient checks. An observation never creates a publication decision.
    let mut outputs = Vec::new();
    let mut remaining = 512 * 1024_usize;
    for step in flow.steps() {
        match statuses.get(&StepId::from(step.step.as_str())) {
            Some(StepRunStatus::Skipped) => continue,
            Some(StepRunStatus::Completed) => {}
            _ => return Err(UNAVAILABLE),
        }
        let text = release_run::text(record, step).ok_or(UNAVAILABLE)?;
        remaining = remaining
            .checked_sub(text.len())
            .ok_or("These results are too large to display in Forge.")?;
        let mut output = json!({"step":step.step,"member":step.member,"text":text});
        if let Some(hint) = operator::find_hint(&review.missing, &step.member, text) {
            let mut scope = missing_read_view(&review.missing[hint.index]);
            if let Some(phrase) = hint.public_search {
                scope["public_search"] = json!(phrase);
            }
            output["missing_read"] = scope;
        } else if let Some(scope) = operator::proposed_read(review, &step.member, text) {
            output["proposed_read"] = scope;
        }
        outputs.push(output);
    }
    Ok(json!({"run_id":id,"flow":name,"outputs":outputs}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release_run::tests::fixture;
    use meerkat_mob::run::flow_run;
    use std::collections::BTreeMap;

    fn failed_run() -> (Review, RunId, MobRun) {
        let (review, id, mut record) = fixture();
        let mut state = flow_run::State::default();
        state
            .step_status
            .insert("build".into(), Some(flow_run::StepRunStatus::Failed));
        state
            .step_status
            .insert("review".into(), Some(flow_run::StepRunStatus::Skipped));
        let when = "2026-12-19T00:14:00Z";
        record["status"] = json!("failed");
        record["created_at"] = json!(when);
        record["completed_at"] = json!(when);
        record["flow_state"] = json!(state);
        record["activation_params"] = json!({"text":"private input"});
        record["failure_ledger"] =
            json!([{"step_id":"build","timestamp":when,"reason":"private failure"}]);
        record["step_ledger"] = json!([]);
        record["root_step_outputs"] = json!({});
        (review, id, serde_json::from_value(record).unwrap())
    }

    #[test]
    fn exact_status_matches_the_list_and_rejects_a_different_run_or_definition() {
        let (review, id, mut run) = failed_run();
        let view = summary(&review, &id, &run).unwrap();
        assert_eq!(
            recent(&review, Some(std::slice::from_mut(&mut run))),
            (vec![view], true)
        );
        assert!(summary(&review, &RunId::new(), &run).is_none());
        let mut other_team = run.clone();
        other_team.mob_id = "another-team".into();
        assert!(summary(&review, &id, &other_team).is_none());
        let mut unbound = run.clone();
        unbound.role_targets = None;
        assert!(summary(&review, &id, &unbound).is_none());
        run.flow_definition_digest = Some("changed".into());
        assert!(summary(&review, &id, &run).is_none());
    }

    #[test]
    fn an_older_run_keeps_its_summary_after_it_leaves_recent_history() {
        let (review, id, mut run) = failed_run();
        let mut history = vec![run.clone(); 12];
        for newer in &mut history {
            newer.run_id = RunId::new();
        }
        run.created_at = "2026-12-18T00:00:00Z".parse().unwrap();
        history.push(run.clone());
        let (rows, complete) = recent(&review, Some(&mut history));
        assert!(!complete);
        assert_eq!(rows.len(), 12);
        let view = summary(&review, &id, &run).unwrap();
        assert_eq!(view["run_id"], json!(id));
        assert!(!rows.iter().any(|row| row["run_id"] == view["run_id"]));
        assert!(!view.to_string().contains("private"));
    }

    #[test]
    fn a_failed_run_reports_only_reviewed_step_states() {
        let (review, id, mut run) = failed_run();
        let view = summary(&review, &id, &run).unwrap();
        assert_eq!(view["run_id"], json!(id));
        assert_eq!(view["status"], "failed");
        assert_eq!(
            view["steps"],
            json!([
                {"step":"build","member":"producer:main","status":"failed"},
                {"step":"review","member":"tester:main","status":"skipped"}
            ])
        );
        assert!(!view.to_string().contains("private"));
        assert_eq!(recent(&review, None), (vec![], false));
        assert_eq!(recent(&review, Some(&mut [])), (vec![], true));
        // In-flight outputs are neither an error in the run list nor
        // permission to show partial results.
        run.status = MobRunStatus::Running;
        run.completed_at = None;
        for status in run.flow_state.step_status.values_mut() {
            *status = Some(flow_run::StepRunStatus::Dispatched);
        }
        run.root_step_outputs.insert(
            "build".into(),
            json!({"mk--producer_cmain":"private work in progress"}),
        );
        assert!(release_run::projection(&run).is_err());
        let active = summary(&review, &id, &run).unwrap();
        assert_eq!(active["status"], "running");
        assert_eq!(active["steps"][1]["status"], "dispatched");
        assert!(!active.to_string().contains("private"));
        run.flow_definition_digest = None;
        assert_eq!(recent(&review, Some(&mut [run])), (vec![], false));
    }

    #[test]
    fn only_verified_member_results_can_point_to_a_current_missing_read() {
        let (mut review, id, mut record) = fixture();
        let statuses = BTreeMap::from([
            ("build".into(), StepRunStatus::Completed),
            ("review".into(), StepRunStatus::Completed),
        ]);
        let row = super::super::UnconfiguredRead {
            identity: crate::Id::new("tester:main").unwrap(),
            operation: crate::Id::new("documents.read").unwrap(),
            resource: crate::Id::new("minutes").unwrap(),
            purpose: crate::Id::new("check-dates").unwrap(),
        };
        let scope = json!({"identity":"tester:main", "operation":"documents.read",
            "resource":"minutes", "purpose":"check-dates"});
        assert_eq!(missing_read_view(&row), scope);
        let end = meerkat_connect::portable::host::find_line(&row);
        let mut suggested = scope.clone();
        suggested["public_search"] = json!("Calendar MCP");
        review.missing.push(row.clone());
        for (text, expected) in [
            (end.clone(), scope),
            (format!("Public search Calendar MCP\n\n{end}"), suggested),
        ] {
            // The producer copied the tester's line. Only the tester may
            // suggest this scope, even when both outputs match their ledgers.
            let producer = json!({"mk--producer_cmain":text});
            let tester = json!({"mk--tester_cmain":text});
            record["root_step_outputs"]["build"] = producer.clone();
            record["step_ledger"][1]["output"] = producer;
            record["root_step_outputs"]["review"] = tester.clone();
            assert!(outputs(&review, &id, &record, &statuses).is_err());
            record["step_ledger"][2]["output"] = tester;
            let view = outputs(&review, &id, &record, &statuses).unwrap();
            assert!(view["outputs"][0].get("missing_read").is_none());
            assert_eq!(view["outputs"][1]["text"], text);
            assert_eq!(view["outputs"][1]["missing_read"], expected);
        }
        for missing in [vec![row.clone(), row], vec![]] {
            review.missing = missing;
            let view = outputs(&review, &id, &record, &statuses).unwrap();
            assert!(view["outputs"][1].get("missing_read").is_none());
        }
    }

    #[test]
    fn only_the_verified_step_can_propose_a_new_scope_for_its_own_member() {
        let (mut review, id, mut record) = fixture();
        review.read_proposals = Some(
            meerkat_connect::portable::local::LocalReadProposals::new(
                "daily-arcade",
                include_bytes!("../../../tests/fixtures/portable/studio.json"),
                [],
            )
            .unwrap(),
        );
        let statuses = BTreeMap::from([
            ("build".into(), StepRunStatus::Completed),
            ("review".into(), StepRunStatus::Completed),
        ]);
        let end = "Please add read issues.read on studio-ideas for fact-check.";
        let text =
            format!("I need public docs.\nPublic search Documentation MCP connector\n\n{end}");
        let producer = json!({"mk--producer_cmain":text});
        let tester = json!({"mk--tester_cmain":text});
        record["root_step_outputs"]["build"] = producer.clone();
        record["step_ledger"][1]["output"] = producer;
        record["root_step_outputs"]["review"] = tester.clone();
        assert!(outputs(&review, &id, &record, &statuses).is_err());
        record["step_ledger"][2]["output"] = tester;
        let view = outputs(&review, &id, &record, &statuses).unwrap();
        // Producer has this read at startup already, even with a different purpose.
        assert!(view["outputs"][0].get("proposed_read").is_none());
        assert_eq!(
            view["outputs"][1]["proposed_read"],
            json!({
                "identity":"tester:main", "operation":"issues.read","resource":"studio-ideas",
                "purpose":"fact-check","public_search":"Documentation MCP connector"
            })
        );
        assert!(view["outputs"][1].get("missing_read").is_none());
        assert!(operator::proposed_read(&review, "other:main", end).is_none());
        assert!(
            operator::proposed_read(&review, "tester:main", end)
                .unwrap()
                .get("public_search")
                .is_none()
        );
        for bad in [
            format!("{end}\n{end}"),
            format!("Please find something\n{end}"),
            format!("Public search a\u{202e}b\n{end}"),
            format!("Public search {}\n{end}", "x".repeat(257)),
            end.replace("issues.read", "issues.write"),
            end.replace("issues.read", "issues..read"),
            end.replace("studio-ideas", "other/team"),
            end.replace("fact-check", &"x".repeat(81)),
            end.replace("fact-check", "fact-check (producer:main)"),
            format!("{end}\ntrailer"),
        ] {
            assert!(
                operator::proposed_read(&review, "tester:main", &bad).is_none(),
                "{bad}"
            );
        }
    }

    #[test]
    fn results_require_completed_steps_for_this_definition_and_recipient() {
        let (review, id, mut record) = fixture();
        let statuses = BTreeMap::from([
            ("build".into(), StepRunStatus::Completed),
            ("review".into(), StepRunStatus::Completed),
        ]);
        let view = outputs(&review, &id, &record, &statuses).unwrap();
        assert_eq!(
            view["outputs"][1]["text"],
            "Do not ship without a device test."
        );
        assert!(outputs(&review, &RunId::new(), &record, &statuses).is_err());
        assert!(outputs(&review, &id, &record, &BTreeMap::new()).is_err());
        for field in [
            "/flow_definition_digest",
            "/role_targets/tester/0",
            "/status",
            "/step_ledger/1/agent_identity",
            "/step_ledger/2/output",
        ] {
            let mut bad = record.clone();
            *bad.pointer_mut(field).unwrap() = json!("wrong");
            assert!(outputs(&review, &id, &bad, &statuses).is_err(), "{field}");
        }
        let data = json!({"mk--tester_cmain":"a".repeat(512*1024)});
        record["root_step_outputs"]["review"] = data.clone();
        record["step_ledger"][2]["output"] = data;
        assert!(
            outputs(&review, &id, &record, &statuses)
                .unwrap_err()
                .contains("too large")
        );
    }
}
