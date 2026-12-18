//! Lifecycle side effects as projections over Core's member lifecycle
//! journal.
//!
//! Core journals each lifecycle step of an identity's member, with the facts
//! MobMachine decided in it: a seat, with its session and, when a rotation
//! made it, that rotation; a rotation's terminal step, whose retirement and
//! seat name each other; a retirement, with its session and why it ended; a
//! fresh life of an identity no member held, which names the incarnation it
//! follows; a host's legacy respawn, two steps whose seat names the
//! incarnation the first retired. Some of these steps owe side effects that
//! Meta runs:
//!
//! | Journal fact | Side effects |
//! |---|---|
//! | the seat of an identity's member, while Core still holds that incarnation | the identity's entry of the bootstrap status raised to active (below), then the customizer's `after_create`, with the session the seat names |
//! | a retirement the roster's unlisting asked for, or Core's seal unlisted, or one an archive or a removal of an identity whose record is its row in the mob's identity store ended | the harvest of the compactions the retired session holds, the distillation of the retired session, the exit interview (`retire`), the retirement hook (`unlisted`) |
//! | a reset's rotation onto a fresh session (online, or a first-boot `Fresh` row's) | the harvest of the compactions the retired session holds and the distillation of the retired session, both behind its reset boundary, the retirement hook (`reset`) |
//! | a delete's rotation onto a fresh session | the harvest of the compactions the retired session holds, then the drop of its semantic-memory scope, the exit interview (`delete`), the retirement hook (`delete`) |
//! | a role move's rotation onto a fresh session, or one no Meta verb asked for (a host's legacy respawn included) that seated another role | the harvest of the compactions the retired session holds, the distillation of the retired session as a retirement's (no reset boundary), the retirement hook (`role_move`) |
//! | a rotation onto a fresh session under the same role no Meta verb asked for (a host's own, or its legacy respawn whose retirement no Meta verb's record answered) | the harvest of the compactions the retired session holds, the distillation of the retired session as a retirement's, the retirement hook (`rotated`) |
//! | the fresh life a reset or a delete seats after an incarnation Core had already retired | that verb's memory side effects of the session the retired incarnation left (the harvest of its compactions included), and no retirement hook |
//! | any other retirement: a reload's, a respawn on the same session, Core's own | none |
//!
//! A release (`retire`, a scoped retire, a reprofile) is no journaled step:
//! its retirement hook stays the verb's own, called before the verb answers.
//! A seat whose incarnation has ended by the time the projection reaches it
//! is told nothing: its retirement's side effects stand for it.
//!
//! # The bootstrap status
//!
//! A roster pass settles an identity Core holds no member of (it awaits its
//! host's preparation, its held creation or its seat) as broken, and the
//! seat Core makes later, in a step of its own, tells that pass's snapshot
//! nothing. So a seat the projection finds current also raises the
//! identity's entry of the bootstrap status to active
//! (`IdentityRuntime::raise_bootstrap_entry_at_core_seat`), when all of this
//! holds. Core journaled the seat after the reads of the pass that published
//! the snapshot, in the journal whose head that pass read: an earlier seat
//! told that pass nothing new, and must not undo what the pass settled for a
//! wake it met refused; while a pass is pending, or failed before it
//! published, no seat raises. Core's entry of the
//! identity, read at the side effect, can be read and does not read broken
//! (Core holds the member Broken, or refused the identity's declaration for
//! good); an entry that shows no member yet is Core's published state
//! trailing the journal's seat, and raises. And the entry does not read
//! warming, which an explicit materialization still running owns. A seat on
//! a host that composes no customizer raises too, and so does the seat of a
//! member with no session of its own: such a seat is read only while the
//! identity's entry does not read active.
//!
//! # At least once, and bounded
//!
//! The projection reads the journal page by page from a cursor kept in
//! Meta's metadata store ([`crate::runtime::LifecycleProjectionCursor`]) and
//! advances the cursor only once the side effects of the facts it covers
//! were attempted. A process stopped in between, by a kill or a crash,
//! attempts them again at its next start, so no side effect a step owes is
//! lost; the cursor lives in whichever metadata store the runtime was
//! given, so with a store that keeps nothing across a restart (an in-memory
//! one) that holds within the process only. Each side effect tolerates the
//! repeat: the exit interview is keyed by the time its step was asked, so a
//! repeat queues nothing more in a store that keys it so; a repeated
//! distillation reads the session again; the retirement hook and
//! `after_create` may hear of the same incarnation again after a restart,
//! and a host keys what it does by the incarnation (`agent_runtime_id`,
//! generation) or the session. Within one process a page that failed part
//! way runs again without repeating the side effects that ran.
//!
//! Each side effect is bounded: an attempt of the retirement hook or of
//! `after_create` that has not answered within its deadline, or an exit
//! interview write that failed or did not land within it, is attempted
//! again, at most [`EFFECT_ATTEMPTS`] times in all; a distillation is
//! attempted once, within the distiller's own pre-rotation bound. The
//! harvest of the compactions a retired session holds is attempted once
//! with the batch the step's settle answered, then, when that failed or no
//! batch came back, through a read of the session's memory, at most
//! [`EFFECT_ATTEMPTS`] times, each within that bound. A harvest or a
//! distillation the realm's agent memory background budget does not admit
//! was not attempted: each waits for the budget, asking again each time it
//! may admit a run, at most [`EFFECT_BUDGET_WAIT`] in all, and one the
//! budget still did not admit by then ends unrun, recorded with the cause
//! [`LifecycleEffectFailureCause::BudgetBusy`]. While it waits, the
//! side effects after it on its lane wait too, every identity's. A shutdown
//! ends such a wait at once: nothing is recorded for the side effect, and
//! over a durable metadata store its page runs again at the next start. An
//! answer the host gives (an error of the hook or of `after_create`) is
//! final. A side effect that failed is recorded durably
//! ([`crate::runtime::LifecycleEffectFailure`]) and reported on the error
//! hook (`retired_member_release_failed` for the retirement hook,
//! `lifecycle_effect_failed` for the others), and the projection moves on:
//! one side effect that never answers, or a write that always fails, delays
//! the side effects after it by at most its bound. A compaction harvest's
//! record has its own key, apart from the distillation's, and goes once
//! the fallback harvested the discards.
//!
//! # What the journal says, and what it does not
//!
//! What each step was is read from Core's facts, never from where they sit
//! in the journal: which rotation a retirement ended in and the seat the
//! same step made (and under which role), the session of each incarnation,
//! why Core's seal unlisted an identity, and which incarnation a fresh life
//! or a legacy respawn's seat follows. The one fact read against journal
//! position is which Meta verb asked for a step, through the head of Core's
//! journal its record keeps (below). Which retirement owes what is decided
//! in one place ([`retirement_owes`]), the facts first; a legacy respawn's
//! seat, whose retirement was a step of its own, owes what such a rotation
//! owes, with the session and role of the incarnation it follows, which the
//! seat's fact does not carry, read by that exact generation from Core's
//! member history, else from the retirement Core journaled for it. A Meta
//! verb's record that answered that retirement (the roster's unlisting the
//! respawn raced) decided what it owes, so the seat then owes nothing more;
//! the projection knows that from the retirement's page, in its own process.
//! After a restart between the two pages the seat owes the rotation's side
//! effects as well, which the at-least-once delivery above allows. Whether a
//! seat's incarnation is still Core's is read from its own page first, then
//! from Core's standing of the identity's member
//! (`SessionBridge::member_standing`); that standing is the state Core's
//! actor last published, which can trail the journal by the step it is
//! committing, so a seat whose end its page holds is not told whatever the
//! standing shows, and a seat the standing does not show yet is read against
//! the journal after its page: one whose end Core journaled is no longer
//! Core's.
//!
//! Core's journal does not say which Meta verb asked for a step: a reset and
//! a delete are the same rotation to Core, and the roster's unlisting the
//! same retirement as any other. Each Meta verb records that
//! ([`crate::runtime::LifecycleEffectIntent`]) before it asks Core for the
//! step, keyed by the incarnation the step ends, for an incarnation the
//! identity spawned only; a reset or a delete of an identity whose last
//! incarnation Core had already retired keys it by that incarnation, and the
//! projection reads it at the fresh life's seat, which names it. That record
//! has a key of its own, apart from the record of the step that ended the
//! incarnation, so consuming one never removes the other. A rotation
//! records the head of Core's journal it read before it asked Core: when it
//! fails, the fact it writes first (its retirement's start, or its seat),
//! past that head, says the rotation reached Core, and its absence says
//! nothing of it did, so it takes its record back and puts back the one it
//! replaced (a later verb's record replaces an earlier one's). A rotation's
//! record that replaces an earlier rotation's record keeps the earlier head
//! ([`kept_head`]), since Core may carry out the earlier rotation's started
//! retirement for the later call without journaling a new start; the step
//! still reads its own reach from the head it read itself. A head that does
//! not read refuses the step before Core is asked. A reset or a delete reads
//! Core's binding of the identity again right after that head, and is
//! refused, retryable, with nothing recorded, when the incarnation changed
//! since the verb first read it (another lifecycle operation of the member
//! ended in between): the incarnation its record names is the one Core held
//! at its head. A declaration reads the head before Core is asked. The
//! projection reads a rotation's record by the same fact ([`step_reached`]):
//! the record answers a retirement of its incarnation, or the fresh life's
//! seat after it, only when Core journaled that fact after the record's head
//! and up to that retirement or seat. That is a rule of journal position,
//! which cannot tell whose fact it is. Another operation's end of the
//! incarnation that started at or before the record's head (a host's own
//! rotation, read while a rotation Core refused still holds its record, or
//! after a restart left that record behind) owes what Core's facts say, and
//! the record is consumed with it and owes nothing. Another operation's
//! start, or fresh life's seat, journaled after the record's head (a host's
//! rotation that starts while the verb asks Core) is read as the verb's,
//! until Core journals which request a rotation carried out. Once the
//! cursor past the fact that consumed a record is recorded, the record goes.
//! A roster pass that lists an identity again takes back an unlisting whose
//! retirement Core's standing shows never started, and hands a batch the
//! unlisting settled back to the session. Whether a member is the
//! identity's is read from the marker or the label its binding carries, in
//! one place ([`PageMembers`]), until membership is read from Core's
//! identity entry fact.
//!
//! What a step knows that no durable record keeps (the exact registration
//! the retiring incarnation held, read before Core was asked; the build
//! draft an `after_create` reports; the batch a step's settle answered for
//! the session it ends) is kept in this process, and the
//! projection takes it under the identity's lifecycle lock, which the step
//! holds until it answers. It waits for the lock at most a side effect's
//! deadline: a step that holds it longer (a build stuck in the customizer)
//! holds back no side effect, and the retirement hook then names no
//! registration. After a restart the retirement hook names no registration,
//! `after_create` reports a context derived from the identity's roster
//! spec (or from Core's binding), with no system prompt, and the
//! retirement's harvest reads a settled batch from the old session's
//! memory, where the settle published it.
//!
//! # A predecessor's backlog
//!
//! The side effects of the events a stopped process left behind its cursor
//! when this one starts run in the background, in a lane of their own, and
//! their count stands in the projection's status until they ran: an
//! identity bootstrap never waits for them. One identity's side effects
//! keep journal order across the two lanes: the live lane holds a page with
//! side effects of an identity the backlog still owes some, after running
//! the other identities' of the page, and the live task runs the page again
//! once the backlog lane ran past that identity; the steps journaled after
//! it follow it there, in the background too.
//!
//! # Scale
//!
//! The projection reads one page at a time, at most [`PAGE_LIMIT`] journal
//! events, with one read of Core's member history per page that holds a
//! seat or a rotation no Meta verb asked for (Core answers a read of one
//! identity's binding from the same fold, so a page reads the fold once),
//! one read of Core's published standing per seat it may tell, and runs the
//! side effects of different identities at most [`EFFECT_CONCURRENCY`] at
//! once in each lane (one identity's in journal order). A seat whose end
//! its page holds reads no standing; a seat Core's standing does not show
//! yet reads the journal after its page on to the head, once per page for
//! all such seats. A retirement onto a fresh session, or a fresh life's
//! seat, that a rotation's record names reads the journal from the record's
//! head up to it. A start that owes a predecessor's backlog reads
//! the backlog's pages once more, for which identities it owes. It wakes no
//! member: an idle journal costs one empty page read per sweep.
//!
//! # Start and stop
//!
//! The identity context that serves the runtime binds the projection
//! ([`IdentityRuntime::bind_lifecycle_projection`]); a runtime that no
//! context serves is bound by the public view an embedder hands the RPC
//! handler, or by its restore, and records nothing for steps while no one
//! binds it. It starts at the end of the context's first roster pass, or at
//! the first step a Meta verb asks Core for after the binding. Each such
//! step kicks it, and a sweep every [`SWEEP_INTERVAL`] reads the steps
//! nothing kicked (Core's own, a host's). The cursor is read, or started at
//! the journal's head when there is none, before the first step Meta asks
//! Core for in this process, so every step Meta asks for is projected; a
//! declaration is refused, retryable, while no cursor is stored and none
//! can be started. With one stored, a step goes ahead whatever else failed: what
//! it journals lies past that cursor, and the live task prepares the
//! projection again at each sweep until a preparation gets through. A
//! unified runtime's identity bootstrap waits for the projection to reach
//! the journal's head before it answers, so the side effects of the
//! bootstrap's own steps run before it answers. A shutdown lets it reach the
//! head within its share of the runtime's event drain window, then stops it;
//! what it did not reach runs at the next start. Preparations, and runs of
//! either lane, that keep failing read stalled in the status.
//!
//! Nothing is projected on a candidate launch, whose verbs change no stored
//! member, or for a runtime without a session bridge. A session bridge that
//! cannot read what the projection reads (Core's member lifecycle journal,
//! Core's member history, or Core's standing of an identity's member) turns
//! it off: that is reported once on the error hook
//! (`lifecycle_projection_off`), and the runtime's status and health read it
//! off.

mod attempt_machine;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use futures::stream::{self, StreamExt};
use meerkat_core::types::SessionId;
use tokio::sync::{Mutex, Notify, watch};
use tokio::task::JoinHandle;

use super::super::bridge::{
    BridgeError, MemberLifecycleFact, MemberLifecycleFactRecord, MemberLifecycleJournalPage,
    MemberStanding, SessionBridge, UnlistedIdentityAnswer,
};
use super::super::contracts::AgentCustomizer;
use super::super::types::{
    AgentIdentity, AgentRuntimeId, DurableAgentSpec, LifecycleProjectionState,
    LifecycleProjectionStatus, RetiredIdentityCause, RetiredIdentityMember,
};
use super::records::unix_ms_now;
use super::{IdentityRuntime, IdentityRuntimeError, binding_spawned_for_identity};
use crate::identity_first::agent_memory::DistillerRunError;
use crate::memory::distiller::{DiscardEntry, DistillCause};
use crate::memory::{BudgetDenied, BudgetPermit};
use crate::mob_handle_runtime::SessionCreatedContext;
use crate::runtime::{
    LifecycleEffectFailure, LifecycleEffectFailureCause, LifecycleEffectIntent,
    LifecycleEffectKind, LifecycleEffectVerb, LifecycleIntentKey, LifecycleProjectionBacklog,
    LifecycleProjectionCursor,
};
use crate::unified_runtime::types::ErrorEvent;

/// The most journal events one page reads: Core's own bound.
const PAGE_LIMIT: usize = meerkat_mob::IDENTITY_ENTRY_PAGE_MAX;

/// How many identities' side effects of one page run at once.
const EFFECT_CONCURRENCY: usize = 16;

/// How often the projection reads the journal when nothing kicked it.
const SWEEP_INTERVAL: Duration = Duration::from_secs(5);

/// How long one attempt of a side effect may run: a retirement hook or an
/// `after_create` that has not answered by then, or an exit interview write
/// that has not landed, failed that attempt.
const EFFECT_DEADLINE: Duration = Duration::from_secs(30);

/// How many times a side effect is attempted before its failure is recorded
/// and the projection moves on.
const EFFECT_ATTEMPTS: u32 = 3;

/// The pause between two attempts of one side effect.
const EFFECT_RETRY_PAUSE: Duration = Duration::from_secs(1);

/// The longest a side effect whose run the realm's agent memory background
/// budget admits (a compaction harvest, a distillation) waits for that
/// budget, in all: as long as one run of the distiller's may take within a
/// step (its pre-rotation bound), so that a run of another retirement's
/// that holds the budget ends within the wait. The wait holds the
/// projection's lane, and every identity's side effects after it with it,
/// so it stays that short: a run the budget did not admit by then is given
/// up (`budget_busy`), and the lane goes on.
const EFFECT_BUDGET_WAIT: Duration = crate::memory::distiller::PRE_ROTATION_TIMEOUT;

/// How many runs in a row may fail before the projection reads as stalled.
const STALLED_AFTER_FAILED_RUNS: u32 = 3;

/// The most intents of an earlier mob incarnation one start removes.
const STALE_INTENT_SWEEP: usize = 1024;

/// How many lifecycle effect failures of the mob a start of the projection
/// keeps: the latest ones.
const FAILURES_KEPT: usize = 1024;

/// After how many failures recorded in one run the projection prunes them
/// again: a long run keeps at most [`FAILURES_KEPT`] and this many more.
const FAILURES_PRUNED_EVERY: usize = 256;

/// How many retirements a Meta verb's record answered the projection keeps
/// noted per identity: the latest ones. A legacy respawn's seat names the
/// incarnation it follows, which is one of an identity's latest.
const ANSWERED_PER_IDENTITY: usize = 8;

/// The identity whose member's standing a preparation reads, only to learn
/// whether the session bridge reads Core's standing at all: no member needs
/// to hold it for that.
const STANDING_PROBE: &str = "lifecycle-projection-standing-probe";

fn lock<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The bounds of each side effect: a deadline per attempt, the attempts,
/// the pause between two of them, and how long one whose run the realm's
/// background budget admits waits for that budget in all.
#[derive(Debug, Clone, Copy)]
struct EffectLimits {
    deadline: Duration,
    attempts: u32,
    pause: Duration,
    budget_wait: Duration,
}

impl Default for EffectLimits {
    fn default() -> Self {
        Self {
            deadline: EFFECT_DEADLINE,
            attempts: EFFECT_ATTEMPTS,
            pause: EFFECT_RETRY_PAUSE,
            budget_wait: EFFECT_BUDGET_WAIT,
        }
    }
}

/// What a bounded side effect came to: its answer, or what ended it, and
/// how many attempts were made.
struct Bounded<T, E = String> {
    attempts: u32,
    outcome: Result<T, E>,
}

/// Run `attempt` until it answers, at most `limits.attempts` times, each
/// attempt bounded by `limits.deadline`. An attempt that answers `Err`
/// failed, as one that did not answer in time did; a side effect whose
/// answer stands whatever it is answers `Ok` with it.
async fn bounded<T, F, Fut>(limits: EffectLimits, mut attempt: F) -> Bounded<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, String>>,
{
    let result = bounded_admitted(
        limits,
        tokio::time::Instant::now(),
        move |_| {
            let run = attempt();
            async move { run.await.map_err(DistillerRunError::Failed) }
        },
        |_| std::future::ready(Err(Unadmitted::Stopped)),
    )
    .await;
    Bounded {
        attempts: result.attempts,
        outcome: result.outcome.map_err(|reason| match reason {
            Unanswered::Failed(error) => error,
            Unanswered::Busy { .. } | Unanswered::Stopped => {
                "invalid lifecycle effect transition".to_owned()
            }
        }),
    }
}

/// Why a wait for the realm's agent memory background budget ended without
/// a run the budget admitted.
#[derive(Debug)]
enum Unadmitted {
    /// The budget did not admit a run within the wait: the denial that
    /// stood when it ran out.
    Busy(BudgetDenied),
    /// The projection is stopping: the wait ended at once.
    Stopped,
}

/// How a side effect whose run the realm's agent memory background budget
/// admits ended short of its answer.
#[derive(Debug, PartialEq, Eq)]
enum Unanswered {
    /// Its last attempt that was made failed, with this error.
    Failed(String),
    /// The budget did not admit its run within its wait: the budget's
    /// denial, and the error of its last attempt that was made and failed
    /// before it, when one was.
    Busy {
        denied: BudgetDenied,
        failed: Option<String>,
    },
    /// The projection stopped while it waited for the budget.
    Stopped,
}

/// [`bounded`], for a side effect whose run the realm's agent memory
/// background budget admits (a compaction harvest, a distillation). An
/// attempt the budget did not admit ([`DistillerRunError::Busy`]) was not
/// made: it does not count, and the side effect waits until the budget
/// admits a run (`admits`, at most until `wait_until`), which the wait
/// takes for its next attempt (`attempt` is handed it). When the budget did
/// not admit one by then, it ends with the budget's denial and the error of
/// the last attempt that was made and failed before it, if one was
/// ([`Unanswered::Busy`]), and at once when the projection stops
/// ([`Unanswered::Stopped`]); an attempt that was made and failed counts, as
/// in [`bounded`].
async fn bounded_admitted<T, F, Fut, W, WFut>(
    limits: EffectLimits,
    wait_until: tokio::time::Instant,
    mut attempt: F,
    mut admits: W,
) -> Bounded<T, Unanswered>
where
    F: FnMut(Option<BudgetPermit>) -> Fut,
    Fut: Future<Output = Result<T, DistillerRunError>>,
    W: FnMut(Duration) -> WFut,
    WFut: Future<Output = Result<Option<BudgetPermit>, Unadmitted>>,
{
    use attempt_machine::{
        AttemptEffect as Effect, AttemptInput as Input, LifecycleAttemptMachineAuthority,
        LifecycleAttemptMachineMutator,
    };

    // This owner is scoped to a single owed journal effect. All dispatch,
    // terminal and retry decisions come from it. A rejected transition
    // interrupts the projection instead of advancing a journal cursor.
    fn step(owner: &mut LifecycleAttemptMachineAuthority, event: Input) -> Option<Effect> {
        let [effect] = <[_; 1]>::try_from(owner.apply(event).ok()?.into_effects()).ok()?;
        Some(effect)
    }
    let mut owner = LifecycleAttemptMachineAuthority::new();
    let mut reserved = None;
    let mut failed = None;
    let mut action = step(
        &mut owner,
        Input::Start {
            budget: u64::from(limits.attempts.max(1)),
        },
    );
    let outcome = loop {
        match action {
            Some(Effect::TryRun) => {}
            Some(Effect::RetryAfterPause) => tokio::time::sleep(limits.pause).await,
            _ => break None,
        }
        let failure = match tokio::time::timeout(limits.deadline, attempt(reserved.take())).await {
            Ok(Ok(answer)) => {
                break (step(&mut owner, Input::Answer) == Some(Effect::Accept))
                    .then_some(Ok(answer));
            }
            Ok(Err(DistillerRunError::Busy(denied))) => {
                if step(&mut owner, Input::Denied) != Some(Effect::WaitForBudget) {
                    break None;
                }
                let wait = wait_until.saturating_duration_since(tokio::time::Instant::now());
                let admission = if wait.is_zero() {
                    Err(Unadmitted::Busy(denied))
                } else {
                    admits(wait).await
                };
                match admission {
                    Ok(taken) => {
                        reserved = taken;
                        action = step(&mut owner, Input::Admitted);
                        continue;
                    }
                    Err(Unadmitted::Busy(denied)) => {
                        break (step(&mut owner, Input::WaitElapsed) == Some(Effect::RecordBusy))
                            .then_some(Err(Unanswered::Busy { denied, failed }));
                    }
                    Err(Unadmitted::Stopped) => {
                        break (step(&mut owner, Input::Stop) == Some(Effect::LeaveForReplay))
                            .then_some(Err(Unanswered::Stopped));
                    }
                }
            }
            Ok(Err(DistillerRunError::Failed(error))) => error,
            Err(_) => format!(
                "timed out: no answer within {} ms",
                limits.deadline.as_millis()
            ),
        };
        action = step(&mut owner, Input::Fail);
        if action == Some(Effect::RecordFailure) {
            break Some(Err(Unanswered::Failed(failure)));
        }
        failed = Some(failure);
    };
    Bounded {
        // Start accepts only the u32 limit above. The schema caps attempts.
        attempts: u32::try_from(owner.state().attempts).unwrap_or(u32::MAX),
        outcome: outcome.unwrap_or_else(|| {
            tracing::error!("lifecycle effect owner rejected the attempt evidence");
            Err(Unanswered::Stopped)
        }),
    }
}

/// What a side effect the projection's stop ended while it waited for the
/// realm's background budget fails its page with: nothing is recorded or
/// reported for it, and over a durable metadata store its page runs again at
/// the next start.
fn stopped_waiting(effect: LifecycleEffectKind) -> String {
    format!(
        "the projection stopped while the {} waited for the agent memory background budget; \
         nothing is recorded for it, and over a durable metadata store its page runs again at \
         the next start",
        effect.as_str()
    )
}

