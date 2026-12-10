//! Rows of the register's storage: what ONE commit answers and writes,
//! on the Memory stores and on the SQLite store.
//!
//! The example rows and the table rows drive the service; these make
//! steps by hand, because the answers of a commit that lost a race (a key
//! recorded meanwhile, a version that moved, work taken or released
//! meanwhile) are not reached through a service that looked first.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{DateTime, Utc};

use crate::order::WorkActor;
use crate::order_service::WorkOrderHoldAnswer;
use crate::order_store_tests::namespace;
use crate::register::{
    WorkParticipantRole, WorkRegisterEvent, WorkRegisterInput, WorkRegisterReceipt,
    WorkRegisterStep, WorkResponsibility, WorkResponsibilityId, WorkResponsibilityState,
    WorkRulingId, WorkVerdict,
};
use crate::register_rows::{REALM, Rig, Seated, StoreKind, actor, member, scope, to};
use crate::register_store::{
    WorkRegisterCommitHold, WorkRegisterHeldStepOutcome, WorkRegisterHeldWork,
    WorkRegisterStepCommit, WorkRegisterStepOutcome, WorkRegisterStore,
};
use crate::types::{WorkAdmission, WorkAdmissionKey, WorkItemId, WorkNamespace};

fn committed_step() -> WorkRegisterHeldStepOutcome {
    WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::Committed)
}

async fn now(rig: &Rig) -> DateTime<Utc> {
    rig.register.register_time_utc().await.unwrap()
}

/// A responsibility for `work` that `responsible` opens, as the service
/// would write it.
fn fresh(work: &WorkItemId, responsible: &WorkActor, at: DateTime<Utc>) -> WorkResponsibility {
    WorkResponsibility {
        id: WorkResponsibilityId::generated(),
        realm_id: REALM.to_string(),
        namespace: namespace(),
        version: 1,
        work: work.clone(),
        state: WorkResponsibilityState::Held,
        responsible: responsible.party().clone(),
        predecessors: Vec::new(),
        parent: None,
        delegated_by: None,
        participants: Vec::new(),
        decider: None,
        created_at: at,
        updated_at: at,
    }
}

/// One step by `caller` under `key` that leaves `responsibility` as given.
fn step(
    caller: &WorkActor,
    key: WorkAdmissionKey,
    responsibility: WorkResponsibility,
    expected_version: Option<u64>,
) -> WorkRegisterStepCommit {
    let kind = match expected_version {
        None => WorkRegisterStep::Open,
        Some(_) => WorkRegisterStep::Name,
    };
    let at = responsibility.updated_at;
    let receipt = WorkRegisterReceipt {
        responsibility_id: responsibility.id.clone(),
        responsibility_version: responsibility.version,
        step: kind,
        child_id: None,
        proposal_id: None,
        ruling_id: None,
        supersedes: None,
        identity: WorkAdmission {
            key,
            request_digest: format!("v1:sha256:{}", "a".repeat(64)),
        },
        at,
    };
    let event = WorkRegisterEvent {
        seq: 0,
        realm_id: responsibility.realm_id.clone(),
        namespace: responsibility.namespace.clone(),
        responsibility_id: responsibility.id.clone(),
        responsibility_version: responsibility.version,
        step: kind,
        actor: caller.record(),
        proposal_id: None,
        ruling_id: None,
        at,
    };
    WorkRegisterStepCommit {
        caller: caller.party().clone(),
        receipt,
        responsibility,
        expected_version,
        held_work: Vec::new(),
        item_reader: None,
        child: None,
        proposal: None,
        rulings: Vec::new(),
        event,
    }
}

/// The next version of a stored responsibility, as a step would leave it.
fn next_version(stored: &WorkResponsibility) -> WorkResponsibility {
    let mut next = stored.clone();
    next.version += 1;
    next
}

async fn events(rig: &Rig) -> Vec<WorkRegisterEvent> {
    rig.register
        .register_events(REALM, &namespace())
        .await
        .unwrap()
}

async fn stored(rig: &Rig, id: &WorkResponsibilityId) -> Option<WorkResponsibility> {
    rig.register
        .responsibility(REALM, &namespace(), id)
        .await
        .unwrap()
}

/// A liaison that holds the plan, and the plan's responsibility committed at
/// version 1 under the liaison's key.
struct Opened {
    rig: Rig,
    liaison: WorkActor,
    plan: WorkItemId,
    first: WorkRegisterStepCommit,
}

impl Opened {
    async fn on(kind: StoreKind) -> Self {
        let rig = Rig::on(kind);
        let liaison = actor("liaison", 3);
        let plan = rig.held_item(&member("liaison"), "release plan").await.id;
        let first = step(
            &liaison,
            rig.key(),
            fresh(&plan, &liaison, now(&rig).await),
            None,
        );
        assert_eq!(
            rig.register.commit_step(first.clone(), None).await.unwrap(),
            committed_step()
        );
        Self {
            rig,
            liaison,
            plan,
            first,
        }
    }

