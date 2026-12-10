//! Observations, not pins: work that is already running in a forked member,
//! or in an adopted member that a member spawn tool seated, when its source
//! (the member it was forked from, or the member that seated it) is retired.
//!
//! Sibling of `spawned_member_turn_in_flight`, which reads the same moment
//! for a member seated with a member spawn tool. The rows print what they
//! read (lines starting `OBSERVED`) and assert nothing about it. Only the
//! steps that build a scene are `expect`ed. Each scene runs in a mob of its
//! own; work is held in the mock executor's typed hold (`hold_start_turns`),
//! released after the source's retire has answered, and read by its caller
//! under a bound.
//!
//! Scenes:
//! - a fork made in the forker's own turn (the `fork_off` shape), its own
//!   job held while the forker is retired;
//! - the same fork with its job done, a tracked turn held while the forker
//!   is retired;
//! - a host fork (no recorded forker), a tracked turn held while the member
//!   it was forked from is retired;
//! - a member seated through
//!   `MobHandle::spawn_spec_with_generated_owner_context` (the function the
//!   member spawn tools end in, called here without a model) and then
//!   adopted into store custody, a tracked turn held while the member that
//!   seated it is retired.

use super::*;
use crate::identity::IdentityPolicyOutcome;
use crate::runtime::{
    AdoptionSource, IdentityAdoption, IdentityChangeConsentInput, IdentityChangeOutcome,
    IdentityChangeRequesterInput, IdentityOperation,
};

/// Failure-only bound of every wait in these rows. A wait that reaches it is
/// printed as NOT REACHED; the row goes on.
const BOUND: Duration = Duration::from_secs(10);

const SOURCE: &str = "source-1";
const CHILD: &str = "child-1";
const FIRST_TURN: &str = "first tracked turn";
const SECOND_TURN: &str = "second tracked turn";

const ALLOW: IdentityChangeConsentInput<'static> =
    IdentityChangeConsentInput::Policy(IdentityPolicyOutcome::Allow);

type Registry = Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>;

/// How the child is seated, and which of its work is held.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A fork in the source's own turn; the fork's own job is held.
    CallerTurnForkJob,
    /// A fork in the source's own turn; its job is done and a tracked turn
    /// is held.
    CallerTurnFork,
    /// A host fork of a settled source; a tracked turn is held.
    HostFork,
    /// Seated under the source's session by the member spawn tools' path,
    /// then adopted into store custody; a tracked turn is held.
    AdoptedSpawnedWorker,
}

/// The work that is held while the source is retired.
enum InFlight {
    Turn(crate::runtime::handle::WorkTurnHandle),
    ForkJob(ForkChildRun),
}

fn result_spec() -> BoundedResultSpec {
    BoundedResultSpec::new("continuity-turn", 256).expect("bounded spec")
}

fn tracked_work(text: &str) -> WorkSpec {
    WorkSpec::new(ContentInput::Text(text.to_string()), WorkOrigin::Internal)
}

