//! Facts the mob's actor, its tasks and its loops record for the idle scan
//! (`actor::idle_scan`): each one a reason the scan cannot say idle that no
//! read of a member or of the actor's own accounting would show.
//!
//! One shared object per actor, handed to the code that learns each fact
//! (the actor, its tasks and loops, and the mob's handles). Every mark is
//! raised where the fact arises and cleared by the scan, by the rule written
//! at its field. Nothing here decides anything: the idle close and every
//! released path never read it.
//!
//! INBOX HAND-OVERS. An item the mob hands to a member's inbox goes into one
//! comms runtime object. The scan reads a member's inbox through the object
//! the provisioner hands out at the observation, which may be another one
//! (the session handle was replaced since). So wherever the mob learns the
//! object an item for a member is addressed to, it records the member's
//! session and a WEAK reference to that object. The sites are the variants
//! of [`HandoverSite`]: the two places that resolve a hosted member's
//! endpoint (peer messages, the wiring notices and the kickoff notices are
//! addressed from one), the retirement's own resolution of the wired peers
//! (the notices of a retirement and of a spawn rollback), the lookup of a
//! session's event injector, the resume's notification, and a helper's
//! wiring. A mark says "this object's inbox must be read", not "this
//! item": one mark per session and object. The scan reads the marked
//! object itself (see `actor::idle_scan`).
//!
//! WHO RAISES A HAND-OVER MARK. Three ways; every site is one of them, and
//! none lets the scan end a mark whose item is still to come.
//!
//! - The actor's own step: the two resolvers of a hosted member's endpoint
//!   and the lookup of the orchestrator's injector. It never runs beside
//!   the scan (the actor is inside the observation).
//! - A task the actor started and holds in a set its released busy counts
//!   read: a member's turn admission in flight and a spawn's activation
//!   (the direct turn's injected event), a flow run (its step), a
//!   retirement's effect task (its notices), and the resume's post-commit
//!   member work (its notification), whose observer is a task of the work
//!   set besides. The scan runs only while those counts are idle, and only
//!   the actor's own step puts a task into those sets: none runs beside
//!   the scan either. (The build's resume notification is raised before
//!   the actor exists.)
//! - Work the actor did not start, in a caller's own future or a task of a
//!   handle: it holds a work guard (`work_guard`) taken BEFORE the raise
//!   and held until the send is done. That is a delegation's run, and a
//!   delegation that seats and wires its helper in its caller's own
//!   future. The scan ends a mark on an empty read only when no guard was
//!   taken, and none was open, between its readings of the guard on both
//!   sides of that read.
//!
//! A new site that raises a mark from anywhere else takes a guard first.
//!
//! NOT MARKED, a hand-over: the notice a helper's wiring sends to a PARENT
//! that is not a member of this mob hosted here (`delegation.rs`). The
//! parent is wired as an external peer; its inbox is then no member's inbox
//! of this mob, and this mob's observation does not speak for it. A parent
//! that is such a member is marked.
//!
//! FLOW RUNS. Every turn a flow run starts on a member is recorded under
//! its run, so that a run whose task is aborted marks exactly the members it
//! dispatched to.
//!
//! NOT MARKED: the abort of a kickoff outcome waiter
//! (`spawn_kickoff_outcome_waiter` in `actor.rs`, aborted through
//! `InitialTurnHandle::abort_and_join` on a member's disposal in
//! `actor/retirement_io.rs` and at two places in `actor.rs` where a
//! member's kickoff tracking is replaced or dropped). The waiter only
//! awaits the kickoff's completion and reports it to the actor: it starts
//! nothing in a member's runtime, so its abort leaves no work behind.

use super::provisioner::MobProvisioner;
use crate::event::MemberRef;
use crate::ids::{AgentIdentity, RunId};
use meerkat_core::agent::CommsRuntime as CoreCommsRuntime;
use meerkat_core::event_injector::SubscribableInjector;
use meerkat_core::types::SessionId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

/// Where the mob raised an inbox hand-over mark. Nothing is decided on it:
/// it names the site in the trace, and a test reads how often a site
/// raised a mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum HandoverSite {
    /// The resolver of a hosted member's endpoint: peer messages, the
    /// wiring notices and the kickoff notices.
    WiringEndpoint,
    /// The resolver of a peer's endpoint for a retiring member's unwire.
    RetiringUnwireEndpoint,
    /// The retirement's own resolution of the wired peers: the notices of
    /// a retirement and of a spawn rollback.
    RetirementNotices,
    /// The injected event of an autonomous member's direct turn.
    DirectTurn,
    /// The injected orchestrator lifecycle notification.
    OrchestratorLifecycle,
    /// The injected autonomous flow step.
    FlowStep,
    /// The orchestrator's resume notification.
    ResumeNotification,
    /// A helper wiring's notice to the helper.
    HelperWiring,
    /// A helper wiring's notice to its parent, where the parent is a member
    /// of this mob hosted here.
    HelperParentNotice,
    /// A test raised the mark itself.
    #[cfg(test)]
    Row,
}