/// The identity runtime's lifecycle projection: where it stands in Core's
/// journal, its tasks, and what this process knows of the steps it asked
/// Core for that no durable record keeps.
pub(super) struct LifecycleProjection {
    phase: StdMutex<Phase>,
    /// Serializes the preparations.
    preparing: Mutex<()>,
    /// The live lane: the journal after where this process started. Held by
    /// the one run of the lane in progress.
    live: Mutex<Lane>,
    /// The backlog lane: what a stopped predecessor still owed. Held by the
    /// one run of the lane in progress.
    backlog: Mutex<Lane>,
    /// What the store holds, as both lanes left it.
    record: StdMutex<Record>,
    /// Serializes the writes of [`Self::record`], so the last one written
    /// is the latest.
    writing: Mutex<()>,
    /// The identities a predecessor's backlog still owes side effects, each
    /// with the last journal event that owes it one: the live lane runs an
    /// identity's side effects only once the backlog lane ran past that
    /// event. `None` until the owed ranges were read.
    owed: watch::Sender<Option<BTreeMap<AgentIdentity, u64>>>,
    /// Serializes the reads of the owed ranges.
    scanning: Mutex<()>,
    /// The runtime the tasks run for.
    owner: StdMutex<Option<Owner>>,
    /// Wakes the live task.
    kick: Arc<Notify>,
    /// Set once the runtime shuts down: the live task finishes the run it is
    /// in, or runs once more, and ends; the backlog task stops at its next
    /// page; no task starts after it.
    stopping: watch::Sender<bool>,
    live_task: StdMutex<Option<JoinHandle<()>>>,
    backlog_task: StdMutex<Option<JoinHandle<()>>>,
    /// The incarnation a step this process asked Core for is about to end,
    /// as the retirement hook reads it, by identity: its registration was
    /// read before Core was asked.
    retiring: StdMutex<BTreeMap<AgentIdentity, Retiring>>,
    /// What a step hands the retirement of the session it asked Core to
    /// end, of a compaction the session owed, by identity and the
    /// generation of the incarnation it ends: the retirement's side effects
    /// harvest the batch in place of a read of the session's memory, and a
    /// step Core refused hands an answered batch to the ordinary compaction
    /// harvest.
    owed_compactions: StdMutex<BTreeMap<(AgentIdentity, u64), OwedCompaction>>,
    /// What the build of a seat-like step made, by identity, until Core
    /// answers the step with its session.
    building: StdMutex<BTreeMap<AgentIdentity, SessionCreatedContext>>,
    /// What the build of a seat-like step made, by identity and the session
    /// Core bound, for the `after_create` of that seat.
    built: StdMutex<BTreeMap<(AgentIdentity, SessionId), SessionCreatedContext>>,
    /// The latest incarnations of each identity whose retirement a Meta
    /// verb's record answered, at most [`ANSWERED_PER_IDENTITY`], as this
    /// process's pages read them (either lane, in either order): a host's
    /// legacy respawn whose seat names one of them owes nothing more.
    answered_retirements: StdMutex<BTreeMap<AgentIdentity, BTreeSet<u64>>>,
    limits: StdMutex<EffectLimits>,
    /// What failed in a row: the preparations, and each lane's runs.
    failed_runs: StdMutex<FailedRuns>,
    /// Whether a step was refused its record for want of a binding, said
    /// once.
    unbound_said: AtomicBool,
    /// How many lifecycle effect failures this run recorded.
    failures_recorded: AtomicUsize,
}

#[derive(Clone)]
enum Phase {
    /// Not prepared yet, or the last preparation failed.
    Unprepared,
    /// The cursor is read, over the journal of the mob incarnation
    /// `incarnation`.
    Ready { incarnation: String },
    /// Nothing to project: a candidate launch, or no session bridge.
    Inactive,
    /// The session bridge cannot read what the projection reads.
    Off { detail: String },
}

#[derive(Clone)]
struct Owner {
    runtime: Weak<IdentityRuntime>,
    /// The customizer the binding carries: an identity context's, the one
    /// its roster passes build with.
    customizer: Option<Arc<dyn AgentCustomizer>>,
    /// An identity context bound it; another binding never replaces one.
    by_context: bool,
}

/// What a step's cold settle of the session it ends left the step to hand
/// over of a compaction the session owed.
enum OwedSettle {
    /// Nothing: nothing was owed; Core hosts the session live (its agent
    /// finalizes the projection, or Core's rotation settles it as it ends
    /// the session); no Distiller is wired; or the bridge has no settle.
    Nothing,
    /// The batch Core's settle published and answered.
    Batch {
        session_key: String,
        discards: Vec<DiscardEntry>,
    },
    /// Core owed a batch the step did not get: a settled projection came
    /// back with no entries (an earlier finalization published it), so
    /// the session's memory holds its discards now.
    Published { session_key: String },
    /// The settle failed or answered busy: the batch stays owed in Core.
    /// Core publishes it into the session's memory as it ends the session
    /// only when that end is a rotation onto a fresh session (a reset, a
    /// role move, a delete) and Core's own settle of the session it leaves
    /// succeeds; a plain retirement (the roster's unlisting) leaves it
    /// owed, for the session's next settle or wake.
    Unsettled,
}

/// What a step hands the retirement's side effects of the incarnation it
/// ends, of a compaction the session owed.
enum OwedCompaction {
    /// The batch Core's settle answered.
    Batch {
        session_key: String,
        discards: Vec<DiscardEntry>,
    },
    /// A harvest of the session's compaction discards, read from its
    /// memory; `failed` holds why an earlier attempt failed. `published`
    /// names the session whose memory already holds the batch (Core's
    /// settle, or an earlier finalization, published it): nothing is owed
    /// in Core any more, so a step Core refuses harvests it from there.
    /// Without it the batch is still owed in Core.
    Fallback {
        failed: Option<String>,
        published: Option<String>,
    },
}

/// An incarnation a step this process asked Core for is about to end, as
/// the retirement hook reads it.
struct Retiring {
    member: RetiredIdentityMember,
    /// The step answered Core's part and settled the registration (a
    /// registration still current after Core's answer was not ended by it):
    /// what the hook names, whether or not the step still holds the
    /// identity's lifecycle lock.
    settled: bool,
}

/// One lane's progress.
#[derive(Default)]
struct Lane {
    /// The cursor of the last journal event whose side effects ran.
    cursor: u64,
    /// The last event the lane reads; `None` reads on to the head.
    until: Option<u64>,
    /// Side effects of facts past `cursor` that ran in this process: a page
    /// that failed after them runs again without them.
    done: BTreeSet<EffectKey>,
}

/// The projection's record, as the store holds it.
#[derive(Clone, Default)]
struct Record {
    cursor: u64,
    backlog: Vec<LifecycleProjectionBacklog>,
    uncleared: BTreeSet<LifecycleIntentKey>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LaneKind {
    Live,
    Backlog,
}

/// What one run of the projection was.
#[derive(Clone, Copy)]
enum Run {
    /// A preparation: the cursor read, or started at the journal's head.
    Prepare,
    /// A run of a lane.
    Lane(LaneKind),
}

/// How many runs of each kind failed in a row, and on what.
#[derive(Default)]
struct FailedRuns {
    prepare: Failures,
    live: Failures,
    backlog: Failures,
}

impl FailedRuns {
    fn of(&mut self, run: Run) -> &mut Failures {
        match run {
            Run::Prepare => &mut self.prepare,
            Run::Lane(LaneKind::Live) => &mut self.live,
            Run::Lane(LaneKind::Backlog) => &mut self.backlog,
        }
    }
}

/// How many runs of one kind failed in a row, and what the last failed on.
#[derive(Default)]
struct Failures {
    in_a_row: u32,
    last: Option<String>,
}

/// Why the lifecycle projection could not be prepared.
pub(super) struct UnpreparedProjection {
    /// What failed.
    detail: String,
    /// The store holds a cursor of the projection over the journal of the
    /// mob's current incarnation already.
    cursor_stored: bool,
}

impl UnpreparedProjection {
    /// Whether the store holds a cursor of the projection over the journal
    /// of the mob's current incarnation already: a step Core journals now
    /// lies past it, so the projection reads that step once a preparation
    /// gets through.
    pub(super) fn cursor_stored(&self) -> bool {
        self.cursor_stored
    }
}

impl std::fmt::Display for UnpreparedProjection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

/// Why a page could not be applied.
enum PageError {
    /// The bridge cannot do this read at all: the projection is off.
    Unreadable(&'static str),
    /// The side effects of these identities on the page follow a
    /// predecessor's backlog, which has not run past them yet: the page
    /// runs again once it has.
    Held(BTreeSet<AgentIdentity>),
    Failed(String),
}

impl From<String> for PageError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

/// Why one identity's side effects of a page stopped short.
enum JobStop {
    /// They follow a predecessor's backlog, which still owes this identity
    /// side effects.
    Held(AgentIdentity),
    /// A side effect's failure could not be recorded, or the projection
    /// stopped while a side effect waited for the realm's background budget.
    Failed(String),
}

/// How a run of a lane ended, short of a failure.
enum LaneEnd {
    /// It reached its end: the journal's head, or the end of the owed
    /// ranges.
    Reached,
    /// It holds a page whose side effects of these identities follow a
    /// predecessor's backlog.
    Held(BTreeSet<AgentIdentity>),
}

impl LifecycleProjection {
    pub(super) fn new() -> Self {
        Self {
            phase: StdMutex::new(Phase::Unprepared),
            preparing: Mutex::new(()),
            live: Mutex::new(Lane::default()),
            backlog: Mutex::new(Lane::default()),
            record: StdMutex::new(Record::default()),
            writing: Mutex::new(()),
            owed: watch::channel(None).0,
            scanning: Mutex::new(()),
            owner: StdMutex::new(None),
            kick: Arc::new(Notify::new()),
            stopping: watch::channel(false).0,
            live_task: StdMutex::new(None),
            backlog_task: StdMutex::new(None),
            retiring: StdMutex::new(BTreeMap::new()),
            owed_compactions: StdMutex::new(BTreeMap::new()),
            building: StdMutex::new(BTreeMap::new()),
            built: StdMutex::new(BTreeMap::new()),
            answered_retirements: StdMutex::new(BTreeMap::new()),
            limits: StdMutex::new(EffectLimits::default()),
            failed_runs: StdMutex::new(FailedRuns::default()),
            unbound_said: AtomicBool::new(false),
            failures_recorded: AtomicUsize::new(0),
        }
    }

    fn phase(&self) -> Phase {
        lock(&self.phase).clone()
    }

    fn set_phase(&self, phase: Phase) {
        *lock(&self.phase) = phase;
    }

    fn limits(&self) -> EffectLimits {
        *lock(&self.limits)
    }

    fn lane(&self, kind: LaneKind) -> &Mutex<Lane> {
        match kind {
            LaneKind::Live => &self.live,
            LaneKind::Backlog => &self.backlog,
        }
    }

    fn stash_retiring(&self, member: RetiredIdentityMember) {
        lock(&self.retiring).insert(
            member.identity.clone(),
            Retiring {
                member,
                settled: false,
            },
        );
    }

    /// Replace the kept incarnation of `member`'s identity with the one its
    /// step settled, while the projection has not taken it yet.
    fn refine_retiring(&self, member: RetiredIdentityMember) {
        let mut retiring = lock(&self.retiring);
        if retiring
            .get(&member.identity)
            .is_some_and(|kept| kept.member.generation == member.generation)
        {
            retiring.insert(
                member.identity.clone(),
                Retiring {
                    member,
                    settled: true,
                },
            );
        }
    }

    fn take_retiring(&self, identity: &AgentIdentity, generation: u64) -> Option<Retiring> {
        let mut retiring = lock(&self.retiring);
        if retiring
            .get(identity)
            .is_some_and(|kept| kept.member.generation == generation)
        {
            return retiring.remove(identity);
        }
        None
    }

    fn stash_owed_compaction(
        &self,
        identity: &AgentIdentity,
        generation: u64,
        owed: OwedCompaction,
    ) {
        lock(&self.owed_compactions).insert((identity.clone(), generation), owed);
    }

    /// Take the compaction harvest a step owes `identity`'s incarnation
    /// `generation`.
    fn take_owed_compaction(
        &self,
        identity: &AgentIdentity,
        generation: u64,
    ) -> Option<OwedCompaction> {
        lock(&self.owed_compactions).remove(&(identity.clone(), generation))
    }

    fn take_built(
        &self,
        identity: &AgentIdentity,
        session: &SessionId,
    ) -> Option<SessionCreatedContext> {
        lock(&self.built).remove(&(identity.clone(), session.clone()))
    }

    /// The build the step in flight for `identity` composed and has not
    /// bound to a seat yet, taken: the step binds nothing after.
    fn take_building(&self, identity: &AgentIdentity) -> Option<SessionCreatedContext> {
        lock(&self.building).remove(identity)
    }

    /// A Meta verb's record answered the retirement of `identity`'s
    /// incarnation `generation`. Past [`ANSWERED_PER_IDENTITY`] notes of the
    /// identity, the oldest goes.
    fn note_answered(&self, identity: &AgentIdentity, generation: u64) {
        let mut answered = lock(&self.answered_retirements);
        let generations = answered.entry(identity.clone()).or_default();
        generations.insert(generation);
        while generations.len() > ANSWERED_PER_IDENTITY {
            generations.pop_first();
        }
    }

    /// Whether a Meta verb's record answered the retirement of `identity`'s
    /// incarnation `generation`, as this process's pages read it.
    fn answered(&self, identity: &AgentIdentity, generation: u64) -> bool {
        lock(&self.answered_retirements)
            .get(identity)
            .is_some_and(|generations| generations.contains(&generation))
    }

    fn owed_events(&self) -> u64 {
        lock(&self.record)
            .backlog
            .iter()
            .map(LifecycleProjectionBacklog::events)
            .sum()
    }

    /// Count a run toward the stall the status reports: `failed` is what it
    /// failed on, `None` when it got through.
    fn note_run(&self, run: Run, failed: Option<&str>) {
        let mut failed_runs = lock(&self.failed_runs);
        let failures = failed_runs.of(run);
        match failed {
            None => *failures = Failures::default(),
            Some(error) => {
                failures.in_a_row = failures.in_a_row.saturating_add(1);
                failures.last = Some(error.to_string());
            }
        }
    }

    /// What the first of `runs` that failed [`STALLED_AFTER_FAILED_RUNS`]
    /// times in a row failed on last, when one did.
    fn stalled(&self, runs: &[Run]) -> Option<String> {
        let mut failed_runs = lock(&self.failed_runs);
        runs.iter().find_map(|run| {
            let failures = failed_runs.of(*run);
            (failures.in_a_row >= STALLED_AFTER_FAILED_RUNS)
                .then(|| failures.last.clone().unwrap_or_default())
        })
    }

    /// Whether a predecessor's backlog still owes `identity` side effects.
    fn still_owed(&self, identity: &AgentIdentity) -> bool {
        backlog_owes(&self.owed.borrow(), identity)
    }
}

/// A step that ends an identity's live incarnation, or seats the fresh life
/// after one Core had already retired, prepared before Core is asked for it
/// ([`IdentityRuntime::prepare_lifecycle_retirement`]).
pub(super) struct PreparedRetirement {
    identity: AgentIdentity,
    generation: u64,
    /// The verb whose step it is.
    verb: LifecycleEffectVerb,
    /// Core had retired the incarnation before the step was asked: the step
    /// seats the fresh life after it.
    predecessor_retired: bool,
    /// The step's intent was recorded, in place of `Some` intent an earlier
    /// step recorded for the same incarnation.
    #[allow(clippy::option_option)]
    // None: nothing recorded; Some(earlier): recorded over `earlier`
    recorded: Option<Option<LifecycleEffectIntent>>,
    /// The incarnation as the retirement hook reads it, when a hook is
    /// installed.
    retiring: Option<RetiredIdentityMember>,
}

impl PreparedRetirement {
    /// The generation of the live incarnation the step ends; `None` for a
    /// step that seats the fresh life after an incarnation Core had already
    /// retired.
    pub(super) fn live_generation(&self) -> Option<u64> {
        (!self.predecessor_retired).then_some(self.generation)
    }

    /// The key of the record the step wrote.
    fn key(&self) -> LifecycleIntentKey {
        if self.predecessor_retired {
            LifecycleIntentKey::fresh_life_after(self.identity.as_str(), self.generation)
        } else {
            LifecycleIntentKey::new(self.identity.as_str(), self.generation)
        }
    }
}

/// What a step records for the incarnation it ends, or follows when Core had
/// already retired it ([`LifecycleEffectIntent`]).
struct IntentOf {
    generation: u64,
    verb: LifecycleEffectVerb,
    /// The incarnation's session, from the binding the step read.
    session_id: Option<SessionId>,
    /// The head of Core's journal the step read before it asks Core.
    asked_after: Option<u64>,
    /// Core had retired the incarnation before the step was asked.
    predecessor_retired: bool,
}

/// Whether any of a step that failed reached Core
/// ([`IdentityRuntime::lifecycle_step_reach`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StepReach {
    /// Core journaled the fact the step writes first after the head the
    /// step read before it asked Core: the step reached Core.
    Reached,
    /// Core journaled no such fact after that head: nothing of the step
    /// reached Core.
    NotReached,
    /// The step read no head before it asked Core (a bridge without the
    /// journal reads), or the journal does not read now.
    Unknown,
}

/// The fact a rotation of an identity's member journals first, by what Core
/// held of the member when the step read it ([`StepFirstFact::of`]): the
/// one fact whose presence after the head the step read says the step
/// reached Core. The end of another operation of the same member, which
/// started before that head, is no such fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StepFirstFact {
    /// Core held the live incarnation `generation`: the rotation starts its
    /// retirement first, naming the rotation's target. When a host's
    /// retirement of that incarnation ended before the rotation reached
    /// Core, Core seats the fresh life after it first instead.
    RetirementStart { generation: u64 },
    /// Core had retired the incarnation `predecessor`: the rotation seats
    /// the fresh life after it first.
    FreshLifeAfter { predecessor: u64 },
    /// Core held no incarnation of the member: the rotation seats one first.
    Seat,
}

impl StepFirstFact {
    /// The fact a rotation journals first, by `last`, Core's last binding of
    /// the member as the step read it (whoever made the member).
    pub(super) fn of(last: Option<&meerkat_mob::MemberBinding>) -> Self {
        match last {
            Some(binding) if binding.is_live() => Self::RetirementStart {
                generation: binding.generation().get(),
            },
            Some(binding) => Self::FreshLifeAfter {
                predecessor: binding.generation().get(),
            },
            None => Self::Seat,
        }
    }

    /// Whether `fact` is this fact of `member`.
    fn is(self, fact: &MemberLifecycleFact, member: &meerkat_mob::AgentIdentity) -> bool {
        match (self, fact) {
            (
                Self::RetirementStart { generation },
                MemberLifecycleFact::RetirementStarted {
                    member: started,
                    generation: retiring,
                    rotation: Some(_),
                    ..
                },
            ) => started == member && *retiring == generation,
            (
                Self::RetirementStart {
                    generation: predecessor,
                }
                | Self::FreshLifeAfter { predecessor },
                MemberLifecycleFact::Seated {
                    member: seated,
                    rotation:
                        Some(meerkat_mob::SeatRotation::FreshLifeAfter {
                            predecessor: after, ..
                        }),
                    ..
                },
            ) => seated == member && after.get() == predecessor,
            (Self::Seat, MemberLifecycleFact::Seated { member: seated, .. }) => seated == member,
            _ => false,
        }
    }
}

/// Whether Core journaled `first`, the fact a rotation of `member` writes
/// first, after `after`, a head of Core's journal a rotation read before it
/// asked Core, and at or before the journal event `upto`. The one predicate
/// of a rotation's reach, for the rotation that failed
/// ([`IdentityRuntime::lifecycle_step_reach`], from the head it read up to
/// the journal's head) and for the projection that reads a rotation's record
/// at a retirement of its incarnation or at the fresh life after it (from
/// the record's head up to that fact): a fact of the member Core journaled
/// at or before `after`, such as the start of another operation's
/// retirement of the incarnation, is not the rotation's. It reads journal
/// position only, so it cannot tell whose fact one after `after` is.
async fn step_reached(
    bridge: &Arc<dyn SessionBridge>,
    member: &meerkat_mob::AgentIdentity,
    first: StepFirstFact,
    after: u64,
    upto: u64,
) -> Result<bool, BridgeError> {
    let mut cursor = after;
    while cursor < upto {
        let page = bridge
            .member_lifecycle_journal_page(cursor, PAGE_LIMIT)
            .await?;
        if page
            .records
            .iter()
            .take_while(|record| record.cursor <= upto)
            .any(|record| first.is(&record.fact, member))
        {
            return Ok(true);
        }
        if page.next <= cursor {
            break;
        }
        cursor = page.next;
    }
    Ok(false)
}

/// Whether `verb` asks Core for a rotation onto a fresh session (a reset, a
/// delete, a role move): its step records the head of Core's journal it read
/// before it asked Core.
fn rotates(verb: LifecycleEffectVerb) -> bool {
    matches!(
        verb,
        LifecycleEffectVerb::Reset | LifecycleEffectVerb::Delete | LifecycleEffectVerb::RoleMove
    )
}

/// The head of Core's journal that `record`, the lifecycle effect intent a
/// step is about to write, keeps in place of `earlier`, the record under the
/// same key that it replaces: the earlier record's head, when both are
/// rotations' records of the same incarnation of the mob and the earlier
/// head is the smaller. The earlier rotation may have started the
/// incarnation's retirement, and Core finishes a rotation it started for a
/// later call without journaling a new start (it re-drives the standing
/// rotation): only the earlier head lies before the start of the retirement
/// Core then ends for the later step. Any other record keeps its own head.
fn kept_head(
    record: &LifecycleEffectIntent,
    earlier: Option<&LifecycleEffectIntent>,
) -> Option<u64> {
    let own = record.asked_after?;
    let carried = earlier
        .filter(|replaced| {
            rotates(record.verb)
                && rotates(replaced.verb)
                && replaced.incarnation == record.incarnation
        })
        .and_then(|replaced| replaced.asked_after);
    Some(carried.map_or(own, |head| head.min(own)))
}

/// Where a side effect was owed: the mob incarnation whose journal owed
/// it, and the event that did.
#[derive(Clone, Copy)]
struct Owed<'a> {
    incarnation: &'a str,
    cursor: u64,
}

/// A side effect that failed, or that the realm's background budget kept
/// from running (`cause`), before it is recorded.
struct FailedEffect<'a> {
    identity: &'a AgentIdentity,
    member: &'a meerkat_mob::AgentIdentity,
    generation: u64,
    session: Option<&'a SessionId>,
    effect: LifecycleEffectKind,
    attempts: u32,
    error: String,
    cause: LifecycleEffectFailureCause,
}

/// Where a side effect stands in the journal: the event that owes it, and
/// which of that event's side effects it is. A fresh life's seat owes the
/// memory side effects of the incarnation it follows before its
/// `after_create`; any other event owes one side effect at most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct EffectKey {
    cursor: u64,
    slot: EffectSlot,
}

/// Which of its journal event's side effects one is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EffectSlot {
    /// The memory side effects a fresh life's seat owes the incarnation it
    /// follows, which Core had retired before the step that asked for the
    /// fresh life.
    Predecessor,
    /// The event's own: a retirement's side effects, a seat's
    /// `after_create`.
    Own,
}

impl EffectKey {
    /// The own side effect of the event at `cursor`.
    fn own(cursor: u64) -> Self {
        Self {
            cursor,
            slot: EffectSlot::Own,
        }
    }

    /// The side effects the fresh life's seat at `cursor` owes the
    /// incarnation it follows.
    fn predecessor(cursor: u64) -> Self {
        Self {
            cursor,
            slot: EffectSlot::Predecessor,
        }
    }
}

/// One side effect a journal fact owes an identity.
enum Effect {
    /// What the seat of the incarnation `generation` owes, which Core bound
    /// to `session` (none for a member with no session of its own) under
    /// `role`: the identity's bootstrap entry raised
    /// ([`IdentityRuntime::raise_bootstrap_entry_at_core_seat`]), then the
    /// customizer's `after_create` when the host composes one and the seat
    /// names a session; `labels` are Core's binding's, for a context derived
    /// without the build's own.
    Told {
        member: meerkat_mob::AgentIdentity,
        generation: u64,
        session: Option<SessionId>,
        role: meerkat_mob::ProfileName,
        labels: BTreeMap<String, String>,
    },
    Retirement(Retirement),
}

/// The retirement of one incarnation, with what it owes.
struct Retirement {
    member: meerkat_mob::AgentIdentity,
    generation: u64,
    session: Option<SessionId>,
    cause: RetiredIdentityCause,
    /// The key of the exit interview it queues, a wall-clock time a replay
    /// after a restart reads again: when its step was asked, or, for a
    /// retirement no Meta verb asked for, when Core journaled the event that
    /// owes it ([`MemberLifecycleFactRecord::recorded_at_ms`]). `None` when
    /// neither is known (a bridge whose journal records carry no time).
    retired_at_ms: Option<u64>,
    /// The retired incarnation's role, for its retirement hook. `None` for
    /// an incarnation Core had retired before the step that owes its memory
    /// side effects (a reset or a delete of an identity no member held): its
    /// end owed nothing when Core retired it, so no hook hears of it.
    hook_role: Option<meerkat_mob::ProfileName>,
}

/// The settled compactions of a session must be harvested before
/// distillation or deletion. The two operations are mutually exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionEnd {
    Retain,
    Reset,
    Rotate,
    Retire,
    Delete,
}

impl SessionEnd {
    fn distill(self) -> Option<DistillCause> {
        match self {
            Self::Reset => Some(DistillCause::Reset),
            Self::Retire | Self::Rotate => Some(DistillCause::Retire),
            Self::Retain | Self::Delete => None,
        }
    }
}

/// Core has already determined who retired. Given that fact and the
/// journal's hook entitlement, determine everything this projection owes.
struct RetirementPlan<'a> {
    session: SessionEnd,
    exit_interview: Option<&'static str>,
    hook_role: Option<&'a meerkat_mob::ProfileName>,
}

impl<'a> RetirementPlan<'a> {
    fn for_cause(
        cause: RetiredIdentityCause,
        hook_role: Option<&'a meerkat_mob::ProfileName>,
    ) -> Self {
        let (session, exit_interview) = match cause {
            RetiredIdentityCause::Unlisted => (SessionEnd::Retire, Some("retire")),
            RetiredIdentityCause::Reset => (SessionEnd::Reset, None),
            RetiredIdentityCause::RoleMove | RetiredIdentityCause::Rotated => {
                (SessionEnd::Rotate, None)
            }
            RetiredIdentityCause::Delete => (SessionEnd::Delete, Some("delete")),
            RetiredIdentityCause::Retire | RetiredIdentityCause::Scoped => {
                (SessionEnd::Retain, None)
            }
        };
        Self {
            session,
            exit_interview,
            hook_role,
        }
    }
}

fn intent_cause(verb: LifecycleEffectVerb) -> Option<RetiredIdentityCause> {
    match verb {
        LifecycleEffectVerb::Unlisted => Some(RetiredIdentityCause::Unlisted),
        LifecycleEffectVerb::Reset => Some(RetiredIdentityCause::Reset),
        LifecycleEffectVerb::Delete => Some(RetiredIdentityCause::Delete),
        LifecycleEffectVerb::RoleMove => Some(RetiredIdentityCause::RoleMove),
        LifecycleEffectVerb::Reload => None,
    }
}

