//! Per dispatch door: what a member that another session seated answers
//! before and after that session's end, read separately for each door.
//!
//! Each row seats a member through
//! `MobHandle::spawn_spec_with_generated_owner_context` (the function the
//! member spawn tools end in, called here without a model), sends it one
//! piece of work through one door while its owner is live, ends the owner,
//! and sends one more through the same door. It prints, for both sends:
//!
//! - who dispatched: in every row the host, through the handle function the
//!   row names (no row dispatches from a model or from a scheduler);
//! - who received the ordinary result: the caller's wait where the door has
//!   one, otherwise whether the member's session was handed the turn;
//! - who received the owner's report: the progress count of the member's
//!   operation in its owner's registry, and that registry's admission.
//!
//! The rows assert what this tree does today, door by door, so the printed
//! table is evidence of current behaviour and not a statement of what the
//! behaviour should be. A row whose door changes its answer fails and is
//! then restated.
//!
//! After the owner's end the five doors that report a dispatch to the
//! owner's registry still refuse the work. The refusal is typed
//! (`MobError::MemberOperationOwnerEnded`): the same doors refuse, nothing is
//! handed to the member and nothing more is reported to the ended owner. A
//! row that sees one of them take the work fails.
//!
//! The rows also read whether MobMachine holds the member as one whose
//! operation owner ended. The mob's own retire of an owner in the same mob
//! marks the member before any send. An end of an owner outside the mob is
//! made by no verb of the mob and marks nobody when it happens: the member
//! is marked when the first send that is refused for it is answered. The
//! host human input door reports nothing, meets no refusal and marks nobody.
//!
//! Two owners:
//! - a member of the same mob, ended by the mob's own retire;
//! - a session that is no member of the mob (the case of an agent seating
//!   into a mob it created), ended by unregistering that session's runtime
//!   registration.
//!
//! The keyed external send is the mob function a scheduled delivery's member
//! send ends in; no schedule runs here.

use super::*;

/// Failure-only bound of every wait that must end.
const BOUND: Duration = Duration::from_secs(10);
/// How long a row waits to see an admitted, untracked turn handed to the
/// member's session before it records that it was not.
const RUN_BOUND: Duration = Duration::from_secs(3);

const SEATING: &str = "seating-1";
const SURVIVOR: &str = "survivor-1";
/// The refusal of the five reporting doors after the owner's end, as the
/// error's `Debug` form: the typed `MobError::MemberOperationOwnerEnded`, a
/// variant with no field. Before it was typed these doors answered an
/// internal error with the text `operation owner is retired`.
const REFUSED_OWNER_RETIRED: &str = "MemberOperationOwnerEnded";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    /// A member of the same mob seats the survivor.
    SameMob,
    /// A session that is no member of the mob seats the survivor.
    Outside,
}

impl Owner {
    fn label(self) -> &'static str {
        match self {
            Self::SameMob => "a member of the same mob",
            Self::Outside => "a session outside the mob",
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Self::SameMob => "same-mob",
            Self::Outside => "outside",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    /// `MobHandle::start_work_for_identity_bounded`: internal work whose
    /// caller waits for the result.
    TrackedWork,
    /// `MemberHandle::internal_turn`: a turn started for the member; no
    /// caller waits.
    InternalTurn,
    /// `MemberHandle::send`: external work, unkeyed.
    ExternalSend,
    /// `MemberHandle::send_with_render_metadata_and_external_identity`:
    /// external work under a caller-stable delivery identity.
    ExternalKeyedSend,
    /// `MemberHandle::start_turn`: an external turn whose caller waits for
    /// its completion.
    ExternalTrackedTurn,
    /// `MobHandle::submit_host_human_input_for_identity_bounded`: a person's
    /// input submitted by the host.
    HostHumanInput,
}

impl Door {
    fn label(self) -> &'static str {
        match self {
            Self::TrackedWork => "tracked work",
            Self::InternalTurn => "internal turn",
            Self::ExternalSend => "external send",
            Self::ExternalKeyedSend => "external keyed send",
            Self::ExternalTrackedTurn => "external tracked turn",
            Self::HostHumanInput => "host human input",
        }
    }