    /// A step that must write nothing: the ledger and the plan's
    /// responsibility are as they were after it.
    async fn writes_nothing(&self, step: WorkRegisterStepCommit) -> WorkRegisterHeldStepOutcome {
        let before = (
            events(&self.rig).await,
            stored(&self.rig, &self.first.responsibility.id).await,
        );
        let key = step.receipt.identity.key.clone();
        let caller = step.caller.clone();
        let recorded = self
            .rig
            .register
            .register_input(REALM, &namespace(), &caller, &key)
            .await
            .unwrap();
        let outcome = self.rig.register.commit_step(step, None).await.unwrap();
        assert_eq!(
            (
                events(&self.rig).await,
                stored(&self.rig, &self.first.responsibility.id).await,
            ),
            before,
            "{outcome:?} wrote"
        );
        assert_eq!(
            self.rig
                .register
                .register_input(REALM, &namespace(), &caller, &key)
                .await
                .unwrap(),
            recorded,
            "{outcome:?} recorded a key"
        );
        outcome
    }
}

/// One commit writes the responsibility, the caller's key with its
/// receipt and the ledger entry, and each is read back as it was written.
async fn a_step_writes_its_responsibility_its_key_and_its_ledger_entry(kind: StoreKind) {
    let opened = Opened::on(kind).await;
    let rig = &opened.rig;
    let first = &opened.first;
    let id = &first.responsibility.id;
    assert_eq!(stored(rig, id).await.as_ref(), Some(&first.responsibility));
    assert_eq!(
        rig.register
            .responsibility_for_work(REALM, &namespace(), &opened.plan)
            .await
            .unwrap()
            .as_ref(),
        Some(&first.responsibility)
    );
    assert_eq!(
        rig.register
            .register_input(
                REALM,
                &namespace(),
                &first.caller,
                &first.receipt.identity.key
            )
            .await
            .unwrap()
            .as_ref(),
        Some(&first.receipt)
    );
    let mut entry = first.event.clone();
    entry.seq = 1;
    assert_eq!(events(rig).await, vec![entry]);
    for nothing in [
        rig.register
            .delegated_under(REALM, &namespace(), id)
            .await
            .unwrap()
            .len(),
        rig.register
            .proposals_of(REALM, &namespace(), id)
            .await
            .unwrap()
            .len(),
        rig.register
            .rulings_of(REALM, &namespace(), id)
            .await
            .unwrap()
            .len(),
    ] {
        assert_eq!(nothing, 0);
    }

    // The next step writes over the responsibility at the version it
    // expects, and the ledger grows by one.
    let second = step(
        &opened.liaison,
        rig.key(),
        next_version(&first.responsibility),
        Some(1),
    );
    assert_eq!(
        rig.register
            .commit_step(second.clone(), None)
            .await
            .unwrap(),
        committed_step()
    );
    assert_eq!(stored(rig, id).await.as_ref(), Some(&second.responsibility));
    assert_eq!(
        events(rig)
            .await
            .iter()
            .map(|event| (event.seq, event.responsibility_version))
            .collect::<Vec<_>>(),
        vec![(1, 1), (2, 2)]
    );
}

/// A key that is recorded answers its first receipt and writes nothing,
/// whatever the step under it is; and a key is its caller's: another
/// caller commits under the same key text and each reads its own receipt.
async fn a_recorded_key_answers_its_first_receipt_and_is_its_callers(kind: StoreKind) {
    let opened = Opened::on(kind).await;
    let rig = &opened.rig;
    let key = opened.first.receipt.identity.key.clone();
    let again = step(
        &opened.liaison,
        key.clone(),
        next_version(&opened.first.responsibility),
        Some(1),
    );
    assert_eq!(
        opened.writes_nothing(again).await,
        WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::KeyRecorded(
            opened.first.receipt.clone()
        ))
    );

    let outsider = actor("outsider", 2);
    let stray = rig.held_item(&member("outsider"), "stray").await.id;
    let theirs = step(
        &outsider,
        key.clone(),
        fresh(&stray, &outsider, now(rig).await),
        None,
    );
    assert_eq!(
        rig.register
            .commit_step(theirs.clone(), None)
            .await
            .unwrap(),
        committed_step()
    );
    for (caller, receipt) in [
        (&opened.first.caller, Some(&opened.first.receipt)),
        (&theirs.caller, Some(&theirs.receipt)),
        (actor("chair", 5).party(), None),
    ] {
        assert_eq!(
            rig.register
                .register_input(REALM, &namespace(), caller, &key)
                .await
                .unwrap()
                .as_ref(),
            receipt
        );
    }
}

