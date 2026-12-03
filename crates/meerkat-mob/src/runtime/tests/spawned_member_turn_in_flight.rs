//! An observation, not a pin: a tracked turn that is already running in a
//! member when the member that seated it is retired.
//!
//! The Known limitation of 0.9.15 (CHANGELOG, "Mob: a member that another
//! member seated with its member tools ...") speaks of turns dispatched to
//! such a member AFTER the member that seated it is retired. This row reads
//! the case that sentence does not name: a turn admitted BEFORE that retire
//! and still running when it happens.
//!
//! The row prints what it reads (lines starting `OBSERVED`) and asserts
//! nothing about it. What a later pin may assert is decided by this row's
//! first run. Only the steps that build the scene are `expect`ed.
//!
//! Three scenes, each in a mob of its own:
//! - control, no retire: the held turn is released and its caller reads it;
//! - control, retire before the turn: a tracked turn sent after the retire;
//! - the observation: the turn is held in its executor, the member that
//!   seated the member is retired with the mob's own retire, the turn is
//!   released, and its caller reads it under a bound.
//!
//! The member is seated through
//! `MobHandle::spawn_spec_with_generated_owner_context` with the session of
//! the member that seats it: the function the member spawn tools end in,
//! called here without a model. The turn is held by the mock executor's typed
//! hold (`hold_start_turns`), not by a delay.

use super::*;

/// Failure-only bound of every wait in this row. A wait that reaches it is
/// printed as NOT REACHED; the row goes on.
const BOUND: Duration = Duration::from_secs(10);

const SPAWNER: &str = "spawner-1";
const MEMBER: &str = "spawned-1";
const FIRST_TURN: &str = "first tracked turn";
const SECOND_TURN: &str = "second tracked turn";

/// When the member that seated `spawned-1` is retired.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SpawnerRetire {
    /// Control: it stays seated.
    Never,
    /// Control: before any turn is sent to `spawned-1`.
    BeforeTheTurn,
    /// The observation: while the first turn of `spawned-1` is held in its
    /// executor.
    WhileTheTurnRuns,
}

fn result_spec() -> BoundedResultSpec {
    BoundedResultSpec::new("spawned-member-turn", 256).expect("bounded spec")
}

fn tracked_work(text: &str) -> WorkSpec {
    WorkSpec::new(ContentInput::Text(text.to_string()), WorkOrigin::Internal)
}

struct Scene {
    name: &'static str,
    handle: MobHandle,
    service: Arc<MockSessionService>,
    member: AgentIdentity,
    member_session_id: SessionId,
    spawner_session_id: SessionId,
    /// The operation registry of the member that seats `spawned-1`.
    spawner_registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
}

impl Scene {
    /// A seated member (`spawner-1`) seats `spawned-1`, a turn-driven member,
    /// under its own session.
    async fn seated(name: &'static str, mob_suffix: &str) -> Self {
        let mut definition = sample_definition();
        definition.id = MobId::from(format!("{}-{mob_suffix}", test_mob_id()));
        let (handle, service) = create_test_mob(definition).await;
        let _adapter = service.enable_runtime_adapter();
        service.set_return_exact_run_result(true);

        let spawner_session_id = handle
            .spawn(
                ProfileName::from("lead"),
                AgentIdentity::from(SPAWNER),
                None,
            )
            .await
            .expect("seat the spawner")
            .bridge_session_id()
            .cloned()
            .expect("the spawner is session-backed");
        let spawner_registry = handle
            .generated_ops_owner_context_for_test(spawner_session_id.clone())
            .await
            .expect("the spawner's operation registry")
            .ops_registry;

        let mut spec = SpawnMemberSpec::new("worker", MEMBER);
        spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        handle
            .spawn_spec_with_generated_owner_context(spec, spawner_session_id.clone())
            .await
            .expect("the member spawn tools' path seats the member under the spawner's session");
        let member = AgentIdentity::from(MEMBER);
        let member_session_id = handle
            .resolve_bridge_session_id(&member)
            .await
            .expect("the spawned member is session-backed");

        Self {
            name,
            handle,
            service,
            member,
            member_session_id,
            spawner_session_id,
            spawner_registry,
        }
    }

    fn say(&self, what: &str, value: impl std::fmt::Display) {
        println!("OBSERVED [{}] {what}: {value}", self.name);
    }