/// One inbox hand-over mark: the comms runtime object an item for the member
/// of `session_id` was addressed to.
#[derive(Clone)]
pub(crate) struct InboxHandoverMark {
    /// The mark's own id, by which the scan settles it.
    pub(crate) id: u64,
    pub(crate) session_id: SessionId,
    /// The object, held weakly; `None` once it was found gone (the weak
    /// reference is then dropped, so the mark holds no memory of the
    /// object).
    pub(crate) comms: Option<Weak<dyn CoreCommsRuntime>>,
    /// The session's registration when the mark was raised, where the raise
    /// site could read it without waiting; otherwise the one the first scan
    /// that read the session registered found. A gone object's mark ends
    /// when the session has another registration, or none.
    pub(crate) registration: Option<meerkat_runtime::RuntimeSessionRegistrationWitness>,
    /// How often the mob raised this mark: once when it was made, and once
    /// more for every later hand-over to the same object. The scan ends a
    /// mark only while this is still the count its attempt read.
    pub(crate) raises: u64,
    /// The count of raises at which an attempt of the scan read the
    /// runtime's answer "not registered" for this mark's session, where no
    /// member read covered it. That first read ends nothing: the mark ends
    /// when the next attempt reads the same at the same count. Any attempt
    /// that reads another answer forgets it, and so does the start of the
    /// next observation.
    pub(crate) unregistered_read_at: Option<u64>,
}

impl InboxHandoverMark {
    /// Whether an earlier attempt read "not registered" for this mark as it
    /// stands now (no raise since).
    pub(crate) fn unregistered_read_before(&self) -> bool {
        self.unregistered_read_at == Some(self.raises)
    }
}

/// The three kinds of session mark the scan ends by what it reads of the
/// session's registration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SessionMarkKind {
    AbortedTask,
    PreviousAttachmentCleanup,
    InputsRequeued,
}

#[derive(Default)]
struct Marks {
    /// Sessions this actor bound, or tried to bind, to an identity, beyond
    /// the ones on its roster: the session a spawn's provision named before
    /// the spawn completed, and every session the machine recorded bound.
    bound_sessions: BTreeSet<SessionId>,
    /// Sessions an aborted task of the actor concerned (`aborted_task_left_
    /// work`): the session a pending spawn was building when its task was
    /// aborted, and the sessions an aborted flow run dispatched a turn to.
    /// A mark stands until the runtime holds no registration of its session
    /// any more.
    aborted_task_sessions: BTreeSet<SessionId>,
    /// An aborted task concerned members nothing names (a flow run's task
    /// with no record of its dispatches): the next scan marks every member
    /// hosted here.
    aborted_task_concerns_every_member: bool,
    /// Members whose stopped attachment was still cleaning up when this
    /// actor's start took them over (`previous_attachment_cleanup`), with
    /// the registration that was current then. A mark stands until the
    /// member's session has another registration, or none.
    previous_attachment_cleanup:
        BTreeMap<SessionId, meerkat_runtime::RuntimeSessionRegistrationWitness>,
    /// Sessions whose live attachment an explicit resume retired with its
    /// queued inputs requeued for a rebuild (`inputs_owed_to_no_
    /// registration`). THE RULE OF THIS MARK, stated here once (the scan
    /// and its rows point at it). For a session a member read of the
    /// attempt covered: the mark ends when that read finds the session
    /// registered again, or the store shows the work the session holds
    /// (which is then accounted as durable work). For a session no member
    /// read covered (its member left the roster, or was not read): the
    /// mark ends when the runtime, asked without waiting, holds no
    /// registration of the session, at the second attempt of one
    /// observation that reads so; where the runtime cannot be asked, the
    /// mark stands.
    inputs_requeued: BTreeSet<SessionId>,
    /// How often a session mark of the three kinds above was raised. The
    /// scan settles those marks only while this is still the count its
    /// attempt read: a raise since is newer than what the attempt read.
    session_marks_raised: u64,
    /// The session marks whose ending answer an attempt of the scan read
    /// from the runtime alone, for a session no member read covered. That
    /// first read ends nothing; the next attempt that reads the same ends
    /// the mark. Replaced by every attempt; a raise of the mark drops it;
    /// the start of an observation empties it.
    ending_read_once: BTreeSet<(SessionMarkKind, SessionId)>,
    /// The inbox hand-over marks (`peer_delivery_unconfirmed`): see the
    /// module documentation and [`InboxHandoverMark`].
    inbox_handovers: Vec<InboxHandoverMark>,
    next_inbox_handover_id: u64,
    /// The sessions each flow run dispatched a turn to. A run's record is
    /// dropped when the actor drops the run after its end, or taken when
    /// the run's task is aborted.
    flow_run_sessions: BTreeMap<RunId, BTreeSet<SessionId>>,
}

