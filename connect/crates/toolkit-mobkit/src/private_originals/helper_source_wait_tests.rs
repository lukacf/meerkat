//! A Find's helper source steps meeting another owner's short section on the
//! owner's originals collection, or an owner change of the shared
//! publication, at the source hold probe's other sites:
//! - `Retain`: the work step's first binding write just done, before its
//!   contributors' check and its publication;
//! - `Recover`: the Find's recovery of that bound source (`advance.recover_helper`),
//!   an exact replay that writes nothing, before the same check and
//!   publication;
//! - `Resolve`: a retention resolving the helper's issued lineage, the work
//!   step's and the recovery's own;
//! - `Observe`: the Find's live-replay helper observation
//!   (`advance.observe_helper`);
//! - `FencedAfter`: a fenced helper create or read just done, before its
//!   source check under the writer;
//! - `IntentsWriter`, `Intents` and `IntentsWritten`: a helper's grant
//!   issuance taking the source writer, then before and after its intent
//!   write;
//! - `FirstWrite`: a first binding write just before it begins its owner
//!   change, the hold lasting into the change, where the write tries the
//!   collection;
//! - `BindingCheck`: a first binding write's check, just before it resolves
//!   the issued controller lineages again;
//! - `PrepareBind`: a helper preparation's capture binder;
//! - `Submit`: a helper submission's source check.
//!
//! A held collection is waited out within Core's owner-change bound, and an
//! owner change met by the lineage resolution is a stale read, waited out
//! with the step's one churn; only the check, the read or the publication is
//! made again, never the binding write. An owner change met by the first
//! binding's check, which writes nothing, is waited out with the same churn
//! and the bind made again. Past the bounds the refusal is typed
//! `tool_unavailable`, never a denial. Another actor's owner change begun
//! while a bind waits is not held up by it.
use super::publication_source_wait::{
    Found, finds_with_hold_and_pause_at, finds_with_hold_at, reply,
};

use crate::source_hold_probe::{Hold, Site};
use meerkat_core::authorization::OWNER_CHANGE_WAIT_BOUND;
use std::time::Duration;

const HOLD: Duration = Duration::from_millis(150);

/// The Find admitted its helper once the hold was waited out: one source row,
/// its controller grant issued once and its source retained once.
fn assert_admitted_after(found: &Found, hold: Duration) {
    assert!(found.turn_completed, "the original's turn completed");
    assert_eq!(found.feedback.len(), 1, "{:?}", found.feedback);
    let first = &found.feedback[0];
    assert!(
        !first.is_error,
        "the hold is waited out, not refused: {}",
        reply(first)
    );
    assert_eq!(
        reply(first)["worker"]["state"],
        "input_admitted",
        "{}",
        reply(first)
    );
    assert_eq!(found.helpers, 1, "the helper was retained once");
    assert_eq!(
        found.issued.len(),
        1,
        "the controller grant was issued once"
    );
    assert_eq!(found.rows.len(), 1, "one canonical source row");
    assert!(
        found.answered_after >= hold - Duration::from_millis(50),
        "the step waited for the hold: {:?}",
        found.answered_after
    );
}

fn collection_held() -> Hold {
    Hold {
        owner_change: false,
        duration: HOLD,
    }
}

