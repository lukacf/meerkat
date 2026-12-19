//! Observations for the destination operator. A future calendar occurrence
//! says nothing about the outcome of a workflow that already started.
use super::{Host, Result};
use crate::{operator::Review, release_run};
use meerkat_mob::{MobRun, MobRunStatus, RunId, StepId, StepRunStatus};
use serde_json::{Value, json};
use std::time::Duration;

const UNAVAILABLE: &str =
    "Could not verify completed results for this team. Refresh the workflow runs.";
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

fn summary(review: &Review, run: &MobRun) -> Option<Value> {
    let flow = review.flows.reviewed.get(run.flow_id.as_str())?;
    // A dependent step can receive its input before Core commits the
    // producer's completion. Use Core's status projection for the list.
    // Keep the stricter output checks in the separate results request.
    let record = serde_json::to_value(run.public_status_value().ok()?).ok()?;
    let status = flow.status(&run.run_id, &record)?;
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
    let mut remaining = 256 * 1024_usize;
    let mut complete = runs.len() <= 12;
    for run in runs.iter().take(12) {
        let Some(row) = summary(review, run) else {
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

pub(super) async fn results(host: &Host<'_>, id: RunId) -> Result<Value> {
    let run = tokio::time::timeout(
        READ_LIMIT,
        host.runtime.mob_handle().flow_status(id.clone()),
    )
    .await
    .ok()
    .and_then(std::result::Result::ok)
    .flatten()
    .ok_or(UNAVAILABLE)?;
    host.check()?;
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
        outputs.push(json!({"step":step.step,"member":step.member,"text":text}));
    }
    Ok(json!({"run_id":id,"flow":name,"outputs":outputs}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release_run::tests::fixture;
    use meerkat_mob::run::flow_run;
    use std::collections::BTreeMap;

    #[test]
    fn a_failed_run_reports_only_reviewed_step_states() {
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
        let mut run: MobRun = serde_json::from_value(record).unwrap();
        let view = summary(&review, &run).unwrap();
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
        let active = summary(&review, &run).unwrap();
        assert_eq!(active["status"], "running");
        assert_eq!(active["steps"][1]["status"], "dispatched");
        assert!(!active.to_string().contains("private"));
        run.flow_definition_digest = None;
        assert_eq!(recent(&review, Some(&mut [run])), (vec![], false));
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