impl Marks {
    /// A session mark was raised: the count moves, and a remembered first
    /// ending read of that mark is dropped (it starts over).
    fn session_mark_raised(&mut self, kind: SessionMarkKind, session_id: &SessionId) {
        self.session_marks_raised = self.session_marks_raised.wrapping_add(1);
        self.ending_read_once.remove(&(kind, session_id.clone()));
    }
}

/// The marks of one actor. See the module documentation.
#[derive(Default)]
pub(crate) struct IdleScanMarks {
    /// The last scan of the remote turn intents could not read its store
    /// (`remote_turn_intents_unread`). Written by that loop after every
    /// scan: raised by a failed one, lowered by the next that reads.
    remote_turn_scan_failed: AtomicBool,
    marks: std::sync::Mutex<Marks>,
    /// How often each site raised an inbox hand-over mark, for the rows.
    #[cfg(test)]
    raised: std::sync::Mutex<BTreeMap<HandoverSite, usize>>,
}

/// What the scan takes from the marks at one observation.
#[derive(Default)]
pub(crate) struct IdleScanMarksSnapshot {
    pub(crate) bound_sessions: BTreeSet<SessionId>,
    pub(crate) aborted_task_sessions: BTreeSet<SessionId>,
    pub(crate) aborted_task_concerns_every_member: bool,
    pub(crate) previous_attachment_cleanup:
        BTreeMap<SessionId, meerkat_runtime::RuntimeSessionRegistrationWitness>,
    pub(crate) inputs_requeued: BTreeSet<SessionId>,
    pub(crate) remote_turn_scan_failed: bool,
    /// The count of session mark raises when this was taken.
    pub(crate) session_marks_raised: u64,
    /// The session marks whose ending answer an earlier attempt read once.
    pub(crate) ending_read_once: BTreeSet<(SessionMarkKind, SessionId)>,
}

impl IdleScanMarks {
    fn marks(&self) -> std::sync::MutexGuard<'_, Marks> {
        self.marks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// This actor bound, or tried to bind, `session_id` to an identity.
    pub(crate) fn note_bound_session(&self, session_id: &SessionId) {
        let mut marks = self.marks();
        if !marks.bound_sessions.contains(session_id) {
            marks.bound_sessions.insert(session_id.clone());
        }
    }

    /// The actor aborted a task it had spawned for `identity` while the mob
    /// keeps running; `session_id` is the session that task was building or
    /// driving. Every abort site names one: a task whose session nothing
    /// names is a flow run's, and goes through
    /// [`Self::note_aborted_flow_task`].
    pub(crate) fn note_aborted_task(&self, identity: &AgentIdentity, session_id: &SessionId) {
        tracing::debug!(
            agent_identity = %identity,
            session_id = %session_id,
            "the mob's actor aborted a task it had spawned: what the task started is not \
             accounted for until that session's registration has ended"
        );
        let mut marks = self.marks();
        marks.aborted_task_sessions.insert(session_id.clone());
        marks.session_mark_raised(SessionMarkKind::AbortedTask, session_id);
    }

    /// The actor took the flow run `run_id` into its tables: its record
    /// starts, empty.
    pub(crate) fn note_flow_run_started(&self, run_id: &RunId) {
        self.marks()
            .flow_run_sessions
            .entry(run_id.clone())
            .or_default();
    }

    /// The flow run `run_id` dispatches a turn to the member whose session
    /// is `session_id`: recorded before anything is delivered.
    pub(crate) fn note_flow_dispatch(&self, run_id: &RunId, session_id: &SessionId) {
        self.marks()
            .flow_run_sessions
            .entry(run_id.clone())
            .or_default()
            .insert(session_id.clone());
    }