/// The cause of a rotation onto a fresh session no Meta verb asked for, read
/// from Core's facts of it: a role move when the step that retired an
/// incarnation running under `role` seated the next one under another role,
/// a rotation when it seated it under the same one.
fn rotation_cause(
    rotation: &meerkat_mob::RetiredRotation,
    role: &meerkat_mob::ProfileName,
) -> RetiredIdentityCause {
    if rotation.successor_role == *role {
        RetiredIdentityCause::Rotated
    } else {
        RetiredIdentityCause::RoleMove
    }
}

/// What a retirement owes ([`retirement_owes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetirementOwes {
    /// The side effects of the verb whose intent names the incarnation, and
    /// describes the end Core journaled.
    Verb(RetiredIdentityCause),
    /// The side effects of the cause Core's facts name: Core's seal unlisted
    /// the identity.
    Facts(RetiredIdentityCause),
    /// The side effects of the cause Core's facts name, when the retired
    /// incarnation is the identity's: a rotation onto a fresh session no
    /// Meta verb asked for.
    IdentitysMember(RetiredIdentityCause),
    /// Nothing.
    Nothing,
}

/// What a retirement owes: the one place a retirement's cause is decided,
/// from what Core's journal says of the incarnation's end (`rotation`,
/// `cause`, and the `role` it ran under) and from the verb whose intent
/// names the incarnation, if one does (`verb`). The facts come first:
///
/// - a rotation onto a fresh session owes the reset's, the delete's or the
///   role move's side effects when that verb asked for it; otherwise it owes
///   a rotation's, or a role move's when the same step seated the next
///   incarnation under another role, for the identity's member only;
/// - a rotation on the member's own session (a reload, a respawn), or one
///   whose target this build does not know, owes nothing;
/// - a plain retirement owes the unlisting's side effects when the roster's
///   unlisting asked for it, or when Core's facts say the retirement ended
///   the agent's place among the mob's agents (the retirement's own cause,
///   never its start's): Core's seal unlisted the identity, or an archive
///   or a removal ended the member of an identity whose record is its row
///   in the mob's identity store. Such an agent is owed what a configured
///   one that leaves the roster is owed. A removal of an archived agent
///   retires no member, so no fact of it reaches here and it owes nothing
///   more. Any other plain retirement owes nothing (a host's adoption of
///   the identity among them: the identity goes on).
fn retirement_owes(
    rotation: Option<&meerkat_mob::RetiredRotation>,
    role: &meerkat_mob::ProfileName,
    cause: Option<meerkat_mob::MemberRetirementCause>,
    verb: Option<LifecycleEffectVerb>,
) -> RetirementOwes {
    let asked = verb.and_then(intent_cause);
    match rotation {
        Some(rotation) if rotation.target == meerkat_mob::RotationTarget::FreshSession => {
            match asked {
                Some(
                    asked @ (RetiredIdentityCause::Reset
                    | RetiredIdentityCause::Delete
                    | RetiredIdentityCause::RoleMove),
                ) => RetirementOwes::Verb(asked),
                _ => RetirementOwes::IdentitysMember(rotation_cause(rotation, role)),
            }
        }
        Some(_) => RetirementOwes::Nothing,
        None => match (asked, cause) {
            (Some(RetiredIdentityCause::Unlisted), _) => {
                RetirementOwes::Verb(RetiredIdentityCause::Unlisted)
            }
            (
                _,
                Some(
                    meerkat_mob::MemberRetirementCause::Unlisted
                    | meerkat_mob::MemberRetirementCause::Archived
                    | meerkat_mob::MemberRetirementCause::Removed,
                ),
            ) => RetirementOwes::Facts(RetiredIdentityCause::Unlisted),
            _ => RetirementOwes::Nothing,
        },
    }
}

/// Whether the intent of `verb` names an end other than the one Core
/// journaled for its incarnation (`owes`): it is consumed all the same, and
/// owes nothing of its own.
fn intent_is_stale(verb: LifecycleEffectVerb, owes: RetirementOwes) -> bool {
    match owes {
        RetirementOwes::Verb(_) => false,
        // A reload asks for a replacement on the same session, or a plain
        // retirement: both owe nothing.
        RetirementOwes::Nothing => verb != LifecycleEffectVerb::Reload,
        RetirementOwes::Facts(_) | RetirementOwes::IdentitysMember(_) => true,
    }
}

/// The cause whose memory side effects a fresh life owes the incarnation it
/// follows, which Core had retired before the verb asked: a reset's or a
/// delete's. No other verb records an intent for such an incarnation.
fn predecessor_cause(verb: LifecycleEffectVerb) -> Option<RetiredIdentityCause> {
    match verb {
        LifecycleEffectVerb::Reset => Some(RetiredIdentityCause::Reset),
        LifecycleEffectVerb::Delete => Some(RetiredIdentityCause::Delete),
        LifecycleEffectVerb::Unlisted
        | LifecycleEffectVerb::RoleMove
        | LifecycleEffectVerb::Reload => None,
    }
}

/// A seat whose side effects wait for the page's reads: Core's member
/// history (whether the member is the identity's), and Core's standing of
/// the identity's member (whether the incarnation is still Core's).
/// `session` is the session the seat names, none for a member with no
/// session of its own.
struct PendingSeat {
    cursor: u64,
    identity: AgentIdentity,
    member: meerkat_mob::AgentIdentity,
    generation: u64,
    role: meerkat_mob::ProfileName,
    session: Option<SessionId>,
}

/// A retirement that owes its side effects only when the retired
/// incarnation is the identity's ([`RetirementOwes::IdentitysMember`]): a
/// rotation onto a fresh session no Meta verb asked for.
struct PendingRotation {
    cursor: u64,
    /// When Core journaled the retirement
    /// ([`MemberLifecycleFactRecord::recorded_at_ms`]).
    recorded_at_ms: Option<u64>,
    identity: AgentIdentity,
    member: meerkat_mob::AgentIdentity,
    generation: u64,
    role: meerkat_mob::ProfileName,
    session: Option<SessionId>,
    cause: RetiredIdentityCause,
}

/// The seat of a host's legacy respawn (`SeatRotation::RespawnAfter`):
/// Core retired the incarnation `predecessor` in a step of its own, a plain
/// retirement that no Meta verb's record answered, and seated this one. The
/// respawn owes what a rotation no Meta verb asked for owes, when the
/// retired incarnation is the identity's and the seat runs on another
/// session.
struct PendingRespawn {
    cursor: u64,
    /// When Core journaled the seat
    /// ([`MemberLifecycleFactRecord::recorded_at_ms`]).
    recorded_at_ms: Option<u64>,
    identity: AgentIdentity,
    member: meerkat_mob::AgentIdentity,
    predecessor: u64,
    /// The seat's role and session.
    role: meerkat_mob::ProfileName,
    session: Option<SessionId>,
}

/// What of a page waits for the page's reads of Core's member history and
/// standing.
#[derive(Default)]
struct PendingFacts {
    seats: Vec<PendingSeat>,
    rotations: Vec<PendingRotation>,
    respawns: Vec<PendingRespawn>,
}

impl PendingFacts {
    fn is_empty(&self) -> bool {
        self.seats.is_empty() && self.rotations.is_empty() && self.respawns.is_empty()
    }
}

/// The facts of `page` a lane runs, and the cursor it stands at once they
/// ran. A lane that ends at `until` takes no fact past it, and covers its
/// range once the page read up to its end.
fn processable(
    page: &MemberLifecycleJournalPage,
    until: Option<u64>,
) -> (&[MemberLifecycleFactRecord], u64) {
    if let Some(until) = until {
        let within = page
            .records
            .iter()
            .take_while(|record| record.cursor <= until)
            .count();
        if page.next >= until {
            return (&page.records[..within], until);
        }
    }
    (&page.records, page.next)
}

/// The page's one read of Core's member history, for whether the members
/// its seats and its rotations no Meta verb asked for name are the
/// identity's: the one place the projection reads membership, from the
/// durable-identity marker or the `agent_identity` label a binding carries
/// ([`binding_spawned_for_identity`]), until membership is read from Core's
/// identity entry fact.
struct PageMembers {
    history: meerkat_mob::MemberBindingHistory,
}

/// Read the page's [`PageMembers`] through `bridge`. A bridge that cannot
/// read Core's member history turns the projection off.
async fn page_members(bridge: &Arc<dyn SessionBridge>) -> Result<PageMembers, PageError> {
    match bridge.member_binding_history().await {
        Ok(history) => Ok(PageMembers { history }),
        Err(BridgeError::Unsupported { .. }) => {
            Err(PageError::Unreadable("read Core's member history"))
        }
        Err(error) => Err(PageError::Failed(format!(
            "reading Core's member history: {error}"
        ))),
    }
}

impl PageMembers {
    /// Core's binding of `member`'s incarnation `generation` as the history
    /// keeps it: the member's latest binding, the latest binding of
    /// `session` (the session the fact names, when it names one), or of
    /// another session since the mob's last reset. `None` when the history
    /// keeps no binding of that incarnation.
    fn incarnation(
        &self,
        member: &meerkat_mob::AgentIdentity,
        generation: u64,
        session: Option<&SessionId>,
    ) -> Option<&meerkat_mob::MemberBinding> {
        let of_generation = |binding: &&meerkat_mob::MemberBinding| {
            binding.identity() == member && binding.generation().get() == generation
        };
        self.history
            .last_binding(member)
            .filter(of_generation)
            .or_else(|| {
                session
                    .and_then(|session| self.history.binding_for_session(session))
                    .filter(of_generation)
            })
            .or_else(|| {
                self.history
                    .session_bindings_since_reset()
                    .find(of_generation)
            })
    }

    /// [`Self::incarnation`], else the member's latest binding of any
    /// generation, whose spawn spec its earlier incarnations carried too.
    fn binding(
        &self,
        member: &meerkat_mob::AgentIdentity,
        generation: u64,
        session: Option<&SessionId>,
    ) -> Option<&meerkat_mob::MemberBinding> {
        self.incarnation(member, generation, session)
            .or_else(|| self.history.last_binding(member))
    }

    /// Whether `member`'s incarnation `generation` (on `session`) is
    /// `identity`'s: an identity-first spawn made it.
    fn is_identitys(
        &self,
        identity: &AgentIdentity,
        member: &meerkat_mob::AgentIdentity,
        generation: u64,
        session: Option<&SessionId>,
    ) -> bool {
        self.binding(member, generation, session)
            .is_some_and(|binding| binding_spawned_for_identity(binding, identity))
    }

    /// The labels of `member`'s incarnation `generation` (on `session`), for
    /// an `after_create` context derived without the build's own.
    fn labels(
        &self,
        member: &meerkat_mob::AgentIdentity,
        generation: u64,
        session: Option<&SessionId>,
    ) -> BTreeMap<String, String> {
        self.binding(member, generation, session)
            .map(|binding| binding.labels().clone())
            .unwrap_or_default()
    }
}

/// Core's standing of `identity`'s member, read through `bridge`. A bridge
/// that cannot read it turns the projection off.
async fn member_standing(
    bridge: &Arc<dyn SessionBridge>,
    identity: &AgentIdentity,
) -> Result<MemberStanding, PageError> {
    match bridge.member_standing(identity).await {
        Ok(standing) => Ok(standing),
        Err(BridgeError::Unsupported { .. }) => Err(PageError::Unreadable(
            "read Core's standing of an identity's member",
        )),
        Err(error) => Err(PageError::Failed(format!(
            "reading Core's standing of {identity}: {error}"
        ))),
    }
}

/// Whether `fact` ends `member`'s incarnation `generation`: its retirement,
/// a later seat of the member (Core seats one only once that incarnation
/// ended), a legacy member reset carrying it on, or a mob reset.
fn ends_incarnation(
    fact: &MemberLifecycleFact,
    member: &meerkat_mob::AgentIdentity,
    generation: u64,
) -> bool {
    match fact {
        MemberLifecycleFact::Retired {
            member: retired,
            generation: ended,
            ..
        } => retired == member && *ended == generation,
        MemberLifecycleFact::Seated {
            member: seated,
            generation: later,
            ..
        } => seated == member && *later > generation,
        MemberLifecycleFact::LegacyReset {
            member: reset,
            previous_generation,
            ..
        } => reset == member && *previous_generation == generation,
        MemberLifecycleFact::MobReset => true,
        MemberLifecycleFact::RetirementStarted { .. }
        | MemberLifecycleFact::EntryAdopted { .. } => false,
    }
}

/// Note in `ended` the seats of `seats` whose incarnation `record` ends
/// after them.
fn note_ended_seats(
    record: &MemberLifecycleFactRecord,
    seats: &[PendingSeat],
    ended: &mut BTreeSet<u64>,
) {
    for seat in seats {
        if record.cursor > seat.cursor
            && ends_incarnation(&record.fact, &seat.member, seat.generation)
        {
            ended.insert(seat.cursor);
        }
    }
}

/// What a fresh life's seat consumes and owes the incarnation it follows
/// ([`IdentityRuntime::fresh_life_after`]).
#[derive(Default)]
struct FreshLifeOwes {
    /// The intents it consumes, removed once the cursor past the seat is
    /// recorded.
    consumed: Vec<LifecycleIntentKey>,
    /// The memory side effects it owes the incarnation it follows.
    retirement: Option<Retirement>,
}

/// Of `seats`, whose incarnations neither their page nor Core's standing
/// shows ended, those whose incarnation Core's journal ends after `upto`
/// (the page's last event), read up to the journal's head
/// ([`ends_incarnation`]). Core's standing is the machine state its actor
/// last published, which can trail the journal by the step the actor is
/// committing, and Core journals an incarnation's end before it publishes
/// the state that shows it: a seat whose end the journal does not hold is
/// the incarnation Core holds.
async fn seats_ended_after(
    bridge: &Arc<dyn SessionBridge>,
    upto: u64,
    seats: &[PendingSeat],
) -> Result<BTreeSet<u64>, PageError> {
    let mut ended = BTreeSet::new();
    let head = match bridge.member_lifecycle_journal_head().await {
        Ok(head) => head.cursor,
        Err(BridgeError::Unsupported { .. }) => {
            return Err(PageError::Unreadable(
                "read the head of Core's member lifecycle journal",
            ));
        }
        Err(error) => {
            return Err(PageError::Failed(format!(
                "reading the head of Core's member lifecycle journal: {error}"
            )));
        }
    };
    let mut after = upto;
    while after < head && ended.len() < seats.len() {
        let page = match bridge
            .member_lifecycle_journal_page(after, PAGE_LIMIT)
            .await
        {
            Ok(page) => page,
            Err(BridgeError::Unsupported { .. }) => {
                return Err(PageError::Unreadable(
                    "read the pages of Core's member lifecycle journal",
                ));
            }
            Err(error) => {
                return Err(PageError::Failed(format!(
                    "reading Core's member lifecycle journal after {after}: {error}"
                )));
            }
        };
        if page.next <= after {
            break;
        }
        for record in &page.records {
            note_ended_seats(record, seats, &mut ended);
        }
        after = page.next;
    }
    Ok(ended)
}

/// What the backward read of [`respawned_incarnation`] met first of the
/// incarnation it reads.
enum RespawnedFact {
    /// Its retirement: the session it names and the role it ran under.
    Retired(Option<SessionId>, meerkat_mob::ProfileName),
    /// Its own seat, at this journal event: no retirement of it lies
    /// between that seat and the respawn's.
    Seated(u64),
}

/// The session and role of `member`'s incarnation `generation`, which the
/// legacy respawn's seat at the journal event `seat` names, read from the
/// retirement Core journaled for that incarnation: the journal is read back
/// from the seat, a page at a time, nearest first, down to the
/// incarnation's own seat at most.
///
/// The read is total. Core journals a legacy respawn as two steps, the
/// retirement of the incarnation (its `Retired` row names the session the
/// incarnation was bound to at its end and the role it ran under) and then
/// the seat, which names the incarnation from the respawn hold the
/// retirement's start installed and the seat's step took; so that
/// retirement lies before the seat, and after the incarnation's own seat.
/// And Core's journal keeps every member lifecycle event its member history
/// folds, retirements included. A journal with no such retirement there
/// breaks that, and fails the page: the respawn stays owed, each later run
/// reads the page again (back to the incarnation's seat, no further), and
/// the projection reads stalled with this failure while it lasts.
async fn respawned_incarnation(
    bridge: &Arc<dyn SessionBridge>,
    member: &meerkat_mob::AgentIdentity,
    generation: u64,
    seat: u64,
) -> Result<(Option<SessionId>, meerkat_mob::ProfileName), PageError> {
    // The window of journal events read next is (after, last].
    let mut last = seat.saturating_sub(1);
    while last > 0 {
        let after = last.saturating_sub(PAGE_LIMIT as u64);
        let page = match bridge
            .member_lifecycle_journal_page(after, PAGE_LIMIT)
            .await
        {
            Ok(page) => page,
            Err(BridgeError::Unsupported { .. }) => {
                return Err(PageError::Unreadable(
                    "read the pages of Core's member lifecycle journal",
                ));
            }
            Err(error) => {
                return Err(PageError::Failed(format!(
                    "reading Core's member lifecycle journal after {after} for the incarnation a \
                     respawn retired: {error}"
                )));
            }
        };
        let met = page
            .records
            .iter()
            .filter(|record| record.cursor <= last)
            .rev()
            .find_map(|record| match &record.fact {
                MemberLifecycleFact::Retired {
                    member: retired,
                    generation: ended,
                    role,
                    session,
                    ..
                } if retired == member && *ended == generation => {
                    Some(RespawnedFact::Retired(session.clone(), role.clone()))
                }
                MemberLifecycleFact::Seated {
                    member: seated,
                    generation: began,
                    ..
                } if seated == member && *began == generation => {
                    Some(RespawnedFact::Seated(record.cursor))
                }
                _ => None,
            });
        match met {
            Some(RespawnedFact::Retired(session, role)) => return Ok((session, role)),
            Some(RespawnedFact::Seated(began)) => {
                return Err(PageError::Failed(format!(
                    "Core's member lifecycle journal holds no retirement of the incarnation \
                     {generation} of {member} between its seat at {began} and the respawn's seat \
                     at {seat}, which names it"
                )));
            }
            None => last = after,
        }
    }
    Err(PageError::Failed(format!(
        "Core's member lifecycle journal holds no retirement of the incarnation {generation} of \
         {member} before the respawn's seat at {seat}, which names it"
    )))
}

/// The durable identity a Core member id names.
fn meta_identity(member: &meerkat_mob::AgentIdentity) -> Option<AgentIdentity> {
    AgentIdentity::parse(&crate::member_comms_id::durable_identity_for_roster_member(
        member.as_str(),
    ))
    .ok()
}

/// Whether the identities a predecessor's backlog owes, as the backlog lane
/// published them, take in `identity`; unread, they may take in any.
fn backlog_owes(
    published: &Option<BTreeMap<AgentIdentity, u64>>,
    identity: &AgentIdentity,
) -> bool {
    published
        .as_ref()
        .is_none_or(|owed| owed.contains_key(identity))
}

/// Wait until the backlog lane ran past every identity of `held`: whether it
/// did (`false` once the projection is gone).
async fn backlog_passed(
    owed: &mut watch::Receiver<Option<BTreeMap<AgentIdentity, u64>>>,
    held: &BTreeSet<AgentIdentity>,
) -> bool {
    loop {
        let pending = {
            let published = owed.borrow_and_update();
            held.iter()
                .any(|identity| backlog_owes(&published, identity))
        };
        if !pending {
            return true;
        }
        if owed.changed().await.is_err() {
            return false;
        }
    }
}

/// The runtime id the retirement hook names for `member`'s incarnation
/// `generation`.
fn incarnation_runtime_id(
    member: &meerkat_mob::AgentIdentity,
    generation: u64,
) -> Option<AgentRuntimeId> {
    AgentRuntimeId::parse(&crate::member_comms_id::public_runtime_alias(
        &meerkat_mob::ids::AgentRuntimeId::new(
            member.clone(),
            meerkat_mob::Generation::new(generation),
        ),
    ))
    .ok()
}

impl IdentityRuntime {
    /// Bind the lifecycle projection to this runtime, with the customizer the
    /// identity context that serves it carries: the context's construction
    /// does. The projection runs its tasks for a bound runtime only.
    pub(crate) fn bind_lifecycle_projection(
        self: &Arc<Self>,
        customizer: Option<Arc<dyn AgentCustomizer>>,
    ) {
        *lock(&self.lifecycle_projection.owner) = Some(Owner {
            runtime: Arc::downgrade(self),
            customizer,
            by_context: true,
        });
    }

    /// Bind the lifecycle projection to this runtime when no identity
    /// context did: the public view an embedder hands the RPC handler, and a
    /// restore without an identity context, do, so such a runtime runs the
    /// side effects of its steps. `customizer` is the one its restore builds
    /// with; without one, `after_create` goes to the runtime's own.
    pub(crate) fn adopt_lifecycle_projection(
        self: &Arc<Self>,
        customizer: Option<Arc<dyn AgentCustomizer>>,
    ) {
        let mut owner = lock(&self.lifecycle_projection.owner);
        if let Some(bound) = owner.as_mut() {
            if !bound.by_context && customizer.is_some() {
                bound.customizer = customizer;
            }
            return;
        }
        *owner = Some(Owner {
            runtime: Arc::downgrade(self),
            customizer,
            by_context: false,
        });
    }

    /// Where the lifecycle projection stands: running, stalled, off and why,
    /// and how many journal events a stopped predecessor's side effects are
    /// still owed for.
    pub fn lifecycle_projection_status(&self) -> LifecycleProjectionStatus {
        let projection = &self.lifecycle_projection;
        let stalled = |detail: String| {
            let mut status = LifecycleProjectionStatus::new(LifecycleProjectionState::Stalled);
            status.detail = Some(detail);
            status
        };
        let mut status = match projection.phase() {
            // A preparation that keeps failing reads stalled: the projection
            // runs nothing until one gets through.
            Phase::Unprepared => match projection.stalled(&[Run::Prepare]) {
                Some(detail) => stalled(detail),
                None => LifecycleProjectionStatus::new(LifecycleProjectionState::Pending),
            },
            Phase::Ready { .. } => match projection
                .stalled(&[Run::Lane(LaneKind::Live), Run::Lane(LaneKind::Backlog)])
            {
                Some(detail) => stalled(detail),
                None => LifecycleProjectionStatus::new(LifecycleProjectionState::Running),
            },
            Phase::Inactive => LifecycleProjectionStatus::new(LifecycleProjectionState::Inactive),
            Phase::Off { detail } => {
                let mut status = LifecycleProjectionStatus::new(LifecycleProjectionState::Off);
                status.detail = Some(detail);
                status
            }
        };
        status.owed_events = projection.owed_events();
        status
    }

    /// One page of the lifecycle side effects the projection recorded as
    /// failed, oldest first: at most `limit` of them, after the first
    /// `skip`. The projection keeps the latest 1024 of the mob's: each start
    /// removes the older ones, and so does a run after every 256 it records.
    pub async fn lifecycle_effect_failures(
        &self,
        skip: usize,
        limit: usize,
    ) -> Result<Vec<LifecycleEffectFailure>, crate::runtime::MetadataStoreError> {
        let (store, mob_id) = self.identity_record_store();
        store.lifecycle_effect_failures(&mob_id, skip, limit).await
    }

    /// Read the projection's cursor, or start it at the journal's head when
    /// the store holds none for the mob's current incarnation; the events a
    /// stopped predecessor left behind its cursor become the backlog. Called
    /// before every step Meta asks Core for, so every such step is
    /// projected; cheap once prepared. A candidate launch and a runtime
    /// without a session bridge project nothing; a bridge that cannot read
    /// Core's journal, or Core's standing of an identity's member, turns the
    /// projection off. A failure says whether a cursor is stored already,
    /// and counts toward the stall the status reports.
    pub(super) async fn prepare_lifecycle_projection(&self) -> Result<(), UnpreparedProjection> {
        let projection = &self.lifecycle_projection;
        if !matches!(projection.phase(), Phase::Unprepared) {
            return Ok(());
        }
        let _preparing = projection.preparing.lock().await;
        if !matches!(projection.phase(), Phase::Unprepared) {
            return Ok(());
        }
        let prepared = self.prepare_lifecycle_projection_locked().await;
        projection.note_run(
            Run::Prepare,
            prepared
                .as_ref()
                .err()
                .map(|unprepared| unprepared.detail.as_str()),
        );
        prepared
    }