    fn dispatched_by(self) -> &'static str {
        match self {
            Self::TrackedWork => "the host, MobHandle::start_work_for_identity_bounded",
            Self::InternalTurn => "the host, MemberHandle::internal_turn",
            Self::ExternalSend => "the host, MemberHandle::send",
            Self::ExternalKeyedSend => {
                "the host, MemberHandle::send_with_render_metadata_and_external_identity"
            }
            Self::ExternalTrackedTurn => "the host, MemberHandle::start_turn",
            Self::HostHumanInput => {
                "the host, MobHandle::submit_host_human_input_for_identity_bounded"
            }
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Self::TrackedWork => "tracked-work",
            Self::InternalTurn => "internal-turn",
            Self::ExternalSend => "external-send",
            Self::ExternalKeyedSend => "external-keyed-send",
            Self::ExternalTrackedTurn => "external-tracked-turn",
            Self::HostHumanInput => "host-human-input",
        }
    }

    /// Whether the door's caller waits for the turn's result or completion.
    fn caller_waits(self) -> bool {
        matches!(self, Self::TrackedWork | Self::ExternalTrackedTurn)
    }

    /// Whether a dispatch through the door is reported to the owner's
    /// registry while the owner is live. The host human input door reports
    /// nothing to it, before or after.
    fn reports_to_the_owner(self) -> bool {
        !matches!(self, Self::HostHumanInput)
    }
}

fn result_spec() -> BoundedResultSpec {
    BoundedResultSpec::new("survivor-door", 256).expect("bounded spec")
}

/// What one send through one door read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reading {
    /// `None` when the door admitted the work; otherwise the refusal, as the
    /// error's `Debug` form.
    refusal: Option<String>,
    /// What the caller's wait received, for a door whose caller waits.
    caller_received: Option<String>,
    /// How many more turns the member's session was handed.
    turns_handed: usize,
    /// How far the progress count of the member's operation in its owner's
    /// registry moved.
    owner_progress_moved: u32,
    /// The owner's registry admission after the send.
    owner_admission: String,
    /// The member's operation in its owner's registry after the send.
    owner_operation: String,
}

impl Reading {
    fn admission(&self) -> String {
        match &self.refusal {
            None => "ADMITTED".to_string(),
            Some(refusal) => format!("REFUSED {refusal}"),
        }
    }

    fn ordinary_result(&self, door: Door) -> String {
        if self.refusal.is_some() {
            return "none (not admitted)".to_string();
        }
        let ran = if self.turns_handed > 0 {
            "the member's session was handed the turn"
        } else {
            "the member's session was NOT handed a turn within the bound"
        };
        match (&self.caller_received, door.caller_waits()) {
            (Some(received), _) => format!("the caller's wait received {received}; {ran}"),
            (None, true) => format!("the caller's wait received nothing; {ran}"),
            (None, false) => format!("no caller waits at this door; {ran}"),
        }
    }

    fn owner_report(&self) -> String {
        format!(
            "progress count moved by {} in the owner's registry (admission {}; operation {})",
            self.owner_progress_moved, self.owner_admission, self.owner_operation
        )
    }
}

struct Scene {
    owner: Owner,
    door: Door,
    handle: MobHandle,
    service: Arc<MockSessionService>,
    adapter: Arc<meerkat_runtime::MeerkatMachine>,
    owner_session_id: SessionId,
    owner_registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
    survivor: AgentIdentity,
    survivor_session_id: SessionId,
    sends: usize,
}

impl Scene {
    async fn seated(owner: Owner, door: Door) -> Self {
        let mut definition = sample_definition();
        definition.id = MobId::from(format!(
            "{}-survivor-door-{}-{}",
            test_mob_id(),
            owner.suffix(),
            door.suffix()
        ));
        // The external doors need a member that admits external work.
        if let Some(ProfileBinding::Inline(worker)) =
            definition.profiles.get_mut(&ProfileName::from("worker"))
        {
            worker.external_addressable = true;
        }
        let (handle, service) = create_test_mob(definition).await;
        let adapter = service.enable_runtime_adapter();
        service.set_return_exact_run_result(true);

        let (owner_session_id, owner_registry) = match owner {
            Owner::SameMob => {
                let session_id = handle
                    .spawn(
                        ProfileName::from("lead"),
                        AgentIdentity::from(SEATING),
                        None,
                    )
                    .await
                    .expect("seat the seating member")
                    .bridge_session_id()
                    .cloned()
                    .expect("the seating member is session-backed");
                let registry = handle
                    .generated_ops_owner_context_for_test(session_id.clone())
                    .await
                    .expect("the seating member's operation registry")
                    .ops_registry;
                (session_id, registry)
            }
            Owner::Outside => {
                let context = handle
                    .create_generated_ops_owner_context_for_test()
                    .await
                    .expect("a session that is no member of the mob, with its operation registry");
                (context.owner_bridge_session_id, context.ops_registry)
            }
        };

        let mut spec = SpawnMemberSpec::new("worker", SURVIVOR);
        spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        handle
            .spawn_spec_with_generated_owner_context(spec, owner_session_id.clone())
            .await
            .expect("the member spawn tools' path seats the member under its owner's session");
        let survivor = AgentIdentity::from(SURVIVOR);
        let survivor_session_id = handle
            .resolve_bridge_session_id(&survivor)
            .await
            .expect("the survivor is session-backed");

        Self {
            owner,
            door,
            handle,
            service,
            adapter,
            owner_session_id,
            owner_registry,
            survivor,
            survivor_session_id,
            sends: 0,
        }
    }