/// A step made on another version than the stored one is answered with
/// the responsibility as it stands, or with none, and writes nothing.
async fn a_responsibility_at_another_version_is_given_as_it_stands(kind: StoreKind) {
    let opened = Opened::on(kind).await;
    let rig = &opened.rig;
    let stands = opened.first.responsibility.clone();
    let moved = |stored: Option<&WorkResponsibility>| {
        WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::VersionMoved(stored.cloned()))
    };
    // A later version than the stored one.
    let ahead = step(&opened.liaison, rig.key(), next_version(&stands), Some(7));
    assert_eq!(opened.writes_nothing(ahead).await, moved(Some(&stands)));
    // A step that expects to create a responsibility that is there.
    let twice = step(&opened.liaison, rig.key(), stands.clone(), None);
    assert_eq!(opened.writes_nothing(twice).await, moved(Some(&stands)));
    // A step on a responsibility that is not there.
    let mut absent = next_version(&stands);
    absent.id = WorkResponsibilityId::generated();
    let nowhere = step(&opened.liaison, rig.key(), absent, Some(1));
    assert_eq!(opened.writes_nothing(nowhere).await, moved(None));
}

/// One responsibility stands for a piece of work: a second one for it, as
/// a responsibility of its own or as a delegated child, is answered with
/// the work and writes nothing.
async fn one_responsibility_stands_for_a_piece_of_work(kind: StoreKind) {
    let opened = Opened::on(kind).await;
    let rig = &opened.rig;
    let stands = opened.first.responsibility.clone();
    let taken = |work: &WorkItemId| {
        WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::WorkTaken(work.clone()))
    };
    let at = now(rig).await;

    // Another responsibility of its own for the plan.
    let second = step(
        &opened.liaison,
        rig.key(),
        fresh(&opened.plan, &opened.liaison, at),
        None,
    );
    assert_eq!(opened.writes_nothing(second).await, taken(&opened.plan));

    // A delegated child for the parent's own work.
    let worker = actor("worker", 4);
    let mut own_work = step(&opened.liaison, rig.key(), next_version(&stands), Some(1));
    own_work.child = Some(fresh(&opened.plan, &worker, at));
    assert_eq!(opened.writes_nothing(own_work).await, taken(&opened.plan));

    // A delegated child for work another responsibility stands for.
    let outsider = actor("outsider", 2);
    let stray = rig.held_item(&member("outsider"), "stray").await.id;
    let theirs = step(&outsider, rig.key(), fresh(&stray, &outsider, at), None);
    assert_eq!(
        rig.register.commit_step(theirs, None).await.unwrap(),
        committed_step()
    );
    let mut their_work = step(&opened.liaison, rig.key(), next_version(&stands), Some(1));
    their_work.child = Some(fresh(&stray, &worker, at));
    assert_eq!(opened.writes_nothing(their_work).await, taken(&stray));

    // A delegated child for free work commits, with its parent.
    let migration = rig.held_item(&member("worker"), "migration").await.id;
    let mut child = fresh(&migration, &worker, at);
    child.parent = Some(stands.id.clone());
    let mut delegated = step(&opened.liaison, rig.key(), next_version(&stands), Some(1));
    delegated.child = Some(child.clone());
    assert_eq!(
        rig.register.commit_step(delegated, None).await.unwrap(),
        committed_step()
    );
    assert_eq!(
        rig.register
            .delegated_under(REALM, &namespace(), &stands.id)
            .await
            .unwrap(),
        vec![child]
    );
}

/// The work a step stands on is read inside the commit: an item that is
/// not there, one nobody claimed and one another owner holds are each
/// answered with the work, and nothing is written.
async fn the_work_a_step_stands_on_is_read_inside_the_commit(kind: StoreKind) {
    let opened = Opened::on(kind).await;
    let rig = &opened.rig;
    let stands = opened.first.responsibility.clone();
    let not_held = |work: &WorkItemId| {
        WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::WorkNotHeld(work.clone()))
    };
    let liaison = member("liaison");
    let standing_on = |held_work: Vec<WorkRegisterHeldWork>| {
        let mut step = step(&opened.liaison, rig.key(), next_version(&stands), Some(1));
        step.held_work = held_work;
        step
    };

    let missing = WorkItemId::generated();
    let unclaimed = rig.open_item("nobody's").await.id;
    let theirs = rig.held_item(&member("outsider"), "stray").await.id;
    for work in [&missing, &unclaimed, &theirs] {
        assert_eq!(
            opened
                .writes_nothing(standing_on(vec![WorkRegisterHeldWork::new(
                    work.clone(),
                    liaison.clone()
                )]))
                .await,
            not_held(work),
        );
    }
    // The plan is the liaison's, not the worker's.
    assert_eq!(
        opened
            .writes_nothing(standing_on(vec![WorkRegisterHeldWork::new(
                opened.plan.clone(),
                member("worker")
            )]))
            .await,
        not_held(&opened.plan),
    );
    // Every piece of work is read: the second is the one that is not held.
    assert_eq!(
        opened
            .writes_nothing(standing_on(vec![
                WorkRegisterHeldWork::new(opened.plan.clone(), liaison.clone()),
                WorkRegisterHeldWork::new(theirs.clone(), liaison.clone()),
            ]))
            .await,
        not_held(&theirs),
    );
    // Held by the owners named, the step commits.
    assert_eq!(
        rig.register
            .commit_step(
                standing_on(vec![
                    WorkRegisterHeldWork::new(opened.plan.clone(), liaison),
                    WorkRegisterHeldWork::new(theirs, member("outsider")),
                ]),
                None
            )
            .await
            .unwrap(),
        committed_step()
    );
}
/// A hold that waits until an instant has passed before it runs the step,
/// as a host's hold does while it takes its guard.
struct WaitingHold {
    until: DateTime<Utc>,
}