    /// [`Self::prepare_lifecycle_projection`], under its lock.
    async fn prepare_lifecycle_projection_locked(&self) -> Result<(), UnpreparedProjection> {
        let projection = &self.lifecycle_projection;
        if self.is_candidate_launch() {
            projection.set_phase(Phase::Inactive);
            return Ok(());
        }
        let Some(bridge) = self.bridge.as_ref() else {
            projection.set_phase(Phase::Inactive);
            return Ok(());
        };
        // The stored cursor first: once one of the mob's current incarnation
        // is stored, a step Core journals lies past it whatever else fails
        // here, so a declaration goes ahead.
        let (store, mob_id) = self.identity_record_store();
        let stored = store
            .lifecycle_projection_cursor(&mob_id)
            .await
            .map_err(|error| UnpreparedProjection {
                detail: format!("reading the lifecycle projection's cursor: {error}"),
                cursor_stored: false,
            })?;
        let head = match bridge.member_lifecycle_journal_head().await {
            Ok(head) => head,
            Err(BridgeError::Unsupported { .. }) => {
                self.turn_lifecycle_projection_off(
                    "read the head of Core's member lifecycle journal",
                );
                return Ok(());
            }
            Err(error) => {
                // Without the head, the bridge's own answer says which
                // incarnation of the mob runs: a cursor of another one (the
                // mob was recreated since), or one the bridge cannot place,
                // makes no step safe.
                let current = bridge.mob_incarnation();
                return Err(UnpreparedProjection {
                    detail: format!("reading the head of Core's member lifecycle journal: {error}"),
                    cursor_stored: stored.as_ref().is_some_and(|stored| {
                        current.as_deref() == Some(stored.incarnation.as_str())
                    }),
                });
            }
        };
        let cursor_stored = stored
            .as_ref()
            .is_some_and(|stored| stored.incarnation == head.incarnation);
        let unprepared = |detail: String| UnpreparedProjection {
            detail,
            cursor_stored,
        };
        // A bridge that reads the head may still read no page.
        match bridge.member_lifecycle_journal_page(head.cursor, 1).await {
            Ok(_) => {}
            Err(BridgeError::Unsupported { .. }) => {
                self.turn_lifecycle_projection_off(
                    "read the pages of Core's member lifecycle journal",
                );
                return Ok(());
            }
            Err(error) => {
                return Err(unprepared(format!(
                    "reading Core's member lifecycle journal after its head: {error}"
                )));
            }
        }
        // Nor, perhaps, Core's standing of an identity's member: the read of
        // any identity's says whether the bridge reads it. A read that fails
        // otherwise is read again where a page needs it.
        let probe = AgentIdentity::parse(STANDING_PROBE).map_err(|error| {
            unprepared(format!(
                "the identity Core's standing is first read for: {error}"
            ))
        })?;
        if let Err(BridgeError::Unsupported { .. }) = bridge.member_standing(&probe).await {
            self.turn_lifecycle_projection_off("read Core's standing of an identity's member");
            return Ok(());
        }
        // With no cursor yet (a new mob, or one an earlier release ran, which
        // owed its side effects in its own process), or one of an earlier
        // incarnation of the mob, whose journal is gone, the projection
        // starts at the journal's head.
        let mut record = Record {
            cursor: head.cursor,
            ..Record::default()
        };
        if let Some(stored) = stored
            && stored.incarnation == head.incarnation
        {
            record.uncleared = stored.uncleared.into_iter().collect();
            if stored.cursor > head.cursor {
                // A mob store older than the cursor: what the cursor names
                // past the head is gone.
                tracing::warn!(
                    runtime_instance_id = %self.runtime_instance_id,
                    stored = stored.cursor,
                    head = head.cursor,
                    "the lifecycle projection's cursor is past the head of Core's journal; the \
                     projection starts at the head"
                );
            } else {
                record.backlog = stored.backlog;
                if stored.cursor < head.cursor {
                    // What a stopped predecessor still owed: it runs in the
                    // background.
                    record
                        .backlog
                        .push(LifecycleProjectionBacklog::new(stored.cursor, head.cursor));
                }
            }
        }
        // Which identities a backlog owes is read when a lane first needs
        // it; with no backlog, it owes none.
        let nothing_owed = record.backlog.is_empty();
        *lock(&projection.record) = record;
        self.write_lifecycle_record(&head.incarnation)
            .await
            .map_err(unprepared)?;
        *projection.live.lock().await = Lane {
            cursor: head.cursor,
            ..Lane::default()
        };
        projection
            .owed
            .send_replace(nothing_owed.then(BTreeMap::new));
        projection.set_phase(Phase::Ready {
            incarnation: head.incarnation.clone(),
        });
        self.clear_uncleared_lifecycle_intents().await;
        self.sweep_stale_lifecycle_intents(&head.incarnation).await;
        self.prune_lifecycle_effect_failures().await;
        Ok(())
    }

    /// The projection is off: the session bridge cannot `read`. Reported
    /// once.
    fn turn_lifecycle_projection_off(&self, read: &str) {
        let detail = format!(
            "the session bridge cannot {read}, so no lifecycle side effect runs: no customizer \
             after_create, no retirement hook, no distillation or exit interview of a retired \
             incarnation. Implement SessionBridge::member_lifecycle_journal_head and \
             member_lifecycle_journal_page, the binding reads and member_standing, or forward \
             them to Meta's MobSessionBridge"
        );
        {
            let mut phase = lock(&self.lifecycle_projection.phase);
            if matches!(*phase, Phase::Off { .. }) {
                return;
            }
            *phase = Phase::Off {
                detail: detail.clone(),
            };
        }
        self.emit_error(ErrorEvent::LifecycleProjectionOff { detail });
    }

    /// Start the projection's tasks for a bound runtime that is not shutting
    /// down: the live one, once, which prepares the projection at each sweep
    /// until a preparation gets through; the backlog one while a
    /// predecessor's side effects are owed.
    pub(crate) fn start_lifecycle_projection(&self) {
        let projection = &self.lifecycle_projection;
        if *projection.stopping.borrow()
            || matches!(projection.phase(), Phase::Inactive | Phase::Off { .. })
        {
            return;
        }
        let Some(owner) = lock(&projection.owner).clone() else {
            return;
        };
        {
            let mut task = lock(&projection.live_task);
            if task.is_none() {
                let kick = Arc::clone(&projection.kick);
                let mut stopping = projection.stopping.subscribe();
                let runtime = owner.runtime.clone();
                *task = Some(tokio::spawn(async move {
                    loop {
                        let Some(identities) = runtime.upgrade() else {
                            return;
                        };
                        // A preparation that failed is tried again here, so a
                        // step that went ahead past a stored cursor is
                        // projected without waiting for another step.
                        if let Err(error) = identities.prepare_lifecycle_projection().await {
                            tracing::warn!(
                                runtime_instance_id = %identities.runtime_instance_id,
                                %error,
                                "the lifecycle projection could not be prepared; it is tried \
                                 again at the next sweep"
                            );
                        }
                        let mut held = None;
                        match identities.lifecycle_projection.phase() {
                            Phase::Ready { .. } => {
                                if let Some(LaneEnd::Held(held_identities)) =
                                    identities.run_logged_lifecycle_lane(LaneKind::Live).await
                                {
                                    held = Some(held_identities);
                                }
                                // The backlog task, for a backlog the
                                // preparation found.
                                identities.start_lifecycle_projection();
                            }
                            Phase::Unprepared => {}
                            Phase::Inactive | Phase::Off { .. } => return,
                        }
                        let mut owed = identities.lifecycle_projection.owed.subscribe();
                        drop(identities);
                        if *stopping.borrow() {
                            return;
                        }
                        match held {
                            // A page held for a predecessor's backlog runs
                            // again once the backlog ran past every identity
                            // it held, or at the next sweep; the steps
                            // journaled after it follow it.
                            Some(held) => tokio::select! {
                                passed = backlog_passed(&mut owed, &held) => {
                                    if !passed {
                                        return;
                                    }
                                }
                                () = tokio::time::sleep(SWEEP_INTERVAL) => {}
                                changed = stopping.changed() => {
                                    if changed.is_err() {
                                        return;
                                    }
                                }
                            },
                            None => tokio::select! {
                                () = kick.notified() => {}
                                () = tokio::time::sleep(SWEEP_INTERVAL) => {}
                                changed = stopping.changed() => {
                                    if changed.is_err() {
                                        return;
                                    }
                                }
                            },
                        }
                    }
                }));
            }
        }
        if !matches!(projection.phase(), Phase::Ready { .. }) || projection.owed_events() == 0 {
            return;
        }
        let mut task = lock(&projection.backlog_task);
        if task.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        let mut stopping = projection.stopping.subscribe();
        let runtime = owner.runtime;
        *task = Some(tokio::spawn(async move {
            loop {
                let Some(identities) = runtime.upgrade() else {
                    return;
                };
                let drained = matches!(
                    identities
                        .run_logged_lifecycle_lane(LaneKind::Backlog)
                        .await,
                    Some(LaneEnd::Reached)
                ) && identities.lifecycle_projection.owed_events() == 0;
                let off = !matches!(identities.lifecycle_projection.phase(), Phase::Ready { .. });
                drop(identities);
                if drained || off || *stopping.borrow() {
                    return;
                }
                tokio::select! {
                    () = tokio::time::sleep(SWEEP_INTERVAL) => {}
                    changed = stopping.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                }
            }
        }));
    }

    /// A step Meta asked Core for was journaled: wake the projection, and
    /// start it when it is bound and has not started yet.
    pub(super) fn kick_lifecycle_projection(&self) {
        self.lifecycle_projection.kick.notify_one();
        self.start_lifecycle_projection();
    }

    /// Run the side effects of every lifecycle step Core journaled since this
    /// process started, here: the live lane reaches the journal's head
    /// before this answers, or stops at a failure, which is logged and read
    /// again at its next sweep. What a stopped predecessor still owed runs
    /// in the background, and never holds this up: a page with side effects
    /// of an identity that backlog still owes is left to the live task,
    /// which runs it once the backlog ran past that identity, and the steps
    /// journaled after it follow it there. Never call it from a retirement
    /// hook or a customizer's `after_create`: it would wait for the side
    /// effect that is running it.
    pub(crate) async fn settle_lifecycle_projection(&self) {
        if let Err(error) = self.prepare_lifecycle_projection().await {
            tracing::warn!(
                runtime_instance_id = %self.runtime_instance_id,
                %error,
                "the lifecycle projection could not be prepared; it is tried again at its next \
                 sweep or its next step"
            );
            self.start_lifecycle_projection();
            return;
        }
        self.run_logged_lifecycle_lane(LaneKind::Live).await;
        // The live task takes up a page this run held.
        self.kick_lifecycle_projection();
    }

    /// Stop the projection at a shutdown: its live task reaches the journal's
    /// head once more and ends, and the backlog task ends at its next page,
    /// by `deadline` at the latest. What they did not reach runs at the next
    /// start, from the record the store holds.
    pub(crate) async fn stop_lifecycle_projection(&self, deadline: tokio::time::Instant) {
        let projection = &self.lifecycle_projection;
        projection.stopping.send_replace(true);
        projection.kick.notify_one();
        let mut tasks = Vec::new();
        tasks.extend(lock(&projection.live_task).take());
        tasks.extend(lock(&projection.backlog_task).take());
        let mut unfinished = 0_usize;
        for mut task in tasks {
            if tokio::time::timeout_at(deadline, &mut task).await.is_err() {
                unfinished += 1;
                task.abort();
                let _ = task.await;
            }
        }
        if unfinished > 0 {
            tracing::warn!(
                runtime_instance_id = %self.runtime_instance_id,
                unfinished,
                "the lifecycle projection did not finish within its share of the shutdown's \
                 window; what it did not reach runs at the next start"
            );
        }
    }

    /// Before Core is asked for a step that ends `identity`'s live
    /// incarnation (`verb`): record what the step owes, keyed by that
    /// incarnation, with `asked_after`, the head of Core's journal the step
    /// read before it asks Core (or the earlier head of a rotation's record
    /// it replaces, [`kept_head`]), and, when its retirement owes the
    /// retirement hook ([`intent_cause`] names a cause for `verb`), keep the
    /// incarnation as the hook reads it. A reset or a delete of an identity
    /// whose last incarnation Core had already retired records what it owes
    /// for that incarnation too, read at the fresh life Core seats after it.
    /// `None` when Core holds no incarnation of the identity's that the step
    /// ends or follows, so the step owes the identity nothing. Refused typed,
    /// with nothing asked of Core, when the record cannot be written.
    pub(super) async fn prepare_lifecycle_retirement(
        &self,
        identity: &AgentIdentity,
        verb: LifecycleEffectVerb,
        asked_after: Option<u64>,
    ) -> Result<Option<PreparedRetirement>, IdentityRuntimeError> {
        let binding = self.core_last_binding(identity).await?;
        self.prepare_lifecycle_retirement_of(identity, binding, verb, asked_after)
            .await
    }

    /// [`Self::prepare_lifecycle_retirement`] of `binding`, the identity's
    /// last binding the step itself read, so the step and its record read
    /// Core's liveness once.
    pub(super) async fn prepare_lifecycle_retirement_of(
        &self,
        identity: &AgentIdentity,
        binding: Option<meerkat_mob::MemberBinding>,
        verb: LifecycleEffectVerb,
        asked_after: Option<u64>,
    ) -> Result<Option<PreparedRetirement>, IdentityRuntimeError> {
        // A member a host made directly on the mob under the identity's
        // member id is not the identity's: its end owes the identity
        // nothing.
        let Some(binding) =
            binding.filter(|binding| binding_spawned_for_identity(binding, identity))
        else {
            return Ok(None);
        };
        // An incarnation Core had already retired owes only a reset's or a
        // delete's memory side effects, at the fresh life the step seats.
        let predecessor_retired = !binding.is_live();
        if predecessor_retired
            && !matches!(
                verb,
                LifecycleEffectVerb::Reset | LifecycleEffectVerb::Delete
            )
        {
            return Ok(None);
        }
        let generation = binding.generation().get();
        let session_id = binding.session_id().cloned();
        let retiring = match intent_cause(verb) {
            Some(cause) if !predecessor_retired => {
                self.retiring_member(identity, &binding, cause).await
            }
            _ => None,
        };
        let recorded = self
            .record_lifecycle_effect_intent(
                identity,
                IntentOf {
                    generation,
                    verb,
                    session_id,
                    asked_after,
                    predecessor_retired,
                },
            )
            .await
            .map_err(|detail| IdentityRuntimeError::IdentityHistoryUnavailable {
                identity: identity.clone(),
                detail: format!(
                    "nothing was asked of Core: the side effects the step owes could not be \
                     recorded ({detail})"
                ),
            })?;
        if let Some(member) = retiring.clone() {
            self.lifecycle_projection.stash_retiring(member);
        }
        Ok(Some(PreparedRetirement {
            identity: identity.clone(),
            generation,
            verb,
            predecessor_retired,
            recorded,
            retiring,
        }))
    }

    /// Core answered the step `prepared` prepared: a registration still
    /// current now was not ended by it, so the hook will name none; then wake
    /// the projection.
    pub(super) async fn settle_lifecycle_retirement(&self, prepared: Option<PreparedRetirement>) {
        if let Some(PreparedRetirement {
            retiring: Some(member),
            ..
        }) = prepared
        {
            let mut retiring = Some(member);
            self.settle_retired_registration(&mut retiring).await;
            if let Some(member) = retiring {
                self.lifecycle_projection.refine_retiring(member);
            }
        }
        self.kick_lifecycle_projection();
    }

    /// Nothing of the step `prepared` prepared reached Core: the step was
    /// not asked of Core, or Core's journal holds no fact of the identity's
    /// member after the head the step read before it asked. Its record goes,
    /// the one an earlier step recorded for the same incarnation is put back,
    /// and what this process kept of it goes: a batch it settled is handed
    /// back to the session, which goes on ([`Self::hand_back_owed_compaction`];
    /// a delete's within its bound, since the retry its refusal invites
    /// drops the session's scope).
    pub(super) async fn abandon_lifecycle_retirement(&self, prepared: Option<PreparedRetirement>) {
        let Some(prepared) = prepared else {
            return;
        };
        let _ = self
            .lifecycle_projection
            .take_retiring(&prepared.identity, prepared.generation);
        self.hand_back_owed_compaction(
            &prepared.identity,
            prepared.generation,
            prepared.verb == LifecycleEffectVerb::Delete,
        )
        .await;
        // The key reads the whole step, so it is taken before `recorded`
        // moves out of it.
        let key = prepared.key();
        let Some(earlier) = prepared.recorded else {
            return;
        };
        let (store, mob_id) = self.identity_record_store();
        let restored = match earlier {
            Some(earlier) => store.set_lifecycle_effect_intent(&earlier).await,
            None => store.clear_lifecycle_effect_intent(&mob_id, &key).await,
        };
        if let Err(error) = restored {
            tracing::warn!(
                identity = %prepared.identity,
                generation = prepared.generation,
                %error,
                "the lifecycle effect intent of a step Core refused could not be taken back; \
                 the next step that ends the same incarnation records its own in its place"
            );
        }
    }

    /// A step, or a declaration, that would have ended `identity`'s
    /// incarnation `generation` did not end it, so the session goes on: a
    /// batch settled for it, or one its memory already holds (Core's
    /// settle, or an earlier finalization, published it, so nothing is
    /// owed in Core any more), is harvested as its live compaction's would
    /// have been. With `awaited` the harvest ends, within its bound, before
    /// this answers; otherwise it runs detached. A batch still owed in Core
    /// (the settle failed or answered busy) stays owed to the session's
    /// next settle or wake.
    pub(super) async fn hand_back_owed_compaction(
        &self,
        identity: &AgentIdentity,
        generation: u64,
        awaited: bool,
    ) {
        let harvest = match self
            .lifecycle_projection
            .take_owed_compaction(identity, generation)
        {
            Some(OwedCompaction::Batch {
                session_key,
                discards,
            }) => Some((session_key, Some(discards))),
            Some(OwedCompaction::Fallback {
                published: Some(session_key),
                ..
            }) => Some((session_key, None)),
            Some(OwedCompaction::Fallback {
                published: None, ..
            })
            | None => None,
        };
        let Some((session_key, discards)) = harvest else {
            return;
        };
        let Some(memory) = self.agent_memory.read().await.clone() else {
            return;
        };
        if !awaited {
            memory.spawn_compaction_harvest(identity, &session_key, discards);
            return;
        }
        if let Err(error) = memory
            .harvest_compaction_within_bound(identity, &session_key, discards, true, None)
            .await
        {
            // A step's answer waits for this harvest, so it does not wait
            // for the budget: a denial gives the run up, reported as a run
            // the budget skipped.
            if let DistillerRunError::Busy(denied) = &error {
                memory.report_budget_denied(denied);
            }
            // The session goes on: what it holds is read again, whether the
            // harvest failed or the realm's background budget did not admit
            // it.
            tracing::warn!(
                %identity,
                session_key = %session_key,
                %error,
                "the compaction harvest of a session a refused step keeps did not harvest it; \
                 the session's next compaction or retirement reads its memory again"
            );
        }
    }

    /// Settle the compaction projections `identity`'s current session
    /// still owes, before a step asks Core to end that session
    /// ([`SessionBridge::settle_owed_compaction_projections`]): Core
    /// finalizes each owed memory batch cold into the session's memory and
    /// answers it. Answers what the step hands over ([`OwedSettle`]):
    /// - the batch, when every settled projection came back with its
    ///   entries;
    /// - the session's memory, when a settled projection came back with
    ///   none (an earlier finalization published it): one harvest reads
    ///   every projection's discards from it, so a step never harvests
    ///   both;
    /// - the session's memory once Core ended the session, when the settle
    ///   failed or answered busy: Core's rotation onto a fresh session (a
    ///   reset, a role move, a delete) publishes the batch there when its
    ///   own settle of the session it leaves succeeds; a plain retirement
    ///   (the roster's unlisting) leaves the batch owed in Core, for the
    ///   session's next settle or wake, and the read finds none of it;
    /// - nothing, when nothing is owed, when Core hosts the session live
    ///   (its live agent finalizes the projection at its boundary, or
    ///   Core's rotation settles it after its archive; the retirement's
    ///   harvest reads the session's memory), when no Distiller is wired,
    ///   or when the bridge has no settle.
    async fn settle_owed_compaction(&self, identity: &AgentIdentity) -> OwedSettle {
        let Some(memory) = self.agent_memory.read().await.clone() else {
            return OwedSettle::Nothing;
        };
        if !memory.distills() {
            return OwedSettle::Nothing;
        }
        let Some(bridge) = self.bridge.as_ref() else {
            return OwedSettle::Nothing;
        };
        match bridge.settle_owed_compaction_projections(identity).await {
            Ok(meerkat_session::OwedCompactionSettlement::Settled { projections }) => {
                let Some(session_key) = projections
                    .first()
                    .map(|settled| settled.projection.session_id().to_string())
                else {
                    return OwedSettle::Nothing;
                };
                if projections.iter().any(|settled| settled.entries.is_empty()) {
                    return OwedSettle::Published { session_key };
                }
                OwedSettle::Batch {
                    session_key,
                    discards: projections
                        .into_iter()
                        .flat_map(|settled| settled.entries)
                        .map(DiscardEntry::from_record)
                        .collect(),
                }
            }
            Ok(meerkat_session::OwedCompactionSettlement::Live) => {
                tracing::debug!(
                    %identity,
                    "Core hosts the session live: its agent finalizes an owed compaction, or \
                     Core's rotation settles it as it ends the session, and the retirement's \
                     harvest reads it from the session's memory"
                );
                OwedSettle::Nothing
            }
            Ok(_) | Err(BridgeError::Unsupported { .. }) => OwedSettle::Nothing,
            Err(error) => {
                tracing::warn!(
                    %identity,
                    %error,
                    "the owed compaction settle failed; a rotation's own settle in Core \
                     publishes the batch as it ends the session, and the retirement then \
                     harvests it from the session's memory (a plain retirement leaves it owed)"
                );
                OwedSettle::Unsettled
            }
        }
    }

    /// [`Self::settle_owed_compaction`] for a step that ends a live
    /// incarnation whose retirement owes side effects (`prepared`): what it
    /// answers waits for them, and the lifecycle projection's retirement
    /// harvests a settled batch in place of a read of the session's memory.
    pub(super) async fn settle_owed_compaction_for_retirement(
        &self,
        identity: &AgentIdentity,
        prepared: Option<&PreparedRetirement>,
    ) {
        if let Some(generation) = prepared.and_then(PreparedRetirement::live_generation) {
            self.settle_owed_compaction_of_incarnation(identity, generation)
                .await;
        }
    }

    /// [`Self::settle_owed_compaction`] for `identity`'s live incarnation
    /// `generation`, which a step or a declaration asks Core to end: what
    /// it answers waits for that incarnation's retirement, whose side
    /// effects harvest it ([`Self::hand_back_owed_compaction`] when Core
    /// does not end it). Answers whether anything was kept.
    pub(super) async fn settle_owed_compaction_of_incarnation(
        &self,
        identity: &AgentIdentity,
        generation: u64,
    ) -> bool {
        let owed = match self.settle_owed_compaction(identity).await {
            OwedSettle::Nothing => return false,
            OwedSettle::Batch {
                session_key,
                discards,
            } => OwedCompaction::Batch {
                session_key,
                discards,
            },
            OwedSettle::Published { session_key } => OwedCompaction::Fallback {
                failed: None,
                published: Some(session_key),
            },
            OwedSettle::Unsettled => OwedCompaction::Fallback {
                failed: None,
                published: None,
            },
        };
        self.lifecycle_projection
            .stash_owed_compaction(identity, generation, owed);
        true
    }

    /// The harvest of the compactions the retired session holds, in the
    /// retirement's side effects: the batch the step's settle answered, or
    /// a read of the session's compaction discards from its memory. Once
    /// Core ended the session, that memory holds what the session still
    /// owed only when Core's rotation, which settles the session it leaves
    /// after its archive, settled it: a settle that failed or ran past the
    /// retirement's deadline, and the roster's unlisting, which is no
    /// rotation, leave the batch owed in Core, and the read finds none of
    /// it. A harvest the realm's agent memory background budget does not
    /// admit was not attempted: it waits for the budget
    /// ([`bounded_admitted`]), the batch's and its fallback's together at
    /// most the side effect's budget wait, and one the budget still did not
    /// admit by then is given up ([`Self::give_up_on_a_busy_budget`]). A
    /// harvest that fails (a timeout, a failed read or extraction) is
    /// recorded as a failed compaction harvest, under a key of its own
    /// (apart from the retirement's distillation), and leaves one fallback
    /// harvest owed, attempted like the other side effects (at most
    /// [`EFFECT_ATTEMPTS`] times, each within its bound): a fallback that
    /// still fails replaces that record, so does one the budget kept from
    /// running (its record then counts the batch's attempt and names its
    /// failure), and one that harvested the discards removes it, so no
    /// record stands for a harvest that was made good. Only a failure to
    /// record, or the projection's stop while the harvest waits for the
    /// budget (over a durable metadata store the page then runs again at the
    /// next start), fails the page.
    #[allow(clippy::too_many_arguments)]
    async fn harvest_owed_compaction(
        &self,
        identity: &AgentIdentity,
        retirement: &Retirement,
        session_key: &str,
        memory: &super::AgentMemoryRuntimeInjector,
        owed_compaction: OwedCompaction,
        owed: Owed<'_>,
        limits: EffectLimits,
    ) -> Result<(), String> {
        // The batch's harvest and its fallback wait for the budget until
        // then, together.
        let wait_until = tokio::time::Instant::now() + limits.budget_wait;
        let admits = move |wait: Duration| self.budget_admits(memory, wait);
        let harvest_failure =
            |attempts: u32, error: String, cause: LifecycleEffectFailureCause| FailedEffect {
                identity,
                member: &retirement.member,
                generation: retirement.generation,
                session: retirement.session.as_ref(),
                effect: LifecycleEffectKind::CompactionHarvest,
                attempts,
                error,
                cause,
            };
        // No life resumes the retired session: its harvest fires no
        // compaction follow-up.
        let earlier = match owed_compaction {
            OwedCompaction::Batch {
                session_key: batch_session,
                discards,
            } => {
                // Attempted once, once the budget admits it.
                let batch = bounded_admitted(
                    EffectLimits {
                        attempts: 1,
                        ..limits
                    },
                    wait_until,
                    |reserved| {
                        let (session, discards) = (batch_session.as_str(), discards.clone());
                        async move {
                            memory
                                .harvest_compaction_within_bound(
                                    identity,
                                    session,
                                    Some(discards),
                                    false,
                                    reserved,
                                )
                                .await
                        }
                    },
                    admits,
                )
                .await;
                match batch.outcome {
                    Ok(()) => return Ok(()),
                    // The budget did not admit it within the harvest's
                    // wait, which leaves its fallback none. Attempted once,
                    // no attempt of it failed before.
                    Err(Unanswered::Busy { denied, .. }) => {
                        let unrun = harvest_failure(
                            batch.attempts,
                            format!(
                                "the realm's background budget did not admit the harvest of \
                                 the settled compaction batch within {} ms: {denied}",
                                limits.budget_wait.as_millis()
                            ),
                            LifecycleEffectFailureCause::BudgetBusy,
                        );
                        return self
                            .give_up_on_a_busy_budget(owed, &unrun, memory, &denied)
                            .await;
                    }
                    Err(Unanswered::Stopped) => {
                        return Err(stopped_waiting(LifecycleEffectKind::CompactionHarvest));
                    }
                    Err(Unanswered::Failed(error)) => Some(error),
                }
            }
            OwedCompaction::Fallback { failed, .. } => failed,
        };
        let recorded = match earlier.as_deref() {
            Some(error) => {
                let failed = harvest_failure(
                    1,
                    format!(
                        "the harvest of the settled compaction batch failed ({error}); a \
                         fallback harvest of the session's memory follows"
                    ),
                    LifecycleEffectFailureCause::Failed,
                );
                self.record_lifecycle_effect_failure(owed, &failed).await?;
                self.report_lifecycle_effect_failure(&failed);
                Some(failed)
            }
            None => None,
        };
        let fallback = bounded_admitted(
            limits,
            wait_until,
            move |reserved| async move {
                memory
                    .harvest_compaction_within_bound(identity, session_key, None, false, reserved)
                    .await
            },
            admits,
        )
        .await;
        match (fallback.outcome, recorded) {
            (Err(Unanswered::Failed(error)), _) => {
                let failed = harvest_failure(
                    fallback.attempts,
                    format!(
                        "the fallback harvest of the compactions the session's memory holds \
                         failed: {error}"
                    ),
                    LifecycleEffectFailureCause::Failed,
                );
                self.record_lifecycle_effect_failure(owed, &failed).await?;
                self.report_lifecycle_effect_failure(&failed);
            }
            (
                Err(Unanswered::Busy {
                    denied,
                    failed: fallback_failed,
                }),
                _,
            ) => {
                let within = limits.budget_wait.as_millis();
                let unrun = match fallback_failed {
                    // An attempt of the fallback ran and failed before the
                    // budget kept its next one from running: the record
                    // names that failure too.
                    Some(error) => format!(
                        "the fallback harvest of the compactions the session's memory holds \
                         failed ({error}), and the realm's background budget did not admit its \
                         next attempt within {within} ms: {denied}"
                    ),
                    None => format!(
                        "the realm's background budget did not admit the fallback harvest of the \
                         compactions the session's memory holds within {within} ms: {denied}"
                    ),
                };
                // The record replaces the batch's failure, when there was
                // one: it says so, and counts the batch's attempt.
                let (attempts, error) = match earlier.as_deref() {
                    Some(failed) => (
                        fallback.attempts + 1,
                        format!(
                            "the harvest of the settled compaction batch failed ({failed}), \
                             and {unrun}"
                        ),
                    ),
                    None => (fallback.attempts, unrun),
                };
                let unrun =
                    harvest_failure(attempts, error, LifecycleEffectFailureCause::BudgetBusy);
                self.give_up_on_a_busy_budget(owed, &unrun, memory, &denied)
                    .await?;
            }
            (Err(Unanswered::Stopped), _) => {
                return Err(stopped_waiting(LifecycleEffectKind::CompactionHarvest));
            }
            // The fallback harvested the discards: the earlier failure's
            // record goes.
            (Ok(()), Some(recorded)) => self.clear_lifecycle_effect_failure(&recorded).await,
            (Ok(()), None) => {}
        }
        Ok(())
    }