fn change_held() -> Hold {
    Hold {
        owner_change: true,
        duration: HOLD,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retain_after_its_binding_write_waits_out_a_held_source_collection() {
    let found = finds_with_hold_at(Site::Retain, 1, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recover_replay_waits_out_a_held_source_collection() {
    let found = finds_with_hold_at(Site::Recover, 1, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retain_lineage_resolution_waits_out_an_owner_change() {
    let found = finds_with_hold_at(Site::Resolve, 1, change_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recover_lineage_resolution_waits_out_an_owner_change() {
    let found = finds_with_hold_at(Site::Resolve, 2, change_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn helper_observation_waits_out_a_held_source_collection() {
    let found = finds_with_hold_at(Site::Observe, 1, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

// Another actor's owner change on the owner's publication, begun 30 ms into a
// bind's wait for the held collection: it needs only the publication writer,
// never the source writer the bind keeps, so it begins at once, and the bind
// still waits the hold out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owner_change_begun_while_a_bind_waits_is_not_held_up() {
    let found = finds_with_hold_at(Site::Retain, 1, collection_held(), 0, true).await;
    assert_admitted_after(&found, HOLD);
    let waited = found
        .concurrent_change
        .expect("the other actor's owner change began");
    assert!(
        waited < Duration::from_millis(50),
        "the other actor's owner change began at once: {waited:?}"
    );
}

/// The Find refused typed once the one budget of the step the hold met ran
/// out, before the hold ended: tool_unavailable, nothing retained.
///
/// A step arms its budget at its start, and the hold begins only once the
/// step reaches the control's site; how long it takes to get there is the
/// host's, not a constant. So the lower limit is not measured from the hold:
/// it is measured from the last hit of `before`, a probe site the work step
/// passes before that budget is armed ([`Found::answered_after_last`]). The
/// refusal comes no sooner than the whole bound after it, with no allowance.
fn assert_refused_once_its_budget_ran_out(found: &Found, hold: Duration, before: Site) -> Duration {
    assert!(found.turn_completed, "the original's turn completed");
    assert_eq!(found.feedback.len(), 1, "{:?}", found.feedback);
    let first = &found.feedback[0];
    assert!(first.is_error, "{}", reply(first));
    assert_eq!(
        reply(first)["error"],
        "tool_unavailable",
        "{}",
        reply(first)
    );
    assert_eq!(found.helpers, 0, "nothing was retained");
    let since_before = found
        .answered_after_last(before)
        .unwrap_or_else(|| panic!("the work step reached {before:?} before the hold"));
    assert!(
        since_before >= OWNER_CHANGE_WAIT_BOUND,
        "refused once the step's bound ran out, no sooner than the whole bound after \
         {before:?}: {since_before:?} ({:?} after the hold began)",
        found.answered_after
    );
    assert!(
        found.answered_after < hold,
        "refused before the hold ended: {:?}",
        found.answered_after
    );
    since_before
}

/// [`assert_refused_once_its_budget_ran_out`] for a hold inside a
/// retention's bind (just before its first binding write, or just after
/// it): the bind's budget is armed at the bind's start, after the
/// retention's lineage resolution, so the lower limit is measured from that
/// resolution (`Site::Resolve`).
fn assert_retain_refused_once_its_budget_ran_out(found: &Found, hold: Duration) -> Duration {
    assert_refused_once_its_budget_ran_out(found, hold, Site::Resolve)
}

// The negative control: the collection held after the binding write past
// Core's owner-change bound, with no owner change. The bind's one budget
// (from its start) runs out before the hold ends; the Find answers
// tool_unavailable then, and nothing is retained or admitted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retain_held_past_the_bound_is_refused_typed() {
    let hold = OWNER_CHANGE_WAIT_BOUND + Duration::from_millis(500);
    let found = finds_with_hold_at(
        Site::Retain,
        1,
        Hold {
            owner_change: false,
            duration: hold,
        },
        0,
        false,
    )
    .await;
    assert_retain_refused_once_its_budget_ran_out(&found, hold);
}

// The same control with the bind slow to reach its write: the bind's thread
// pauses 300 ms at the first binding check, which comes after the budget is
// armed and before the binding write. The hold then begins at least 300 ms
// into the budget, and the refusal comes that much sooner after it: about
// 1.7 s. Measured from the lineage resolution it is still the whole bound.
//
// RED with the lower limit measured from the hold and a fixed allowance
// (`answered_after >= OWNER_CHANGE_WAIT_BOUND - 100 ms`), the form a loaded
// host failed once with no pause seeded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retain_held_past_the_bound_is_refused_typed_when_the_bind_is_slow_to_its_write() {
    const PAUSE: Duration = Duration::from_millis(300);
    let hold = OWNER_CHANGE_WAIT_BOUND + Duration::from_millis(500);
    let found = finds_with_hold_and_pause_at(
        Site::Retain,
        1,
        Hold {
            owner_change: false,
            duration: hold,
        },
        0,
        false,
        Some((Site::BindingCheck, PAUSE)),
    )
    .await;
    let since_resolve = assert_retain_refused_once_its_budget_ran_out(&found, hold);
    assert!(
        since_resolve.saturating_sub(found.answered_after) >= PAUSE,
        "the bind reached its write no sooner than its pause after the lineage resolution: \
         answered {since_resolve:?} after the resolution, {:?} after the hold began",
        found.answered_after
    );
}

// An owner change held at the lineage resolution past the stale-read churn's
// bound: the retention stays typed, tool_unavailable, and never answers
// access_denied for a change it could not see the end of. The hold ends one
// second after that bound, within the original's next model request's own
// wait for the change, so the turn completes; a refusal at once (the old
// denial) leaves the change to outlast that wait, so the turn's completion
// is not part of this row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retain_lineage_resolution_past_the_bounds_is_unavailable_never_denied() {
    let hold = OWNER_CHANGE_WAIT_BOUND + Duration::from_secs(1);
    let found = finds_with_hold_at(
        Site::Resolve,
        1,
        Hold {
            owner_change: true,
            duration: hold,
        },
        0,
        false,
    )
    .await;
    assert_eq!(found.feedback.len(), 1, "{:?}", found.feedback);
    let first = &found.feedback[0];
    assert!(first.is_error, "{}", reply(first));
    assert_eq!(
        reply(first)["error"],
        "tool_unavailable",
        "a change is never a denial: {}",
        reply(first)
    );
    assert_eq!(found.helpers, 0, "nothing was retained");
}

// An owner change of the shared publication in progress at the work step's
// first binding check, as another original's first binding holds one (the
// change holds the collection too): the check's lineage resolution cannot
// say now, which is contention, not a denial. Nothing is written yet, so the
// retention waits the change out with the step's one churn and binds again:
// the Find admits its helper, its grant issued once.
//
// RED before the fix: the check answers a denial (`access_denied`) at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_binding_check_waits_out_an_owner_change() {
    let found = finds_with_hold_at(Site::BindingCheck, 1, change_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

// The same owner change held past Core's owner-change bound: the retention
// stays typed, tool_unavailable, never access_denied, and nothing is retained.
//
// RED before the fix: `access_denied`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_binding_check_past_the_bounds_is_unavailable_never_denied() {
    let hold = OWNER_CHANGE_WAIT_BOUND + Duration::from_secs(1);
    let found = finds_with_hold_at(
        Site::BindingCheck,
        1,
        Hold {
            owner_change: true,
            duration: hold,
        },
        0,
        false,
    )
    .await;
    assert_eq!(found.feedback.len(), 1, "{:?}", found.feedback);
    let first = &found.feedback[0];
    assert!(first.is_error, "{}", reply(first));
    assert_eq!(
        reply(first)["error"],
        "tool_unavailable",
        "a change is never a denial: {}",
        reply(first)
    );
    assert_eq!(found.helpers, 0, "nothing was retained");
}

fn held_past_the_bound() -> Hold {
    Hold {
        owner_change: false,
        duration: OWNER_CHANGE_WAIT_BOUND + Duration::from_millis(500),
    }
}

// The work step's fenced create of the helper's work item just done: its
// check of the helper's sources under the source writer meets the held
// collection and waits it out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admitted_helper_after_its_fenced_create_waits_out_a_held_source_collection() {
    let found = finds_with_hold_at(Site::FencedAfter, 1, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

// The Find's live-replay observation, its fenced read just done: the same
// source check waits the hold out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn observed_helper_after_its_fenced_read_waits_out_a_held_source_collection() {
    let found = finds_with_hold_at(Site::FencedAfter, 2, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

// The helper's grant issuance meets the source writer held by another
// writer before its intent write: it waits for the writer within the
// issuance's deadline.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issuance_waits_out_a_held_source_writer_before_its_intent_write() {
    let found = finds_with_hold_at(Site::IntentsWriter, 1, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

// With the writer taken, the issuance's source check before its intent
// write meets the held collection and waits it out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issuance_waits_out_a_held_source_collection_before_its_intent_write() {
    let found = finds_with_hold_at(Site::Intents, 1, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

// After the intent write, the issuance's source check meets the held
// collection and waits it out; the intent is never written again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issuance_waits_out_a_held_source_collection_after_its_intent_write() {
    let found = finds_with_hold_at(Site::IntentsWritten, 1, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

// The first binding write tries the collection inside its owner change and
// finds it held: the change ends with nothing changed, the collection is
// waited for outside it, and the change begins again, before the CAS.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_binding_write_waits_out_a_held_source_collection_outside_its_change() {
    let found = finds_with_hold_at(Site::FirstWrite, 1, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

// The work step's helper preparation: its capture binder meets the held
// collection inside Core's governed bind. It refuses with nothing captured;
// the preparation waits for the collection outside the bind and binds again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn helper_preparation_binds_again_after_a_held_source_collection() {
    let found = finds_with_hold_at(Site::PrepareBind, 1, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

// The same at the Find's own helper preparation after the work step
// (`advance.prepare_helper`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn find_helper_preparation_binds_again_after_a_held_source_collection() {
    let found = finds_with_hold_at(Site::PrepareBind, 2, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

// The helper's submission (`advance.submit_helper`): its source check meets
// the held collection and waits it out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn submission_waits_out_a_held_source_collection() {
    let found = finds_with_hold_at(Site::Submit, 1, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
}

// The helper preparation's capture binder meets the held collection
// inside Core's governed bind and answers "not now" with nothing captured;
// Meta waits outside the identity's lock and binds the same binder again.
// RED on the base: the binder refuses and the preparation binds again
// itself, in a send of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn helper_preparation_held_at_its_capture_answers_not_now_once() {
    let found = finds_with_hold_at(Site::PrepareBind, 1, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
    assert_eq!(
        found.not_now,
        vec![(Site::HelperNotNow, "prepare".to_owned())],
        "the capture answered not now once"
    );
}

// The helper submission's binder meets the held collection at its
// source check, before any write of the send, and answers "not now"; Meta
// waits outside the identity's lock and binds again; admitted once.
// RED on the base: the check refuses inside the bind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn helper_submission_held_at_its_source_check_answers_not_now_once() {
    let found = finds_with_hold_at(Site::SubmitBind, 1, collection_held(), 0, false).await;
    assert_admitted_after(&found, HOLD);
    assert_eq!(
        found.not_now,
        vec![(Site::HelperNotNow, "submit".to_owned())],
        "the source check answered not now once"
    );
}

// Negative controls, held past Core's owner-change bound: each step answers
// tool_unavailable once its one deadline ran out, before the hold ended, and
// nothing is retained.
//
// The grant issuance's writer: the issuance arms its deadline at its start
// and waits for the source writer until then. The work step prepares its
// helper before it issues, so the lower limit is measured from that
// preparation's bind (`Site::PrepareBind`), which comes before the
// issuance's deadline is armed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issuance_writer_held_past_the_bound_is_refused_typed() {
    let hold = held_past_the_bound();
    let found = finds_with_hold_at(Site::IntentsWriter, 1, hold, 0, false).await;
    assert_refused_once_its_budget_ran_out(&found, hold.duration, Site::PrepareBind);
    assert!(found.issued.is_empty(), "nothing was issued");
}

// The same control with the issuance slow to reach its writer: the
// issuance's thread pauses 700 ms at this site, after the deadline is armed
// and before the hold begins. The hold then begins at least 700 ms into the
// budget, and the refusal comes that much sooner after it: about 1.3 s.
// Measured from the preparation's bind it is still the whole bound.
//
// RED with the lower limit measured from the hold and a fixed allowance
// (`answered_after >= OWNER_CHANGE_WAIT_BOUND - 500 ms`), the form this row
// had.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issuance_writer_held_past_the_bound_is_refused_typed_when_the_issuance_is_slow_to_it() {
    const PAUSE: Duration = Duration::from_millis(700);
    let hold = held_past_the_bound();
    let found = finds_with_hold_and_pause_at(
        Site::IntentsWriter,
        1,
        hold,
        0,
        false,
        Some((Site::IntentsWriter, PAUSE)),
    )
    .await;
    let since_prepare =
        assert_refused_once_its_budget_ran_out(&found, hold.duration, Site::PrepareBind);
    assert!(
        since_prepare.saturating_sub(found.answered_after) >= PAUSE,
        "the issuance reached its writer no sooner than its pause after the preparation's \
         bind: answered {since_prepare:?} after that bind, {:?} after the hold began",
        found.answered_after
    );
    assert!(found.issued.is_empty(), "nothing was issued");
}

// The collection held from just before the first binding write past Core's
// owner-change bound, with no owner change: the write tries the collection
// inside its owner change, waits for it outside the change within the bind's
// one budget, and is refused when that budget ran out. The budget is armed
// before the bind reaches this site, so the lower limit is measured as the
// retain rows measure it: from the retention's lineage resolution.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_binding_write_held_past_the_bound_is_refused_typed() {
    let hold = held_past_the_bound();
    let found = finds_with_hold_at(Site::FirstWrite, 1, hold, 0, false).await;
    assert_retain_refused_once_its_budget_ran_out(&found, hold.duration);
}

// The same control with the bind slow to reach its write: the bind's thread
// pauses 700 ms at the first binding check, which comes after the budget is
// armed and just before this site. The hold then begins at least 700 ms into
// the budget, and the refusal comes that much sooner after it: about 1.3 s.
// Measured from the lineage resolution it is still the whole bound.
//
// RED with the lower limit measured from the hold and a fixed allowance
// (`answered_after >= OWNER_CHANGE_WAIT_BOUND - 500 ms`), the form this row
// had.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_binding_write_held_past_the_bound_is_refused_typed_when_the_bind_is_slow_to_it() {
    const PAUSE: Duration = Duration::from_millis(700);
    let hold = held_past_the_bound();
    let found = finds_with_hold_and_pause_at(
        Site::FirstWrite,
        1,
        hold,
        0,
        false,
        Some((Site::BindingCheck, PAUSE)),
    )
    .await;
    let since_resolve = assert_retain_refused_once_its_budget_ran_out(&found, hold.duration);
    assert!(
        since_resolve.saturating_sub(found.answered_after) >= PAUSE,
        "the bind reached its write no sooner than its pause after the lineage resolution: \
         answered {since_resolve:?} after the resolution, {:?} after the hold began",
        found.answered_after
    );
}

// The helper preparation's capture binder: the preparation arms its one
// deadline at its start, and a binder that answers "not now" is waited for
// as long as is left of that deadline when its first bind answered. The work
// step's fenced admission comes before its helper preparation, so the lower
// limit is measured from that admission (`Site::FencedAfter`), which comes
// before the preparation's deadline is armed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn helper_preparation_held_past_the_bound_is_refused_typed() {
    let hold = held_past_the_bound();
    let found = finds_with_hold_at(Site::PrepareBind, 1, hold, 0, false).await;
    assert_refused_once_its_budget_ran_out(&found, hold.duration, Site::FencedAfter);
    assert!(found.issued.is_empty(), "nothing was issued");
}

// The same control with the preparation's bind slow to reach its capture:
// the bind's thread pauses 1 s at this site, after the preparation's deadline
// is armed and before the hold begins, and the collection is then held for
// 1.5 s only. The hold ends no sooner than half a second after the
// preparation's deadline (a 1 s pause and a 1.5 s hold against the 2 s
// bound), so the preparation is refused: what is left of its deadline is
// read when the bind answered "not now", at most about 1 s, not when its
// send began.
//
// RED with the budget read at the send's start (about 2 s, before the pause):
// the wait then outlasts the hold, the bind binds again and captures, and
// the Find is admitted after the hold ended, past the preparation's
// deadline. That red is by outcome and has one limit: it holds while less
// than about half a second passes between the preparation's arming and the
// send's read of the budget. On a host slower than that the old read's wait
// ends before the hold does, and the old form refuses too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn helper_preparation_slow_to_its_capture_is_refused_at_its_deadline() {
    const PAUSE: Duration = Duration::from_secs(1);
    let hold = Hold {
        owner_change: false,
        duration: Duration::from_millis(1500),
    };
    let found = finds_with_hold_and_pause_at(
        Site::PrepareBind,
        1,
        hold,
        0,
        false,
        Some((Site::PrepareBind, PAUSE)),
    )
    .await;
    let since_fenced =
        assert_refused_once_its_budget_ran_out(&found, hold.duration, Site::FencedAfter);
    assert!(
        since_fenced.saturating_sub(found.answered_after) >= PAUSE,
        "the bind reached its capture no sooner than its pause after the fenced admission: \
         answered {since_fenced:?} after that admission, {:?} after the hold began",
        found.answered_after
    );
    assert!(found.issued.is_empty(), "nothing was issued");
}

// A control of the shipped first-attempt window, not a fix: the helper
// binder writes the helper's first custody attempt and is refused before its
// enrollment. Another writer holds the source writer from the submission's
// source check (`Submit`) past the helper's source deadline, so the attempt's
// write waits, lands, and the binder's deadline check after it refuses.
// Nothing is admitted: the Find answers native_outcome_unavailable, the
// helper's native session holds no input, no custody is enrolled and no
// settlement is retained. The written attempt stays pending with no
// observation spent. Nothing in this process visits it again (the cold census
// skips a live first binding); a send of the same input runs every check
// again before it could adopt it, and after a restart the cold census
// withdraws it without submitting anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn helper_first_attempt_refused_after_its_write_admits_nothing() {
    use super::{Fixture, Report, acquisition_denial};
    use crate::original_ingress::custody_attempt::{CustodyAttempt, CustodyDecision};
    use futures::FutureExt;
    use meerkat_runtime::SessionServiceRuntimeExt;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use toolkit_store::ToolkitStore;

    const SETUP_TIMEOUT_MS: u64 = 5_000;
    let script = acquisition_denial::Script::for_expiring_setup(SETUP_TIMEOUT_MS);
    let report = Report::new(script.tools().result_tool());
    let (fixture, _runtime_store) =
        Fixture::for_configured_helper_report(script.clone(), report.clone()).await;
    super::start_custody_recovery(&fixture);
    let owner = fixture.source.owner.clone();
    let submissions = Arc::new(AtomicUsize::new(0));
    let seen = submissions.clone();
    crate::source_hold_probe::install(Arc::new(move |at, _key| {
        if at == Site::Submit && seen.fetch_add(1, Ordering::SeqCst) == 0 {
            crate::source_hold_probe::retain(
                owner.hold_writer_for_test(Duration::from_millis(SETUP_TIMEOUT_MS + 1_000)),
            );
        }
        None
    }));
    let checked = std::panic::AssertUnwindSafe(tokio::time::timeout(
        Duration::from_secs(30),
        Box::pin(async {
            let first = fixture.submit().await;
            // The Find answers once its helper's bind was refused.
            while script.observations().0.is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let finished = fixture.finish(&first).await;
            assert!(
                finished.is_ok(),
                "the original's turn completed: {finished:?}"
            );
            assert_eq!(
                submissions.load(Ordering::SeqCst),
                1,
                "one helper submission"
            );
            let (feedback, _, _) = script.observations();
            assert_eq!(feedback.len(), 1, "{feedback:?}");
            let answer = reply(&feedback[0]);
            assert_eq!(
                answer["worker"]["state"], "native_outcome_unavailable",
                "the helper did not start: {answer}"
            );
            let helpers = fixture.source.helper_sources.lock().unwrap().clone();
            assert_eq!(helpers.len(), 1, "the helper's source was retained once");
            let held = &helpers[0];
            assert!(
                held.first_custody.lock().unwrap().is_none(),
                "no custody was enrolled"
            );
            assert!(
                held.handoffs_for_test().is_empty(),
                "no settlement was retained"
            );
            let row = fixture
                .store
                .get(&held.source_record().key)
                .await
                .unwrap()
                .unwrap();
            let attempt: CustodyAttempt =
                serde_json::from_value(row.data.body["custody_attempt"].clone())
                    .expect("the binder wrote the helper's first attempt");
            assert!(
                attempt.decision() == CustodyDecision::Pending,
                "the attempt stays pending"
            );
            assert!(
                !attempt.observation_entered(),
                "no observation was spent on it"
            );
            assert!(
                fixture
                    .machine
                    .input_state(attempt.session(), attempt.input_id())
                    .await
                    .unwrap()
                    .is_none(),
                "native never received the helper's input"
            );
        }),
    ))
    .catch_unwind()
    .await;
    fixture.source.stop_custody_recovery();
    crate::source_hold_probe::clear();
    report.release();
    report.leaf.context.lock().unwrap().take();
    let cleanup = fixture.shutdown().await;
    let recovery = fixture.source.join_custody_recovery().await;
    assert!(cleanup.is_ok(), "{cleanup:?}");
    assert!(
        recovery.is_ok(),
        "the custody recovery joined: {recovery:?}"
    );
    match checked {
        Ok(Ok(())) => (),
        Ok(Err(_)) => panic!("the Find did not settle before the fixture deadline"),
        Err(payload) => std::panic::resume_unwind(payload),
    }
}