    /// The survivor's operation in its owner's registry: its progress count
    /// and a printable form.
    fn owner_operation(&self) -> (u32, String) {
        use meerkat_core::ops_lifecycle::{OperationKind, OperationSource};

        let source = OperationSource::session_child(self.survivor_session_id.clone());
        match self.owner_registry.list_operations() {
            Ok(operations) => {
                let own = operations
                    .into_iter()
                    .filter(|operation| {
                        operation.kind == OperationKind::MobMemberChild
                            && operation.operation_source.as_ref() == Some(&source)
                    })
                    .collect::<Vec<_>>();
                let progress: u32 = own.iter().map(|operation| operation.progress_count).sum();
                let printed = own
                    .iter()
                    .map(|operation| {
                        format!(
                            "status {:?}, terminal {}",
                            operation.status, operation.terminal
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                (progress, format!("{} found: {printed}", own.len()))
            }
            Err(error) => (
                0,
                format!("the registry did not list its operations: {error:?}"),
            ),
        }
    }

    fn owner_admission(&self) -> String {
        format!("{:?}", self.owner_registry.owner_admission())
    }

    /// Whether MobMachine holds the survivor as a member whose operation
    /// owner ended.
    fn survivor_marked(&self) -> bool {
        let identity = crate::machines::mob_machine::AgentIdentity::from_domain(&self.survivor);
        self.handle
            .machine_state_watch_rx
            .borrow()
            .member_operation_owner_ended
            .contains(&identity)
    }

    async fn turns_handed_to_the_survivor(&self) -> usize {
        self.service
            .recorded_start_turn_prompts()
            .await
            .iter()
            .filter(|(recorded, _)| recorded == &self.survivor_session_id)
            .count()
    }

    async fn wait_for_a_turn_handed(&self, before: usize) {
        let deadline = std::time::Instant::now() + RUN_BOUND;
        while self.turns_handed_to_the_survivor().await <= before
            && std::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Send one piece of work through the row's door and read what happened.
    async fn send(&mut self, phase: &str) -> Reading {
        self.sends += 1;
        let text = format!("{} {phase} the owner's end", self.door.label());
        let content = ContentInput::Text(text.clone());
        let turns_before = self.turns_handed_to_the_survivor().await;
        let (progress_before, _) = self.owner_operation();

        let mut caller_received = None;
        let refusal = match self.door {
            Door::TrackedWork => {
                let admission = tokio::time::timeout(
                    BOUND,
                    self.handle.start_work_for_identity_bounded(
                        self.survivor.clone(),
                        WorkSpec::new(content, WorkOrigin::Internal),
                        HandlingMode::Queue,
                        result_spec(),
                    ),
                )
                .await
                .expect("the door answers within the bound");
                match admission {
                    Err(error) => Some(format!("{error:?}")),
                    Ok(turn) => {
                        let result = tokio::time::timeout(BOUND, turn.wait_bounded(result_spec()))
                            .await
                            .expect("the caller's wait ends within the bound");
                        caller_received = Some(match result {
                            Ok(result) => {
                                let received = result.result().result().text().to_string();
                                format!(
                                    "the turn's text (equal to the text sent: {})",
                                    received == text
                                )
                            }
                            Err(error) => format!("an error: {:?}", error.failure()),
                        });
                        None
                    }
                }
            }
            Door::InternalTurn => {
                let member = self
                    .handle
                    .member(&self.survivor)
                    .await
                    .expect("member handle");
                tokio::time::timeout(BOUND, member.internal_turn(content))
                    .await
                    .expect("the door answers within the bound")
                    .err()
                    .map(|error| format!("{error:?}"))
            }
            Door::ExternalSend => {
                let member = self
                    .handle
                    .member(&self.survivor)
                    .await
                    .expect("member handle");
                tokio::time::timeout(BOUND, member.send(content, HandlingMode::Queue))
                    .await
                    .expect("the door answers within the bound")
                    .err()
                    .map(|error| format!("{error:?}"))
            }
            Door::ExternalKeyedSend => {
                let member = self
                    .handle
                    .member(&self.survivor)
                    .await
                    .expect("member handle");
                let identity = crate::store::MobExternalDeliveryIdentity::new(
                    format!("survivor-door-{}-{}", self.owner.suffix(), self.sends),
                    Uuid::new_v4().to_string(),
                )
                .expect("external delivery identity");
                tokio::time::timeout(
                    BOUND,
                    member.send_with_render_metadata_and_external_identity(
                        content,
                        HandlingMode::Queue,
                        None,
                        identity,
                    ),
                )
                .await
                .expect("the door answers within the bound")
                .err()
                .map(|error| format!("{error:?}"))
            }
            Door::ExternalTrackedTurn => {
                let member = self
                    .handle
                    .member(&self.survivor)
                    .await
                    .expect("member handle");
                let admission = tokio::time::timeout(
                    BOUND,
                    member.start_turn(
                        content,
                        HandlingMode::Queue,
                        crate::MemberTurnOptions::default(),
                        None,
                    ),
                )
                .await
                .expect("the door answers within the bound");
                match admission {
                    Err(error) => Some(format!("{error:?}")),
                    Ok(turn) => {
                        let completion = tokio::time::timeout(BOUND, turn.wait())
                            .await
                            .expect("the caller's wait ends within the bound");
                        caller_received = Some(match completion {
                            Ok(_) => "the turn's completion".to_string(),
                            Err(error) => format!("an error: {error:?}"),
                        });
                        None
                    }
                }
            }
            Door::HostHumanInput => {
                let delivery_identity = crate::store::MobDeliveryIdentity::new(
                    format!("survivor-door-human-{}-{}", self.owner.suffix(), self.sends),
                    Uuid::new_v4().to_string(),
                )
                .expect("delivery identity");
                tokio::time::timeout(
                    BOUND,
                    self.handle.submit_host_human_input_for_identity_bounded(
                        self.survivor.clone(),
                        WorkSpec::new(content, WorkOrigin::External),
                        HandlingMode::Queue,
                        delivery_identity,
                        meerkat_core::time_compat::Instant::now() + BOUND,
                    ),
                )
                .await
                .expect("the door answers within the bound")
                .err()
                .map(|error| format!("{error:?}"))
            }
        };

        if refusal.is_none() {
            self.wait_for_a_turn_handed(turns_before).await;
        }
        let turns_handed = self
            .turns_handed_to_the_survivor()
            .await
            .saturating_sub(turns_before);
        let (progress_after, owner_operation) = self.owner_operation();
        let reading = Reading {
            refusal,
            caller_received,
            turns_handed,
            owner_progress_moved: progress_after.saturating_sub(progress_before),
            owner_admission: self.owner_admission(),
            owner_operation,
        };
        self.say(phase, &reading);
        reading
    }

    fn say(&self, phase: &str, reading: &Reading) {
        println!(
            "DOOR TABLE | owner: {} | door: {} | {phase} the owner's end | dispatched by: {} | admission: {} | \
             ordinary result: {} | owner's report: {}",
            self.owner.label(),
            self.door.label(),
            self.door.dispatched_by(),
            reading.admission(),
            reading.ordinary_result(self.door),
            reading.owner_report()
        );
    }

    /// End the survivor's owner, and check the scene: the owner is gone and
    /// the survivor keeps its seat.
    async fn end_the_owner(&self) {
        match self.owner {
            Owner::SameMob => {
                tokio::time::timeout(BOUND, self.handle.retire(AgentIdentity::from(SEATING)))
                    .await
                    .expect("the seating member's retire answers")
                    .expect("the seating member retires");
                assert!(
                    self.handle
                        .get_member(&AgentIdentity::from(SEATING))
                        .await
                        .expect("read the roster")
                        .is_none(),
                    "staging: the seating member is retired"
                );
            }
            Owner::Outside => {
                let _ = tokio::time::timeout(
                    BOUND,
                    self.adapter.unregister_session(&self.owner_session_id),
                )
                .await
                .expect("the outside session's unregister answers");
            }
        }
        assert_eq!(
            self.owner_admission(),
            "Ok(Retired)",
            "staging: the owner's registration has ended"
        );
        assert!(
            self.handle
                .get_member(&self.survivor)
                .await
                .expect("read the roster")
                .is_some(),
            "the survivor keeps its seat"
        );
    }

    async fn shut_down(self) {
        tokio::time::timeout(BOUND, self.handle.shutdown())
            .await
            .expect("the mob's shutdown answers")
            .expect("the mob shuts down");
    }
}

/// What a door answers after the owner's end, as this tree behaves today.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Today {
    /// The door refuses with the typed refusal of a retired operation owner;
    /// nothing runs.
    Refused,
    /// The door admits the work and the member's session runs it.
    Taken,
}

/// One row: one door, one owner, a send before and a send after the owner's
/// end.
async fn pin(owner: Owner, door: Door, today: Today) {
    let mut scene = Scene::seated(owner, door).await;

    let before = scene.send("before").await;
    scene.end_the_owner().await;
    let marked_by_the_end = scene.survivor_marked();
    let after = scene.send("after").await;
    let marked_after_the_send = scene.survivor_marked();
    println!(
        "DOOR TABLE | owner: {} | door: {} | the survivor is marked as a member whose operation owner ended: \
         after the owner's end {marked_by_the_end}, after the send that followed {marked_after_the_send}",
        owner.label(),
        door.label()
    );

    assert_eq!(
        before.refusal, None,
        "before the owner's end the door admits the work"
    );
    assert_eq!(
        marked_by_the_end,
        owner == Owner::SameMob,
        "the mob's own retire of the owner marks the survivor; the end of an owner outside the mob, which no \
         verb of the mob made, marks nobody when it happens"
    );
    assert_eq!(
        before.turns_handed, 1,
        "before the owner's end the member's session is handed the turn"
    );
    if door.caller_waits() {
        assert!(
            before.caller_received.is_some(),
            "before the owner's end the caller's wait ends"
        );
    }
    assert_eq!(
        (before.owner_progress_moved, before.owner_admission.as_str()),
        (u32::from(door.reports_to_the_owner()), "Ok(Open)"),
        "before the owner's end the dispatch is reported to the owner's registry, at every door but the host \
         human input door"
    );
    assert_eq!(
        (after.owner_progress_moved, after.owner_admission.as_str()),
        (0, "Ok(Retired)"),
        "after the owner's end nothing is reported to the owner's registry"
    );
    match today {
        Today::Refused => {
            assert_eq!(
                after.refusal.as_deref(),
                Some(REFUSED_OWNER_RETIRED),
                "today this door refuses the work after the owner's end"
            );
            assert_eq!(
                (after.turns_handed, &after.caller_received),
                (0, &None),
                "today nothing runs and no caller receives a result"
            );
            assert!(
                marked_after_the_send,
                "the survivor is marked once a send was refused because its operation owner ended"
            );
        }
        Today::Taken => {
            assert_eq!(
                after.refusal, None,
                "today this door admits the work after the owner's end"
            );
            assert_eq!(
                after.turns_handed, 1,
                "today the member's session is handed the turn"
            );
            assert_eq!(
                marked_after_the_send, marked_by_the_end,
                "a door that reports nothing to the owner meets no refusal and marks nobody"
            );
        }
    }

    scene.shut_down().await;
}

/// A tracked turn that is running when the owner ends: held in the member's
/// executor by the mock executor's typed hold, released after the owner's
/// end.
async fn pin_a_turn_in_flight(owner: Owner) {
    let scene = Scene::seated(owner, Door::TrackedWork).await;
    if owner == Owner::SameMob {
        // The seating member's own first turn is handed to the executor
        // before the hold is set, so the hold catches the survivor's alone.
        let deadline = std::time::Instant::now() + BOUND;
        while !scene
            .service
            .recorded_start_turn_prompts()
            .await
            .iter()
            .any(|(recorded, _)| recorded == &scene.owner_session_id)
        {
            assert!(
                std::time::Instant::now() < deadline,
                "staging: the seating member's own first turn reaches the executor"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    let text = "tracked work in flight at the owner's end".to_string();
    let (progress_before, _) = scene.owner_operation();
    let mut held = scene.service.held_start_turn_entries();
    let held_before = *held.borrow_and_update();
    scene.service.hold_start_turns();
    let turn = tokio::time::timeout(
        BOUND,
        scene.handle.start_work_for_identity_bounded(
            scene.survivor.clone(),
            WorkSpec::new(ContentInput::Text(text.clone()), WorkOrigin::Internal),
            HandlingMode::Queue,
            result_spec(),
        ),
    )
    .await
    .expect("the door answers within the bound")
    .expect("staging: the turn is admitted while the owner is live");
    tokio::time::timeout(BOUND, held.wait_for(|entries| *entries > held_before))
        .await
        .expect("staging: the turn enters the executor's hold")
        .expect("the hold's signal stays open");
    let (progress_dispatched, _) = scene.owner_operation();

    scene.end_the_owner().await;
    scene.service.release_held_start_turns();

    let result = tokio::time::timeout(BOUND, turn.wait_bounded(result_spec()))
        .await
        .expect("the caller's wait ends within the bound");
    let received = match &result {
        Ok(result) => format!(
            "the turn's text (equal to the text sent: {})",
            result.result().result().text() == text
        ),
        Err(error) => format!("an error: {:?}", error.failure()),
    };
    let (progress_after, owner_operation) = scene.owner_operation();
    println!(
        "DOOR TABLE | owner: {} | door: tracked work, in flight at the owner's end | dispatched before, \
         completed after the owner's end | dispatched by: {} | admission: ADMITTED (before the end) | \
         ordinary result: the caller's wait received {received} | owner's report: progress count moved by {} at \
         the dispatch and by {} after the end (admission {}; operation {owner_operation})",
        owner.label(),
        Door::TrackedWork.dispatched_by(),
        progress_dispatched.saturating_sub(progress_before),
        progress_after.saturating_sub(progress_dispatched),
        scene.owner_admission()
    );
    assert_eq!(
        progress_dispatched.saturating_sub(progress_before),
        1,
        "the dispatch is reported to the owner's registry while the owner is live"
    );
    assert_eq!(
        result
            .as_ref()
            .map(|result| result.result().result().text().to_string())
            .map_err(|error| format!("{:?}", error.failure())),
        Ok(text),
        "today the caller of a turn in flight at the owner's end receives the turn's result"
    );
    assert_eq!(
        progress_after.saturating_sub(progress_dispatched),
        0,
        "today nothing more is reported to the owner's registry after its end"
    );

    scene.shut_down().await;
}

#[tokio::test]
async fn same_mob_owner_tracked_work_door_today() {
    pin(Owner::SameMob, Door::TrackedWork, Today::Refused).await;
}

#[tokio::test]
async fn same_mob_owner_internal_turn_door_today() {
    pin(Owner::SameMob, Door::InternalTurn, Today::Refused).await;
}

#[tokio::test]
async fn same_mob_owner_external_send_door_today() {
    pin(Owner::SameMob, Door::ExternalSend, Today::Refused).await;
}

#[tokio::test]
async fn same_mob_owner_external_keyed_send_door_today() {
    pin(Owner::SameMob, Door::ExternalKeyedSend, Today::Refused).await;
}

#[tokio::test]
async fn same_mob_owner_external_tracked_turn_door_today() {
    pin(Owner::SameMob, Door::ExternalTrackedTurn, Today::Refused).await;
}

#[tokio::test]
async fn same_mob_owner_host_human_input_door_today() {
    pin(Owner::SameMob, Door::HostHumanInput, Today::Taken).await;
}

#[tokio::test]
async fn same_mob_owner_tracked_work_in_flight_today() {
    pin_a_turn_in_flight(Owner::SameMob).await;
}

#[tokio::test]
async fn outside_owner_tracked_work_door_today() {
    pin(Owner::Outside, Door::TrackedWork, Today::Refused).await;
}

#[tokio::test]
async fn outside_owner_internal_turn_door_today() {
    pin(Owner::Outside, Door::InternalTurn, Today::Refused).await;
}

#[tokio::test]
async fn outside_owner_external_send_door_today() {
    pin(Owner::Outside, Door::ExternalSend, Today::Refused).await;
}

#[tokio::test]
async fn outside_owner_external_keyed_send_door_today() {
    pin(Owner::Outside, Door::ExternalKeyedSend, Today::Refused).await;
}

#[tokio::test]
async fn outside_owner_external_tracked_turn_door_today() {
    pin(Owner::Outside, Door::ExternalTrackedTurn, Today::Refused).await;
}

#[tokio::test]
async fn outside_owner_host_human_input_door_today() {
    pin(Owner::Outside, Door::HostHumanInput, Today::Taken).await;
}

#[tokio::test]
async fn outside_owner_tracked_work_in_flight_today() {
    pin_a_turn_in_flight(Owner::Outside).await;
}