    /// Wait until the realm's background budget admits a run of `memory`'s
    /// distiller, at most `wait`, and take that run for the caller's next
    /// attempt; or end at once when the projection stops, since a shutdown
    /// does not wait for the budget.
    async fn budget_admits(
        &self,
        memory: &super::AgentMemoryRuntimeInjector,
        wait: Duration,
    ) -> Result<Option<BudgetPermit>, Unadmitted> {
        let mut stopping = self.lifecycle_projection.stopping.subscribe();
        tokio::select! {
            admitted = memory.until_budget_admits(wait) => admitted.map_err(Unadmitted::Busy),
            Ok(_) = stopping.wait_for(|stop| *stop) => Err(Unadmitted::Stopped),
        }
    }

    /// Give `unrun` up, a side effect the realm's background budget did not
    /// admit within its wait: the denial that gave it up is reported as a
    /// run the budget skipped (its warning and `memory.budget.denied`), and
    /// the side effect is recorded and reported with the cause
    /// `budget_busy`. Only a failure to record fails the page.
    async fn give_up_on_a_busy_budget(
        &self,
        owed: Owed<'_>,
        unrun: &FailedEffect<'_>,
        memory: &super::AgentMemoryRuntimeInjector,
        denied: &BudgetDenied,
    ) -> Result<(), String> {
        memory.report_budget_denied(denied);
        self.record_lifecycle_effect_failure(owed, unrun).await?;
        self.report_lifecycle_effect_failure(unrun);
        Ok(())
    }

    /// The incarnation of each registered identity a complete roster of
    /// `specs` does not list, as the retirement hook reads it, kept for the
    /// projection before Core is asked: Core's seal may retire it (cause
    /// `Unlisted`), and the registration its session holds is read now,
    /// before that retirement ends it, as for a retire Meta asks for. The
    /// step holds these identities' lifecycle locks, so the projection takes
    /// what is kept once the step answered. Nothing is read when no
    /// retirement hook is installed, and nothing for an identity the roster
    /// does not hold: a roster pass acts only on the names the roster
    /// declares.
    pub(super) async fn keep_unlisting_incarnations(
        &self,
        specs: &[DurableAgentSpec],
    ) -> Vec<RetiredIdentityMember> {
        if self.retired_member_observer().is_none() {
            return Vec::new();
        }
        let listed = specs
            .iter()
            .map(|spec| &spec.identity)
            .collect::<BTreeSet<_>>();
        let unlisted = self
            .entries
            .read()
            .await
            .keys()
            .filter(|identity| !listed.contains(identity))
            .cloned()
            .collect::<Vec<_>>();
        let unlisted = self.roster_held(unlisted).await;
        let mut kept = Vec::new();
        for identity in unlisted {
            match self
                .retiring_incarnation(&identity, RetiredIdentityCause::Unlisted)
                .await
            {
                Ok(Some(member)) => {
                    self.lifecycle_projection.stash_retiring(member.clone());
                    kept.push(member);
                }
                Ok(None) => {}
                Err(error) => tracing::debug!(
                    %identity,
                    %error,
                    "the incarnation a complete roster may unlist did not read; its retirement \
                     hook names no registration"
                ),
            }
        }
        kept
    }

    /// What becomes of the incarnations [`Self::keep_unlisting_incarnations`]
    /// kept once Core answered the roster (`unlisted`, what its seal did): one
    /// Core retired keeps its record, its registration settled as a retire's
    /// is; any other is taken back.
    pub(super) async fn settle_unlisting_incarnations(
        &self,
        kept: Vec<RetiredIdentityMember>,
        unlisted: &BTreeMap<AgentIdentity, UnlistedIdentityAnswer>,
    ) {
        for member in kept {
            if matches!(
                unlisted.get(&member.identity),
                Some(UnlistedIdentityAnswer::Retired)
            ) {
                let mut retiring = Some(member);
                self.settle_retired_registration(&mut retiring).await;
                if let Some(member) = retiring {
                    self.lifecycle_projection.refine_retiring(member);
                }
            } else {
                let _ = self
                    .lifecycle_projection
                    .take_retiring(&member.identity, member.generation);
            }
        }
    }

    /// The incarnation of the mob whose journal the lifecycle projection
    /// reads, once the projection is prepared
    /// ([`Self::prepare_lifecycle_projection`]); `None` before that, and
    /// where no projection runs.
    pub(super) fn lifecycle_mob_incarnation(&self) -> Option<String> {
        match self.lifecycle_projection.phase() {
            Phase::Ready { incarnation } => Some(incarnation),
            Phase::Unprepared | Phase::Inactive | Phase::Off { .. } => None,
        }
    }

