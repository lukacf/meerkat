//! The question a member of a second mob asks a person, in a real turn.
//!
//! The fixture is the launch of the agent memory rows
//! ([`super::mob_memory_tests`]): a launch that composes an identity plane
//! for its launch mob and for a second mob of its host, with an agent of
//! ONE name, `desk`, in each. The row gives the launch what a gateway with
//! a Console gives it: durable decisions in a state directory and a Console
//! on which a person decides, so the launch mob's agent can ask a person.
//! The members' model calls the `ask_user` tool its member's build carries.

#![allow(clippy::expect_used)]

use std::sync::{Arc, Mutex, PoisonError};

use meerkat_core::ask_user::ASK_USER_TOOL;

use super::mob_memory_tests::{
    DESK, config_of_the_launch, desk, launch_with_memory, with_a_second_mob,
};
use crate::console_schedules::{ConsoleScheduleDoor, ConsoleScheduledSend};
use crate::durable_decisions::RuntimeDecisions;

/// What the row sends the launch mob's `desk` to make it ask.
const ASK_OF_THE_LAUNCH_DESK: &str = "ASK-LAUNCH-DESK: ask which day to release.";
/// What the row sends the second mob's `desk` to make it ask.
const ASK_OF_THE_SECOND_DESK: &str = "ASK-SECOND-DESK: ask which day to release.";
/// The file of the durable decisions under a state directory.
const DECISIONS_FILE: &str = "approval_decisions.sqlite3";

/// The id of the tool call the model makes for the ask `ask`.
fn call_id_of(ask: &str) -> String {
    format!(
        "call-{}",
        ask.split(':').next().unwrap_or_default().to_lowercase()
    )
}

/// A Console send path that sends nothing: installed, it says the launch
/// serves a Console on which a person decides.
struct APersonDecides;

#[async_trait::async_trait]
impl ConsoleScheduleDoor for APersonDecides {
    fn takes_a_persons_decision(&self) -> bool {
        true
    }

    fn refuses_every_caller(&self) -> bool {
        false
    }

    async fn send(&self, _send: &ConsoleScheduledSend, _delivery_key: &str) -> Result<(), String> {
        Ok(())
    }
}

/// A members' model that calls its member's `ask_user` tool once for the
/// newest ask its conversation holds ([`ASK_OF_THE_LAUNCH_DESK`],
/// [`ASK_OF_THE_SECOND_DESK`]) and answers every other request in text. It
/// keeps every request it was sent, rendered.
#[derive(Clone, Default)]
struct AsksAPerson {
    asked: Arc<Mutex<Vec<String>>>,
}

