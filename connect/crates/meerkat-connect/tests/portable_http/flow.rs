//! One native flow activation drives both members. Only the model is scripted.

use super::*;
use meerkat_core::types::SystemNoticeBlock;
use meerkat_mob::{MobRunStatus, StepRunStatus, mob_machine_run_status_is_terminal};
use meerkat_mobkit::member_comms_id::roster_member_id_for_identity;

const DESK: &str = "launch-desk";
const CALENDAR: &str = "release_calendar";
const HANDOFF: &str = "Channel reports Thursday. The seed exchange is unconfirmed.";
const BRIEF: &str = "The seed library opens Friday at 10 a.m. The channel says Thursday. Confirm the seed exchange.";

struct BriefingModel;

#[async_trait]
impl LlmClient for BriefingModel {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_llm_core::LlmStream<'a> {
        let prompt = request
            .messages
            .iter()
            .rev()
            .find_map(|message| {
                let Message::SystemNotice(notice) = message else {
                    return None;
                };
                match notice.blocks.as_slice() {
                    [
                        SystemNoticeBlock::RuntimeNotice {
                            category, detail, ..
                        },
                    ] if category == "flow_step" => detail.as_deref(),
                    _ => None,
                }
            })
            .expect("a native workflow step reaches the member as a typed notice");
        let (own, other, reply) = if prompt.contains("Read the latest launch-channel updates") {
            (HISTORY, CALENDAR, HANDOFF)
        } else {
            assert!(
                prompt.contains("Output from research") && prompt.contains(HANDOFF),
                "{prompt}"
            );
            assert!(
                !prompt.contains("basil"),
                "raw channel snapshot leaked into the handoff"
            );
            (CALENDAR, HISTORY, BRIEF)
        };
        assert!(request.tools.iter().any(|tool| tool.name == own));
        assert!(!request.tools.iter().any(|tool| tool.name == other));

        let result = request.messages.iter().find_map(|message| match message {
            Message::ToolResults { results, .. } => results.iter().find(|r| r.tool_use_id == own),
            _ => None,
        });
        let (event, stop) = if let Some(record) = result {
            let text = record.text_content();
            assert!(!record.is_error, "{text}");
            if own == HISTORY {
                assert!(
                    text.contains("Thursday") && text.contains("seed exchange"),
                    "{text}"
                );
            } else {
                assert!(
                    text.contains("Friday") && text.contains("10 a.m."),
                    "{text}"
                );
            }
            (
                LlmEvent::TextDelta {
                    delta: reply.into(),
                    meta: None,
                },
                meerkat::StopReason::EndTurn,
            )
        } else {
            (
                LlmEvent::ToolCallComplete {
                    id: own.into(),
                    name: own.into(),
                    args: json!({}),
                    meta: None,
                },
                meerkat::StopReason::ToolUse,
            )
        };
        Box::pin(futures_util::stream::iter([
            Ok(event),
            Ok(LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    Provider::OpenAI,
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            }),
            Ok(LlmEvent::Done {
                outcome: meerkat::LlmDoneOutcome::success(stop),
            }),
        ]))
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forge_briefing_runs_member_scoped_reads_and_passes_the_research_handoff() {
    let team =
        PortableTeam::parse(DESK, include_bytes!("../fixtures/portable/briefing.json")).unwrap();
    let workflows = team.workflows().unwrap();
    let workflow = &workflows["briefing"];
    let reads = DestinationReads::parse(
        &team,
        Some(include_bytes!(
            "../../examples/portable_team/paired.snapshots.json"
        )),
        [],
        |_, context| context.read_only_execution_required(),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let builder = team
        .prepare_meta(Some(reads.host_reads(None).unwrap()))
        .unwrap()
        .builder
        .session_identity_config_root(dir.path())
        .persistent_state(dir.path())
        .continuity_from_state_dir(dir.path())
        .await
        .unwrap()
        .default_llm_client(Arc::new(BriefingModel))
        .module_config(MetaConfig {
            modules: vec![],
            discovery: DiscoverySpec {
                namespace: DESK.into(),
                modules: vec![],
            },
            pre_spawn: vec![],
        });
    let runtime = timeout(BOUND, Box::pin(builder.build()))
        .await
        .unwrap()
        .unwrap();
    let identities = runtime.identity_runtime().unwrap();
    let (status, timed_out) = identities.wait_identity_bootstrap_terminal(BOUND).await;
    assert!(!timed_out && status.ready, "{status:?}");
    drop(identities);

    assert!(workflow.matches_definition(runtime.mob_handle().definition()));
    let targets = json!({"research":["research:main"],"editor":["editor:main"]});
    let started = rpc(
        &runtime,
        "meta/run_flow",
        workflow.request(Default::default()),
    )
    .await;
    assert_eq!(started["role_targets"], targets);
    let run_id = workflow.admitted(&started).unwrap();
    let run = timeout(BOUND, async {
        loop {
            let run = runtime
                .mob_handle()
                .flow_status(run_id.clone())
                .await
                .unwrap()
                .unwrap();
            if mob_machine_run_status_is_terminal(&run_id, &run.status).unwrap() {
                break run;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("briefing should finish");
    let status = rpc(&runtime, "meta/flow_status", json!({"run_id":run_id})).await;
    assert_eq!(
        workflow.status(&run_id, &status),
        Some(MobRunStatus::Completed)
    );
    stop(runtime).await;
    assert_eq!(
        run.status,
        MobRunStatus::Completed,
        "{:?}",
        run.failure_ledger
    );
    assert!(run.failure_ledger.is_empty());
    // The step ledger records system provenance. Its aggregate output is keyed
    // by the roster identity that actually produced each turn.
    let completed = run
        .step_ledger
        .iter()
        .filter(|entry| entry.status == StepRunStatus::Completed)
        .map(|entry| (entry.step_id.as_str(), entry.output.as_ref().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(completed.len(), 2, "{completed:?}");
    for (step, member, text) in [
        ("research", "research:main", HANDOFF),
        ("edit", "editor:main", BRIEF),
    ] {
        let producer = roster_member_id_for_identity(member);
        let expected = json!({(producer.as_str()): text});
        assert!(completed.contains(&(step, &expected)), "{completed:?}");
        assert_eq!(
            run.root_step_outputs[&meerkat_mob::StepId::from(step)],
            expected
        );
    }
}