    /// The cursor of the head of Core's member lifecycle journal, read
    /// before a step of `identity` asks Core for anything, so the step can
    /// read after a failure whether any of it reached Core
    /// ([`Self::lifecycle_step_reach`]). `None` without a session bridge, or
    /// over a bridge without the journal reads. A head that does not read
    /// otherwise refuses the step, retryable, before Core is asked: a
    /// failure of the step could not be told apart from one that reached
    /// Core.
    pub(super) async fn lifecycle_journal_head(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<u64>, IdentityRuntimeError> {
        let Some(bridge) = self.bridge.as_ref() else {
            return Ok(None);
        };
        match bridge.member_lifecycle_journal_head().await {
            Ok(head) => Ok(Some(head.cursor)),
            Err(BridgeError::Unsupported { .. }) => Ok(None),
            Err(error) => Err(IdentityRuntimeError::IdentityHistoryUnavailable {
                identity: identity.clone(),
                detail: format!(
                    "nothing was asked of Core: the head of Core's member lifecycle journal did \
                     not read ({error})"
                ),
            }),
        }
    }

    /// Whether any of a step of `identity` that failed reached Core: the
    /// fact the step writes first (`first`), which Core journaled after
    /// `asked_after`, the head the step read before it asked Core. Core
    /// journals a step's facts before it answers the step, so the journal
    /// is read up to its head as it stands now. Another fact of the member,
    /// the end of an operation that started before that head, says nothing
    /// of the step. The projection reads the step's record by the same
    /// predicate ([`step_reached`]).
    pub(super) async fn lifecycle_step_reach(
        &self,
        identity: &AgentIdentity,
        asked_after: Option<u64>,
        first: StepFirstFact,
    ) -> StepReach {
        let (Some(bridge), Some(after)) = (self.bridge.as_ref(), asked_after) else {
            return StepReach::Unknown;
        };
        let unread = |error: BridgeError| {
            tracing::debug!(
                %identity,
                %error,
                "Core's member lifecycle journal did not read after a failed step; the step \
                 keeps what it recorded"
            );
            StepReach::Unknown
        };
        let head = match bridge.member_lifecycle_journal_head().await {
            Ok(head) => head.cursor,
            Err(error) => return unread(error),
        };
        // A head behind the one the step read is another journal's: the mob
        // was created again since.
        if head < after {
            return StepReach::Unknown;
        }
        let member = crate::member_comms_id::roster_member_id_for_identity(identity.as_str());
        match step_reached(bridge, &member, first, after, head).await {
            Ok(true) => StepReach::Reached,
            Ok(false) => StepReach::NotReached,
            Err(error) => unread(error),
        }
    }

    /// Keep what the build of a seat-like step of `identity` made, which the
    /// step is about to ask Core for, for the `after_create` the projection
    /// tells once it reaches the seat.
    pub(super) fn note_lifecycle_build(
        &self,
        identity: &AgentIdentity,
        context: SessionCreatedContext,
    ) {
        lock(&self.lifecycle_projection.building).insert(identity.clone(), context);
    }

    /// Core answered the step [`Self::note_lifecycle_build`] kept a build for
    /// with a seat on `session`: the build is the one that seat's
    /// `after_create` reports. Called before the step releases the
    /// identity's lifecycle lock.
    pub(super) fn bind_lifecycle_build(&self, identity: &AgentIdentity, session: &SessionId) {
        let projection = &self.lifecycle_projection;
        if let Some(context) = lock(&projection.building).remove(identity) {
            lock(&projection.built).insert((identity.clone(), session.clone()), context);
        }
    }

    /// The step [`Self::note_lifecycle_build`] kept a build for seated
    /// nothing.
    pub(super) fn forget_lifecycle_build(&self, identity: &AgentIdentity) {
        lock(&self.lifecycle_projection.building).remove(identity);
    }

    /// A roster pass lists `roster`: an unlisting whose retirement Core
    /// never started is taken back, so a later retirement of that
    /// incarnation that no Meta verb asked for owes nothing, and a batch the
    /// unlisting settled is handed back to the session, which goes on
    /// ([`Self::hand_back_owed_compaction`]). Core's standing
    /// of the identity's member says so: it still holds the incarnation the
    /// unlisting named, seated and not retiring. An unlisting whose
    /// retirement Core started (it journaled the start, and the member reads
    /// retiring) stands: the retirement Core ends is the unlisting's. An
    /// identity whose lifecycle lock a step holds past a side effect's
    /// deadline is skipped, and a later pass takes its unlisting back.
    pub(super) async fn take_back_relisted_unlistings(&self, roster: &[DurableAgentSpec]) {
        let Phase::Ready { incarnation } = self.lifecycle_projection.phase() else {
            return;
        };
        let Some(bridge) = self.bridge.as_ref() else {
            return;
        };
        let (store, mob_id) = self.identity_record_store();
        let intents = match store.lifecycle_effect_intents(&mob_id).await {
            Ok(intents) => intents,
            Err(error) => {
                tracing::warn!(
                    %error,
                    "the lifecycle effect intents could not be listed; an unlisting the roster \
                     undid is taken back by a later pass"
                );
                return;
            }
        };
        let listed = roster
            .iter()
            .map(|spec| &spec.identity)
            .collect::<BTreeSet<_>>();
        for intent in intents.into_iter().filter(|intent| {
            intent.verb == LifecycleEffectVerb::Unlisted && intent.incarnation == incarnation
        }) {
            let Ok(identity) = AgentIdentity::parse(&intent.identity) else {
                continue;
            };
            if !listed.contains(&identity) {
                continue;
            }
            // Under the identity's lifecycle lock, which a step holds while
            // it records: the record is taken back only while it is still
            // the unlisting's, never one a step recorded since. A step that
            // holds the lock past a side effect's deadline (a build stuck in
            // the customizer) is not waited for: the record stays, and a
            // later pass takes it back.
            let step = self.lifecycle_lock_for(&identity).await;
            let deadline = self.lifecycle_projection.limits().deadline;
            let Ok(_lifecycle_guard) = tokio::time::timeout(deadline, step.lock_owned()).await
            else {
                tracing::warn!(
                    %identity,
                    ?deadline,
                    "a step of a relisted identity held its lifecycle lock past a side effect's \
                     deadline; its unlisting is taken back by a later roster pass"
                );
                continue;
            };
            match store.lifecycle_effect_intent(&mob_id, &intent.key()).await {
                Ok(Some(current)) if current == intent => {}
                Ok(_) => continue,
                Err(error) => {
                    tracing::warn!(
                        %identity,
                        %error,
                        "the unlisting of a relisted identity did not read again; a later pass \
                         takes it back"
                    );
                    continue;
                }
            }
            let standing = match bridge.member_standing(&identity).await {
                Ok(standing) => standing,
                Err(BridgeError::Unsupported { .. }) => {
                    self.turn_lifecycle_projection_off(
                        "read Core's standing of an identity's member",
                    );
                    return;
                }
                Err(error) => {
                    tracing::warn!(
                        %identity,
                        %error,
                        "Core's standing of a relisted identity's member did not read"
                    );
                    continue;
                }
            };
            let never_started = matches!(
                standing,
                MemberStanding::Seated { generation } if generation == intent.generation
            );
            if !never_started {
                continue;
            }
            match store
                .clear_lifecycle_effect_intent(&mob_id, &intent.key())
                .await
            {
                // The session goes on: a batch the unlisting settled for it
                // is handed back, as a step Core refused hands its own.
                Ok(()) => {
                    self.hand_back_owed_compaction(&identity, intent.generation, false)
                        .await;
                }
                Err(error) => tracing::warn!(
                    %identity,
                    generation = intent.generation,
                    %error,
                    "the unlisting of a relisted identity could not be taken back"
                ),
            }
        }
    }

    /// Record what the step that ends `identity`'s incarnation (or follows
    /// it, when Core had already retired it) owes, durably, before Core is
    /// asked for it, with the intent it replaces: a later step's intent for
    /// an incarnation replaces an earlier one's. `Ok(None)` when nothing is
    /// projected, or nothing would consume the record (no identity context
    /// or public view bound the projection), so nothing is recorded.
    ///
    /// A rotation's record that replaces an earlier rotation's record keeps
    /// the earlier, smaller head of Core's journal ([`kept_head`]): Core may
    /// finish the earlier rotation's started retirement for this step
    /// without journaling a new start. The step reads its own reach from the
    /// head it read itself ([`Self::lifecycle_step_reach`]), and the intent
    /// it answers as replaced is the earlier record as it was read, so a step
    /// Core refused takes its record back and puts the earlier one back
    /// unchanged. Across verbs the earlier head reads the earlier rotation's
    /// retirement as the later verb's while the later record stands: a
    /// delete Core refused while an earlier reset's rotation still ran, read
    /// by the projection before the delete takes its record back, answers the
    /// reset's retirement as a delete's. Reading the record by its presence
    /// would answer it the same way, and a record that kept the delete's own
    /// head would answer it as a rotation no Meta verb asked for (`rotated`);
    /// neither is right, and telling the two apart needs Core to journal
    /// which request a rotation carried out.
    async fn record_lifecycle_effect_intent(
        &self,
        identity: &AgentIdentity,
        intent: IntentOf,
    ) -> Result<Option<Option<LifecycleEffectIntent>>, String> {
        self.prepare_lifecycle_projection()
            .await
            .map_err(|unprepared| unprepared.detail)?;
        let Phase::Ready { incarnation } = self.lifecycle_projection.phase() else {
            return Ok(None);
        };
        if lock(&self.lifecycle_projection.owner).is_none() {
            if !self
                .lifecycle_projection
                .unbound_said
                .swap(true, Ordering::SeqCst)
            {
                tracing::warn!(
                    runtime_instance_id = %self.runtime_instance_id,
                    "no identity context or public view serves this identity runtime: the \
                     lifecycle side effects of its steps are not recorded or run"
                );
            }
            return Ok(None);
        }
        let (store, mob_id) = self.identity_record_store();
        let record = LifecycleEffectIntent::new(
            mob_id.clone(),
            incarnation,
            identity.as_str(),
            intent.generation,
            intent.verb,
            intent.session_id,
            unix_ms_now(),
        )
        .with_asked_after(intent.asked_after)
        .with_predecessor_retired(intent.predecessor_retired);
        // The record it replaces is the one under its own key: a fresh
        // life's record never replaces the record of the step that ended
        // the incarnation it follows.
        let earlier = store
            .lifecycle_effect_intent(&mob_id, &record.key())
            .await
            .map_err(|error| {
                format!("reading the incarnation's lifecycle effect intent: {error}")
            })?;
        // A rotation's record over an earlier rotation's keeps the earlier
        // head; what this answers as replaced is the earlier record as read.
        let head = kept_head(&record, earlier.as_ref());
        let record = record.with_asked_after(head);
        store
            .set_lifecycle_effect_intent(&record)
            .await
            .map_err(|error| format!("recording the step's lifecycle effect intent: {error}"))?;
        Ok(Some(earlier))
    }

    /// Run `kind`'s lane, logging what stopped it short and counting it
    /// toward the stall the status reports: how it ended, `None` when it
    /// failed.
    async fn run_logged_lifecycle_lane(&self, kind: LaneKind) -> Option<LaneEnd> {
        let outcome = self.run_lifecycle_lane(kind).await;
        self.lifecycle_projection
            .note_run(Run::Lane(kind), outcome.as_ref().err().map(String::as_str));
        match outcome {
            Ok(end) => Some(end),
            Err(error) => {
                tracing::warn!(
                    runtime_instance_id = %self.runtime_instance_id,
                    %error,
                    "the lifecycle projection stopped short; it reads from where it stopped at \
                     its next sweep"
                );
                None
            }
        }
    }

    /// Read the journal for `kind`'s lane from its cursor to its end (the
    /// head, for the live lane; the owed ranges, for the backlog lane),
    /// running each page's side effects and then recording where the lane
    /// stands. The live lane holds a page with side effects of an identity a
    /// predecessor's backlog still owes, and ends there. A lane's runs are
    /// serialized.
    async fn run_lifecycle_lane(&self, kind: LaneKind) -> Result<LaneEnd, String> {
        let projection = &self.lifecycle_projection;
        let Phase::Ready { incarnation } = projection.phase() else {
            return Ok(LaneEnd::Reached);
        };
        let Some(bridge) = self.bridge.clone() else {
            return Ok(LaneEnd::Reached);
        };
        let mut lane = projection.lane(kind).lock().await;
        // The live lane moved past pages with no fact since its last write.
        let mut unwritten = false;
        loop {
            if kind == LaneKind::Backlog {
                if *projection.stopping.borrow() {
                    return Ok(LaneEnd::Reached);
                }
                // The first owed range is the one the lane reads.
                let Some(range) = lock(&projection.record).backlog.first().copied() else {
                    return Ok(LaneEnd::Reached);
                };
                if lane.until != Some(range.until) || lane.cursor < range.after {
                    *lane = Lane {
                        cursor: range.after,
                        until: Some(range.until),
                        ..Lane::default()
                    };
                }
            }
            let after = lane.cursor;
            let page = match bridge
                .member_lifecycle_journal_page(after, PAGE_LIMIT)
                .await
            {
                Ok(page) => page,
                Err(BridgeError::Unsupported { .. }) => {
                    self.turn_lifecycle_projection_off(
                        "read the pages of Core's member lifecycle journal",
                    );
                    return Ok(LaneEnd::Reached);
                }
                Err(error) => {
                    return Err(format!(
                        "reading Core's member lifecycle journal after {after}: {error}"
                    ));
                }
            };
            let (records, upto) = if page.next > after {
                processable(&page, lane.until)
            } else if let Some(until) = lane.until {
                // An owed range past what the journal holds: nothing of it
                // is left to read.
                tracing::warn!(
                    after,
                    until,
                    "an owed range of the lifecycle projection lies past Core's journal"
                );
                (&page.records[..0], until)
            } else {
                // The live lane is at the journal's head.
                if unwritten {
                    self.write_lifecycle_record(&incarnation).await?;
                }
                return Ok(LaneEnd::Reached);
            };
            let consumed = match self
                .apply_lifecycle_page(kind, &incarnation, records, upto, &mut lane.done)
                .await
            {
                Ok(consumed) => consumed,
                Err(PageError::Unreadable(read)) => {
                    self.turn_lifecycle_projection_off(read);
                    return Ok(LaneEnd::Reached);
                }
                // Side effects on the page follow a predecessor's backlog,
                // which has not run past their identities yet: the page
                // runs again once it has, without the side effects that
                // ran, and the lane ends here.
                Err(PageError::Held(held)) => {
                    if unwritten {
                        self.write_lifecycle_record(&incarnation).await?;
                    }
                    return Ok(LaneEnd::Held(held));
                }
                Err(PageError::Failed(error)) => return Err(error),
            };
            lane.cursor = upto;
            lane.done.retain(|key| key.cursor > upto);
            {
                let mut record = lock(&projection.record);
                match kind {
                    LaneKind::Live => record.cursor = upto,
                    LaneKind::Backlog => {
                        let finished = lane.until.is_some_and(|until| upto >= until);
                        if finished {
                            if !record.backlog.is_empty() {
                                record.backlog.remove(0);
                            }
                        } else if let Some(first) = record.backlog.first_mut() {
                            first.after = upto;
                        }
                    }
                }
                record.uncleared.extend(consumed);
            }
            if kind == LaneKind::Backlog {
                // The backlog ran every side effect up to `upto`: an
                // identity it owes nothing after that is the live lane's.
                projection.owed.send_modify(|owed| {
                    if let Some(owed) = owed {
                        owed.retain(|_, last| *last > upto);
                    }
                });
            }
            if kind == LaneKind::Live && records.is_empty() {
                // A page with no fact moved the cursor only: it is written
                // with the next page that has one, or when the lane reaches
                // the head.
                unwritten = true;
                continue;
            }
            unwritten = false;
            self.write_lifecycle_record(&incarnation).await?;
            self.clear_uncleared_lifecycle_intents().await;
        }
    }

    /// Write the projection's record as both lanes left it.
    async fn write_lifecycle_record(&self, incarnation: &str) -> Result<(), String> {
        let projection = &self.lifecycle_projection;
        let _writing = projection.writing.lock().await;
        let snapshot = lock(&projection.record).clone();
        let (store, mob_id) = self.identity_record_store();
        let mut cursor =
            LifecycleProjectionCursor::new(mob_id, incarnation, snapshot.cursor, unix_ms_now());
        cursor.backlog = snapshot.backlog;
        cursor.uncleared = snapshot.uncleared.into_iter().collect();
        store
            .set_lifecycle_projection_cursor(&cursor)
            .await
            .map_err(|error| format!("recording the lifecycle projection's cursor: {error}"))
    }

    /// Remove the intents of the retirements whose side effects ran, which
    /// the recorded cursor covers; one that cannot be removed now is tried
    /// again after the next write, and at the next start.
    async fn clear_uncleared_lifecycle_intents(&self) {
        let keys = lock(&self.lifecycle_projection.record)
            .uncleared
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        if keys.is_empty() {
            return;
        }
        let (store, mob_id) = self.identity_record_store();
        for key in keys {
            match store.clear_lifecycle_effect_intent(&mob_id, &key).await {
                Ok(()) => {
                    lock(&self.lifecycle_projection.record)
                        .uncleared
                        .remove(&key);
                }
                Err(error) => tracing::warn!(
                    identity = %key.identity,
                    generation = key.generation,
                    %error,
                    "the lifecycle effect intent of a step whose side effects ran could not be \
                     removed; it is tried again"
                ),
            }
        }
    }

    /// Remove the intents an earlier incarnation of the mob left, at most
    /// [`STALE_INTENT_SWEEP`]: no journal this runtime reads names their
    /// steps.
    async fn sweep_stale_lifecycle_intents(&self, incarnation: &str) {
        let (store, mob_id) = self.identity_record_store();
        let intents = match store.lifecycle_effect_intents(&mob_id).await {
            Ok(intents) => intents,
            Err(error) => {
                tracing::warn!(%error, "the lifecycle effect intents could not be listed for the sweep");
                return;
            }
        };
        for intent in intents
            .into_iter()
            .filter(|intent| intent.incarnation != incarnation)
            .take(STALE_INTENT_SWEEP)
        {
            if let Err(error) = store
                .clear_lifecycle_effect_intent(&mob_id, &intent.key())
                .await
            {
                tracing::warn!(
                    identity = %intent.identity,
                    generation = intent.generation,
                    %error,
                    "a lifecycle effect intent of an earlier incarnation of the mob could not be \
                     removed"
                );
            }
        }
    }

    /// Keep the latest [`FAILURES_KEPT`] lifecycle effect failures of the
    /// mob and remove the older ones: one is recorded per failed side
    /// effect, so a hook that fails every retirement would otherwise leave
    /// one per retirement for good.
    async fn prune_lifecycle_effect_failures(&self) {
        let (store, mob_id) = self.identity_record_store();
        match store
            .prune_lifecycle_effect_failures(&mob_id, FAILURES_KEPT)
            .await
        {
            Ok(0) => {}
            Ok(removed) => tracing::debug!(
                removed,
                "the oldest lifecycle effect failures of the mob were removed"
            ),
            Err(error) => tracing::warn!(
                %error,
                "the lifecycle effect failures of the mob could not be pruned; the next start \
                 tries again"
            ),
        }
    }

    /// Run the side effects of `records`, `kind`'s lane's, read up to the
    /// journal event `upto`, skipping those `done` names and adding those
    /// that run to it. Answers the intents the page consumed, for removal
    /// once the cursor past them is recorded. What each retirement owes is
    /// decided from Core's facts of it and the intent a Meta verb recorded
    /// for its incarnation ([`retirement_owes`]); whether a seat is told
    /// `after_create`, from Core's standing of the identity's member. A side
    /// effect that fails is recorded and reported, and the page goes on; a
    /// read the page depends on that fails fails the page, which runs again.
    /// The live lane runs an identity's side effects only once the backlog
    /// lane ran those a predecessor still owed it: until then the page is
    /// held, after the side effects of the other identities ran.
    async fn apply_lifecycle_page(
        &self,
        kind: LaneKind,
        incarnation: &str,
        records: &[MemberLifecycleFactRecord],
        upto: u64,
        done: &mut BTreeSet<EffectKey>,
    ) -> Result<Vec<LifecycleIntentKey>, PageError> {
        if records.is_empty() {
            return Ok(Vec::new());
        }
        // Which identities a predecessor's backlog owes is read before
        // either lane runs a side effect.
        self.scan_owed_lifecycle_backlog().await?;
        let customizer = self.after_create_customizer().await;
        let mut effects: Vec<(EffectKey, AgentIdentity, Effect)> = Vec::new();
        let mut pending = PendingFacts::default();
        let mut consumed = Vec::new();
        let (store, mob_id) = self.identity_record_store();
        for record in records {
            match &record.fact {
                MemberLifecycleFact::Seated {
                    member,
                    generation,
                    role,
                    session,
                    rotation,
                    ..
                } => {
                    let Some(identity) = meta_identity(member) else {
                        continue;
                    };
                    // A rotation's terminal seat (the successor, or the
                    // fresh life after the incarnation it retired): the
                    // identity's rotation record, the rollback mirror, is at
                    // rest, removed, as 0.9.10's next roster pass leaves it
                    // once Core finished the rotation, whether this process
                    // asked for it or Core finished it on its own. A blind
                    // removal, never a read. A record a later rotation of the
                    // identity wrote before this page ran goes with it: Core
                    // finishes that rotation from its own record, as it does
                    // after a crash before the record's write.
                    if matches!(
                        rotation,
                        Some(
                            meerkat_mob::SeatRotation::Successor { .. }
                                | meerkat_mob::SeatRotation::FreshLifeAfter { .. }
                        )
                    ) {
                        self.clear_rotation_intent(&identity).await;
                    }
                    match rotation {
                        // A rotation's terminal step seated it: the
                        // retirement the same step journaled names the link
                        // and owes the rotation's side effects.
                        Some(meerkat_mob::SeatRotation::Successor { .. }) => {}
                        // A fresh life of an identity whose last incarnation
                        // Core had retired owes what a reset or a delete
                        // recorded for that incarnation.
                        Some(meerkat_mob::SeatRotation::FreshLifeAfter { predecessor, .. }) => {
                            let owes = self
                                .fresh_life_after(
                                    incarnation,
                                    &identity,
                                    member,
                                    predecessor.get(),
                                    record.cursor,
                                )
                                .await?;
                            consumed.extend(owes.consumed);
                            if let Some(retirement) = owes.retirement {
                                effects.push((
                                    EffectKey::predecessor(record.cursor),
                                    identity.clone(),
                                    Effect::Retirement(retirement),
                                ));
                            }
                        }
                        // A host's legacy respawn: Core retired the
                        // incarnation it follows in a step of its own, and
                        // this seat names it. What it owes is read with the
                        // page's member history, unless a Meta verb's record
                        // answered that retirement (a roster's unlisting the
                        // respawn raced): the record decided what the
                        // retirement owes, and the respawn owes nothing more.
                        Some(meerkat_mob::SeatRotation::RespawnAfter { predecessor, .. }) => {
                            if !self
                                .lifecycle_projection
                                .answered(&identity, predecessor.get())
                            {
                                pending.respawns.push(PendingRespawn {
                                    cursor: record.cursor,
                                    recorded_at_ms: record.recorded_at_ms,
                                    identity: identity.clone(),
                                    member: member.clone(),
                                    predecessor: predecessor.get(),
                                    role: role.clone(),
                                    session: session.clone(),
                                });
                            }
                        }
                        // A seat whose rotation this build cannot read reads
                        // as a plain seat, and says so.
                        Some(unknown) => {
                            tracing::warn!(
                                %identity,
                                generation = *generation,
                                rotation = ?unknown,
                                "a seat names a rotation this build cannot read; it reads as a \
                                 plain seat and owes the incarnation it follows nothing"
                            );
                        }
                        // A seat no rotation made owes its predecessor
                        // nothing.
                        None => {}
                    }
                    // A seat owes its `after_create` when the host composes
                    // a customizer and the seat names a session (a peer-only
                    // member has none of its own), and it may raise the
                    // identity's bootstrap entry while that entry does not
                    // read active. A seat that owes neither is passed over
                    // with no read of Core.
                    let tells = customizer.is_some() && session.is_some();
                    if !tells && !self.bootstrap_entry_may_be_raised(&identity) {
                        continue;
                    }
                    pending.seats.push(PendingSeat {
                        cursor: record.cursor,
                        identity,
                        member: member.clone(),
                        generation: *generation,
                        role: role.clone(),
                        session: session.clone(),
                    });
                }
                MemberLifecycleFact::Retired {
                    member,
                    generation,
                    role,
                    session,
                    cause,
                    rotation,
                    ..
                } => {
                    let Some(identity) = meta_identity(member) else {
                        continue;
                    };
                    // The record of the step that ended the incarnation;
                    // what a reset or a delete recorded for the fresh life
                    // after it has a key of its own, read at that seat.
                    let intent = store
                        .lifecycle_effect_intent(
                            &mob_id,
                            &LifecycleIntentKey::new(identity.as_str(), *generation),
                        )
                        .await
                        .map_err(|error| {
                            format!(
                                "reading the lifecycle effect intent of {identity} at \
                                 generation {generation}: {error}"
                            )
                        })?;
                    if let Some(intent) = intent.as_ref() {
                        consumed.push(intent.key());
                    }
                    // An intent of an earlier incarnation of the mob names
                    // another journal's step.
                    let intent = intent.filter(|intent| intent.incarnation == incarnation);
                    let mut owes = retirement_owes(
                        rotation.as_ref(),
                        role,
                        *cause,
                        intent.as_ref().map(|intent| intent.verb),
                    );
                    // A rotation's record decides what the retirement owes
                    // only when Core journaled a start of the incarnation's
                    // retirement after the record's head, up to this
                    // retirement (rotation_record_answers): a rule of journal
                    // position, which cannot tell whose start it is. A
                    // rotation that started at or before that head (a host's
                    // own, ended while a rotation Core refused still held its
                    // record) owes what Core's facts say.
                    let mut claims = true;
                    if let (RetirementOwes::Verb(_), Some(found)) = (owes, intent.as_ref())
                        && !self
                            .rotation_record_answers(
                                &identity,
                                member,
                                found,
                                StepFirstFact::RetirementStart {
                                    generation: *generation,
                                },
                                record.cursor,
                            )
                            .await?
                    {
                        tracing::info!(
                            %identity,
                            generation = *generation,
                            verb = ?found.verb,
                            "no start of this retirement follows the head of Core's journal a \
                             lifecycle effect intent keeps; the intent is consumed and owes nothing"
                        );
                        owes = retirement_owes(rotation.as_ref(), role, *cause, None);
                        claims = false;
                    }
                    if claims && let Some(intent) = intent.as_ref() {
                        if intent_is_stale(intent.verb, owes) {
                            tracing::info!(
                                %identity,
                                generation = *generation,
                                verb = ?intent.verb,
                                "a lifecycle effect intent names an end Core did not journal for \
                                 its incarnation; it is consumed and owes nothing"
                            );
                        } else {
                            // The record answered this retirement: a host's
                            // legacy respawn whose seat names the
                            // incarnation owes nothing more.
                            self.lifecycle_projection
                                .note_answered(&identity, *generation);
                        }
                    }
                    // The session Core's journal names; a row written
                    // before it named one reads the session the verb read.
                    let session = session
                        .clone()
                        .or_else(|| intent.as_ref().and_then(|intent| intent.session_id.clone()));
                    match owes {
                        RetirementOwes::Verb(cause) | RetirementOwes::Facts(cause) => {
                            effects.push((
                                EffectKey::own(record.cursor),
                                identity,
                                Effect::Retirement(Retirement {
                                    member: member.clone(),
                                    generation: *generation,
                                    session,
                                    cause,
                                    retired_at_ms: intent
                                        .as_ref()
                                        .map(|intent| intent.recorded_at_ms)
                                        .or(record.recorded_at_ms),
                                    hook_role: Some(role.clone()),
                                }),
                            ));
                        }
                        RetirementOwes::IdentitysMember(cause) => {
                            pending.rotations.push(PendingRotation {
                                cursor: record.cursor,
                                recorded_at_ms: record.recorded_at_ms,
                                identity,
                                member: member.clone(),
                                generation: *generation,
                                role: role.clone(),
                                session,
                                cause,
                            });
                        }
                        RetirementOwes::Nothing => {}
                    }
                }
                // A retirement's start, a legacy adoption, a legacy member
                // reset and a mob reset owe no side effect.
                MemberLifecycleFact::RetirementStarted { .. }
                | MemberLifecycleFact::EntryAdopted { .. }
                | MemberLifecycleFact::LegacyReset { .. }
                | MemberLifecycleFact::MobReset => {}
            }
        }
        if !pending.is_empty() {
            self.resolve_member_facts(records, upto, pending, &mut effects)
                .await?;
        }
        // One identity's side effects in journal order; different
        // identities' at most EFFECT_CONCURRENCY at once.
        effects.sort_by_key(|(key, _, _)| *key);
        let mut jobs: BTreeMap<AgentIdentity, Vec<(EffectKey, Effect)>> = BTreeMap::new();
        for (key, identity, effect) in effects {
            if done.contains(&key) {
                continue;
            }
            jobs.entry(identity).or_default().push((key, effect));
        }
        let outcomes = stream::iter(jobs.into_iter().map(|(identity, effects)| {
            let customizer = customizer.clone();
            async move {
                if kind == LaneKind::Live && self.lifecycle_projection.still_owed(&identity) {
                    return (Vec::new(), Err(JobStop::Held(identity)));
                }
                let mut ran = Vec::with_capacity(effects.len());
                for (key, effect) in effects {
                    let owed = Owed {
                        incarnation,
                        cursor: key.cursor,
                    };
                    if let Err(error) = self
                        .run_lifecycle_effect(&identity, effect, customizer.as_ref(), owed)
                        .await
                    {
                        return (ran, Err(JobStop::Failed(error)));
                    }
                    ran.push(key);
                }
                (ran, Ok(()))
            }
        }))
        .buffer_unordered(EFFECT_CONCURRENCY)
        .collect::<Vec<_>>()
        .await;
        let mut failure = None;
        let mut held = BTreeSet::new();
        for (ran, outcome) in outcomes {
            done.extend(ran);
            match outcome {
                Ok(()) => {}
                Err(JobStop::Held(identity)) => {
                    held.insert(identity);
                }
                Err(JobStop::Failed(error)) => {
                    failure.get_or_insert(error);
                }
            }
        }
        if let Some(error) = failure {
            return Err(PageError::Failed(error));
        }
        if !held.is_empty() {
            return Err(PageError::Held(held));
        }
        Ok(consumed)
    }

    /// What the fresh life's seat of `identity`'s member owes the
    /// incarnation `predecessor` it follows, which Core had retired before a
    /// reset or a delete asked for the fresh life: the verb's memory side
    /// effects on the session the verb read, and no retirement hook (that
    /// end owed none when Core retired the incarnation). The verb's intent is
    /// consumed here, and with it the identity's intents for earlier
    /// incarnations Core had retired, which no fresh life follows any more.
    /// A fresh life Core then closed again (a spawn's compensation) consumes
    /// it the same: the incarnation it follows is the one the verb named,
    /// and no later fresh life names it. The record owes the verb's side
    /// effects only when this fresh life's seat, the journal event `seat`,
    /// lies after the record's head ([`Self::rotation_record_answers`]): a
    /// rule of journal position, so another operation's fresh life seated
    /// after that head is read as the verb's too.
    async fn fresh_life_after(
        &self,
        incarnation: &str,
        identity: &AgentIdentity,
        member: &meerkat_mob::AgentIdentity,
        predecessor: u64,
        seat: u64,
    ) -> Result<FreshLifeOwes, PageError> {
        let (store, mob_id) = self.identity_record_store();
        let Some(intent) = store
            .lifecycle_effect_intent(
                &mob_id,
                &LifecycleIntentKey::fresh_life_after(identity.as_str(), predecessor),
            )
            .await
            .map_err(|error| {
                format!(
                    "reading the fresh life's lifecycle effect intent of {identity} after \
                     generation {predecessor}: {error}"
                )
            })?
        else {
            return Ok(FreshLifeOwes::default());
        };
        let mut owes = FreshLifeOwes {
            consumed: vec![intent.key()],
            retirement: None,
        };
        match store.lifecycle_effect_intents(&mob_id).await {
            Ok(intents) => {
                for earlier in intents {
                    if earlier.predecessor_retired
                        && earlier.identity == intent.identity
                        && earlier.generation < predecessor
                    {
                        owes.consumed.push(earlier.key());
                    }
                }
            }
            Err(error) => tracing::warn!(
                %identity,
                %error,
                "the lifecycle effect intents could not be listed; those of earlier incarnations \
                 the identity's fresh life follows no more are removed at a later one"
            ),
        }
        // An intent of an earlier incarnation of the mob names another
        // journal's step.
        if intent.incarnation != incarnation {
            return Ok(owes);
        }
        // A fresh life seated at or before the record's head (a host's own)
        // owes the verb nothing.
        if !self
            .rotation_record_answers(
                identity,
                member,
                &intent,
                StepFirstFact::FreshLifeAfter { predecessor },
                seat,
            )
            .await?
        {
            tracing::info!(
                %identity,
                predecessor,
                verb = ?intent.verb,
                "this fresh life's seat does not follow the head of Core's journal a fresh life's \
                 lifecycle effect intent keeps; the intent is consumed and owes nothing"
            );
            return Ok(owes);
        }
        if let Some(cause) = predecessor_cause(intent.verb) {
            owes.retirement = Some(Retirement {
                member: member.clone(),
                generation: predecessor,
                session: intent.session_id,
                cause,
                retired_at_ms: Some(intent.recorded_at_ms),
                hook_role: None,
            });
        }
        Ok(owes)
    }

    /// Whether `intent`, the record a Meta verb's step wrote for `member`'s
    /// incarnation before it asked Core, answers the fact at the journal
    /// event `upto`: a retirement of the incarnation, or the fresh life's
    /// seat after it. A rotation's record (a reset's, a delete's, a role
    /// move's) answers it only when Core journaled `first`, the fact such a
    /// rotation writes first, after the record's head (the head the rotation
    /// read before it asked Core, or the earlier one it kept, [`kept_head`])
    /// and up to `upto` ([`step_reached`], the predicate the rotation reads
    /// its own reach with). So a record that Core's refusal of its rotation
    /// is about to take back, or one a restart left behind, claims no end of
    /// the incarnation that another operation started at or before that
    /// head. The rule reads journal position, so it cannot tell whose fact it
    /// is: a start another operation journals after that head (a host's
    /// rotation that starts while the verb asks Core) is read as the
    /// rotation's. Any other record, and a rotation's record with no head (an
    /// earlier build's), answers as it names.
    async fn rotation_record_answers(
        &self,
        identity: &AgentIdentity,
        member: &meerkat_mob::AgentIdentity,
        intent: &LifecycleEffectIntent,
        first: StepFirstFact,
        upto: u64,
    ) -> Result<bool, PageError> {
        if !rotates(intent.verb) {
            return Ok(true);
        }
        let (Some(after), Some(bridge)) = (intent.asked_after, self.bridge.as_ref()) else {
            return Ok(true);
        };
        step_reached(bridge, member, first, after, upto)
            .await
            .map_err(|error| match error {
                BridgeError::Unsupported { .. } => {
                    PageError::Unreadable("read the pages of Core's member lifecycle journal")
                }
                error => PageError::Failed(format!(
                    "reading Core's member lifecycle journal after {after} for the rotation that \
                     recorded the lifecycle effect intent of {identity}: {error}"
                )),
            })
    }

    /// Read, once per start, which identities a predecessor's backlog owes
    /// side effects, and the last journal event that owes each one: a read
    /// of the owed ranges' pages, nothing more. What the backlog lane ran
    /// meanwhile is not owed.
    async fn scan_owed_lifecycle_backlog(&self) -> Result<(), PageError> {
        let projection = &self.lifecycle_projection;
        if projection.owed.borrow().is_some() {
            return Ok(());
        }
        let _scanning = projection.scanning.lock().await;
        if projection.owed.borrow().is_some() {
            return Ok(());
        }
        let Some(bridge) = self.bridge.as_ref() else {
            return Ok(());
        };
        let ranges = lock(&projection.record).backlog.clone();
        let mut owed = BTreeMap::new();
        for range in ranges {
            let mut after = range.after;
            while after < range.until {
                let page = match bridge
                    .member_lifecycle_journal_page(after, PAGE_LIMIT)
                    .await
                {
                    Ok(page) => page,
                    Err(BridgeError::Unsupported { .. }) => {
                        return Err(PageError::Unreadable(
                            "read the pages of Core's member lifecycle journal",
                        ));
                    }
                    Err(error) => {
                        return Err(PageError::Failed(format!(
                            "reading which identities the backlog owes, in Core's member \
                             lifecycle journal after {after}: {error}"
                        )));
                    }
                };
                // A range past what the journal holds has nothing left.
                if page.next <= after {
                    break;
                }
                for record in page
                    .records
                    .iter()
                    .take_while(|record| record.cursor <= range.until)
                {
                    let member = match &record.fact {
                        MemberLifecycleFact::Seated { member, .. }
                        | MemberLifecycleFact::Retired { member, .. } => member,
                        MemberLifecycleFact::RetirementStarted { .. }
                        | MemberLifecycleFact::EntryAdopted { .. }
                        | MemberLifecycleFact::LegacyReset { .. }
                        | MemberLifecycleFact::MobReset => continue,
                    };
                    if let Some(identity) = meta_identity(member) {
                        owed.insert(identity, record.cursor);
                    }
                }
                after = page.next;
            }
        }
        projection.owed.send_modify(|published| {
            if published.is_none() {
                // The backlog lane ran every event before the first owed
                // range's start, and the backlog is done once no range is
                // left.
                let ran_until = lock(&projection.record)
                    .backlog
                    .first()
                    .map(|range| range.after);
                owed.retain(|_, last| ran_until.is_some_and(|after| *last > after));
                *published = Some(std::mem::take(&mut owed));
            }
        });
        Ok(())
    }

    /// The side effects of the page's seats, of its rotations no Meta verb
    /// asked for and of its legacy respawns, from the page's one read of
    /// Core's member history ([`page_members`]: whether each member is the
    /// identity's, and the session and role of the incarnation a respawn
    /// retired, which its seat's fact does not carry, else read from Core's
    /// journal) and, for each seat whose end the page does not hold, Core's
    /// standing of the identity's member. A seat is told `after_create`
    /// while Core still holds its incarnation, seated or retiring; one whose
    /// incarnation ended since (on its page, in Core's standing, or in the
    /// journal after the page) is told nothing, its retirement standing for
    /// it.
    async fn resolve_member_facts(
        &self,
        records: &[MemberLifecycleFactRecord],
        upto: u64,
        pending: PendingFacts,
        effects: &mut Vec<(EffectKey, AgentIdentity, Effect)>,
    ) -> Result<(), PageError> {
        let Some(bridge) = self.bridge.as_ref() else {
            return Ok(());
        };
        let PendingFacts {
            seats,
            rotations,
            respawns,
        } = pending;
        let members = page_members(bridge).await?;
        for respawn in respawns {
            // The session and role of the incarnation the respawn retired,
            // which the seat's fact does not carry, read by its exact
            // generation: from Core's member history, else from the
            // retirement Core journaled for it, a read that is total
            // ([`respawned_incarnation`]). Reading the history departs from
            // reading a session from its step's own facts only: the
            // retirement may lie pages before the seat, and the history
            // answers without reading back to it.
            let (retired_session, retired_role) =
                match members.incarnation(&respawn.member, respawn.predecessor, None) {
                    Some(retired) => (retired.session_id().cloned(), retired.role().clone()),
                    None => {
                        respawned_incarnation(
                            bridge,
                            &respawn.member,
                            respawn.predecessor,
                            respawn.cursor,
                        )
                        .await?
                    }
                };
            // A member no identity-first step made is a worker's.
            if !members.is_identitys(
                &respawn.identity,
                &respawn.member,
                respawn.predecessor,
                retired_session.as_ref(),
            ) {
                continue;
            }
            // A respawn onto the session the retired incarnation ran on owes
            // nothing, as any replacement on its own session does; nor does
            // one of a member bound to no session of its own. A host's
            // respawn of a worker never lands here: Core launches its
            // successor on a fresh session, and refuses any other launch
            // mode. The replacement an identity reconcile seats for the
            // member it retired does, when it resumes the session its
            // intent names and the retired incarnation ran on.
            let (Some(retired_session), Some(seated)) = (retired_session, respawn.session.as_ref())
            else {
                continue;
            };
            if retired_session == *seated {
                continue;
            }
            let cause = if retired_role == respawn.role {
                RetiredIdentityCause::Rotated
            } else {
                RetiredIdentityCause::RoleMove
            };
            effects.push((
                EffectKey::predecessor(respawn.cursor),
                respawn.identity,
                Effect::Retirement(Retirement {
                    member: respawn.member,
                    generation: respawn.predecessor,
                    session: Some(retired_session),
                    cause,
                    retired_at_ms: respawn.recorded_at_ms,
                    hook_role: Some(retired_role),
                }),
            ));
        }
        for rotation in rotations {
            // A member no identity-first step made is a worker's.
            if !members.is_identitys(
                &rotation.identity,
                &rotation.member,
                rotation.generation,
                rotation.session.as_ref(),
            ) {
                continue;
            }
            effects.push((
                EffectKey::own(rotation.cursor),
                rotation.identity,
                Effect::Retirement(Retirement {
                    member: rotation.member,
                    generation: rotation.generation,
                    session: rotation.session,
                    cause: rotation.cause,
                    retired_at_ms: rotation.recorded_at_ms,
                    hook_role: Some(rotation.role),
                }),
            ));
        }
        // A seat whose end its own page holds is not told, whatever Core's
        // standing shows: that standing is the state Core's actor last
        // published, which can trail the journal.
        let mut ended_on_page = BTreeSet::new();
        for record in records {
            note_ended_seats(record, &seats, &mut ended_on_page);
        }
        let mut current = Vec::new();
        let mut unplaced = Vec::new();
        for seat in seats {
            if ended_on_page.contains(&seat.cursor) {
                continue;
            }
            // A seat no identity-first step made is a worker's.
            if !members.is_identitys(
                &seat.identity,
                &seat.member,
                seat.generation,
                seat.session.as_ref(),
            ) {
                continue;
            }
            match member_standing(bridge, &seat.identity).await?.generation() {
                // Core still holds the incarnation, seated or retiring.
                Some(held) if held == seat.generation => current.push(seat),
                // A later incarnation holds the identity: this one ended.
                Some(held) if held > seat.generation => {}
                // Core's standing does not show the incarnation: the state
                // that shows its seat may not be published yet, or it ended
                // with no later one.
                _ => unplaced.push(seat),
            }
        }
        if !unplaced.is_empty() {
            let ended = seats_ended_after(bridge, upto, &unplaced).await?;
            current.extend(
                unplaced
                    .into_iter()
                    .filter(|seat| !ended.contains(&seat.cursor)),
            );
        }
        for seat in current {
            let labels = members.labels(&seat.member, seat.generation, seat.session.as_ref());
            effects.push((
                EffectKey::own(seat.cursor),
                seat.identity,
                Effect::Told {
                    member: seat.member,
                    generation: seat.generation,
                    session: seat.session,
                    role: seat.role,
                    labels,
                },
            ));
        }
        Ok(())
    }

    /// The customizer `after_create` goes to: the one the projection's
    /// binding carries, else the runtime's own.
    async fn after_create_customizer(&self) -> Option<Arc<dyn AgentCustomizer>> {
        let bound = lock(&self.lifecycle_projection.owner)
            .as_ref()
            .and_then(|owner| owner.customizer.clone());
        match bound {
            Some(customizer) => Some(customizer),
            None => self.customizer.read().await.clone(),
        }
    }

    /// The lock of `identity`'s lifecycle steps, once the step that holds it
    /// answered: `None` when one holds it past `limits.deadline` (a build
    /// stuck in the customizer), which a side effect does not wait for.
    async fn answered_step(
        &self,
        identity: &AgentIdentity,
        limits: EffectLimits,
    ) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        let step = self.lifecycle_lock_for(identity).await;
        match tokio::time::timeout(limits.deadline, step.lock_owned()).await {
            Ok(answered) => Some(answered),
            Err(_) => {
                tracing::warn!(
                    %identity,
                    deadline = ?limits.deadline,
                    "a step of the identity held its lifecycle lock past a side effect's \
                     deadline; the side effect runs without what the step kept for it"
                );
                None
            }
        }
    }