    /// The actor aborted the task of the flow run `run_id` while the mob
    /// keeps running: the sessions that run dispatched to are marked
    /// (`aborted_task_left_work`) and leave the run's record, which stays,
    /// empty, until the actor drops the run. A run whose record is empty
    /// dispatched to no member, or was marked already, and marks none. A
    /// run with NO record (it must not happen: a record starts with the run
    /// and ends where the actor drops the run) cannot be shown to have
    /// started nothing: every member hosted here is marked.
    pub(crate) fn note_aborted_flow_task(&self, run_id: &RunId) {
        let mut marks = self.marks();
        match marks.flow_run_sessions.get_mut(run_id).map(std::mem::take) {
            Some(sessions) => {
                tracing::debug!(
                    run_id = %run_id,
                    sessions = sessions.len(),
                    "the mob's actor aborted a flow run's task: what the run started on the \
                     members it dispatched to is not accounted for until those sessions' \
                     registrations have ended"
                );
                for session_id in sessions {
                    marks.session_mark_raised(SessionMarkKind::AbortedTask, &session_id);
                    marks.aborted_task_sessions.insert(session_id);
                }
            }
            None => marks.aborted_task_concerns_every_member = true,
        }
    }

    /// The actor dropped the flow run `run_id` from its tables: its record
    /// is dropped.
    pub(crate) fn forget_flow_run(&self, run_id: &RunId) {
        self.marks().flow_run_sessions.remove(run_id);
    }