impl WorkRegisterCommitHold for WaitingHold {
    fn commit_while_current(&self, commit: &mut dyn FnMut()) -> WorkOrderHoldAnswer {
        while Utc::now() <= self.until {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        commit();
        WorkOrderHoldAnswer::Held
    }
}

/// A lease is read at the instant the step is committed, not at the
/// instant the step was handed to the store: a claim whose lease runs out
/// while the step waits for its hold is not held, and nothing is written.
/// The same claim, read while its lease runs, is held.
async fn a_lease_that_runs_out_while_the_step_waits_is_not_held(kind: StoreKind) {
    let opened = Opened::on(kind).await;
    let rig = &opened.rig;
    let stands = opened.first.responsibility.clone();
    let worker = member("worker");
    let standing_on = |work: &WorkItemId| {
        let mut step = step(&opened.liaison, rig.key(), next_version(&stands), Some(1));
        step.held_work = vec![WorkRegisterHeldWork::new(work.clone(), worker.clone())];
        step
    };

    // The lease is long enough that a stall of this row between reading
    // the clock and the claim does not fail the claim itself.
    let expires = Utc::now() + chrono::Duration::milliseconds(6_000);
    let leased = rig.leased_item(&worker, "leased", expires).await.id;
    let waited = WaitingHold {
        until: expires + chrono::Duration::milliseconds(100),
    };
    let before = events(rig).await;
    assert_eq!(
        rig.register
            .commit_step(standing_on(&leased), Some(&waited))
            .await
            .unwrap(),
        WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::WorkNotHeld(leased)),
        "the lease ran out before the step was committed"
    );
    assert_eq!(events(rig).await, before);
    assert_eq!(stored(rig, &stands.id).await, Some(stands.clone()));

    // A lease that still runs when the step is committed is held.
    let long = Utc::now() + chrono::Duration::seconds(600);
    let held = rig.leased_item(&worker, "leased for long", long).await.id;
    let at_once = WaitingHold { until: Utc::now() };
    assert_eq!(
        rig.register
            .commit_step(standing_on(&held), Some(&at_once))
            .await
            .unwrap(),
        committed_step()
    );
}

/// A hold of a row: it runs the step or not, and answers what it is told
/// to.
struct RowHold {
    runs: bool,
    answers: WorkOrderHoldAnswer,
    asked: AtomicUsize,
}

impl RowHold {
    fn new(runs: bool, answers: WorkOrderHoldAnswer) -> Self {
        Self {
            runs,
            answers,
            asked: AtomicUsize::new(0),
        }
    }
}

impl WorkRegisterCommitHold for RowHold {
    fn commit_while_current(&self, commit: &mut dyn FnMut()) -> WorkOrderHoldAnswer {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.runs {
            commit();
        }
        self.answers
    }
}

/// A step given with a hold runs inside it, once, and only where the hold
/// runs it: a hold that does not writes nothing and is answered by name; a
/// step the hold ran stands whatever the hold says afterwards.
async fn a_held_step_runs_inside_its_hold_and_only_there(kind: StoreKind) {
    let opened = Opened::on(kind).await;
    let rig = &opened.rig;
    let stands = opened.first.responsibility.clone();
    for (answers, outcome) in [
        (
            WorkOrderHoldAnswer::NotCurrent,
            WorkRegisterHeldStepOutcome::NotCurrent,
        ),
        (
            WorkOrderHoldAnswer::CouldNotHold,
            WorkRegisterHeldStepOutcome::CouldNotHold,
        ),
    ] {
        let hold = RowHold::new(false, answers);
        let before = (events(rig).await, stored(rig, &stands.id).await);
        let unheld = step(&opened.liaison, rig.key(), next_version(&stands), Some(1));
        let key = unheld.receipt.identity.key.clone();
        assert_eq!(
            rig.register.commit_step(unheld, Some(&hold)).await.unwrap(),
            outcome
        );
        assert_eq!(hold.asked.load(Ordering::SeqCst), 1);
        assert_eq!((events(rig).await, stored(rig, &stands.id).await), before);
        assert_eq!(
            rig.register
                .register_input(REALM, &namespace(), &opened.first.caller, &key)
                .await
                .unwrap(),
            None
        );
    }

    // A step's own answer comes through the hold that ran it.
    let hold = RowHold::new(true, WorkOrderHoldAnswer::Held);
    let stale = step(&opened.liaison, rig.key(), next_version(&stands), Some(7));
    assert_eq!(
        rig.register.commit_step(stale, Some(&hold)).await.unwrap(),
        WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::VersionMoved(Some(
            stands.clone()
        )))
    );
    let held = step(&opened.liaison, rig.key(), next_version(&stands), Some(1));
    assert_eq!(
        rig.register
            .commit_step(held.clone(), Some(&hold))
            .await
            .unwrap(),
        committed_step()
    );
    assert_eq!(hold.asked.load(Ordering::SeqCst), 2);
    assert_eq!(
        stored(rig, &stands.id).await.as_ref(),
        Some(&held.responsibility)
    );

    // The write is the fact: a hold that ran the step and then says it
    // did not cannot unwrite it.
    let hold = RowHold::new(true, WorkOrderHoldAnswer::NotCurrent);
    let written = step(
        &opened.liaison,
        rig.key(),
        next_version(&held.responsibility),
        Some(2),
    );
    assert_eq!(
        rig.register
            .commit_step(written.clone(), Some(&hold))
            .await
            .unwrap(),
        committed_step()
    );
    assert_eq!(
        stored(rig, &stands.id).await.as_ref(),
        Some(&written.responsibility)
    );
    assert_eq!(events(rig).await.len(), 3);
}

