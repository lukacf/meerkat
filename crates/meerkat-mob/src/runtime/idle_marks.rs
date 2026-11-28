//! Facts the mob's actor, its tasks and its loops record for the idle scan
//! (`actor::idle_scan`): each one a reason the scan cannot say idle that no
//! read of a member or of the actor's own accounting would show.
//!
//! One shared object per actor, handed to the code that learns each fact.
//! Every mark is raised where the fact arises and cleared by the scan, by
//! the rule written at its field. Nothing here decides anything: the idle
//! close and every released path never read it.

use crate::ids::AgentIdentity;
use meerkat_core::types::SessionId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
struct Marks {
    /// Sessions this actor bound, or tried to bind, to an identity, beyond
    /// the ones on its roster: the session a spawn's provision named before
    /// the spawn completed, and every session the machine recorded bound.
    bound_sessions: BTreeSet<SessionId>,
    /// Sessions an aborted task of the actor concerned (`aborted_task_left_
    /// work`): the session a pending spawn was building when its task was
    /// aborted. A mark stands until the runtime holds no registration of
    /// its session any more.
    aborted_task_sessions: BTreeSet<SessionId>,
    /// An aborted task concerned members the abort site could not name (a
    /// flow run's task): the next scan marks every member hosted here.
    aborted_task_concerns_every_member: bool,
    /// Members whose stopped attachment was still cleaning up when this
    /// actor's start took them over (`previous_attachment_cleanup`), with
    /// the registration that was current then. A mark stands until the
    /// member's session has another registration, or none.
    previous_attachment_cleanup:
        BTreeMap<SessionId, meerkat_runtime::RuntimeSessionRegistrationWitness>,
    /// Sessions whose live attachment an explicit resume retired with its
    /// queued inputs requeued for a rebuild (`inputs_owed_to_no_
    /// registration`). A mark stands until the session reads registered
    /// again or its store shows the work it holds.
    inputs_requeued: BTreeSet<SessionId>,
}

/// The marks of one actor. See the module documentation.
#[derive(Default)]
pub(crate) struct IdleScanMarks {
    /// The last scan of the remote turn intents could not read its store
    /// (`remote_turn_intents_unread`). Written by that loop after every
    /// scan: raised by a failed one, lowered by the next that reads.
    remote_turn_scan_failed: AtomicBool,
    marks: std::sync::Mutex<Marks>,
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
    /// driving, when the abort site knows it.
    pub(crate) fn note_aborted_task(
        &self,
        identity: &AgentIdentity,
        session_id: Option<&SessionId>,
    ) {
        tracing::debug!(
            agent_identity = %identity,
            session_id = ?session_id,
            "the mob's actor aborted a task it had spawned: what the task started is not \
             accounted for until that session's registration has ended"
        );
        if let Some(session_id) = session_id {
            self.marks()
                .aborted_task_sessions
                .insert(session_id.clone());
        }
    }

    /// The actor aborted a task whose members the abort site cannot name
    /// (a flow run's task): every member hosted here is concerned.
    pub(crate) fn note_aborted_task_of_unnamed_members(&self) {
        self.marks().aborted_task_concerns_every_member = true;
    }

    /// The start took over `session_id` while its stopped attachment's
    /// cleanup was still running; `registration` was current then.
    pub(crate) fn note_previous_attachment_cleanup(
        &self,
        session_id: &SessionId,
        registration: meerkat_runtime::RuntimeSessionRegistrationWitness,
    ) {
        self.marks()
            .previous_attachment_cleanup
            .insert(session_id.clone(), registration);
    }

    /// An explicit resume retired `session_id`'s live attachment and its
    /// queued inputs were requeued for the rebuild that is to follow.
    pub(crate) fn note_inputs_requeued(&self, session_id: &SessionId) {
        self.marks().inputs_requeued.insert(session_id.clone());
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
        }
    }

    /// The scan resolved "every member hosted here" into these sessions.
    pub(crate) fn resolve_aborted_task_members(&self, sessions: impl Iterator<Item = SessionId>) {
        let mut marks = self.marks();
        marks.aborted_task_concerns_every_member = false;
        marks.aborted_task_sessions.extend(sessions);
    }

    /// The scan found these marks no longer standing.
    pub(crate) fn clear(
        &self,
        bound_sessions: &[SessionId],
        aborted_task_sessions: &[SessionId],
        previous_attachment_cleanup: &[SessionId],
        inputs_requeued: &[SessionId],
    ) {
        let mut marks = self.marks();
        for session_id in bound_sessions {
            marks.bound_sessions.remove(session_id);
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
    }
}
