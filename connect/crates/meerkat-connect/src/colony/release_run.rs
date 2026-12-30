//! A completed workflow is its own durable source. Never substitute a
//! chat turn, an operator preview, or an agent supplied member name.
use super::{ContentDigest, Result, operator::Review};
use meerkat_connect::portable::{publication::PublicationRequest, workflow::WorkflowStep};
use meerkat_mob::{MobRunStatus, RunId, StepRunStatus, run::FLOW_RUN_PROVENANCE_AGENT_ID};
use meerkat_mobkit::{UnifiedRuntime, member_comms_id::roster_member_id_for_identity};
use serde_json::{Value, json};

pub(super) struct Evidence {
    run: RunId,
    step: String,
    member: String,
    record: ContentDigest,
}

impl Evidence {
    pub(super) fn record_digest(&self) -> &ContentDigest {
        &self.record
    }

    pub(super) fn member(&self) -> &str {
        &self.member
    }

    pub(super) fn interaction(&self) -> String {
        format!("workflow/{}/{}", self.run, self.step)
    }

    pub(super) async fn current(&self, runtime: &UnifiedRuntime) -> bool {
        record(runtime, &self.run)
            .await
            .is_ok_and(|value| digest(&value) == self.record)
    }
}

fn digest(value: &Value) -> ContentDigest {
    ContentDigest::of_bytes(value.to_string().as_bytes())
}

pub(super) async fn record(runtime: &UnifiedRuntime, id: &RunId) -> Result<Value> {
    if !runtime.speaks_for_composition() {
        return Err("no active team".into());
    }
    let run = runtime
        .mob_handle()
        .flow_status(id.clone())
        .await?
        .ok_or("missing workflow")?;
    projection(&run)
}

pub(super) fn projection(run: &meerkat_mob::MobRun) -> Result<Value> {
    let steps = run.step_status_snapshot()?;
    if run
        .root_step_outputs
        .keys()
        .any(|key| steps.get(key) != Some(&StepRunStatus::Completed))
    {
        return Err("output without native completion".into());
    }
    // Hash Core's public run projection, excluding store-local timestamps.
    Ok(serde_json::to_value(run.public_status_value()?)?)
}

// Portable steps use one-to-one dispatch with collection policy All.
// The ledger is credited to the flow machine. The single roster key
// and the run's immutable role targets identify the actual member.
pub(super) fn text<'a>(run: &'a Value, step: &WorkflowStep) -> Option<&'a str> {
    let output = run["root_step_outputs"].get(&step.step)?;
    let member = roster_member_id_for_identity(&step.member);
    let values = output.as_object()?;
    if values.len() != 1 {
        return None;
    }
    let mut dispatched = false;
    let mut completed = false;
    for row in run["step_ledger"]
        .as_array()?
        .iter()
        .filter(|row| row["step_id"] == step.step)
    {
        if row["agent_identity"] != FLOW_RUN_PROVENANCE_AGENT_ID {
            return None;
        }
        match row["status"].as_str()? {
            "dispatched" if !dispatched && !completed && row["output"].is_null() => {
                dispatched = true
            }
            "completed" if !completed && row["output"] == *output => completed = true,
            _ => return None,
        }
    }
    if !completed {
        return None;
    }
    values.get(member.as_str())?.as_str()
}