    /// Run one side effect, bounded. Only a failure to record a failed side
    /// effect fails the page, and the projection's stop while a side effect
    /// waits for the realm's background budget (the page then runs again at
    /// the next start).
    async fn run_lifecycle_effect(
        &self,
        identity: &AgentIdentity,
        effect: Effect,
        customizer: Option<&Arc<dyn AgentCustomizer>>,
        owed: Owed<'_>,
    ) -> Result<(), String> {
        match effect {
            Effect::Told {
                member,
                generation,
                session,
                role,
                labels,
            } => {
                // Core's journal holds the seat current: the identity's
                // bootstrap entry is raised first, whatever the host
                // composes.
                self.raise_bootstrap_entry_at_core_seat(identity, owed.incarnation, owed.cursor)
                    .await;
                let (Some(customizer), Some(session)) = (customizer, session) else {
                    return Ok(());
                };
                let limits = self.lifecycle_projection.limits();
                // What the step that made the seat kept of its build, taken
                // once the step answered: it holds the identity's lifecycle
                // lock until then. A step that holds the lock past the
                // deadline is not waited for; a build it bound, keyed by
                // the seat's own session, is the seat's all the same, and so
                // is the build it composed and has not bound yet (a
                // declaration whose other seats Core is still making when
                // Core journals this one): Core seated the identity with it.
                let built = {
                    let answered = self.answered_step(identity, limits).await;
                    match self.lifecycle_projection.take_built(identity, &session) {
                        Some(context) => Some(context),
                        None if answered.is_none() => {
                            self.lifecycle_projection.take_building(identity)
                        }
                        None => None,
                    }
                };
                let context = match built {
                    Some(context) => context,
                    None => self.derived_created_context(identity, &role, labels).await,
                };
                let customizer: &dyn AgentCustomizer = &**customizer;
                let (session_ref, context_ref) = (&session, &context);
                let told = bounded(limits, move || async move {
                    Ok::<_, String>(
                        customizer
                            .after_create(identity, session_ref, context_ref)
                            .await,
                    )
                })
                .await;
                let error = match told.outcome {
                    Ok(Ok(())) => return Ok(()),
                    Ok(Err(error)) => format!("after_create answered an error: {error}"),
                    Err(error) => format!("after_create {error}"),
                };
                let failed = FailedEffect {
                    identity,
                    member: &member,
                    generation,
                    session: Some(&session),
                    effect: LifecycleEffectKind::AfterCreate,
                    attempts: told.attempts,
                    error,
                    cause: LifecycleEffectFailureCause::Failed,
                };
                self.record_lifecycle_effect_failure(owed, &failed).await?;
                self.report_lifecycle_effect_failure(&failed);
                Ok(())
            }
            Effect::Retirement(retirement) => {
                self.run_lifecycle_retirement(identity, retirement, owed)
                    .await
            }
        }
    }

    /// The memory side effects of one retirement, then its hook.
    async fn run_lifecycle_retirement(
        &self,
        identity: &AgentIdentity,
        retirement: Retirement,
        owed: Owed<'_>,
    ) -> Result<(), String> {
        let limits = self.lifecycle_projection.limits();
        let memory = self.agent_memory.read().await.clone();
        let session_key = retirement.session.as_ref().map(ToString::to_string);
        // The exit interview's key ([`Retirement::retired_at_ms`]): a
        // wall-clock time a replay after a restart reads again, so the
        // interview is queued once. When neither is known (a bridge whose
        // journal records carry no time), the time the side effects run.
        let retired_at_ms = retirement.retired_at_ms.unwrap_or_else(unix_ms_now);
        let owes = RetirementPlan::for_cause(retirement.cause, retirement.hook_role.as_ref());
        if let Some(memory) = memory.as_ref() {
            if let Some(session_key) = session_key.as_deref() {
                if owes.session == SessionEnd::Reset {
                    memory.note_reset_boundary(session_key);
                }
                if matches!(owes.session, SessionEnd::Rotate | SessionEnd::Reset) {
                    memory.note_session_generation(identity, session_key, retirement.generation);
                }
                // The compactions the session it ended holds: the batch the
                // step settled and handed over, or a read of the session's
                // memory. They are harvested after the marks (a reset's land
                // quarantined), before the transcript is distilled and
                // before a delete drops the scope, which waits for them.
                if let Some(owed_compaction) = self
                    .lifecycle_projection
                    .take_owed_compaction(identity, retirement.generation)
                    .or_else(|| {
                        (owes.session != SessionEnd::Retain).then_some(OwedCompaction::Fallback {
                            failed: None,
                            published: None,
                        })
                    })
                {
                    self.harvest_owed_compaction(
                        identity,
                        &retirement,
                        session_key,
                        memory,
                        owed_compaction,
                        owed,
                        limits,
                    )
                    .await?;
                }
                if let Some(cause) = owes.session.distill() {
                    // Attempted once, once the realm's background budget
                    // admits it.
                    let distilled = bounded_admitted(
                        EffectLimits {
                            attempts: 1,
                            ..limits
                        },
                        tokio::time::Instant::now() + limits.budget_wait,
                        move |reserved| {
                            memory.distill_before_rotation_within_bound(
                                identity,
                                session_key,
                                cause,
                                reserved,
                            )
                        },
                        move |wait: Duration| self.budget_admits(memory, wait),
                    )
                    .await;
                    let distillation =
                        |attempts: u32, error: String, ended_by: LifecycleEffectFailureCause| {
                            FailedEffect {
                                identity,
                                member: &retirement.member,
                                generation: retirement.generation,
                                session: retirement.session.as_ref(),
                                effect: LifecycleEffectKind::Distillation,
                                attempts,
                                error,
                                cause: ended_by,
                            }
                        };
                    match distilled.outcome {
                        Ok(()) => {}
                        Err(Unanswered::Failed(error)) => {
                            let failed = distillation(
                                distilled.attempts,
                                error,
                                LifecycleEffectFailureCause::Failed,
                            );
                            self.record_lifecycle_effect_failure(owed, &failed).await?;
                            self.report_lifecycle_effect_failure(&failed);
                        }
                        // Attempted once, no attempt of it failed before.
                        Err(Unanswered::Busy { denied, .. }) => {
                            let unrun = distillation(
                                distilled.attempts,
                                format!(
                                    "the realm's background budget did not admit the \
                                     distillation within {} ms: {denied}",
                                    limits.budget_wait.as_millis()
                                ),
                                LifecycleEffectFailureCause::BudgetBusy,
                            );
                            self.give_up_on_a_busy_budget(owed, &unrun, memory, &denied)
                                .await?;
                        }
                        // The identity's later side effects (its exit
                        // interview, its retirement hook) wait with it for
                        // the next start, which runs them over a durable
                        // metadata store.
                        Err(Unanswered::Stopped) => {
                            return Err(stopped_waiting(LifecycleEffectKind::Distillation));
                        }
                    }
                }
                if owes.session == SessionEnd::Delete {
                    let dropped = bounded(limits, move || {
                        memory.try_drop_retired_scope(session_key, DistillCause::Delete)
                    })
                    .await;
                    if let Err(error) = dropped.outcome {
                        let failed = FailedEffect {
                            identity,
                            member: &retirement.member,
                            generation: retirement.generation,
                            session: retirement.session.as_ref(),
                            effect: LifecycleEffectKind::SessionScopeDrop,
                            attempts: dropped.attempts,
                            error,
                            cause: LifecycleEffectFailureCause::Failed,
                        };
                        self.record_lifecycle_effect_failure(owed, &failed).await?;
                        self.report_lifecycle_effect_failure(&failed);
                    }
                }
            }
            if let Some(harvest) = owes.exit_interview {
                let key = session_key.as_deref();
                let queued = bounded(limits, move || async move {
                    memory
                        .record_identity_retired_at(identity, key, harvest, retired_at_ms)
                        .await
                        .map_err(|error| error.to_string())
                })
                .await;
                if let Err(error) = queued.outcome {
                    let failed = FailedEffect {
                        identity,
                        member: &retirement.member,
                        generation: retirement.generation,
                        session: retirement.session.as_ref(),
                        effect: LifecycleEffectKind::ExitInterview,
                        attempts: queued.attempts,
                        error,
                        cause: LifecycleEffectFailureCause::Failed,
                    };
                    self.record_lifecycle_effect_failure(owed, &failed).await?;
                    self.report_lifecycle_effect_failure(&failed);
                }
            }
            // Only an unlisting removes the identity. A scoped release or
            // an explicit retire still owns its session on the next wake.
            if owes.session == SessionEnd::Retire
                && let Some(key) = session_key.as_deref()
            {
                memory.unlist_session(identity, key);
            }
        }
        // An incarnation Core had retired before the step that owes its
        // memory side effects owes no hook.
        let Some(role) = owes.hook_role.cloned() else {
            return Ok(());
        };
        let Some(observer) = self.retired_member_observer() else {
            return Ok(());
        };
        let Some(agent_runtime_id) =
            incarnation_runtime_id(&retirement.member, retirement.generation)
        else {
            tracing::warn!(
                %identity,
                member = %retirement.member,
                generation = retirement.generation,
                "the retired incarnation has no runtime id; its retirement hook is not called"
            );
            return Ok(());
        };
        // What the step that ended the incarnation kept for the hook, taken
        // once the step answered: it holds the identity's lifecycle lock
        // until then. When a step holds the lock past the deadline, what was
        // kept counts only if its step settled it already (another step may
        // hold the lock); otherwise the hook names no registration.
        let registration = {
            let answered = self.answered_step(identity, limits).await;
            self.lifecycle_projection
                .take_retiring(identity, retirement.generation)
                .filter(|kept| answered.is_some() || kept.settled)
                .and_then(|kept| kept.member.registration)
        };
        let member = RetiredIdentityMember {
            identity: identity.clone(),
            member: retirement.member.as_str().to_string(),
            role,
            agent_runtime_id,
            generation: retirement.generation,
            session_id: retirement.session.clone(),
            registration,
            cause: retirement.cause,
        };
        let (observer, retired) = (&observer, &member);
        let hooked = bounded(limits, move || {
            let call = observer(retired.clone());
            async move { Ok::<_, String>(call.await) }
        })
        .await;
        let error = match hooked.outcome {
            Ok(Ok(())) => return Ok(()),
            // The host's answer stands: not tried again.
            Ok(Err(error)) => error,
            Err(error) => format!("the retirement hook {error}, {} attempts", hooked.attempts),
        };
        let failed = FailedEffect {
            identity,
            member: &retirement.member,
            generation: retirement.generation,
            session: retirement.session.as_ref(),
            effect: LifecycleEffectKind::RetirementHook,
            attempts: hooked.attempts,
            error: error.clone(),
            cause: LifecycleEffectFailureCause::Failed,
        };
        self.record_lifecycle_effect_failure(owed, &failed).await?;
        self.emit_error(super::retired_member_release_failed(&member, error));
        Ok(())
    }

    /// Record `failed`, owed by the journal event `owed` names, durably,
    /// before the cursor moves past that event. An error leaves it
    /// unrecorded: the page that owes it runs again.
    async fn record_lifecycle_effect_failure(
        &self,
        owed: Owed<'_>,
        failed: &FailedEffect<'_>,
    ) -> Result<(), String> {
        match failed.cause {
            LifecycleEffectFailureCause::BudgetBusy => tracing::warn!(
                identity = %failed.identity,
                generation = failed.generation,
                effect = failed.effect.as_str(),
                attempts = failed.attempts,
                error = %failed.error,
                "a lifecycle side effect did not run: the realm's background budget did not \
                 admit it within its wait; it is recorded, and the projection goes on"
            ),
            _ => tracing::warn!(
                identity = %failed.identity,
                generation = failed.generation,
                effect = failed.effect.as_str(),
                attempts = failed.attempts,
                error = %failed.error,
                "a lifecycle side effect failed; it is recorded, and the projection goes on"
            ),
        }
        let (store, mob_id) = self.identity_record_store();
        store
            .record_lifecycle_effect_failure(
                &LifecycleEffectFailure::new(
                    mob_id,
                    owed.incarnation,
                    owed.cursor,
                    failed.identity.as_str(),
                    failed.generation,
                    failed.effect,
                    failed.attempts,
                    failed.error.clone(),
                    unix_ms_now(),
                )
                .with_session(failed.session.cloned())
                .with_cause(failed.cause),
            )
            .await
            .map_err(|error| {
                format!(
                    "recording the failure of the {} of {}: {error}",
                    failed.effect.as_str(),
                    failed.identity
                )
            })?;
        // A long run prunes as it records, not only at its start.
        let recorded = self
            .lifecycle_projection
            .failures_recorded
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1);
        if recorded.is_multiple_of(FAILURES_PRUNED_EVERY) {
            self.prune_lifecycle_effect_failures().await;
        }
        Ok(())
    }

    /// Report `failed` on the error hook (`lifecycle_effect_failed`).
    fn report_lifecycle_effect_failure(&self, failed: &FailedEffect<'_>) {
        self.emit_error(ErrorEvent::LifecycleEffectFailed {
            identity: failed.identity.to_string(),
            agent_runtime_id: incarnation_runtime_id(failed.member, failed.generation).map_or_else(
                || format!("{}:{}", failed.member, failed.generation),
                |runtime_id| runtime_id.to_string(),
            ),
            session_id: failed.session.map(ToString::to_string),
            effect: failed.effect.as_str().to_string(),
            attempts: failed.attempts,
            error: failed.error.clone(),
            cause: failed.cause,
        });
    }

    /// Remove the record of `failed`, a side effect a later attempt made
    /// good. A record that could not be removed stays, logged: the side
    /// effect is not run again, so a later run of the page would not remove
    /// it either.
    async fn clear_lifecycle_effect_failure(&self, failed: &FailedEffect<'_>) {
        let (store, mob_id) = self.identity_record_store();
        if let Err(error) = store
            .clear_lifecycle_effect_failure(
                &mob_id,
                failed.generation,
                failed.effect,
                failed.identity.as_str(),
            )
            .await
        {
            tracing::warn!(
                identity = %failed.identity,
                generation = failed.generation,
                effect = failed.effect.as_str(),
                %error,
                "a later attempt made a recorded lifecycle side effect good, but its record \
                 could not be removed; it stays"
            );
        }
    }

    /// What a seat's `after_create` reports when this process did not build
    /// it (a restart came between the seat and the call): the identity's
    /// roster spec, or Core's binding of an identity this runtime does not
    /// list, and no system prompt.
    async fn derived_created_context(
        &self,
        identity: &AgentIdentity,
        role: &meerkat_mob::ProfileName,
        labels: BTreeMap<String, String>,
    ) -> SessionCreatedContext {
        let spec = self
            .entries
            .read()
            .await
            .get(identity)
            .map(|entry| entry.spec.clone());
        match spec {
            Some(spec) => self.session_created_context(&spec, &Self::base_build_draft(&spec)),
            None => SessionCreatedContext {
                model: self.profile_model(role),
                labels,
                system_prompt: None,
            },
        }
    }
}

#[cfg(test)]
impl IdentityRuntime {
    /// Bound each attempt of a lifecycle side effect by `deadline`, and try
    /// one at most `attempts` times: rows that wait for a bound use short
    /// ones.
    pub(crate) fn set_lifecycle_effect_limits(&self, deadline: Duration, attempts: u32) {
        let mut limits = lock(&self.lifecycle_projection.limits);
        limits.deadline = deadline;
        limits.attempts = attempts;
        limits.pause = Duration::from_millis(10);
    }

    /// Let a side effect whose run the realm's background budget admits wait
    /// for that budget at most `wait` in all: rows that wait the wait out use
    /// a short one.
    pub(crate) fn set_lifecycle_effect_budget_wait(&self, wait: Duration) {
        lock(&self.lifecycle_projection.limits).budget_wait = wait;
    }