/// "Oldest first" is the order in which the records were first written,
/// and a record that is written again keeps its place: a delegated child
/// at a later version, a proposal with an answer, a ruling that was
/// replaced.
async fn records_are_read_oldest_first_and_keep_their_place(kind: StoreKind) {
    let mut seated = Seated::on(kind).await;
    let id = seated.responsibility.clone();
    let plan = seated.plan.clone();

    // A second child, and then a step on the first one.
    seated.rig.host.seat("helper", 6);
    let part = seated.rig.held_item(&member("helper"), "a part").await;
    seated.rig.part_of(&part, &plan).await;
    let child_work = part.id.clone();
    seated
        .liaison(|id, version| WorkRegisterInput::delegate(id, version, child_work, to("helper")))
        .await;
    let children = seated
        .rig
        .register
        .delegated_under(REALM, &namespace(), &id)
        .await
        .unwrap();
    assert_eq!(
        children
            .iter()
            .map(|child| child.work.clone())
            .collect::<Vec<_>>(),
        vec![seated.migration.id.clone(), part.id.clone()]
    );
    crate::register_rows::committed(
        seated
            .rig
            .as_actor("worker", 4)
            .input(seated.rig.request(WorkRegisterInput::name(
                children[0].id.clone(),
                children[0].version,
                to("reviewer"),
                WorkParticipantRole::Consulted,
            )))
            .await,
    );
    let again = seated
        .rig
        .register
        .delegated_under(REALM, &namespace(), &id)
        .await
        .unwrap();
    assert_eq!(
        again
            .iter()
            .map(|child| (child.id.clone(), child.version))
            .collect::<Vec<_>>(),
        vec![
            (children[0].id.clone(), children[0].version + 1),
            (children[1].id.clone(), children[1].version),
        ]
    );

    // Three proposals; the first is answered, then ruled on; the second
    // is ruled on; the third's ruling replaces the first's.
    let mut proposals = Vec::new();
    for question in ["First?", "Second?", "Third?"] {
        proposals.push(
            seated
                .liaison(|id, version| {
                    WorkRegisterInput::propose(id, version, scope(&["release.cut"]), question)
                })
                .await
                .proposal_id
                .unwrap(),
        );
    }
    let first = proposals[0].clone();
    seated
        .by("reviewer", 1, |id, version| {
            WorkRegisterInput::answer(id, version, first, "Noted.")
        })
        .await;
    let mut rulings: Vec<WorkRulingId> = Vec::new();
    for (proposal, replaces) in [(0, None), (1, None), (2, Some(0))] {
        let proposal = proposals[proposal].clone();
        let earlier = replaces.map(|index: usize| rulings[index].clone());
        rulings.push(
            seated
                .by("chair", 5, |id, version| {
                    let rule = WorkRegisterInput::rule(
                        id,
                        version,
                        proposal,
                        WorkVerdict::Approved,
                        "Ruled.",
                    );
                    match earlier {
                        Some(earlier) => rule.superseding(earlier),
                        None => rule,
                    }
                })
                .await
                .ruling_id
                .unwrap(),
        );
    }
    assert_eq!(
        seated
            .rig
            .register
            .proposals_of(REALM, &namespace(), &id)
            .await
            .unwrap()
            .iter()
            .map(|proposal| (proposal.id.clone(), proposal.answers.len()))
            .collect::<Vec<_>>(),
        vec![
            (proposals[0].clone(), 1),
            (proposals[1].clone(), 0),
            (proposals[2].clone(), 0),
        ]
    );
    assert_eq!(
        seated
            .rig
            .register
            .rulings_of(REALM, &namespace(), &id)
            .await
            .unwrap()
            .iter()
            .map(|ruling| (ruling.id.clone(), ruling.superseded_by.clone()))
            .collect::<Vec<_>>(),
        vec![
            (rulings[0].clone(), Some(rulings[2].clone())),
            (rulings[1].clone(), None),
            (rulings[2].clone(), None),
        ]
    );
}