pub(super) fn proposal<'a>(
    review: &Review,
    request: &PublicationRequest,
    id: &RunId,
    step: &str,
    run: &'a Value,
) -> Option<(&'a str, Value)> {
    let name = run["flow_id"].as_str()?;
    let flow = review.flows.reviewed.get(name)?;
    if flow.status(id, run)? != MobRunStatus::Completed {
        return None;
    }
    let source = flow.steps().iter().find(|s| s.step == step)?;
    let body = request.proposed_html(&source.member, text(run, source)?)?;
    // Show all independent direct responses, even negative ones. No
    // reviewer text decides whether a publication is allowed.
    let mut feedback = vec![];
    let mut remaining = 128 * 1024_usize;
    for next in flow
        .steps()
        .iter()
        .filter(|s| s.member != source.member && s.receives_outputs_from.contains(&source.step))
    {
        let reply = text(run, next)?;
        if reply.trim().is_empty() {
            return None;
        }
        remaining = remaining.checked_sub(reply.len())?;
        feedback.push(json!({"step": next.step, "member": next.member, "output":reply}));
    }
    if feedback.is_empty() {
        return None;
    }
    Some((
        body,
        json!({
            "run_id": id, "flow_id": name, "step": step, "definition_sha256": flow.definition_digest(),
            "record_sha256": digest(run), "responses":feedback
        }),
    ))
}

/// Produce hints only. Each command reads the record again. Only a
/// publication can ask for a decision or deliver a file.
pub(super) fn review_commands(
    review: &Review,
    id: &RunId,
    run: &Value,
    selected: Option<&str>,
) -> Vec<String> {
    let mut commands = Vec::new();
    if review.publications.is_empty() {
        return commands;
    }
    let Some(flow) = run["flow_id"]
        .as_str()
        .and_then(|name| review.flows.reviewed.get(name))
    else {
        return commands;
    };
    for source in flow.steps() {
        if selected.is_some_and(|step| step != source.step) {
            continue;
        }
        for (index, request) in review.publications.iter().enumerate() {
            if request.member.as_str() == source.member
                && proposal(review, request, id, &source.step, run).is_some()
            {
                let selection = format!("{} {id} {}", index + 1, source.step);
                commands.push(format!("Check the local file with /delivery {selection}"));
                commands.push(format!(
                    "Review the original build with /publish {selection}"
                ));
            }
        }
    }
    commands
}