    /// The mob-child operations of `spawned-1` in the spawner's registry.
    fn member_operations_under_the_spawner(&self) -> String {
        use meerkat_core::ops_lifecycle::{OperationKind, OperationSource};

        let source = OperationSource::session_child(self.member_session_id.clone());
        match self.spawner_registry.list_operations() {
            Ok(operations) => {
                let own = operations
                    .into_iter()
                    .filter(|operation| {
                        operation.kind == OperationKind::MobMemberChild
                            && operation.operation_source.as_ref() == Some(&source)
                    })
                    .map(|operation| {
                        format!(
                            "(status {:?}, terminal {}, terminal outcome {:?}, progress count {})",
                            operation.status,
                            operation.terminal,
                            operation.terminal_outcome,
                            operation.progress_count
                        )
                    })
                    .collect::<Vec<_>>();
                format!("{} operation(s) {}", own.len(), own.join(" "))
            }
            Err(error) => format!("the registry did not list its operations: {error:?}"),
        }
    }

    /// What the spawner's registry answers for its owner admission.
    fn spawner_registry_admission(&self) -> String {
        format!("{:?}", self.spawner_registry.owner_admission())
    }

    async fn membership(&self, identity: &str) -> String {
        match self.handle.get_member(&AgentIdentity::from(identity)).await {
            Ok(Some(_)) => "a member".to_string(),
            Ok(None) => "not a member".to_string(),
            Err(error) => format!("the roster read failed: {error:?}"),
        }
    }

    /// How many turns of `session_id` the mock executor has been handed.
    async fn turns_handed_to_the_executor(&self, session_id: &SessionId) -> usize {
        self.service
            .recorded_start_turn_prompts()
            .await
            .iter()
            .filter(|(recorded, _)| recorded == session_id)
            .count()
    }