/// A read is of one realm and one namespace: the same ids read in another
/// realm, or in another namespace, find nothing.
async fn a_read_is_scoped_to_its_realm_and_namespace(kind: StoreKind) {
    let opened = Opened::on(kind).await;
    let rig = &opened.rig;
    let first = &opened.first;
    let elsewhere = WorkNamespace::new("elsewhere").unwrap();
    for (realm, space) in [("realm-b", namespace()), (REALM, elsewhere)] {
        assert_eq!(
            rig.register
                .responsibility(realm, &space, &first.responsibility.id)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            rig.register
                .responsibility_for_work(realm, &space, &opened.plan)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            rig.register
                .register_input(realm, &space, &first.caller, &first.receipt.identity.key)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            rig.register.register_events(realm, &space).await.unwrap(),
            Vec::new()
        );
    }
}

/// Run every listed row on the Memory stores and on the SQLite store: one
/// test per row and store, named `on_memory::<row>` and `on_sqlite::<row>`.
macro_rules! register_store_rows {
    ($($row:ident),* $(,)?) => {
        mod on_memory {
            $(
                #[tokio::test]
                async fn $row() {
                    super::$row(super::StoreKind::Memory).await;
                }
            )*
        }

        #[cfg(not(target_arch = "wasm32"))]
        mod on_sqlite {
            $(
                #[tokio::test]
                async fn $row() {
                    super::$row(super::StoreKind::Sqlite).await;
                }
            )*
        }
    };
}

register_store_rows!(
    a_step_writes_its_responsibility_its_key_and_its_ledger_entry,
    a_recorded_key_answers_its_first_receipt_and_is_its_callers,
    a_responsibility_at_another_version_is_given_as_it_stands,
    one_responsibility_stands_for_a_piece_of_work,
    the_work_a_step_stands_on_is_read_inside_the_commit,
    a_lease_that_runs_out_while_the_step_waits_is_not_held,
    a_held_step_runs_inside_its_hold_and_only_there,
    records_are_read_oldest_first_and_keep_their_place,
    a_read_is_scoped_to_its_realm_and_namespace,
);
/// Rows of the SQLite store alone: the register's schema domain beside the
/// released one.
#[cfg(not(target_arch = "wasm32"))]
mod sqlite_domain {
    use std::path::Path;

    use super::*;
    use crate::register::WorkRegisterError;
    use crate::register_store_sqlite::WORKGRAPH_REGISTER_DOMAIN;
    use crate::{SqliteWorkGraphStore, WorkGraphError, WorkGraphStore};

    const REGISTER_TABLES: [&str; 5] = [
        "workgraph_register_events",
        "workgraph_register_keys",
        "workgraph_register_proposals",
        "workgraph_register_responsibilities",
        "workgraph_register_rulings",
    ];

    fn read_only(path: &Path) -> rusqlite::Connection {
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap()
    }