    /// How often `site` raised an inbox hand-over mark on this actor.
    #[cfg(test)]
    pub(crate) fn raised_at(&self, site: HandoverSite) -> usize {
        self.raised
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&site)
            .copied()
            .unwrap_or(0)
    }

    /// An item for the member whose session is `session_id` is addressed to
    /// `comms`: that object's inbox must be read. `registration` is the
    /// session's registration now, where the caller can read it without
    /// waiting. `site` names the caller.
    ///
    /// One mark per session and object: a second hand-over to an object
    /// already marked keeps the one mark (found by holding both weak
    /// references; nothing is decided on it) and counts one more raise, so
    /// that a scan which read the mark before does not end it. A mark
    /// whose object is gone
    /// drops its weak reference here, and one such mark is kept per session,
    /// so the marks of a mob that is never observed stay small.
    pub(crate) fn note_inbox_handover(
        &self,
        session_id: &SessionId,
        comms: &Arc<dyn CoreCommsRuntime>,
        registration: Option<meerkat_runtime::RuntimeSessionRegistrationWitness>,
        site: HandoverSite,
    ) {
        tracing::trace!(session_id = %session_id, ?site, "an inbox hand-over is marked");
        #[cfg(test)]
        {
            *self
                .raised
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(site)
                .or_default() += 1;
        }
        let object = Arc::downgrade(comms);
        let mut marks = self.marks();
        let mut known = false;
        for mark in marks
            .inbox_handovers
            .iter_mut()
            .filter(|mark| &mark.session_id == session_id)
        {
            if mark
                .comms
                .as_ref()
                .is_some_and(|held| held.strong_count() == 0)
            {
                mark.comms = None;
            }
            if mark
                .comms
                .as_ref()
                .is_some_and(|held| Weak::ptr_eq(held, &object))
            {
                known = true;
                mark.raises = mark.raises.wrapping_add(1);
                if mark.registration.is_none() {
                    mark.registration.clone_from(&registration);
                }
            }
        }
        // One mark of a gone object per session: the one raised last stands
        // (its registration is the latest, so it ends no earlier than the
        // others would).
        let last_gone = marks
            .inbox_handovers
            .iter()
            .rposition(|mark| &mark.session_id == session_id && mark.comms.is_none());
        if let Some(last_gone) = last_gone {
            let mut index = 0;
            marks.inbox_handovers.retain(|mark| {
                let keep =
                    index == last_gone || &mark.session_id != session_id || mark.comms.is_some();
                index += 1;
                keep
            });
        }
        if known {
            return;
        }
        let id = marks.next_inbox_handover_id;
        marks.next_inbox_handover_id = id.wrapping_add(1);
        marks.inbox_handovers.push(InboxHandoverMark {
            id,
            session_id: session_id.clone(),
            comms: Some(object),
            registration,
            raises: 1,
            unregistered_read_at: None,
        });
    }

    /// The inbox hand-over marks as they stand, for one attempt of the scan.
    pub(crate) fn inbox_handovers(&self) -> Vec<InboxHandoverMark> {
        self.marks().inbox_handovers.clone()
    }

    /// The scan settled these hand-over marks: `ended` are cleared, each by
    /// its id and the count of raises the attempt read, and each of
    /// `witnessed` gets the registration the scan read for its session,
    /// where the mark had none. A mark the mob raised again since the
    /// attempt read it (its count moved) is not cleared: the hand-over that
    /// raised it came after what the attempt read of its object.
    /// `unregistered_reads` are the marks for which the attempt read the
    /// runtime's "not registered" (by id and count of raises): a standing
    /// mark remembers that read, and every other mark forgets an earlier
    /// one.
    pub(crate) fn settle_inbox_handovers(
        &self,
        ended: &[(u64, u64)],
        witnessed: Vec<(u64, meerkat_runtime::RuntimeSessionRegistrationWitness)>,
        unregistered_reads: &[(u64, u64)],
    ) {
        let mut marks = self.marks();
        marks
            .inbox_handovers
            .retain(|mark| !ended.contains(&(mark.id, mark.raises)));
        for mark in &mut marks.inbox_handovers {
            mark.unregistered_read_at = unregistered_reads
                .contains(&(mark.id, mark.raises))
                .then_some(mark.raises);
        }
        for (id, registration) in witnessed {
            if let Some(mark) = marks
                .inbox_handovers
                .iter_mut()
                .find(|mark| mark.id == id && mark.registration.is_none())
            {
                mark.registration = Some(registration);
            }
        }
    }

    /// The start took over `session_id` while its stopped attachment's
    /// cleanup was still running; `registration` was current then.
    pub(crate) fn note_previous_attachment_cleanup(
        &self,
        session_id: &SessionId,
        registration: meerkat_runtime::RuntimeSessionRegistrationWitness,
    ) {
        let mut marks = self.marks();
        marks
            .previous_attachment_cleanup
            .insert(session_id.clone(), registration);
        marks.session_mark_raised(SessionMarkKind::PreviousAttachmentCleanup, session_id);
    }

    /// An explicit resume retired `session_id`'s live attachment and its
    /// queued inputs were requeued for the rebuild that is to follow.
    pub(crate) fn note_inputs_requeued(&self, session_id: &SessionId) {
        let mut marks = self.marks();
        marks.inputs_requeued.insert(session_id.clone());
        marks.session_mark_raised(SessionMarkKind::InputsRequeued, session_id);
    }

    /// This mob's retirement of the member whose session is `session_id`
    /// reached its terminal with that session ARCHIVED (MobMachine's
    /// `ObserveMemberRetirementArchived` with the disposal `Archived`,
    /// committed). No registration of the session is left to take what was
    /// handed to it, so every mark that ends on "the runtime holds no
    /// registration of the session" ends here: its inbox hand-over marks
    /// and its three session marks.
    ///
    /// The scan ends such a mark only by asking the runtime through a comms
    /// object (the marked one, or a member's hosted here). A mob whose last
    /// member was retired has none to ask through, and the retired
    /// member's own object is gone: without this, the marks of a retired
    /// worker would stand for as long as its mob has no other member.
    ///
    /// Called by the actor's own step, which never runs beside the scan. A
    /// mark raised after it is a new mark and stands by the scan's rule.
    pub(crate) fn note_session_archived_by_retirement(&self, session_id: &SessionId) {
        let mut marks = self.marks();
        marks
            .inbox_handovers
            .retain(|mark| &mark.session_id != session_id);
        marks.aborted_task_sessions.remove(session_id);
        marks.previous_attachment_cleanup.remove(session_id);
        marks.inputs_requeued.remove(session_id);
        marks
            .ending_read_once
            .retain(|(_, marked)| marked != session_id);
    }

    /// The remote turn loop's last scan read its store, or could not.
    pub(crate) fn set_remote_turn_scan_failed(&self, failed: bool) {
        self.remote_turn_scan_failed.store(failed, Ordering::SeqCst);
    }

    /// What stands now, for one observation.
    pub(crate) fn snapshot(&self) -> IdleScanMarksSnapshot {
        let marks = self.marks();
        IdleScanMarksSnapshot {
            bound_sessions: marks.bound_sessions.clone(),
            aborted_task_sessions: marks.aborted_task_sessions.clone(),
            aborted_task_concerns_every_member: marks.aborted_task_concerns_every_member,
            previous_attachment_cleanup: marks.previous_attachment_cleanup.clone(),
            inputs_requeued: marks.inputs_requeued.clone(),
            remote_turn_scan_failed: self.remote_turn_scan_failed.load(Ordering::SeqCst),
            session_marks_raised: marks.session_marks_raised,
            ending_read_once: marks.ending_read_once.clone(),
        }
    }

    /// The scan resolved "every member hosted here" into these sessions.
    pub(crate) fn resolve_aborted_task_members(&self, sessions: impl Iterator<Item = SessionId>) {
        let mut marks = self.marks();
        marks.aborted_task_concerns_every_member = false;
        for session_id in sessions {
            marks.session_mark_raised(SessionMarkKind::AbortedTask, &session_id);
            marks.aborted_task_sessions.insert(session_id);
        }
    }

    /// The scan took these bound sessions into its own state: they leave
    /// the marks. (The session marks are cleared by
    /// [`Self::settle_session_marks`] alone.)
    pub(crate) fn clear_bound_sessions(&self, bound_sessions: &[SessionId]) {
        let mut marks = self.marks();
        for session_id in bound_sessions {
            marks.bound_sessions.remove(session_id);
        }
    }

    /// A row lifts one `previous_attachment_cleanup` mark itself and
    /// touches nothing else of the marks.
    #[cfg(test)]
    pub(crate) fn lift_previous_attachment_cleanup(&self, session_id: &SessionId) {
        self.marks().previous_attachment_cleanup.remove(session_id);
    }

    /// One attempt of the scan settled the session marks it took at the
    /// count `raised`: the ended ones are cleared, and `read_once` (the
    /// marks whose ending answer it read from the runtime alone) replaces
    /// what earlier attempts remembered. Both only while no session mark
    /// was raised since the attempt took them: otherwise a raise is newer
    /// than what the attempt read, nothing is cleared, nothing is
    /// remembered, and the next attempt starts over.
    pub(crate) fn settle_session_marks(
        &self,
        raised: u64,
        aborted_task_sessions: &[SessionId],
        previous_attachment_cleanup: &[SessionId],
        inputs_requeued: &[SessionId],
        read_once: BTreeSet<(SessionMarkKind, SessionId)>,
    ) {
        let mut marks = self.marks();
        if marks.session_marks_raised != raised {
            marks.ending_read_once.clear();
            return;
        }
        for session_id in aborted_task_sessions {
            marks.aborted_task_sessions.remove(session_id);
        }
        for session_id in previous_attachment_cleanup {
            marks.previous_attachment_cleanup.remove(session_id);
        }
        for session_id in inputs_requeued {
            marks.inputs_requeued.remove(session_id);
        }
        marks.ending_read_once = read_once;
    }

    /// An observation begins: every first ending read the last one
    /// remembered is forgotten, of the session marks and of the hand-over
    /// marks alike. A first read counts only inside the observation that
    /// made it, so the first attempt of every observation ends no mark on
    /// the runtime's answer alone.
    pub(crate) fn forget_first_ending_reads(&self) {
        let mut marks = self.marks();
        marks.ending_read_once.clear();
        for mark in &mut marks.inbox_handovers {
            mark.unregistered_read_at = None;
        }
    }
}