    /// Whether, within the bound, the mock executor has been handed more
    /// than `before` turns of `session_id`.
    async fn executor_was_handed_a_turn(&self, session_id: &SessionId, before: usize) -> bool {
        let deadline = std::time::Instant::now() + BOUND;
        loop {
            if self.turns_handed_to_the_executor(session_id).await > before {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The state the scene prints at each of its points.
    async fn say_the_state(&self, point: &str) {
        self.say(
            &format!("{point}: the spawner"),
            self.membership(SPAWNER).await,
        );
        self.say(
            &format!("{point}: the member"),
            self.membership(MEMBER).await,
        );
        self.say(
            &format!("{point}: the spawner's registry admission"),
            self.spawner_registry_admission(),
        );
        self.say(
            &format!("{point}: the member's operation in the spawner's registry"),
            self.member_operations_under_the_spawner(),
        );
    }

    /// Retire the spawner with the mob's own retire, under the bound.
    async fn retire_the_spawner(&self) {
        let answer =
            tokio::time::timeout(BOUND, self.handle.retire(AgentIdentity::from(SPAWNER))).await;
        match answer {
            Err(_) => self.say(
                "the spawner's retire",
                format!("NOT REACHED: no answer within {} s", BOUND.as_secs()),
            ),
            Ok(Ok(())) => self.say("the spawner's retire", "Ok"),
            Ok(Err(error)) => self.say(
                "the spawner's retire",
                format!("an error: {error:?}; printed as \"{error}\""),
            ),
        }
        self.say_the_state("after the spawner's retire").await;
    }

    /// Read what the caller of `turn` receives, under the bound, and print
    /// which it is: the turn's result, a cancelled turn, another error, or a
    /// wait that did not end.
    async fn read_the_turn(
        &self,
        what: &str,
        sent: &str,
        turn: crate::runtime::handle::WorkTurnHandle,
    ) {
        match tokio::time::timeout(BOUND, turn.wait_bounded(result_spec())).await {
            Err(_) => self.say(
                what,
                format!(
                    "NOT REACHED: the caller's wait did not end within {} s",
                    BOUND.as_secs()
                ),
            ),
            Ok(Ok(result)) => {
                let text = result.result().result().text();
                self.say(
                    what,
                    format!(
                        "RESULT RECEIVED: text {text:?}; the text sent was {sent:?}; equal: {}",
                        text == sent
                    ),
                );
            }
            Ok(Err(error)) => {
                let kind = if matches!(error.failure(), BoundedTurnFailure::Cancelled { .. }) {
                    "THE TURN WAS CANCELLED"
                } else {
                    "AN ERROR RECEIVED"
                };
                self.say(
                    what,
                    format!(
                        "{kind}: type BoundedTurnFailure, value {:?}; printed as \"{error}\"",
                        error.failure()
                    ),
                );
            }
        }
    }

    /// Send one tracked turn (`start_work_for_identity_bounded`) under the
    /// bound and print its admission. `Some` when it was admitted.
    async fn send_a_tracked_turn(
        &self,
        what: &str,
        text: &str,
    ) -> Option<crate::runtime::handle::WorkTurnHandle> {
        let admission = tokio::time::timeout(
            BOUND,
            self.handle.start_work_for_identity_bounded(
                self.member.clone(),
                tracked_work(text),
                HandlingMode::Queue,
                result_spec(),
            ),
        )
        .await;
        match admission {
            Err(_) => {
                self.say(
                    what,
                    format!("NOT REACHED: no answer within {} s", BOUND.as_secs()),
                );
                None
            }
            Ok(Err(error)) => {
                self.say(
                    what,
                    format!("REFUSED: type MobError, value {error:?}; printed as \"{error}\""),
                );
                None
            }
            Ok(Ok(turn)) => {
                self.say(what, "ADMITTED");
                Some(turn)
            }
        }
    }
}

/// One scene, from its seating to its end.
async fn observe(name: &'static str, mob_suffix: &str, spawner_retire: SpawnerRetire) {
    let scene = Scene::seated(name, mob_suffix).await;
    // The spawner's own first turn, if it has one, is handed to the executor
    // before any hold is set, so the hold below catches the member's turn
    // alone.
    let spawner_turn_seen = scene
        .executor_was_handed_a_turn(&scene.spawner_session_id, 0)
        .await;
    scene.say(
        "the spawner's own first turn was handed to the executor before the hold",
        spawner_turn_seen,
    );
    scene.say_the_state("after the seating").await;

    if spawner_retire == SpawnerRetire::BeforeTheTurn {
        scene.retire_the_spawner().await;
    }

    // The first tracked turn. Where no retire came before it, it is held in
    // its executor until the scene releases it.
    let hold = spawner_retire != SpawnerRetire::BeforeTheTurn;
    let handed_before = scene
        .turns_handed_to_the_executor(&scene.member_session_id)
        .await;
    let mut held = scene.service.held_start_turn_entries();
    let held_before = *held.borrow_and_update();
    if hold {
        scene.service.hold_start_turns();
    }
    let first = scene
        .send_a_tracked_turn("the first tracked turn, its admission", FIRST_TURN)
        .await;
    if let Some(turn) = first {
        if hold {
            let entered =
                tokio::time::timeout(BOUND, held.wait_for(|entries| *entries > held_before))
                    .await
                    .map(|signal| signal.is_ok());
            scene.say(
                "the first tracked turn entered the executor's hold",
                match entered {
                    Ok(true) => "yes".to_string(),
                    Ok(false) => "the hold's signal closed".to_string(),
                    Err(_) => format!("NOT REACHED within {} s", BOUND.as_secs()),
                },
            );
            scene.say(
                "turns of the member handed to the executor since the hold was set",
                scene
                    .turns_handed_to_the_executor(&scene.member_session_id)
                    .await
                    - handed_before,
            );
        }
        if spawner_retire == SpawnerRetire::WhileTheTurnRuns {
            scene.retire_the_spawner().await;
        }
        if hold {
            scene.service.release_held_start_turns();
            scene.say("the executor's hold", "released");
        }
        scene
            .read_the_turn("the first tracked turn, its caller", FIRST_TURN, turn)
            .await;
    } else if hold {
        scene.service.release_held_start_turns();
    }
    scene.say_the_state("after the first tracked turn").await;

    // A second tracked turn, sent after everything above and not held.
    let second = scene
        .send_a_tracked_turn("the second tracked turn, its admission", SECOND_TURN)
        .await;
    if let Some(turn) = second {
        scene
            .read_the_turn("the second tracked turn, its caller", SECOND_TURN, turn)
            .await;
    }
    scene.say_the_state("at the end").await;

    let shut_down = tokio::time::timeout(BOUND, scene.handle.shutdown())
        .await
        .map(|answer| answer.is_ok());
    scene.say(
        "the mob's shutdown",
        match shut_down {
            Ok(true) => "Ok".to_string(),
            Ok(false) => "an error".to_string(),
            Err(_) => format!("NOT REACHED within {} s", BOUND.as_secs()),
        },
    );
}

/// Observation of current behaviour, printed and not asserted: what the
/// caller of a tracked turn receives when the member that seated the turn's
/// member is retired while the turn runs, what that member's operation reads
/// afterwards, and what a second tracked turn sent after the retire answers.
/// Two controls run in mobs of their own: the same turn with no retire, and
/// a tracked turn sent after a retire with no turn running.
#[tokio::test]
async fn spawned_member_observation_tracked_turn_started_before_its_spawner_is_retired() {
    observe("control, no retire", "no-retire", SpawnerRetire::Never).await;
    observe(
        "control, retire before the turn",
        "retire-before-the-turn",
        SpawnerRetire::BeforeTheTurn,
    )
    .await;
    observe(
        "observation, retire while the turn runs",
        "retire-while-the-turn-runs",
        SpawnerRetire::WhileTheTurnRuns,
    )
    .await;
    println!("OBSERVED end of the row: nothing above is asserted");
}