    /// The file's schema ledger: every domain with its version.
    fn schema_domains(path: &Path) -> Vec<(String, i64)> {
        let conn = read_only(path);
        let mut stmt = conn
            .prepare("SELECT domain, version FROM meerkat_schema ORDER BY domain")
            .unwrap();
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    /// The file's whole catalog: every table, index, trigger and view with
    /// its stored definition.
    fn catalog(path: &Path) -> Vec<(String, String, Option<String>)> {
        let conn = read_only(path);
        let mut stmt = conn
            .prepare("SELECT type, name, sql FROM sqlite_master ORDER BY type, name")
            .unwrap();
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    fn of_the_register(name: &str) -> bool {
        name.contains("workgraph_register")
    }

    /// The catalog without the register's objects and without SQLite's own
    /// sequence table, which SQLite creates for the register ledger's
    /// AUTOINCREMENT key and which belongs to no domain.
    fn released_objects(
        catalog: Vec<(String, String, Option<String>)>,
    ) -> Vec<(String, String, Option<String>)> {
        catalog
            .into_iter()
            .filter(|(_, name, _)| !of_the_register(name) && name != "sqlite_sequence")
            .collect()
    }

    fn row_count(path: &Path, table: &str) -> i64 {
        read_only(path)
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    fn stamp_register_version(path: &Path, version: i64) {
        rusqlite::Connection::open(path)
            .unwrap()
            .execute(
                "UPDATE meerkat_schema SET version = ?1 WHERE domain = 'workgraph-register'",
                [version],
            )
            .unwrap();
    }

    /// A file no register step ever reached holds no register storage:
    /// every read answers "none" and creates nothing. The first step that
    /// reaches the store creates the storage, also where that step is
    /// answered without a write: the domain is there and holds no record.
    /// The first committed step is read back.
    #[tokio::test]
    async fn the_register_storage_is_created_by_the_first_step_and_by_no_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workgraph.sqlite3");
        let store = SqliteWorkGraphStore::open(&path).unwrap();
        let id = WorkResponsibilityId::generated();
        let work = WorkItemId::generated();
        let liaison = actor("liaison", 3);
        let released = vec![(
            "workgraph".to_string(),
            crate::WORKGRAPH_DOMAIN.supported_version(),
        )];
        assert_eq!(schema_domains(&path), released);
        assert_eq!(
            store
                .responsibility(REALM, &namespace(), &id)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .responsibility_for_work(REALM, &namespace(), &work)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .delegated_under(REALM, &namespace(), &id)
                .await
                .unwrap(),
            Vec::new()
        );
        assert_eq!(
            store.proposals_of(REALM, &namespace(), &id).await.unwrap(),
            Vec::new()
        );
        assert_eq!(
            store.rulings_of(REALM, &namespace(), &id).await.unwrap(),
            Vec::new()
        );
        assert_eq!(
            store
                .register_input(
                    REALM,
                    &namespace(),
                    liaison.party(),
                    &WorkAdmissionKey::new("a-key").unwrap()
                )
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            store.register_events(REALM, &namespace()).await.unwrap(),
            Vec::new()
        );
        assert_eq!(schema_domains(&path), released, "a read created the domain");

        // A step that stands on work nobody holds writes nothing; it
        // reached the store, so the storage is there now, and empty.
        let both = vec![
            released[0].clone(),
            (
                "workgraph-register".to_string(),
                WORKGRAPH_REGISTER_DOMAIN.supported_version(),
            ),
        ];
        let at = store.register_time_utc().await.unwrap();
        let mut refused = step(
            &liaison,
            WorkAdmissionKey::new("first").unwrap(),
            fresh(&work, &liaison, at),
            None,
        );
        refused.held_work = vec![WorkRegisterHeldWork::new(work.clone(), member("liaison"))];
        assert_eq!(
            store.commit_step(refused, None).await.unwrap(),
            WorkRegisterHeldStepOutcome::Step(WorkRegisterStepOutcome::WorkNotHeld(work.clone()))
        );
        assert_eq!(schema_domains(&path), both);
        for table in REGISTER_TABLES {
            assert_eq!(row_count(&path, table), 0, "{table}");
        }
        assert_eq!(
            store.register_events(REALM, &namespace()).await.unwrap(),
            Vec::new()
        );

        let first = step(
            &liaison,
            WorkAdmissionKey::new("second").unwrap(),
            fresh(&work, &liaison, at),
            None,
        );
        assert_eq!(
            store.commit_step(first.clone(), None).await.unwrap(),
            committed_step()
        );
        assert_eq!(schema_domains(&path), both);
        assert_eq!(
            store
                .responsibility(REALM, &namespace(), &first.responsibility.id)
                .await
                .unwrap(),
            Some(first.responsibility)
        );
    }

    /// The register's storage is five tables of its own beside the
    /// released domain, which is exactly as it was: no released object
    /// changes, no foreign key reaches into the released tables and no
    /// trigger is added. A build that knows only the released domain opens
    /// the file, reads and writes its items and rebuilds its item
    /// projection, and the register is as it was afterwards.
    #[tokio::test]
    async fn a_build_that_knows_only_the_released_domain_serves_a_file_that_holds_a_register() {
        let rig = Rig::on(StoreKind::Sqlite);
        let path = rig.sqlite_path().unwrap();
        let plan = rig.held_item(&member("liaison"), "release plan").await;
        let released_catalog = catalog(&path);
        let released = (
            "workgraph".to_string(),
            crate::WORKGRAPH_DOMAIN.supported_version(),
        );
        assert_eq!(schema_domains(&path), vec![released.clone()]);

        let opened = crate::register_rows::committed(
            rig.as_actor("liaison", 3)
                .input(rig.request(WorkRegisterInput::open(plan.id.clone())))
                .await,
        );
        let responsibility = stored(&rig, &opened.responsibility_id).await;
        let ledger = events(&rig).await;
        let both = vec![
            released.clone(),
            (
                "workgraph-register".to_string(),
                WORKGRAPH_REGISTER_DOMAIN.supported_version(),
            ),
        ];
        assert_eq!(schema_domains(&path), both);

        let after = catalog(&path);
        let mut tables: Vec<String> = after
            .iter()
            .filter(|(kind, name, _)| kind == "table" && of_the_register(name))
            .map(|(_, name, _)| name.clone())
            .collect();
        tables.sort();
        assert_eq!(tables, REGISTER_TABLES);
        assert_eq!(released_objects(after), released_objects(released_catalog));
        {
            let conn = read_only(&path);
            for table in REGISTER_TABLES {
                let foreign_keys: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM pragma_foreign_key_list(?1)",
                        [table],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert_eq!(foreign_keys, 0, "{table} holds no foreign key");
            }
            let triggers: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(triggers, 0);
        }

        // What a build that knows only the released domain does at its
        // open: the released domain's own schema check, and its migration
        // runner. Neither names a register object, and both pass.
        assert!(
            crate::WORKGRAPH_DOMAIN
                .owned_objects
                .iter()
                .all(|object| !of_the_register(object.name))
        );
        let mut as_released = meerkat_sqlite::open_with(
            &path,
            meerkat_sqlite::ConnectionProfile::PRIMARY,
            meerkat_sqlite::OpenOptions {
                schema_preflight: &[&crate::WORKGRAPH_DOMAIN],
                ..Default::default()
            },
        )
        .unwrap();
        meerkat_sqlite::apply_domain_migrations(&mut as_released, &crate::WORKGRAPH_DOMAIN)
            .unwrap();
        drop(as_released);

        // Its item reads and writes, and its rebuild of the item
        // projection: the item stands as it was, claimed, a new item is
        // written beside the register, and the register is untouched.
        let reopened = SqliteWorkGraphStore::open(&path).unwrap();
        assert_eq!(
            reopened
                .get_item(REALM, &namespace(), &plan.id)
                .await
                .unwrap()
                .unwrap()
                .claim
                .map(|claim| claim.owner.key),
            Some(member("liaison"))
        );
        rig.held_item(&member("worker"), "written beside the register")
            .await;
        reopened.rebuild_projection_from_events().unwrap();
        assert_eq!(
            reopened
                .responsibility(REALM, &namespace(), &opened.responsibility_id)
                .await
                .unwrap(),
            responsibility
        );
        assert_eq!(
            reopened.register_events(REALM, &namespace()).await.unwrap(),
            ledger
        );
        assert_eq!(schema_domains(&path), both);
    }

    /// A register storage this build cannot read is refused, by every
    /// register read and by a register step, and is never read as "no
    /// register": one of a later version, and one whose tables are not
    /// this schema. The released domain is not part of it: the items stay
    /// readable and writable.
    #[tokio::test]
    async fn a_register_storage_this_build_cannot_read_is_refused_and_the_items_are_not() {
        let rig = Rig::on(StoreKind::Sqlite);
        let path = rig.sqlite_path().unwrap();
        let plan = rig.held_item(&member("liaison"), "release plan").await;
        let liaison = rig.as_actor("liaison", 3);
        let opened = crate::register_rows::committed(
            liaison
                .input(rig.request(WorkRegisterInput::open(plan.id.clone())))
                .await,
        );
        let id = opened.responsibility_id.clone();

        for (unreadable, saying) in [
            ("a later version", "from the future"),
            (
                "an index of this schema gone",
                "idx_workgraph_register_rulings_of",
            ),
        ] {
            match unreadable {
                "a later version" => stamp_register_version(&path, 2),
                _ => {
                    stamp_register_version(&path, 1);
                    assert_eq!(
                        stored(&rig, &id).await.map(|stored| stored.id),
                        Some(id.clone())
                    );
                    rusqlite::Connection::open(&path)
                        .unwrap()
                        .execute_batch("DROP INDEX idx_workgraph_register_rulings_of;")
                        .unwrap();
                }
            }
            let refused = |error: WorkGraphError| {
                assert!(
                    matches!(&error, WorkGraphError::Store(text)
                        if text.contains("workgraph-register") && text.contains(saying)),
                    "{unreadable}: {error:?}"
                );
            };
            let register = &rig.register;
            refused(
                register
                    .responsibility(REALM, &namespace(), &id)
                    .await
                    .unwrap_err(),
            );
            refused(
                register
                    .responsibility_for_work(REALM, &namespace(), &plan.id)
                    .await
                    .unwrap_err(),
            );
            refused(
                register
                    .delegated_under(REALM, &namespace(), &id)
                    .await
                    .unwrap_err(),
            );
            refused(
                register
                    .proposals_of(REALM, &namespace(), &id)
                    .await
                    .unwrap_err(),
            );
            refused(
                register
                    .rulings_of(REALM, &namespace(), &id)
                    .await
                    .unwrap_err(),
            );
            refused(
                register
                    .register_input(
                        REALM,
                        &namespace(),
                        actor("liaison", 3).party(),
                        &opened.identity.key,
                    )
                    .await
                    .unwrap_err(),
            );
            refused(
                register
                    .register_events(REALM, &namespace())
                    .await
                    .unwrap_err(),
            );
            // A step is refused before it reads anything, and a read
            // through the service is the store's failure, never "no such
            // responsibility".
            let next = step(
                &actor("liaison", 3),
                rig.key(),
                fresh(&plan.id, &actor("liaison", 3), opened.at),
                None,
            );
            refused(register.commit_step(next, None).await.unwrap_err());
            match liaison.readback(&id).await {
                Err(WorkRegisterError::Graph(error)) => refused(error),
                other => panic!("{unreadable}: expected the store's failure, got {other:?}"),
            }
            // The items are served as before.
            assert!(
                rig.graph
                    .get_item(REALM, &namespace(), &plan.id)
                    .await
                    .unwrap()
                    .is_some(),
                "{unreadable}"
            );
            rig.held_item(&member("worker"), "written beside it").await;
            assert_eq!(row_count(&path, "workgraph_register_responsibilities"), 1);
        }
    }
}