/// Record that an item may be handed to the comms runtime object the
/// provisioner hands out now for the session `session_id`.
pub(crate) async fn note_session_inbox_handover(
    marks: &IdleScanMarks,
    provisioner: &dyn MobProvisioner,
    session_id: &SessionId,
    site: HandoverSite,
) {
    let member_ref = MemberRef::Session {
        session_id: session_id.clone(),
    };
    if let Some(comms) = provisioner.comms_runtime(&member_ref).await {
        marks.note_inbox_handover(session_id, &comms, None, site);
    }
}

/// The event injector of the session `session_id`, as the provisioner hands
/// it out, with the hand-over marked: an injector puts its items into the
/// inbox of the comms runtime object of the session handle it came from.
/// That object is looked up before and after the injector, and both are
/// marked (one mark when they are one object), so a handle replaced once
/// around the injector's lookup is covered whichever side it fell on.
pub(crate) async fn marked_interaction_event_injector(
    marks: &IdleScanMarks,
    provisioner: &dyn MobProvisioner,
    session_id: &SessionId,
    site: HandoverSite,
) -> Option<Arc<dyn SubscribableInjector>> {
    note_session_inbox_handover(marks, provisioner, session_id, site).await;
    let injector = provisioner.interaction_event_injector(session_id).await;
    if injector.is_some() {
        note_session_inbox_handover(marks, provisioner, session_id, site).await;
    }
    injector
}