pub(super) async fn read(
    runtime: &UnifiedRuntime,
    review: &Review,
    request: &PublicationRequest,
    id: RunId,
    step: String,
) -> Result<(String, Value, Evidence)> {
    let run = record(runtime, &id).await?;
    let (body, context) = proposal(review, request, &id, &step, &run)
        .ok_or("missing completed proposal and direct review")?;
    Ok((
        body.to_owned(),
        context,
        Evidence {
            run: id,
            step,
            member: request.member.as_str().to_owned(),
            record: digest(&run),
        },
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{PortableTeam, operator::Workflows};

    pub(crate) fn fixture() -> (Review, RunId, Value) {
        let team = PortableTeam::parse(
            "daily-arcade",
            include_bytes!("../../tests/fixtures/portable/studio.json"),
        )
        .unwrap();
        let review = Review {
            flows: Workflows::from_team(&team).unwrap(),
            publications: team.publication_requests().to_vec(),
            ..Default::default()
        };
        let id = RunId::new();
        let producer = roster_member_id_for_identity("producer:main");
        let tester = roster_member_id_for_identity("tester:main");
        let proposal = format!(
            "<!doctype html><html>draft</html>\n{}",
            review.publications[0].review_line()
        );
        let source = json!({(producer.as_str()):proposal});
        let response = json!({(tester.as_str()):"Do not ship without a device test."});
        let run = json!({
            "run_id":id, "mob_id":"daily-arcade", "flow_id":"prototype",
            "flow_definition_digest":review.flows.reviewed["prototype"].definition_digest(),
            "role_targets":{"producer":[producer],"tester":[tester]},
            "status":"completed",
            "root_step_outputs":{"build":source, "review":response},
            "step_ledger":[
                {"step_id":"build","agent_identity":FLOW_RUN_PROVENANCE_AGENT_ID,"status":"dispatched","output":null},
                {"step_id":"build","agent_identity":FLOW_RUN_PROVENANCE_AGENT_ID,"status":"completed","output":source},
                {"step_id":"review","agent_identity":FLOW_RUN_PROVENANCE_AGENT_ID,"status":"completed","output":response}
            ]
        });
        (review, id, run)
    }

    #[test]
    fn review_commands_require_the_exact_completed_run_and_producer_step() {
        let (review, id, mut run) = fixture();
        let expected = vec![
            format!("Check the local file with /delivery 1 {id} build"),
            format!("Review the original build with /publish 1 {id} build"),
        ];
        assert_eq!(review_commands(&review, &id, &run, None), expected);
        assert_eq!(review_commands(&review, &id, &run, Some("build")), expected);
        assert!(review_commands(&review, &id, &run, Some("review")).is_empty());
        assert!(review_commands(&review, &RunId::new(), &run, None).is_empty());
        run["status"] = json!("running");
        assert!(review_commands(&review, &id, &run, None).is_empty());
        run["status"] = json!("completed");
        run["step_ledger"][2]["output"] = Value::Null;
        assert!(review_commands(&review, &id, &run, None).is_empty());
    }

    #[test]
    fn proposal_binds_the_native_run_and_includes_negative_feedback() {
        let (review, id, run) = fixture();
        let request = &review.publications[0];
        let (html, evidence) = proposal(&review, request, &id, "build", &run).unwrap();
        assert_eq!(html, "<!doctype html><html>draft</html>");
        assert_eq!(
            evidence["responses"][0]["output"],
            "Do not ship without a device test."
        );
        assert_eq!(evidence["responses"][0]["member"], "tester:main");
        assert!(proposal(&review, request, &RunId::new(), "build", &run).is_none());
        assert!(proposal(&review, request, &id, "review", &run).is_none());
        for field in [
            "/mob_id",
            "/flow_id",
            "/flow_definition_digest",
            "/role_targets/producer/0",
            "/role_targets/tester/0",
            "/status",
            "/step_ledger/1/status",
            "/step_ledger/1/agent_identity",
            "/step_ledger/2/output",
            "/root_step_outputs/build",
            "/root_step_outputs/review",
        ] {
            let mut changed = run.clone();
            *changed.pointer_mut(field).unwrap() = json!("changed");
            assert!(
                proposal(&review, request, &id, "build", &changed).is_none(),
                "{field}"
            );
        }
    }

    #[test]
    fn reject_ambiguous_incomplete_or_misdirected_outputs_even_if_ledger_agrees() {
        let (review, id, mut run) = fixture();
        let accepts =
            |run: &Value| proposal(&review, &review.publications[0], &id, "build", run).is_some();
        let producer = roster_member_id_for_identity("producer:main");
        let tester = roster_member_id_for_identity("tester:main");
        let mut duplicate = run.clone();
        let row = duplicate["step_ledger"][1].clone();
        duplicate["step_ledger"].as_array_mut().unwrap().push(row);
        assert!(!accepts(&duplicate));
        let mut repeated = run.clone();
        repeated["step_ledger"]
            .as_array_mut()
            .unwrap()
            .insert(0, run["step_ledger"][0].clone());
        assert!(!accepts(&repeated));
        let original = &run["root_step_outputs"]["build"][producer.as_str()];
        for (name, index, output) in [
            ("build", 1, json!({(tester.as_str()):original})),
            (
                "build",
                1,
                json!({(producer.as_str()):original,"other":original}),
            ),
            (
                "build",
                1,
                json!({(producer.as_str()):"<!doctype html><html>missing request</html>"}),
            ),
            ("review", 2, json!({(producer.as_str()):"self review"})),
            ("review", 2, json!({(tester.as_str()):"   "})),
            ("review", 2, json!({(tester.as_str()):"x".repeat(131073)})),
        ] {
            let mut changed = run.clone();
            changed["root_step_outputs"][name] = output.clone();
            changed["step_ledger"][index]["output"] = output;
            assert!(!accepts(&changed));
        }
        run["step_ledger"].as_array_mut().unwrap().pop();
        assert!(!accepts(&run));
    }
}
