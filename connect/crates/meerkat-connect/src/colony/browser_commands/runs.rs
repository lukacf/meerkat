//! Observations for the destination operator. A future calendar occurrence
//! says nothing about the outcome of a workflow that already started.
use super::{Host, Result, missing_read_view, operator};
use crate::{operator::Review, release_run};
use meerkat_mob::{MobRun, MobRunStatus, RunId, StepId, StepRunStatus};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use std::{collections::HashSet, time::Duration};

const UNAVAILABLE: &str =
    "Could not verify completed results for this team. Refresh the workflow runs.";
const STATUS_UNAVAILABLE: &str =
    "Could not verify a workflow run with this ID for the current team.";
const INPUTS_UNAVAILABLE: &str =
    "Could not verify reusable inputs for this completed workflow. Refresh the workflow runs.";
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

pub(super) fn activity(review: &Review, runs: Option<&[MobRun]>) -> Option<Value> {
    // With no current workflows, list() skips Core and returns an empty
    // history for the UI. Earlier revisions may still have active runs.
    if review.flows.reviewed.is_empty() {
        return None;
    }
    let runs = runs?;
    let mut seen = HashSet::with_capacity(runs.len());
    let (mut pending, mut running) = (0_usize, 0_usize);
    for run in runs {
        if run.mob_id.as_str() != review.flows.project || !seen.insert(&run.run_id) {
            return None;
        }
        // Count the whole destination, including runs whose definition
        // or recipients no longer qualify for an individual summary.
        match run.status() {
            MobRunStatus::Pending => pending += 1,
            MobRunStatus::Running => running += 1,
            MobRunStatus::Completed | MobRunStatus::Failed | MobRunStatus::Canceled => {}
        }
    }
    Some(json!({"pending":pending, "running":running}))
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
    let mut row = json!({"run_id":run.run_id, "flow":run.flow_id, "status":status,
        "created_at":run.created_at, "completed_at":run.completed_at, "steps":steps});
    if crate::operator::Workflows::reserved_inputs(
        &run.activation_params,
        review.studio_flow(run.flow_id.as_str()),
    ) {
        row["copy_inputs"] = json!(false);
    }
    Some(row)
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InputSelection {
    #[serde(deserialize_with = "exact_run_id")]
    run_id: RunId,
    flow: String,
    definition_digest: String,
}

fn exact_run_id<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<RunId, D::Error> {
    let text = String::deserialize(input)?;
    text.parse::<RunId>()
        .ok()
        .filter(|id| !id.as_uuid().is_nil() && id.to_string() == text)
        .ok_or_else(|| serde::de::Error::custom("expected an exact run ID"))
}

impl InputSelection {
    pub(super) async fn inputs(self, host: &Host<'_>) -> Result<Value> {
        let run = lookup(host, &self.run_id, INPUTS_UNAVAILABLE).await?;
        self.draft(host.review, &run).ok_or(INPUTS_UNAVAILABLE)
    }

    fn draft(&self, review: &Review, run: &MobRun) -> Option<Value> {
        let flow = review.flows.reviewed.get(&self.flow)?;
        if !run.activation_params.is_object()
            || self.definition_digest != flow.definition_digest()
            || flow.status(&self.run_id, &release_run::projection(run).ok()?)?
                != MobRunStatus::Completed
        {
            return None;
        }
        // For role-bound meta/run_flow calls Core stores only the caller's
        // params here. Bindings and any schedule key are separate. Recheck
        // that this exact object can enter a fresh review without changes.
        let params_json = run.activation_params.to_string();
        let request = review.activation(&self.flow, &params_json)?;
        if request["params"] != run.activation_params {
            return None;
        }
        Some(json!({
            "run_id": self.run_id, "flow": self.flow,
            "definition_digest": flow.definition_digest(), "params_json": params_json,
        }))
    }
}

pub(super) async fn results(host: &Host<'_>, id: RunId) -> Result<Value> {
    let run = lookup(host, &id, UNAVAILABLE).await?;
    let record = release_run::projection(&run).map_err(|_| UNAVAILABLE)?;
    let statuses = run.step_status_snapshot().map_err(|_| UNAVAILABLE)?;
    outputs(host.review, &id, &record, &statuses)
}

// A JSON handoff must remain usable by the next workflow step. Inspect only
// the single explicit request field. Never infer scope from prose describing
// the source, copied messages, partial matches or other JSON strings.
fn read_request(text: &str) -> Option<std::borrow::Cow<'_, str>> {
    #[derive(Deserialize)]
    struct Report<'a> {
        #[serde(borrow)]
        missing_sources: [&'a RawValue; 1],
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Missing {
        #[serde(rename = "source")]
        _source: String,
        needed_read: String,
    }
    // Like the workbook viewer, accept a single whole-response Markdown
    // fence. Never search prose, other languages or a second block for JSON.
    let report = if let Some(block) = text.trim().strip_prefix("```") {
        let (language, body) = block.split_once('\n')?;
        let language = language.trim_end_matches([' ', '\t', '\r']);
        if !language.is_empty() && !language.eq_ignore_ascii_case("json") {
            return None;
        }
        body.strip_suffix("\n```")?
    } else if text.trim_start().starts_with('{') {
        text
    } else {
        return Some(text.into());
    };
    // Serde also accepts positional arrays for structs. Check the original
    // entry so only named fields count and duplicate keys remain visible.
    let [entry] = serde_json::from_str::<Report<'_>>(report)
        .ok()?
        .missing_sources;
    if !entry.get().starts_with('{') {
        return None;
    }
    let missing = serde_json::from_str::<Missing>(entry.get()).ok()?;
    Some(missing.needed_read.into())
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
    let proposals = super::write_proposals::extract(review, id, record);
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
        if let Some(proposal) = proposals.iter().find(|p| p.step == step.step) {
            output["write_proposal"] = json!(proposal);
        }
        if let Some(request) = read_request(text) {
            if let Some(hint) = operator::find_hint(&review.missing, &step.member, &request) {
                let mut scope = missing_read_view(&review.missing[hint.index]);
                if let Some(phrase) = hint.public_search {
                    scope["public_search"] = json!(phrase);
                }
                output["missing_read"] = scope;
            } else if let Some(scope) = operator::proposed_read(review, &step.member, &request) {
                output["proposed_read"] = scope;
            } else if let Some(index) =
                operator::access_hint(&review.available, &step.member, &request).or_else(|| {
                    operator::bound_setup_hint(&review.available, &step.member, &request)
                })
            {
                let row = &review.available[index];
                // The browser selects by member and tool, not by scope. Only
                // link a row that also resolves uniquely in the live controls.
                if super::selection(review, &step.member, row.name.as_str()).is_ok() {
                    output["access_request"] = json!({"identity":row.identity,"tool":row.name});
                }
            }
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

    fn completed_run() -> (Review, InputSelection, MobRun) {
        let (review, run_id, mut record) = fixture();
        let selection = InputSelection {
            run_id,
            flow: "prototype".into(),
            definition_digest: review.flows.reviewed["prototype"]
                .definition_digest()
                .into(),
        };
        let when = "2026-12-19T00:14:00Z";
        let mut state = flow_run::State::default();
        for step in ["build", "review"] {
            state
                .step_status
                .insert(step.into(), Some(flow_run::StepRunStatus::Completed));
        }
        for row in record["step_ledger"].as_array_mut().unwrap() {
            row["timestamp"] = json!(when);
        }
        record["created_at"] = json!(when);
        record["completed_at"] = json!(when);
        record["flow_state"] = json!(state);
        record["failure_ledger"] = json!([]);
        record["activation_params"] = json!({"ticket":u64::MAX,"topic":["private input"]});
        (review, selection, serde_json::from_value(record).unwrap())
    }

    #[test]
    fn only_run_inputs_returns_the_effective_object_as_text() {
        let (review, selection, mut run) = completed_run();
        let id = &selection.run_id;
        let params = run.activation_params.to_string();
        assert!(params.contains("18446744073709551615"));
        assert_eq!(
            selection.draft(&review, &run).unwrap(),
            json!({
                "run_id": id, "flow":"prototype", "definition_digest":selection.definition_digest,
                "params_json":params,
            })
        );
        let status = summary(&review, id, &run).unwrap();
        let (recent, complete) = recent(&review, Some(std::slice::from_mut(&mut run)));
        assert!(complete);
        assert_eq!(recent.as_slice(), std::slice::from_ref(&status));
        let results = outputs(
            &review,
            id,
            &release_run::projection(&run).unwrap(),
            &run.step_status_snapshot().unwrap(),
        )
        .unwrap();
        for view in [status, results] {
            assert!(!view.to_string().contains("private input"));
            assert!(view.get("params_json").is_none());
        }
    }

    #[test]
    fn run_inputs_requires_the_exact_completed_record_and_current_selection() {
        let (review, mut selection, run) = completed_run();
        let mut record = json!(run);
        for field in [
            "/run_id",
            "/mob_id",
            "/flow_id",
            "/flow_definition_digest",
            "/role_targets/tester/0",
            "/role_targets",
        ] {
            let mut bad = record.clone();
            *bad.pointer_mut(field).unwrap() = match field {
                "/run_id" => json!(RunId::new()),
                "/role_targets" => Value::Null,
                _ => json!("other"),
            };
            assert!(
                selection
                    .draft(&review, &serde_json::from_value(bad).unwrap())
                    .is_none(),
                "{field}"
            );
        }
        for state in ["pending", "running", "failed", "canceled"] {
            record["status"] = json!(state);
            assert!(
                selection
                    .draft(&review, &serde_json::from_value(record.clone()).unwrap())
                    .is_none()
            );
        }
        selection.flow = "other".into();
        assert!(selection.draft(&review, &run).is_none());
        selection.flow = "prototype".into();
        selection.definition_digest.push('0');
        assert!(selection.draft(&review, &run).is_none());
    }

    #[test]
    fn run_inputs_reuses_the_activation_object_and_byte_limits() {
        let (review, selection, mut run) = completed_run();
        for params in [
            json!(null),
            json!([]),
            json!("private input"),
            json!({"private_revision":{"source_html":"unverified"}}),
            json!({"x":"é".repeat(8189)}),
        ] {
            run.activation_params = params;
            assert!(selection.draft(&review, &run).is_none());
        }
        run.activation_params = json!({"private_revision":{"source_html":"hidden-source"}});
        let summary = summary(&review, &selection.run_id, &run).unwrap();
        assert_eq!(summary["copy_inputs"], false);
        assert!(!summary.to_string().contains("hidden-source"));
        run.activation_params = json!({"x":"é".repeat(8188)});
        assert_eq!(run.activation_params.to_string().len(), 16 * 1024);
        assert!(selection.draft(&review, &run).is_some());
    }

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
    fn activity_counts_older_revisions_beyond_recent_history_without_disclosing_them() {
        let (review, _, mut run) = failed_run();
        let mut history = vec![run.clone(); 12];
        for newer in &mut history {
            newer.run_id = RunId::new();
        }
        run.created_at = "2026-12-18T00:00:00Z".parse().unwrap();
        run.completed_at = None;
        run.flow_definition_digest = Some("previous".into());
        run.status = MobRunStatus::Running;
        history.push(run.clone());
        run.run_id = RunId::new();
        run.flow_id = "retired".into();
        run.status = MobRunStatus::Pending;
        history.push(run.clone());
        run.run_id = RunId::new();
        run.status = MobRunStatus::Running;
        history.push(run);

        assert_eq!(
            activity(&review, Some(&history)),
            Some(json!({"pending":1,"running":2}))
        );
        let (rows, complete) = recent(&review, Some(&mut history));
        assert!(!complete);
        assert_eq!(rows.len(), 12);
        assert!(rows.iter().all(|row| row["status"] == "failed"));
    }

    #[test]
    fn activity_distinguishes_observed_idle_from_unknown() {
        let (mut review, _, mut run) = failed_run();
        let idle = Some(json!({"pending":0,"running":0}));
        assert_eq!(activity(&review, Some(&[])), idle);
        assert_eq!(activity(&review, Some(std::slice::from_ref(&run))), idle);
        assert_eq!(activity(&review, None), None);
        assert_eq!(activity(&review, Some(&[run.clone(), run.clone()])), None);
        run.mob_id = "another-team".into();
        assert_eq!(activity(&review, Some(&[run])), None);
        review.flows.reviewed.clear();
        assert_eq!(activity(&review, Some(&[])), None);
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
    fn access_requests_only_link_one_configured_read_for_the_verified_member() {
        let (mut review, id, mut record) = fixture();
        let statuses = BTreeMap::from([
            ("build".into(), StepRunStatus::Completed),
            ("review".into(), StepRunStatus::Completed),
        ]);
        let row = || operator::Read {
            identity: crate::Id::new("tester:main").unwrap(),
            operation: crate::Id::new("documents.read").unwrap(),
            resource: crate::Id::new("minutes").unwrap(),
            purpose: crate::Id::new("check-dates").unwrap(),
            name: "read_minutes".into(),
            mcp_server: None,
            public_arguments: Default::default(),
        };
        review.available.push(row());
        let line = review.available[0].review_line();
        let find = "Please find documents.read on minutes for check-dates (tester:main).";
        let add = "Please add read documents.read on minutes for check-dates.";
        let report = json!({"missing_sources":[{"source":"minutes","needed_read":line}]});
        let mut results = |review: &Review, text: &str| {
            // Both members returned the same text. The producer cannot
            // suggest the tester's read, even with a matching ledger.
            let producer = json!({"mk--producer_cmain":text});
            let tester = json!({"mk--tester_cmain":text});
            record["root_step_outputs"]["build"] = producer.clone();
            record["step_ledger"][1]["output"] = producer;
            record["root_step_outputs"]["review"] = tester.clone();
            record["step_ledger"][2]["output"] = Value::Null;
            assert!(outputs(review, &id, &record, &statuses).is_err());
            record["step_ledger"][2]["output"] = tester;
            let mut view = outputs(review, &id, &record, &statuses).unwrap();
            assert!(view["outputs"][0].get("access_request").is_none());
            let output = &mut view["outputs"][1];
            assert_eq!(output["text"], text);
            assert!(output.get("missing_read").is_none());
            assert!(output.get("proposed_read").is_none());
            output.get_mut("access_request").map(Value::take)
        };
        for text in [
            line.clone(),
            format!("I need the meeting date.\r\n{line}\r\n"),
            report.to_string(),
            format!("```json\n{report}\n```"),
            find.to_owned(),
            add.to_owned(),
            format!("Public search Calendar MCP\n\n{find}"),
            json!({"missing_sources":[{"source":"minutes","needed_read":format!("Public search Calendar MCP\n{add}")}]}).to_string(),
        ] {
            assert_eq!(
                results(&review, &text),
                Some(json!({"identity":"tester:main","tool":"read_minutes"}))
            );
        }
        for text in [
            format!("{line} "),
            format!("{line}\n{line}"),
            line.replace("minutes", "notes"),
            find.replace("tester:main", "producer:main"),
            find.replace("check-dates", "other-purpose"),
            add.replace("check-dates", "other-purpose"),
            add.replace("documents.read", "calendar.read"),
            add.replace("minutes", "notes"),
            format!("{find}\n{add}"),
            format!("{line}\n{find}"),
            format!("{line}\n{add}"),
            format!("{add} "),
            format!("Public search A\u{202e}B\n{find}"),
            json!({"missing_sources":[{"source":line,"needed_read":""}]}).to_string(),
            json!({"missing_sources":[{"source":"minutes","needed_read":line,"tool":"read_minutes"}]}).to_string(),
        ] {
            assert_eq!(results(&review, &text), None);
        }
        review.available.push(operator::Read {
            name: "other_tool".into(),
            ..row()
        });
        assert_eq!(results(&review, &line), None);
        assert_eq!(results(&review, find), None);
        assert_eq!(results(&review, add), None);
        review.available[1] = operator::Read {
            resource: crate::Id::new("notes").unwrap(),
            ..row()
        };
        assert_eq!(results(&review, &line), None);
        assert_eq!(results(&review, find), None);
        assert_eq!(results(&review, add), None);
        review.available.clear();
        assert_eq!(results(&review, &line), None);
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
        let report =
            json!({"missing_sources":[{"source":"minutes","needed_read":end}]}).to_string();
        for (text, expected) in [
            (end.clone(), scope.clone()),
            (report.clone(), scope.clone()),
            (format!("```json\n{report}\n```"), scope.clone()),
            (format!(" \r\n```JSON \r\n{report}\r\n```\n"), scope.clone()),
            (format!("```\n{report}\n```"), scope),
            (format!("Public search Calendar MCP\n\n{end}"), suggested.clone()),
            (
                json!({"missing_sources":[{"source":"minutes","needed_read":format!("Public search Calendar MCP\n{end}")}]}).to_string(),
                suggested,
            ),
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
    fn a_structured_report_must_identify_one_unambiguous_read() {
        let line = "Please add read issues.read on studio-ideas for fact-check.";
        let missing = json!({"source":"issues","needed_read":line});
        for value in [
            json!({"observations":[line]}),
            json!({"missing_sources":[]}),
            json!({"missing_sources":[["issues",line]]}),
            json!({"missing_sources":[missing,missing]}),
            json!({"missing_sources":[{"source":line}]}),
            json!({"missing_sources":[{"source":"issues","needed_read":line,"member":"tester:main"}]}),
            json!({"missing_sources":[{"source":"issues","needed_read":[line]}]}),
        ] {
            assert!(read_request(&value.to_string()).is_none());
        }
        for bad in [
            r#"{"missing_sources":[],"missing_sources":[{"source":"x","needed_read":"a"}]}"#,
            r#"{"missing_sources":[{"source":"x","needed_read":"a","needed_read":"b"}]}"#,
        ] {
            assert!(read_request(bad).is_none());
        }
    }

    #[test]
    fn fenced_requests_must_be_a_single_complete_json_document() {
        let line = "Please add read issues.read on studio-ideas for fact-check.";
        let report = json!({"missing_sources":[{"source":"issues","needed_read":line}]});
        let block = format!("```json\n{report}\n```");
        assert_eq!(read_request(&block).as_deref(), Some(line));
        for bad in [
            format!("{block}\nAnother thought"),
            format!("{block}\n{block}"),
            format!("```rust\n{report}\n```"),
            format!("```json\n{line}\n```"),
            format!("```json\n{report}"),
            format!("```json\n{report}\n{report}\n```"),
        ] {
            assert!(read_request(&bad).is_none());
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
        let handoff = json!({"observations":[],"gaps":[],"missing_sources":[{"source":"studio","needed_read":text}]}).to_string();
        let structured = json!({"mk--tester_cmain":handoff});
        record["root_step_outputs"]["review"] = structured.clone();
        record["step_ledger"][2]["output"] = structured;
        let actual = outputs(&review, &id, &record, &statuses).unwrap();
        assert_eq!(
            actual["outputs"][1]["proposed_read"],
            view["outputs"][1]["proposed_read"]
        );
        assert_eq!(actual["outputs"][1]["text"], handoff);
        // The same verified result now points to access for the bound scope,
        // even if the original proposal would still pass the importer's checks.
        review.available.push(operator::Read {
            identity: crate::Id::new("tester:main").unwrap(),
            operation: crate::Id::new("issues.read").unwrap(),
            resource: crate::Id::new("studio-ideas").unwrap(),
            purpose: crate::Id::new("fact-check").unwrap(),
            name: "read_issues".into(),
            mcp_server: None,
            public_arguments: Default::default(),
        });
        let bound = outputs(&review, &id, &record, &statuses).unwrap();
        let output = &bound["outputs"][1];
        assert_eq!(
            output["access_request"],
            json!({"identity":"tester:main","tool":"read_issues"})
        );
        assert!(output.get("proposed_read").is_none());
        assert!(output.get("missing_read").is_none());
        assert!(bound["outputs"][0].get("access_request").is_none());
        review.available.clear();
        assert!(operator::proposed_read(&review, "other:main", end).is_none());
        assert!(
            operator::proposed_read(&review, "tester:main", end)
                .unwrap()
                .get("public_search")
                .is_none()
        );
        for bad in [
            format!("{end}\n{end}"),
            format!("Missing evidence. {end}"),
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