impl AsksAPerson {
    /// The first request whose messages hold every one of `needles`, once
    /// there is one, or none after thirty seconds.
    async fn request_with(&self, needles: &[&str]) -> Option<String> {
        for _ in 0..300 {
            let found = self
                .asked
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .find(|request| needles.iter().all(|needle| request.contains(needle)))
                .cloned();
            if found.is_some() {
                return found;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        None
    }
}

#[async_trait::async_trait]
impl meerkat_client::LlmClient for AsksAPerson {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a meerkat_client::LlmRequest,
    ) -> meerkat_client::types::LlmStream<'a> {
        // The newest ask of the conversation, called for once: a request
        // after the call carries the call, by its id, after the ask.
        let rendered = serde_json::to_string(&request.messages).unwrap_or_default();
        let call = [ASK_OF_THE_LAUNCH_DESK, ASK_OF_THE_SECOND_DESK]
            .into_iter()
            .filter_map(|ask| rendered.rfind(ask).map(|at| (at, ask)))
            .max_by_key(|(at, _)| *at)
            .and_then(|(at, ask)| {
                let after = rendered.get(at..).unwrap_or_default();
                (!after.contains(&call_id_of(ask))).then(|| call_id_of(ask))
            });
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(rendered);
        let (lead, stop_reason) = match call {
            Some(id) => (
                meerkat_client::LlmEvent::ToolCallComplete {
                    id,
                    name: ASK_USER_TOOL.to_string(),
                    args: serde_json::json!({
                        "title": "Release plan",
                        "questions": [{
                            "id": "day",
                            "prompt": "Which day?",
                            "choices": [
                                {"id": "mon", "label": "Monday"},
                                {"id": "fri", "label": "Friday"},
                            ],
                            "recommended": "mon",
                        }],
                    }),
                    meta: None,
                },
                meerkat_core::StopReason::ToolUse,
            ),
            None => (
                meerkat_client::LlmEvent::TextDelta {
                    delta: "noted".to_string(),
                    meta: None,
                },
                meerkat_core::StopReason::EndTurn,
            ),
        };
        let [usage, done] = crate::mob_handle_runtime::test_llm_usage::usage_then_done(
            request,
            meerkat_core::Provider::OpenAI,
            stop_reason,
        );
        Box::pin(futures::stream::iter(vec![Ok(lead), Ok(usage), Ok(done)]))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// On a host of two mobs whose launch mob's agents can ask a person, an
/// agent of the second mob that calls `ask_user` in a turn is answered, in
/// that turn, that no person can be asked: an answer could not be routed
/// back to a member of that mob. Nothing is held for it, under its name or
/// any other, and no decision store is written. The launch mob's agent of
/// the same name, asked after it, is asked, and the one set held is its
/// own. Each turn is sent through its mob's own identity runtime, and the
/// tool each model calls is the one its member's build carries.
#[tokio::test]
async fn a_second_mobs_agent_that_asks_a_person_in_a_turn_is_answered_that_none_can_be_asked() {
    let temp = tempfile::tempdir().expect("tempdir");
    let model = AsksAPerson::default();
    let of_the_members = model.clone();
    let mut kept = with_a_second_mob(
        launch_with_memory(&temp, config_of_the_launch(), move |spec| {
            spec.with_options(crate::mob_handle_runtime::MobBootstrapOptions {
                allow_ephemeral_sessions: false,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(Arc::new(of_the_members)),
            })
        })
        .await,
    )
    .await;
    // What a gateway with a Console gives its launch: a Console on which a
    // person decides, and durable decisions in its state directory. The
    // runtime fills its one question surface from them, for its launch mob.
    let state_dir = temp.path().join("decisions");
    std::fs::create_dir_all(&state_dir).expect("the state directory");
    kept.host
        .console_schedule_doors()
        .install(Arc::new(APersonDecides));
    let decisions = RuntimeDecisions::in_state_dir(
        &state_dir,
        meerkat_core::RealmId::parse("team").expect("realm"),
        crate::durable_decisions::DecisionIngressDeclarations::default(),
        Arc::new(
            crate::runtime::SqliteMetadataStore::open(state_dir.join("metadata.sqlite3"))
                .expect("a metadata store in the state directory"),
        ),
        kept.host.mob_handle().mob_id().to_string(),
        true,
    );
    kept.host.set_durable_decisions(decisions.clone());
    let text = |content: &str| meerkat_core::ContentInput::Text(content.to_string());
    let held = || {
        crate::ask_user::open_question_sets(&decisions)
            .expect("the open question sets read")
            .iter()
            .map(|set| set.asker().to_string())
            .collect::<Vec<_>>()
    };

    let second_context = kept.second_context().await;
    assert!(
        second_context.is_some(),
        "the second mob of the host has an identity plane"
    );
    if let Some(second_context) = second_context {
        let to_the_second_desk = second_context
            .runtime
            .send(&desk(), &text(ASK_OF_THE_SECOND_DESK))
            .await;
        assert!(
            to_the_second_desk.is_ok(),
            "the send to the second mob's agent: {:?}",
            to_the_second_desk.as_ref().err()
        );
    }
    let answered_the_second_desk = model
        .request_with(&[
            &call_id_of(ASK_OF_THE_SECOND_DESK),
            r#"\"outcome\":\"no_human_surface\""#,
        ])
        .await;
    assert!(
        answered_the_second_desk.is_some(),
        "the second mob's agent's call is answered, in its turn, that no person can be asked"
    );
    assert_eq!(
        held(),
        Vec::<String>::new(),
        "no question set is held for the second mob's agent, under any name"
    );
    assert!(
        !state_dir.join(DECISIONS_FILE).exists(),
        "the call of the second mob's agent writes no decision store"
    );

    let to_the_launch_desk = kept
        .launch_context
        .runtime
        .send(&desk(), &text(ASK_OF_THE_LAUNCH_DESK))
        .await;
    assert!(
        to_the_launch_desk.is_ok(),
        "the send to the launch mob's agent: {:?}",
        to_the_launch_desk.as_ref().err()
    );
    let answered_the_launch_desk = model
        .request_with(&[
            &call_id_of(ASK_OF_THE_LAUNCH_DESK),
            r#"\"outcome\":\"asked\""#,
        ])
        .await;
    assert!(
        answered_the_launch_desk.is_some(),
        "the launch mob's agent of the same name is asked: its launch has a person to ask"
    );
    assert_eq!(
        held(),
        vec![DESK.to_string()],
        "one set is held: the launch mob's agent's"
    );
    kept.shut_down().await;
}

/// Rows of a destroy of a mob of the host whose request is abandoned while
/// the host releases what it kept for the mob.
///
/// The fixture is the launch of the agent memory rows with its second mob,
/// which is the mob the rows destroy, and a third mob the mob set built for
/// the host that has no entry yet: the task that follows the set is held,
/// and a destroy asks for no pass, so the first pass after the third mob's
/// build is the one the destroy's release makes. That pass is stood still
/// between taking the third mob's wiring and putting its entry in, and the
/// destroy's request is dropped there.
mod a_destroy_that_is_abandoned {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    use meerkat_mob::MobId;

    use super::super::mob_entries_tests::{set_of, shut_down};
    use super::super::mob_memory_tests::{
        KeptMemory, definition_keeping_memory, launch_keeping_memory,
    };
    use crate::memory::sqlite_store::HOSTED_MOBS_DIR;
    use crate::rpc::mob_addressing::MobRefusalDoor;
    use crate::rpc::mob_hosting::{MOBS_DESTROY, handle_mob_hosting_method};

    /// How long a row waits for a step of the host before it says that the
    /// step did not come.
    const A_STEP: Duration = Duration::from_secs(60);

    /// What a row reads after the abandoned destroy.
    struct Abandoned {
        kept: KeptMemory,
        /// The mob the destroy named.
        destroyed: MobId,
        /// The mob whose entry the destroy's release was making.
        built: MobId,
        /// The directory of the destroyed mob's memory.
        memory_of_the_destroyed: PathBuf,
        /// The topology state file beside the destroyed mob's store, when
        /// the mob had a store file.
        state_of_the_destroyed: Option<PathBuf>,
    }

    /// The destroy of the second mob, dropped while its release's pass
    /// stands between taking the third mob's wiring and putting its entry
    /// in; then the standstill ended, and the table's tasks at rest.
    async fn a_destroy_dropped_in_its_release(temp: &tempfile::TempDir) -> Abandoned {
        let kept = launch_keeping_memory(temp).await;
        let destroyed = kept.second_id.clone();
        let table = Arc::clone(kept.host.other_mobs());
        assert!(
            kept.second_context().await.is_some(),
            "the second mob resolves before its destroy"
        );
        assert!(
            table.entry_in_tests(&destroyed).is_some(),
            "the second mob has its entry before its destroy"
        );

        // What the host keeps for the second mob: its memory directory, and
        // a topology state file beside its store when it has a store file.
        let memory_of_the_destroyed = kept.of_the_second().root().to_path_buf();
        assert_eq!(
            memory_of_the_destroyed,
            temp.path()
                .join("agent-memory")
                .join(HOSTED_MOBS_DIR)
                .join(destroyed.as_str()),
            "the second mob's memory is its own directory"
        );
        assert!(
            memory_of_the_destroyed.exists(),
            "the second mob's memory directory stands before the destroy"
        );
        let set = set_of(&kept.host);
        let state_of_the_destroyed =
            super::super::mob_topology::state_path_of(&set, &kept.second_handle().await);
        if let Some(state) = &state_of_the_destroyed
            && !state.exists()
        {
            std::fs::write(state, b"{}").expect("a topology state file beside the store");
        }

        // From here a pass runs only when a request asks for one.
        table.hold_the_follower_in_tests().await;
        table.destroys_ask_for_no_pass_in_tests();
        let of_the_built = definition_keeping_memory("built");
        let built = of_the_built.id.clone();
        Box::pin(set.mob_create_definition(of_the_built))
            .await
            .expect("the mob set builds a third mob for the host");
        assert!(
            table.entry_in_tests(&built).is_none(),
            "no pass made the third mob's entry yet"
        );

        table.stand_the_next_pass_still_in_tests();
        let resolver = kept.host.mob_resolver();
        let named = destroyed.clone();
        let destroy = tokio::spawn(async move {
            handle_mob_hosting_method(
                &resolver,
                MobRefusalDoor::Host,
                MOBS_DESTROY,
                &serde_json::json!({ "mob_id": named.as_str() }),
            )
            .await
        });
        tokio::time::timeout(A_STEP, table.a_pass_stands_still_in_tests())
            .await
            .expect("the destroy's release makes the pass that takes the third mob's wiring");
        // The request is abandoned: its future is dropped where it waits.
        destroy.abort();
        let _ = destroy.await;
        table.end_the_standstill_in_tests();
        tokio::time::timeout(A_STEP, async {
            while table.pass_tasks_running_in_tests() > 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the table's tasks come to rest");
        Abandoned {
            kept,
            destroyed,
            built,
            memory_of_the_destroyed,
            state_of_the_destroyed,
        }
    }

    /// A destroy that is abandoned while its release makes another mob's
    /// entry leaves that entry made: the table holds it, and a request that
    /// names the mob resolves it.
    #[tokio::test]
    async fn an_abandoned_destroy_leaves_the_entry_it_was_making_made() {
        let temp = tempfile::tempdir().expect("tempdir");
        let abandoned = a_destroy_dropped_in_its_release(&temp).await;
        let table = Arc::clone(abandoned.kept.host.other_mobs());
        assert!(
            table.entry_in_tests(&abandoned.built).is_some(),
            "the table holds the entry of the mob the abandoned destroy's release was making"
        );
        assert!(
            abandoned
                .kept
                .host
                .resolve_mob(Some(&abandoned.built))
                .await
                .is_ok(),
            "a request that names that mob resolves it"
        );
        assert!(
            table.entry_in_tests(&abandoned.destroyed).is_none(),
            "the destroyed mob's entry went"
        );
        shut_down(&abandoned.kept.host, &[&abandoned.built]).await;
    }

    /// A destroy that is abandoned while the host releases what it kept
    /// for the mob has released it all the same: the mob's memory
    /// directory and its topology state are gone. A repeat of the destroy
    /// finds no mob of the host under the id and releases nothing: what
    /// stands under the id after the first release stays.
    #[tokio::test]
    async fn an_abandoned_destroy_has_released_what_the_host_kept() {
        let temp = tempfile::tempdir().expect("tempdir");
        let abandoned = a_destroy_dropped_in_its_release(&temp).await;
        assert!(
            !abandoned.memory_of_the_destroyed.exists(),
            "the destroyed mob's memory directory is gone"
        );
        if let Some(state) = &abandoned.state_of_the_destroyed {
            assert!(
                !state.exists(),
                "the destroyed mob's topology state file is gone"
            );
        }

        // What stands under the id from here on is not the destroyed mob's.
        std::fs::create_dir_all(&abandoned.memory_of_the_destroyed)
            .expect("a directory under the destroyed mob's id");
        if let Some(state) = &abandoned.state_of_the_destroyed {
            std::fs::write(state, b"{}").expect("a file under the destroyed mob's store name");
        }
        let repeated = handle_mob_hosting_method(
            &abandoned.kept.host.mob_resolver(),
            MobRefusalDoor::Host,
            MOBS_DESTROY,
            &serde_json::json!({ "mob_id": abandoned.destroyed.as_str() }),
        )
        .await;
        assert!(
            repeated.is_err(),
            "a repeat of the destroy finds no mob of the host under the id"
        );
        assert!(
            abandoned.memory_of_the_destroyed.exists(),
            "the repeat releases no memory"
        );
        if let Some(state) = &abandoned.state_of_the_destroyed {
            assert!(state.exists(), "the repeat removes no topology state");
        }
        shut_down(&abandoned.kept.host, &[&abandoned.built]).await;
    }
}