    /// Run the backlog lane once, as its task does at each sweep: whether it
    /// reached its end. Rows that need its runs now run them so.
    pub(crate) async fn run_lifecycle_backlog_once(&self) -> bool {
        matches!(
            self.run_logged_lifecycle_lane(LaneKind::Backlog).await,
            Some(LaneEnd::Reached)
        )
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod tests {
    use super::*;

    fn alpha() -> meerkat_mob::AgentIdentity {
        meerkat_mob::AgentIdentity::from("alpha")
    }

    fn lead() -> meerkat_mob::ProfileName {
        meerkat_mob::ProfileName::from("lead")
    }

    fn retired(cursor: u64) -> MemberLifecycleFactRecord {
        MemberLifecycleFactRecord::new(cursor, MemberLifecycleFact::retired(alpha(), 1, lead()))
    }

    fn seated(cursor: u64, generation: u64) -> MemberLifecycleFactRecord {
        MemberLifecycleFactRecord::new(
            cursor,
            MemberLifecycleFact::seated(alpha(), generation, lead()),
        )
    }

    fn rotation(
        target: meerkat_mob::RotationTarget,
        successor_role: &str,
    ) -> meerkat_mob::RetiredRotation {
        meerkat_mob::RetiredRotation::new(
            target,
            meerkat_mob::Generation::new(2),
            meerkat_mob::ProfileName::from(successor_role),
        )
    }

    /// A page is run whole up to where it read, a retirement at its end
    /// included: which seat follows a retirement is read from Core's facts,
    /// never from where they sit, so nothing waits for the next read.
    #[test]
    fn a_retirement_ending_a_full_page_runs_with_the_page() {
        let page = MemberLifecycleJournalPage::new(
            vec![seated(3, 0), retired(PAGE_LIMIT as u64)],
            PAGE_LIMIT as u64,
        );
        let (records, upto) = processable(&page, None);
        assert_eq!(records, page.records.as_slice());
        assert_eq!(upto, PAGE_LIMIT as u64);
    }

    /// An owed range takes no fact past its end, and a page that read past
    /// the end covers the range.
    #[test]
    fn an_owed_range_ends_where_it_ends() {
        let page = MemberLifecycleJournalPage::new(
            vec![seated(3, 0), retired(5), seated(6, 2), retired(8)],
            8,
        );
        let (records, upto) = processable(&page, Some(5));
        assert_eq!(records, &page.records[..2]);
        assert_eq!(upto, 5);
        let short = MemberLifecycleJournalPage::new(vec![seated(3, 0)], 3);
        let (records, upto) = processable(&short, Some(5));
        assert_eq!(records, short.records.as_slice());
        assert_eq!(upto, 3, "a page short of the range's end reads on");
    }

    /// What a retirement owes is decided from Core's facts of its end first,
    /// and from the intent a Meta verb recorded for its incarnation: a
    /// rotation onto a fresh session owes its verb's side effects, or a
    /// rotation's (a role move's under another role) for the identity's
    /// member when no verb asked for it; a rotation on the same session owes
    /// nothing; a plain retirement owes the unlisting's when the roster or
    /// Core's seal unlisted the identity, and nothing otherwise. An intent
    /// that names another end than Core's is stale.
    #[test]
    fn each_retirement_owes_what_core_s_facts_and_its_intent_say() {
        use LifecycleEffectVerb as Verb;
        use RetiredIdentityCause as Cause;
        let fresh = rotation(meerkat_mob::RotationTarget::FreshSession, "lead");
        let moved = rotation(meerkat_mob::RotationTarget::FreshSession, "reviewer");
        let same = rotation(meerkat_mob::RotationTarget::SameSession, "lead");
        let unlisted = Some(meerkat_mob::MemberRetirementCause::Unlisted);
        let rows = [
            (
                Some(&fresh),
                None,
                Some(Verb::Reset),
                RetirementOwes::Verb(Cause::Reset),
            ),
            (
                Some(&fresh),
                None,
                Some(Verb::Delete),
                RetirementOwes::Verb(Cause::Delete),
            ),
            (
                Some(&moved),
                None,
                Some(Verb::RoleMove),
                RetirementOwes::Verb(Cause::RoleMove),
            ),
            (
                Some(&fresh),
                None,
                None,
                RetirementOwes::IdentitysMember(Cause::Rotated),
            ),
            // A rotation's retirement owes what its rotation owes, whatever
            // cause it names.
            (
                Some(&fresh),
                unlisted,
                None,
                RetirementOwes::IdentitysMember(Cause::Rotated),
            ),
            (
                Some(&moved),
                None,
                None,
                RetirementOwes::IdentitysMember(Cause::RoleMove),
            ),
            (
                Some(&fresh),
                None,
                Some(Verb::Unlisted),
                RetirementOwes::IdentitysMember(Cause::Rotated),
            ),
            (
                Some(&fresh),
                None,
                Some(Verb::Reload),
                RetirementOwes::IdentitysMember(Cause::Rotated),
            ),
            (
                Some(&same),
                None,
                Some(Verb::Reload),
                RetirementOwes::Nothing,
            ),
            (Some(&same), None, None, RetirementOwes::Nothing),
            (
                Some(&same),
                None,
                Some(Verb::Reset),
                RetirementOwes::Nothing,
            ),
            (
                None,
                None,
                Some(Verb::Unlisted),
                RetirementOwes::Verb(Cause::Unlisted),
            ),
            (None, unlisted, None, RetirementOwes::Facts(Cause::Unlisted)),
            // An archive or a removal that ended the member of an identity
            // whose record is its row owes what the unlisting owes.
            (
                None,
                Some(meerkat_mob::MemberRetirementCause::Archived),
                None,
                RetirementOwes::Facts(Cause::Unlisted),
            ),
            (
                None,
                Some(meerkat_mob::MemberRetirementCause::Removed),
                None,
                RetirementOwes::Facts(Cause::Unlisted),
            ),
            // A host's adoption ends the entry, not the identity.
            (
                None,
                Some(meerkat_mob::MemberRetirementCause::HostAdopted),
                None,
                RetirementOwes::Nothing,
            ),
            (
                None,
                unlisted,
                Some(Verb::Unlisted),
                RetirementOwes::Verb(Cause::Unlisted),
            ),
            (None, None, Some(Verb::Reload), RetirementOwes::Nothing),
            (None, None, Some(Verb::Reset), RetirementOwes::Nothing),
            (None, None, None, RetirementOwes::Nothing),
        ];
        for (rotation, cause, verb, owes) in rows {
            assert_eq!(
                retirement_owes(rotation, &lead(), cause, verb),
                owes,
                "rotation {rotation:?}, cause {cause:?}, verb {verb:?}"
            );
        }
        assert!(!intent_is_stale(
            Verb::Reset,
            RetirementOwes::Verb(Cause::Reset)
        ));
        assert!(!intent_is_stale(Verb::Reload, RetirementOwes::Nothing));
        assert!(intent_is_stale(Verb::Reset, RetirementOwes::Nothing));
        assert!(intent_is_stale(
            Verb::Unlisted,
            RetirementOwes::IdentitysMember(Cause::Rotated)
        ));
    }

    #[test]
    fn a_retirement_has_one_plan_for_its_session_interview_and_hook() {
        use RetiredIdentityCause as Cause;
        let role = meerkat_mob::ProfileName::from("review");
        for (cause, session, interview) in [
            (Cause::Unlisted, SessionEnd::Retire, Some("retire")),
            (Cause::Reset, SessionEnd::Reset, None),
            (Cause::RoleMove, SessionEnd::Rotate, None),
            (Cause::Rotated, SessionEnd::Rotate, None),
            (Cause::Delete, SessionEnd::Delete, Some("delete")),
            (Cause::Retire, SessionEnd::Retain, None),
            (Cause::Scoped, SessionEnd::Retain, None),
        ] {
            for hook in [None, Some(&role)] {
                let plan = RetirementPlan::for_cause(cause, hook);
                assert_eq!(plan.hook_role, hook);
                assert_eq!(plan.session, session);
                assert_eq!(plan.exit_interview, interview);
                assert_eq!(
                    plan.session != SessionEnd::Retain,
                    plan.session.distill().is_some() || session == SessionEnd::Delete
                );
            }
        }
    }

    /// A fresh life owes the incarnation it follows the memory side effects
    /// of a reset or a delete only: no other verb records an intent for an
    /// incarnation Core had already retired.
    #[test]
    fn a_fresh_life_owes_its_predecessor_a_reset_s_or_a_delete_s_memory_only() {
        assert_eq!(
            predecessor_cause(LifecycleEffectVerb::Reset),
            Some(RetiredIdentityCause::Reset)
        );
        assert_eq!(
            predecessor_cause(LifecycleEffectVerb::Delete),
            Some(RetiredIdentityCause::Delete)
        );
        for verb in [
            LifecycleEffectVerb::Unlisted,
            LifecycleEffectVerb::RoleMove,
            LifecycleEffectVerb::Reload,
        ] {
            assert_eq!(predecessor_cause(verb), None, "{verb:?}");
        }
    }

    /// An incarnation ends with its own retirement, a later seat of the same
    /// member, a legacy member reset that carries it on, or a mob reset;
    /// another member's facts and its own retirement start do not end it.
    #[test]
    fn an_incarnation_ends_where_core_s_journal_ends_it() {
        let other = meerkat_mob::AgentIdentity::from("beta");
        let ends = |fact: MemberLifecycleFact| ends_incarnation(&fact, &alpha(), 1);
        assert!(ends(MemberLifecycleFact::retired(alpha(), 1, lead())));
        assert!(ends(MemberLifecycleFact::seated(alpha(), 2, lead())));
        assert!(ends(MemberLifecycleFact::legacy_reset(alpha(), 1, 2)));
        assert!(ends(MemberLifecycleFact::mob_reset()));
        assert!(!ends(MemberLifecycleFact::retired(alpha(), 0, lead())));
        assert!(!ends(MemberLifecycleFact::seated(alpha(), 1, lead())));
        assert!(!ends(MemberLifecycleFact::retired(
            other.clone(),
            1,
            lead()
        )));
        assert!(!ends(MemberLifecycleFact::seated(other, 2, lead())));
        assert!(!ends(MemberLifecycleFact::retirement_started(
            alpha(),
            1,
            None,
            None
        )));
    }

    /// A failed step reached Core when the fact it journals first follows
    /// the head it read. For an incarnation it read live, that is the start
    /// of the incarnation's retirement naming a rotation or, when a host's
    /// retirement of it ended before the rotation reached Core, the fresh
    /// life Core seated after it; for an incarnation Core had retired, that
    /// fresh life; for a member Core held none of, any seat. Another fact of
    /// the member (a plain retirement's start, the seat of a rotation another
    /// step started, a retirement) is no reach.
    #[test]
    fn a_step_reaches_core_with_the_fact_it_journals_first() {
        let started =
            |rotation| MemberLifecycleFact::retirement_started(alpha(), 0, rotation, None);
        let seated_after = |rotation| {
            MemberLifecycleFact::seated(alpha(), 1, lead()).with_seat_rotation(Some(rotation))
        };
        let fresh_life = || {
            seated_after(meerkat_mob::SeatRotation::fresh_life_after(
                meerkat_mob::Generation::new(0),
            ))
        };
        let live = StepFirstFact::RetirementStart { generation: 0 };
        let retired = StepFirstFact::FreshLifeAfter { predecessor: 0 };
        for (first, fact, reached) in [
            (
                live,
                started(Some(meerkat_mob::RotationTarget::FreshSession)),
                true,
            ),
            (live, started(None), false),
            (live, fresh_life(), true),
            (
                live,
                seated_after(meerkat_mob::SeatRotation::successor(
                    meerkat_mob::Generation::new(0),
                    meerkat_mob::RotationTarget::FreshSession,
                )),
                false,
            ),
            (
                live,
                MemberLifecycleFact::retired(alpha(), 0, lead()),
                false,
            ),
            (retired, fresh_life(), true),
            (
                retired,
                MemberLifecycleFact::seated(alpha(), 1, lead()),
                false,
            ),
            (
                StepFirstFact::Seat,
                MemberLifecycleFact::seated(alpha(), 1, lead()),
                true,
            ),
            (
                StepFirstFact::Seat,
                MemberLifecycleFact::seated(meerkat_mob::AgentIdentity::from("beta"), 0, lead()),
                false,
            ),
        ] {
            assert_eq!(first.is(&fact, &alpha()), reached, "{first:?} at {fact:?}");
        }
    }

    /// A rotation's record that replaces an earlier rotation's record of the
    /// same incarnation of the mob keeps the smaller of the two heads, across
    /// verbs too. Any other record keeps its own head: one that replaces no
    /// record, an unlisting's record, a record whose step read no head, and a
    /// rotation's record over an unlisting's, over a record with no head, or
    /// over a record of another incarnation of the mob.
    #[test]
    fn a_rotation_s_record_over_an_earlier_rotation_s_keeps_the_earlier_head() {
        use LifecycleEffectVerb as Verb;
        let intent = |verb: Verb, head: Option<u64>, incarnation: &str| {
            LifecycleEffectIntent::new("mob", incarnation, "personal:alice", 0, verb, None, 0)
                .with_asked_after(head)
        };
        for (verb, head, over, earlier_head, incarnation, kept) in [
            (Verb::Reset, 5, Verb::Reset, Some(2), "one", 2),
            (Verb::Delete, 5, Verb::Reset, Some(2), "one", 2),
            (Verb::RoleMove, 5, Verb::Delete, Some(2), "one", 2),
            (Verb::Reset, 5, Verb::RoleMove, Some(7), "one", 5),
            (Verb::Reset, 5, Verb::Reset, None, "one", 5),
            (Verb::Reset, 5, Verb::Reset, Some(2), "two", 5),
            (Verb::Reset, 5, Verb::Unlisted, Some(2), "one", 5),
            (Verb::Unlisted, 5, Verb::Reset, Some(2), "one", 5),
        ] {
            let record = intent(verb, Some(head), "one");
            let earlier = intent(over, earlier_head, incarnation);
            assert_eq!(
                kept_head(&record, Some(&earlier)),
                Some(kept),
                "{verb:?} at {head} over {earlier:?}"
            );
        }
        let reset = intent(Verb::Reset, Some(5), "one");
        assert_eq!(kept_head(&reset, None), Some(5));
        let unheaded = intent(Verb::Reset, None, "one");
        assert_eq!(kept_head(&unheaded, Some(&reset)), None);
    }

    /// The note of a later retirement a Meta verb's record answered keeps
    /// the earlier one's: the live lane may read an identity's later
    /// retirement before the backlog lane reads the respawn's seat that
    /// names the earlier.
    #[test]
    #[allow(clippy::expect_used)]
    fn a_later_answered_retirement_keeps_the_earlier_one() {
        let projection = LifecycleProjection::new();
        let alice = AgentIdentity::parse("personal:alice").expect("identity");
        projection.note_answered(&alice, 3);
        projection.note_answered(&alice, 4);
        assert!(
            projection.answered(&alice, 3),
            "the earlier retirement is still answered"
        );
        assert!(projection.answered(&alice, 4));
        assert!(!projection.answered(&alice, 5));
    }

    /// An identity keeps at most [`ANSWERED_PER_IDENTITY`] notes of answered
    /// retirements, the latest; another identity's are its own.
    #[test]
    #[allow(clippy::expect_used)]
    fn answered_retirements_keep_the_latest_up_to_the_cap() {
        let projection = LifecycleProjection::new();
        let alice = AgentIdentity::parse("personal:alice").expect("identity");
        let bob = AgentIdentity::parse("personal:bob").expect("identity");
        projection.note_answered(&bob, 0);
        let cap = ANSWERED_PER_IDENTITY as u64;
        for generation in 0..=cap {
            projection.note_answered(&alice, generation);
        }
        assert!(
            !projection.answered(&alice, 0),
            "the oldest goes past the cap"
        );
        assert!((1..=cap).all(|generation| projection.answered(&alice, generation)));
        assert!(
            projection.answered(&bob, 0),
            "another identity's note stays"
        );
    }

    /// A bounded side effect that never answers is attempted as often as
    /// its bound allows, and fails timed out; one that answers is attempted
    /// once; a failing write is attempted again, and stops at its first
    /// success.
    #[tokio::test]
    async fn a_bounded_side_effect_stops_at_its_attempts() {
        let limits = EffectLimits {
            deadline: Duration::from_millis(20),
            attempts: 3,
            pause: Duration::from_millis(1),
            budget_wait: Duration::from_secs(1),
        };
        let calls = std::sync::atomic::AtomicU32::new(0);
        let calls = &calls;
        let never = bounded(limits, move || async move {
            calls.fetch_add(1, Ordering::SeqCst);
            std::future::pending::<Result<(), String>>().await
        })
        .await;
        assert_eq!(never.attempts, 3);
        assert!(
            never
                .outcome
                .as_ref()
                .is_err_and(|error| error.starts_with("timed out")),
            "{:?}",
            never.outcome
        );
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        let answered = bounded(limits, || async { Ok::<_, String>(Err::<(), _>("no")) }).await;
        assert_eq!(answered.attempts, 1, "an answer stands");
        assert!(matches!(answered.outcome, Ok(Err("no"))));

        let tries = std::sync::atomic::AtomicU32::new(0);
        let tries = &tries;
        let written = bounded(limits, move || async move {
            if tries.fetch_add(1, Ordering::SeqCst) == 0 {
                Err("busy".to_string())
            } else {
                Ok(())
            }
        })
        .await;
        assert_eq!(written.attempts, 2);
        assert!(written.outcome.is_ok());
    }

    /// The limits of the rows of a side effect whose run the realm's
    /// background budget admits.
    fn budgeted_limits() -> EffectLimits {
        EffectLimits {
            deadline: Duration::from_secs(5),
            attempts: 2,
            pause: Duration::from_millis(1),
            budget_wait: Duration::from_secs(5),
        }
    }

    /// The budget's answer while one run of the realm is in flight.
    fn ceiling() -> BudgetDenied {
        BudgetDenied::ConcurrencyCeiling { cap: 1 }
    }

    /// An attempt the realm's background budget did not admit is no
    /// attempt: the side effect waits for the budget and asks again, and
    /// only the attempts that ran count toward its bound.
    #[tokio::test]
    async fn a_budget_denial_is_no_attempt_and_the_side_effect_waits_for_the_budget() {
        let limits = budgeted_limits();
        let calls = std::sync::atomic::AtomicU32::new(0);
        let calls = &calls;
        let waits = std::sync::atomic::AtomicU32::new(0);
        let waits = &waits;
        // Four busy answers, then a failure, then the answer: more busy
        // answers than the side effect has attempts.
        let answered = bounded_admitted(
            limits,
            tokio::time::Instant::now() + limits.budget_wait,
            move |_reserved| async move {
                match calls.fetch_add(1, Ordering::SeqCst) {
                    0..=3 => Err(DistillerRunError::Busy(ceiling())),
                    4 => Err(DistillerRunError::Failed("extraction failed".to_string())),
                    _ => Ok(()),
                }
            },
            move |_wait| async move {
                waits.fetch_add(1, Ordering::SeqCst);
                Ok::<_, Unadmitted>(None)
            },
        )
        .await;
        assert_eq!(answered.outcome, Ok(()));
        assert_eq!(
            answered.attempts, 2,
            "the failure and the answer count, no busy answer does"
        );
        assert_eq!(
            waits.load(Ordering::SeqCst),
            4,
            "each busy answer waits for the budget"
        );
    }

    /// The run a wait took for the side effect is handed to its next
    /// attempt, and only to that one.
    #[tokio::test]
    async fn the_run_a_wait_took_is_handed_to_the_next_attempt() {
        let limits = budgeted_limits();
        let budget = crate::memory::BackgroundBudget::new(crate::memory::BackgroundBudgetConfig {
            runs_per_window: 10,
            window: Duration::from_mins(1),
            max_concurrent: 1,
        });
        let handed = StdMutex::new(Vec::new());
        let handed = &handed;
        let budget = &budget;
        let answered = bounded_admitted(
            limits,
            tokio::time::Instant::now() + limits.budget_wait,
            move |reserved: Option<BudgetPermit>| async move {
                let mut handed = lock(handed);
                handed.push(reserved.is_some());
                if handed.len() == 1 {
                    Err(DistillerRunError::Busy(ceiling()))
                } else {
                    Ok(())
                }
            },
            move |wait| async move {
                budget
                    .until_admissible("realm-a", wait)
                    .await
                    .map(Some)
                    .map_err(Unadmitted::Busy)
            },
        )
        .await;
        assert_eq!(answered.outcome, Ok(()));
        assert_eq!(*lock(handed), vec![false, true]);
    }

    /// A side effect the budget does not admit within its wait ends with the
    /// budget's denial, and no attempt; one whose wait is already spent ends
    /// at its next denial, asking the budget nothing; one whose wait the
    /// projection's stop ends ends stopped.
    #[tokio::test]
    async fn a_side_effect_the_budget_does_not_admit_within_its_wait_ends_busy() {
        let limits = budgeted_limits();
        let ended = bounded_admitted(
            limits,
            tokio::time::Instant::now() + limits.budget_wait,
            |_reserved| async { Err::<(), _>(DistillerRunError::Busy(ceiling())) },
            |_wait| async { Err::<Option<BudgetPermit>, _>(Unadmitted::Busy(ceiling())) },
        )
        .await;
        assert_eq!(ended.attempts, 0);
        assert_eq!(
            ended.outcome,
            Err(Unanswered::Busy {
                denied: ceiling(),
                failed: None
            })
        );

        let waits = std::sync::atomic::AtomicU32::new(0);
        let waits = &waits;
        let spent = bounded_admitted(
            limits,
            tokio::time::Instant::now(),
            |_reserved| async { Err::<(), _>(DistillerRunError::Busy(ceiling())) },
            move |_wait| async move {
                waits.fetch_add(1, Ordering::SeqCst);
                Ok::<_, Unadmitted>(None)
            },
        )
        .await;
        assert_eq!(spent.attempts, 0);
        assert_eq!(
            spent.outcome,
            Err(Unanswered::Busy {
                denied: ceiling(),
                failed: None
            })
        );
        assert_eq!(waits.load(Ordering::SeqCst), 0, "a spent wait asks nothing");

        let stopped = bounded_admitted(
            limits,
            tokio::time::Instant::now() + limits.budget_wait,
            |_reserved| async { Err::<(), _>(DistillerRunError::Busy(ceiling())) },
            |_wait| async { Err::<Option<BudgetPermit>, _>(Unadmitted::Stopped) },
        )
        .await;
        assert_eq!(stopped.attempts, 0);
        assert_eq!(stopped.outcome, Err(Unanswered::Stopped));
    }

    /// A long run prunes the failures it records as it goes, not only at a
    /// start: the store never holds more than the kept failures and one
    /// prune's worth, however many side effects the run gives up on.
    #[tokio::test]
    #[allow(clippy::expect_used)]
    async fn a_long_run_prunes_the_failures_it_records() {
        const RECORDED: u64 = 2000;
        /// The most a run leaves: the kept failures and one prune's worth.
        const MOST: usize = 1024 + 256;
        let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
            Arc::new(crate::runtime::InMemoryMetadataStore::new());
        let runtime = IdentityRuntime::new(crate::identity_first::IdentityRuntimeConfig {
            continuity_store: Arc::new(
                crate::identity_first::LocalContinuityStore::in_memory().expect("store"),
            ),
            lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
            runtime_instance_id: "long-run".to_string(),
            has_runtime_store: true,
            durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        });
        runtime.set_identity_records(Arc::clone(&records), "long-run".to_string());
        let member = meerkat_mob::AgentIdentity::from("alpha");
        for index in 0..RECORDED {
            let identity =
                AgentIdentity::parse(&format!("personal:failed-{index:04}")).expect("identity");
            let failed = FailedEffect {
                identity: &identity,
                member: &member,
                generation: 0,
                session: None,
                effect: LifecycleEffectKind::AfterCreate,
                attempts: 3,
                error: "timed out".to_string(),
                cause: LifecycleEffectFailureCause::Failed,
            };
            runtime
                .record_lifecycle_effect_failure(
                    Owed {
                        incarnation: "long-run",
                        cursor: index + 1,
                    },
                    &failed,
                )
                .await
                .expect("record the failure");
        }
        let kept = records
            .lifecycle_effect_failures("long-run", 0, usize::MAX)
            .await
            .expect("read the failures")
            .len();
        assert!(kept <= MOST, "the run kept {kept} failures");
    }

    /// The sessions of the rows whose harvest meets a busy background
    /// budget: each holds one compaction discard and no transcript, and
    /// whether a session is private fails to read the first
    /// `privacy_failures` times it is asked.
    #[derive(Default)]
    struct BudgetRowSessions {
        privacy_failures: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl crate::memory::distiller::TranscriptSource for BudgetRowSessions {
        async fn read(
            &self,
            _session_key: &str,
            _from_index: u64,
        ) -> Result<
            Option<crate::memory::distiller::TranscriptSlice>,
            crate::memory::distiller::DistillerError,
        > {
            Ok(None)
        }

        async fn private_to_a_person(
            &self,
            _session_key: &str,
        ) -> Result<bool, crate::memory::distiller::DistillerError> {
            let failing = self
                .privacy_failures
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok();
            if failing {
                return Err(crate::memory::distiller::DistillerError::Transcript(
                    "the session's labels did not read".to_string(),
                ));
            }
            Ok(false)
        }
    }

    #[async_trait::async_trait]
    impl crate::memory::distiller::CompactionDiscardSource for BudgetRowSessions {
        async fn read_discards(
            &self,
            session_key: &str,
            _limit: usize,
        ) -> Result<Vec<DiscardEntry>, crate::memory::distiller::DistillerError> {
            Ok(vec![discard_of(session_key)])
        }
    }

    /// The compaction discard the memory of `session_key` holds.
    fn discard_of(session_key: &str) -> DiscardEntry {
        DiscardEntry {
            content: format!("DISCARD of {session_key}"),
            range: Some((0, 1)),
        }
    }

    /// The distiller's model client: never asked, since the budget is busy
    /// or the session's privacy does not read.
    struct UnaskedModel;

    #[async_trait::async_trait]
    impl crate::memory::distiller::DistillerClientHandle for UnaskedModel {
        async fn client(
            &self,
        ) -> Result<Arc<dyn meerkat_client::LlmClient>, crate::memory::distiller::DistillerError>
        {
            Ok(Arc::new(meerkat_client::TestClient::default()))
        }

        fn invalidate(&self) {}
    }

    /// An identity runtime with no session bridge, over an in-memory record
    /// store, and agent memory over a store in `dir` whose distiller reads
    /// `sessions` and emits its timeline events to `events`; and that
    /// distiller.
    #[allow(clippy::expect_used)]
    fn runtime_with_budgeted_memory(
        dir: &std::path::Path,
        sessions: Arc<BudgetRowSessions>,
        events: &Arc<crate::memory::events::CollectingEventSink>,
    ) -> (
        IdentityRuntime,
        crate::identity_first::AgentMemoryRuntimeInjector,
        Arc<crate::memory::distiller::DistillerEngine>,
    ) {
        let runtime = IdentityRuntime::new(crate::identity_first::IdentityRuntimeConfig {
            continuity_store: Arc::new(
                crate::identity_first::LocalContinuityStore::in_memory().expect("store"),
            ),
            lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
            runtime_instance_id: "budget-rows".to_string(),
            has_runtime_store: true,
            durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        });
        runtime.set_identity_records(
            Arc::new(crate::runtime::InMemoryMetadataStore::new()),
            "budget-rows".to_string(),
        );
        let store =
            Arc::new(crate::SqliteAgentMemoryStore::open(dir).expect("open the memory store"));
        let distiller = Arc::new(crate::memory::distiller::DistillerEngine::new(
            crate::memory::distiller::DistillerProfile::embedded_default(),
            crate::memory::distiller::DistillerConfig {
                enabled: true,
                ..crate::memory::distiller::DistillerConfig::default()
            },
            Arc::new(UnaskedModel),
            store.clone(),
            store.clone(),
            Arc::clone(&sessions) as Arc<dyn crate::memory::distiller::TranscriptSource>,
            Some(sessions as Arc<dyn crate::memory::distiller::CompactionDiscardSource>),
            None,
            "default",
        ));
        distiller.set_event_sink(Arc::clone(events) as Arc<dyn crate::memory::MemoryEventSink>);
        let memory = crate::identity_first::AgentMemoryRuntimeInjector::new(
            store,
            crate::identity_first::AgentMemoryConfig::default(),
        )
        .with_distiller(Arc::clone(&distiller));
        (runtime, memory, distiller)
    }

    /// The bounds of a harvest in the rows that wait a busy budget out.
    fn short_budget_limits() -> EffectLimits {
        EffectLimits {
            deadline: Duration::from_secs(10),
            attempts: 2,
            pause: Duration::from_millis(1),
            budget_wait: Duration::from_millis(200),
        }
    }

    /// The reset of alpha's incarnation 0, which ended `session`.
    fn reset_of(session: &SessionId) -> Retirement {
        Retirement {
            member: alpha(),
            generation: 0,
            session: Some(session.clone()),
            cause: RetiredIdentityCause::Reset,
            retired_at_ms: None,
            hook_role: None,
        }
    }

    /// A harvest the realm's background budget does not admit within its
    /// wait is given up, recorded with the cause `budget_busy`, and the
    /// denial that gave it up is reported as a run the budget skipped
    /// (`memory.budget.denied`), once: the denials it waited through are
    /// not.
    ///
    /// RED before a harvest given up reported its denial: no denial of the
    /// budget reached the timeline.
    #[tokio::test]
    #[allow(clippy::expect_used)]
    async fn a_harvest_given_up_on_a_busy_budget_reports_the_denial() {
        let dir = tempfile::tempdir().expect("memory dir");
        let events = Arc::new(crate::memory::events::CollectingEventSink::new());
        let (runtime, memory, distiller) = runtime_with_budgeted_memory(
            dir.path(),
            Arc::new(BudgetRowSessions::default()),
            &events,
        );
        let _held = distiller
            .hold_budget()
            .expect("the budget admits the holder");
        let identity = AgentIdentity::parse("personal:alpha").expect("identity");
        let session = SessionId::new();

        runtime
            .harvest_owed_compaction(
                &identity,
                &reset_of(&session),
                &session.to_string(),
                &memory,
                OwedCompaction::Fallback {
                    failed: None,
                    published: None,
                },
                Owed {
                    incarnation: "budget-rows",
                    cursor: 1,
                },
                short_budget_limits(),
            )
            .await
            .expect("the harvest is given up and recorded");

        let failures = runtime
            .lifecycle_effect_failures(0, 16)
            .await
            .expect("the recorded failures read");
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert_eq!(
            failures[0].cause,
            LifecycleEffectFailureCause::BudgetBusy,
            "{failures:?}"
        );
        assert_eq!(
            events.types(),
            vec!["memory.budget.denied"],
            "the denial that gave the harvest up is reported once"
        );
    }

    /// A step Core refused hands the batch it settled back to the session
    /// and harvests it before the refusal is answered: a harvest the budget
    /// does not admit is reported as a run the budget skipped
    /// (`memory.budget.denied`), and the session's memory keeps the batch.
    ///
    /// RED before such a harvest reported its denial: it was only logged.
    #[tokio::test]
    #[allow(clippy::expect_used)]
    async fn a_handed_back_harvest_the_budget_does_not_admit_reports_the_denial() {
        let dir = tempfile::tempdir().expect("memory dir");
        let events = Arc::new(crate::memory::events::CollectingEventSink::new());
        let (runtime, memory, distiller) = runtime_with_budgeted_memory(
            dir.path(),
            Arc::new(BudgetRowSessions::default()),
            &events,
        );
        runtime.set_agent_memory(Some(memory)).await;
        let _held = distiller
            .hold_budget()
            .expect("the budget admits the holder");
        let identity = AgentIdentity::parse("personal:alpha").expect("identity");
        let session_key = SessionId::new().to_string();
        runtime.lifecycle_projection.stash_owed_compaction(
            &identity,
            0,
            OwedCompaction::Batch {
                discards: vec![discard_of(&session_key)],
                session_key,
            },
        );

        runtime.hand_back_owed_compaction(&identity, 0, true).await;

        assert_eq!(
            events.types(),
            vec!["memory.budget.denied"],
            "the handed-back harvest's denial is reported"
        );
    }

    /// A harvest whose settled batch failed, and whose fallback the budget
    /// then does not admit within its wait, keeps one record that says
    /// both: the attempt the batch made counts, and the error names its
    /// failure beside the budget's denial.
    ///
    /// RED before the record counted the batch: the fallback's record
    /// replaced the batch's failure and counted no attempt.
    #[tokio::test]
    #[allow(clippy::expect_used)]
    async fn a_failed_batch_then_a_fallback_the_budget_keeps_busy_records_both() {
        let dir = tempfile::tempdir().expect("memory dir");
        let events = Arc::new(crate::memory::events::CollectingEventSink::new());
        let (runtime, memory, distiller) = runtime_with_budgeted_memory(
            dir.path(),
            Arc::new(BudgetRowSessions {
                privacy_failures: std::sync::atomic::AtomicUsize::new(1),
            }),
            &events,
        );
        let _held = distiller
            .hold_budget()
            .expect("the budget admits the holder");
        let identity = AgentIdentity::parse("personal:alpha").expect("identity");
        let session = SessionId::new();
        let session_key = session.to_string();

        runtime
            .harvest_owed_compaction(
                &identity,
                &reset_of(&session),
                &session_key,
                &memory,
                OwedCompaction::Batch {
                    session_key: session_key.clone(),
                    discards: vec![discard_of(&session_key)],
                },
                Owed {
                    incarnation: "budget-rows",
                    cursor: 1,
                },
                short_budget_limits(),
            )
            .await
            .expect("the harvest is given up and recorded");

        let failures = runtime
            .lifecycle_effect_failures(0, 16)
            .await
            .expect("the recorded failures read");
        assert_eq!(failures.len(), 1, "{failures:?}");
        let ended = &failures[0];
        assert_eq!(
            (ended.cause, ended.attempts),
            (LifecycleEffectFailureCause::BudgetBusy, 1),
            "{ended:?}"
        );
        assert!(
            ended
                .error
                .contains("the harvest of the settled compaction batch failed")
                && ended.error.contains("did not admit"),
            "{ended:?}"
        );
    }

    /// A fallback harvest whose attempt ran and failed, and whose next
    /// attempt the budget then does not admit within its wait, keeps one
    /// record that says both: the failed attempt counts, and the error names
    /// its failure beside the budget's denial.
    ///
    /// RED before the record named that failure: it counted the attempt and
    /// named only the budget's denial.
    #[tokio::test]
    #[allow(clippy::expect_used)]
    async fn a_failed_fallback_attempt_then_a_busy_budget_records_both() {
        let dir = tempfile::tempdir().expect("memory dir");
        let events = Arc::new(crate::memory::events::CollectingEventSink::new());
        let (runtime, memory, distiller) = runtime_with_budgeted_memory(
            dir.path(),
            Arc::new(BudgetRowSessions {
                privacy_failures: std::sync::atomic::AtomicUsize::new(1),
            }),
            &events,
        );
        let _held = distiller
            .hold_budget()
            .expect("the budget admits the holder");
        let identity = AgentIdentity::parse("personal:alpha").expect("identity");
        let session = SessionId::new();

        runtime
            .harvest_owed_compaction(
                &identity,
                &reset_of(&session),
                &session.to_string(),
                &memory,
                OwedCompaction::Fallback {
                    failed: None,
                    published: None,
                },
                Owed {
                    incarnation: "budget-rows",
                    cursor: 1,
                },
                short_budget_limits(),
            )
            .await
            .expect("the harvest is given up and recorded");

        let failures = runtime
            .lifecycle_effect_failures(0, 16)
            .await
            .expect("the recorded failures read");
        assert_eq!(failures.len(), 1, "{failures:?}");
        let ended = &failures[0];
        assert_eq!(
            (ended.cause, ended.attempts),
            (LifecycleEffectFailureCause::BudgetBusy, 1),
            "{ended:?}"
        );
        assert!(
            ended.error.contains("the session's labels did not read")
                && ended.error.contains("did not admit"),
            "{ended:?}"
        );
    }

    /// A side effect whose run the realm's background budget admits waits
    /// for it, by default, at most as long as one run of the distiller's
    /// may take within a step (its pre-rotation bound, 15 seconds): the
    /// bound the deployment guide states.
    #[test]
    fn the_budget_wait_defaults_to_one_distiller_run_s_bound() {
        assert_eq!(
            EffectLimits::default().budget_wait,
            crate::memory::distiller::PRE_ROTATION_TIMEOUT
        );
        assert_eq!(EffectLimits::default().budget_wait, Duration::from_secs(15));
    }
}