fn turn_driven_worker(identity: &AgentIdentity) -> SpawnMemberSpec {
    let mut spec = SpawnMemberSpec::new(ProfileName::from("worker"), identity.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    spec
}

/// What `registry` answers for its owner admission.
fn admission(registry: &Registry) -> String {
    format!("{:?}", registry.owner_admission())
}

struct Scene {
    name: &'static str,
    handle: MobHandle,
    service: Arc<MockSessionService>,
    source: AgentIdentity,
    child: AgentIdentity,
    source_session_id: SessionId,
    source_registry: Registry,
    child_session_id: Option<SessionId>,
    child_registry: Option<Registry>,
    /// The comms identity root of the adopted scene's mob.
    _keys: Option<tempfile::TempDir>,
}

impl Scene {
    /// The mob of the scene with its source seated, and no child yet.
    async fn with_source(name: &'static str, label: &str, kind: Kind) -> Self {
        let source = AgentIdentity::from(SOURCE);
        let (handle, service, keys) = if kind == Kind::AdoptedSpawnedWorker {
            // The mob of the store-owned identity rows: mob tools on the
            // worker profile, every profile turn-driven, session-scoped
            // member comms identities.
            let keys = tempfile::tempdir().expect("a comms identity root");
            let service = Arc::new(MockSessionService::new());
            let _adapter = service.enable_runtime_adapter();
            let mut definition = with_unique_mob_id(sample_definition_with_mob_tools(), label);
            for binding in definition.profiles.values_mut() {
                if let Some(profile) = binding.as_inline_mut() {
                    profile.runtime_mode = crate::MobRuntimeMode::TurnDriven;
                }
            }
            let handle = MobBuilder::new(definition, MobStorage::in_memory())
                .with_session_service(service.clone())
                .with_member_comms_identity_root(keys.path())
                .create()
                .await
                .expect("create the mob");
            (handle, service, Some(keys))
        } else {
            let (handle, service) =
                create_test_mob(with_unique_mob_id(sample_definition(), label)).await;
            (handle, service, None)
        };
        service.set_return_exact_run_result(true);

        match kind {
            Kind::CallerTurnForkJob | Kind::CallerTurnFork => {
                spawn_bounded_fork_source(&handle, &source).await;
            }
            Kind::HostFork => {
                let _settled = spawn_settled_fork_source(&handle, &source).await;
            }
            Kind::AdoptedSpawnedWorker => {
                let _seated = handle
                    .spawn_spec(turn_driven_worker(&source))
                    .await
                    .expect("seat the source");
            }
        }
        let source_session_id = handle
            .resolve_bridge_session_id(&source)
            .await
            .expect("the source is session-backed");
        let source_registry = handle
            .generated_ops_owner_context_for_test(source_session_id.clone())
            .await
            .expect("the source's operation registry")
            .ops_registry;

        Self {
            name,
            handle,
            service,
            source,
            child: AgentIdentity::from(CHILD),
            source_session_id,
            source_registry,
            child_session_id: None,
            child_registry: None,
            _keys: keys,
        }
    }

    fn say(&self, what: &str, value: impl std::fmt::Display) {
        println!("OBSERVED [{}] {what}: {value}", self.name);
    }

    /// Read the child's own operation registry.
    async fn read_the_childs_own_registry(&mut self) {
        let Some(session_id) = self.child_session_id.clone() else {
            return;
        };
        match self
            .handle
            .generated_ops_owner_context_for_test(session_id)
            .await
        {
            Ok(context) => self.child_registry = Some(context.ops_registry),
            Err(error) => self.say(
                "the child's own registry",
                format!("not read: {error:?}; printed as \"{error}\""),
            ),
        }
    }

    /// The mob-child operations of the child in `registry`.
    fn child_operations_in(&self, registry: &Registry) -> String {
        use meerkat_core::ops_lifecycle::{OperationKind, OperationSource};

        let Some(session_id) = self.child_session_id.clone() else {
            return "the child's session was not read".to_string();
        };
        let source = OperationSource::session_child(session_id);
        match registry.list_operations() {
            Ok(operations) => {
                let own = operations
                    .into_iter()
                    .filter(|operation| {
                        operation.kind == OperationKind::MobMemberChild
                            && operation.operation_source.as_ref() == Some(&source)
                    })
                    .map(|operation| {
                        format!(
                            "(owner is the source: {}, status {:?}, terminal {}, terminal outcome {:?}, progress count {})",
                            operation.owner_session_id == self.source_session_id,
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

    async fn membership(&self, identity: &AgentIdentity) -> String {
        match self.handle.get_member(identity).await {
            Ok(Some(entry)) => format!("a member, roster spawned_by {:?}", entry.spawned_by),
            Ok(None) => "not a member".to_string(),
            Err(error) => format!("the roster read failed: {error:?}"),
        }
    }

    /// The state the scene prints at each of its points.
    async fn say_the_state(&self, point: &str) {
        self.say(
            &format!("{point}: the source"),
            self.membership(&self.source).await,
        );
        self.say(
            &format!("{point}: the child"),
            self.membership(&self.child).await,
        );
        self.say(
            &format!("{point}: the source's registry"),
            format!(
                "admission {}; the child's operation there: {}",
                admission(&self.source_registry),
                self.child_operations_in(&self.source_registry)
            ),
        );
        self.say(
            &format!("{point}: the child's own registry"),
            match &self.child_registry {
                Some(registry) => format!(
                    "admission {}; the child's operation there: {}",
                    admission(registry),
                    self.child_operations_in(registry)
                ),
                None => "not read at this point".to_string(),
            },
        );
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

    /// Fork the child in the source's own turn, with a job of its own
    /// (`fork_member_then_run_detached`, the `fork_off` shape), under the
    /// bound. `Some` with the job's run when the fork was admitted.
    async fn fork_in_the_sources_own_turn(&mut self) -> Option<ForkChildRun> {
        let what = "the fork in the source's own turn, its admission";
        let admission = tokio::time::timeout(
            BOUND,
            self.handle.fork_member_then_run_detached(
                &self.source,
                bounded_fork_child_spec(&self.child),
                None,
                "fork_child_result",
                256,
                meerkat_core::DurableForkSourceAdmission::CallerTurn,
                None,
                None,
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
                    format!(
                        "REFUSED: type BoundedMemberRunError, value {error:?}; printed as \"{error}\""
                    ),
                );
                None
            }
            Ok(Ok((fork, run))) => {
                self.say(what, "ADMITTED");
                self.child_session_id = Some(fork.session_id);
                Some(run)
            }
        }
    }

    /// Adopt the child into store custody as a host surface, under the
    /// bound, and print the adoption's answer.
    async fn adopt_the_child(&self) {
        let generation = self
            .handle
            .get_member(&self.child)
            .await
            .expect("read the roster")
            .expect("the child is seated")
            .generation;
        let operation = "adopt-child-1";
        let digest = meerkat_core::approval::decision::Sha256Digest::of(operation.as_bytes())
            .as_str()
            .to_string();
        let answer = tokio::time::timeout(
            BOUND,
            self.handle.adopt_identity(
                IdentityAdoption::new(
                    IdentityOperation::new(operation, digest),
                    IdentityChangeRequesterInput::host("console"),
                    CHILD,
                    AdoptionSource::worker(generation),
                ),
                ALLOW,
            ),
        )
        .await;
        self.say(
            "the child's adoption into store custody",
            match answer {
                Err(_) => format!("NOT REACHED: no answer within {} s", BOUND.as_secs()),
                Ok(Ok(IdentityChangeOutcome::Committed { .. })) => "COMMITTED".to_string(),
                Ok(Ok(other)) => format!("not a new commit: {other:?}"),
                Ok(Err(error)) => {
                    format!("REFUSED: type MobError, value {error:?}; printed as \"{error}\"")
                }
            },
        );
    }

    /// Retire the source with the mob's own retire, under the bound.
    async fn retire_the_source(&self) {
        let answer = tokio::time::timeout(BOUND, self.handle.retire(self.source.clone())).await;
        match answer {
            Err(_) => self.say(
                "the source's retire",
                format!("NOT REACHED: no answer within {} s", BOUND.as_secs()),
            ),
            Ok(Ok(())) => self.say("the source's retire", "Ok"),
            Ok(Err(error)) => self.say(
                "the source's retire",
                format!("an error: {error:?}; printed as \"{error}\""),
            ),
        }
        self.say_the_state("after the source's retire").await;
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

    /// Read what the caller of the fork's own job receives, under the bound.
    async fn read_the_fork_job(&self, what: &str, run: ForkChildRun) {
        match tokio::time::timeout(BOUND, run.outcome()).await {
            Err(_) => self.say(
                what,
                format!(
                    "NOT REACHED: the caller's wait did not end within {} s",
                    BOUND.as_secs()
                ),
            ),
            Ok(None) => self.say(
                what,
                "NO OUTCOME: the runtime supervising the child stopped before the job reached one",
            ),
            Ok(Some(ForkChildRunOutcome::Completed(result))) => self.say(
                what,
                format!(
                    "RESULT RECEIVED: text {:?}",
                    result.result().result().text()
                ),
            ),
            Ok(Some(other)) => self.say(
                what,
                format!("NO RESULT: type ForkChildRunOutcome, value {other:?}"),
            ),
        }
    }

    /// Send one tracked turn to the child (`start_work_for_identity_bounded`)
    /// under the bound and print its admission. `Some` when it was admitted.
    async fn send_a_tracked_turn(
        &self,
        what: &str,
        text: &str,
    ) -> Option<crate::runtime::handle::WorkTurnHandle> {
        let admission = tokio::time::timeout(
            BOUND,
            self.handle.start_work_for_identity_bounded(
                self.child.clone(),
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
async fn observe(name: &'static str, label: &str, kind: Kind) {
    let mut scene = Scene::with_source(name, label, kind).await;
    let source_session_id = scene.source_session_id.clone();
    if matches!(kind, Kind::CallerTurnForkJob | Kind::CallerTurnFork) {
        // The source's own first turn is handed to the executor before any
        // hold is set, so the hold below catches the child's work alone.
        let seen = scene
            .executor_was_handed_a_turn(&source_session_id, 0)
            .await;
        scene.say(
            "the source's own first turn was handed to the executor before the hold",
            seen,
        );
    }

    // Seat the child, for every kind whose seating is not the held work.
    match kind {
        Kind::CallerTurnForkJob => {}
        Kind::CallerTurnFork => {
            if let Some(run) = scene.fork_in_the_sources_own_turn().await {
                scene
                    .read_the_fork_job("the fork's own job, read before anything is held", run)
                    .await;
            }
            scene.read_the_childs_own_registry().await;
        }
        Kind::HostFork => {
            let child = scene.child.clone();
            let fork = scene
                .handle
                .fork_member(&scene.source, turn_driven_worker(&child), None)
                .await
                .expect("fork the child from its settled source");
            scene.child_session_id = Some(fork.session_id);
            scene.read_the_childs_own_registry().await;
        }
        Kind::AdoptedSpawnedWorker => {
            let child = scene.child.clone();
            scene
                .handle
                .spawn_spec_with_generated_owner_context(
                    turn_driven_worker(&child),
                    source_session_id.clone(),
                )
                .await
                .expect("the member spawn tools' path seats the child under the source's session");
            scene.child_session_id = scene.handle.resolve_bridge_session_id(&child).await;
            scene
                .say_the_state("after the seating, before the adoption")
                .await;
            scene.adopt_the_child().await;
        }
    }
    if kind != Kind::CallerTurnForkJob {
        scene.say_the_state("after the seating").await;
    }

    // The work that is held in its executor until the scene releases it.
    let mut held = scene.service.held_start_turn_entries();
    let held_before = *held.borrow_and_update();
    scene.service.hold_start_turns();
    let work = if kind == Kind::CallerTurnForkJob {
        let run = scene.fork_in_the_sources_own_turn().await;
        scene.read_the_childs_own_registry().await;
        run.map(InFlight::ForkJob)
    } else {
        scene
            .send_a_tracked_turn("the first tracked turn, its admission", FIRST_TURN)
            .await
            .map(InFlight::Turn)
    };
    if let Some(work) = work {
        let entered = tokio::time::timeout(BOUND, held.wait_for(|entries| *entries > held_before))
            .await
            .map(|signal| signal.is_ok());
        scene.say(
            "the work entered the executor's hold",
            match entered {
                Ok(true) => "yes".to_string(),
                Ok(false) => "the hold's signal closed".to_string(),
                Err(_) => format!("NOT REACHED within {} s", BOUND.as_secs()),
            },
        );
        if kind == Kind::CallerTurnForkJob {
            scene.say_the_state("after the seating, the job held").await;
        }
        scene.retire_the_source().await;
        scene.service.release_held_start_turns();
        match work {
            InFlight::Turn(turn) => {
                scene
                    .read_the_turn(
                        "the work in flight (the first tracked turn), its caller",
                        FIRST_TURN,
                        turn,
                    )
                    .await;
            }
            InFlight::ForkJob(run) => {
                scene
                    .read_the_fork_job("the work in flight (the fork's own job), its caller", run)
                    .await;
            }
        }
    } else {
        scene.service.release_held_start_turns();
    }

    // A tracked turn sent after everything above and not held.
    let second = scene
        .send_a_tracked_turn("a tracked turn sent afterwards, its admission", SECOND_TURN)
        .await;
    if let Some(turn) = second {
        scene
            .read_the_turn(
                "a tracked turn sent afterwards, its caller",
                SECOND_TURN,
                turn,
            )
            .await;
    }
    if scene.child_registry.is_none() {
        scene.read_the_childs_own_registry().await;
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
/// caller of a forked member's work receives when the member it was forked
/// from is retired while that work runs, and what a tracked turn sent to the
/// forked member afterwards answers. Three scenes: a fork in the forker's
/// own turn with its job running, the same fork with a tracked turn
/// running, and a host fork with a tracked turn running.
#[tokio::test]
async fn forked_member_observation_work_started_before_its_source_is_retired() {
    observe(
        "fork in the forker's turn, its job running",
        "fork-job-in-flight",
        Kind::CallerTurnForkJob,
    )
    .await;
    observe(
        "fork in the forker's turn, a tracked turn running",
        "fork-turn-in-flight",
        Kind::CallerTurnFork,
    )
    .await;
    observe(
        "host fork, a tracked turn running",
        "host-fork-turn-in-flight",
        Kind::HostFork,
    )
    .await;
    println!("OBSERVED end of the row: nothing above is asserted");
}

/// Observation of current behaviour, printed and not asserted: a member that
/// a member spawn tool's path seated and that was then adopted into store
/// custody, with a tracked turn running when the member that seated it is
/// retired; and a tracked turn sent to it afterwards.
#[tokio::test]
async fn adopted_spawned_member_observation_tracked_turn_started_before_its_former_spawner_is_retired()
 {
    observe(
        "adopted member a spawn tool seated, a tracked turn running",
        "adopted-turn-in-flight",
        Kind::AdoptedSpawnedWorker,
    )
    .await;
    println!("OBSERVED end of the row: nothing above is asserted");
}
