//! The receiving side of a sender's read of its own peer send.
//!
//! A peer that sent this session an input can ask, later, what became of
//! it ([`meerkat_core::ReceivedPeerInputStatusSource`]). The answer is a view
//! of the row the runtime already keeps for the input: its lifecycle state,
//! and while it waits, for how long. Nothing is stored for the read and no
//! second clock is kept.
//!
//! The row is found by the key the comms bridge admits a peer delivery
//! under ([`crate::comms_bridge::peer_ingress_idempotency_key`]): the
//! verified sender's peer id and the envelope id. The asking peer's verified
//! id is the first part of the key, so a peer reaches only inputs it sent
//! itself. An id another peer sent an input under has no row under the
//! asker's key, and answers exactly like an id nobody ever sent.

use std::sync::{Arc, Weak};

use chrono::{DateTime, Utc};
use meerkat_core::comms::PeerId;
use meerkat_core::types::SessionId;
use meerkat_core::{PeerSendState, ReceivedPeerInputStatus, ReceivedPeerInputStatusSource};

use super::MeerkatMachine;
use crate::completion::CompletionClass;
use crate::input_state::{InputLifecycleState, StoredInputState};
use crate::service_ext::SessionServiceRuntimeExt;

/// Answers a peer's read from the input rows of one session of a machine.
///
/// It holds the machine weakly: a comms runtime that outlives its machine
/// answers "not known", never a stale row.
struct SessionInputRowsStatusSource {
    machine: Weak<MeerkatMachine>,
    session_id: SessionId,
}

impl MeerkatMachine {
    /// The source a comms runtime attached to `session_id` answers peers'
    /// reads of their own sends from.
    pub(crate) fn received_peer_input_status_source(
        self: &Arc<Self>,
        session_id: &SessionId,
    ) -> Arc<dyn ReceivedPeerInputStatusSource> {
        Arc::new(SessionInputRowsStatusSource {
            machine: Arc::downgrade(self),
            session_id: session_id.clone(),
        })
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl ReceivedPeerInputStatusSource for SessionInputRowsStatusSource {
    async fn received_peer_input_status(
        &self,
        sender: PeerId,
        envelope_id: uuid::Uuid,
    ) -> Option<ReceivedPeerInputStatus> {
        let machine = self.machine.upgrade()?;
        let key = crate::comms_bridge::peer_ingress_idempotency_key(
            sender,
            meerkat_core::InteractionId(envelope_id),
        );
        // A row that cannot be read is no answer for this input: the read
        // fails closed for it as "not known" and says nothing else.
        let stored = machine
            .input_state_by_idempotency_key(&self.session_id, &key.0)
            .await
            .ok()
            .flatten()?;
        // The public completion refines a row a run had taken: whether a
        // consumed input's outcome is known, and whether an abandoned one
        // ended with its run's failure. A completion that cannot be read
        // refines nothing: the row's own phase, read above, is then the
        // answer. No completion is the ordinary case for a terminal that
        // stages no receipt (the read refuses those by contract), so its
        // absence is not an unreadable row and never turns the answer into
        // "not known".
        let completion = match stored.seed.phase {
            InputLifecycleState::Consumed => true,
            InputLifecycleState::Abandoned => stored.seed.attempt_count > 0,
            _ => false,
        };
        let completion = if completion {
            machine
                .input_terminal_completion(&self.session_id, &stored.state.input_id)
                .await
                .ok()
                .flatten()
                .map(|outcome| outcome.class())
        } else {
            None
        };
        Some(received_peer_input_status(&stored, completion, Utc::now()))
    }
}

/// The status a row answers with at `now`.
///
/// `completion`: the class of the row's public completion, where one could
/// be read. It refines a consumed input (the run's outcome for it may be
/// unknown after a recovery) and an input that ended after a run had taken
/// it (the run may have failed).
fn received_peer_input_status(
    stored: &StoredInputState,
    completion: Option<CompletionClass>,
    now: DateTime<Utc>,
) -> ReceivedPeerInputStatus {
    let state = match stored.seed.phase {
        InputLifecycleState::Accepted | InputLifecycleState::Queued => PeerSendState::Queued,
        InputLifecycleState::Staged
        | InputLifecycleState::Applied
        | InputLifecycleState::AppliedPendingConsumption => PeerSendState::Running,
        InputLifecycleState::Consumed if completion == Some(CompletionClass::OutcomeUnknown) => {
            PeerSendState::OutcomeUnknown
        }
        InputLifecycleState::Consumed => PeerSendState::Finished,
        InputLifecycleState::Superseded => PeerSendState::Superseded,
        InputLifecycleState::Coalesced => PeerSendState::Coalesced,
        InputLifecycleState::Abandoned if stored.seed.attempt_count == 0 => {
            PeerSendState::EndedWithoutRun
        }
        InputLifecycleState::Abandoned
            if completion == Some(CompletionClass::AbandonedWithError) =>
        {
            PeerSendState::RunFailed
        }
        InputLifecycleState::Abandoned => PeerSendState::EndedUnfinished,
    };
    let queued_for_ms = (state == PeerSendState::Queued).then(|| {
        u64::try_from(
            now.signed_duration_since(stored.state.created_at)
                .num_milliseconds(),
        )
        .unwrap_or(0)
    });
    ReceivedPeerInputStatus {
        state,
        queued_for_ms,
    }
}

/// The sending session's own record of a send takes the end its addressee
/// answered for it.
///
/// A runtime at which an accepted peer input ended before a run finished
/// with it answers its sender once ([`meerkat_core::PeerInputEndOutcome`]).
/// The peer drain calls this where it has admitted that answer from
/// `responder`: for a plain message, after the machine took the answer from
/// the peer the message was sent to; for a request, after the machine took
/// the terminal reply from the request's addressee. The record then holds
/// the end as the last state `responder` reported, so a later read says it
/// even when that peer can no longer be asked.
///
/// The machine keeps a state only from the send's recorded addressee, so an
/// answer for a send this session has no record of (an older one, or one the
/// record's bound dropped) changes nothing; that refusal is expected and
/// only traced. An outcome this build does not know records nothing.
pub(crate) fn record_peer_input_end_answer(
    handle: &dyn meerkat_core::handles::PeerInteractionHandle,
    corr_id: meerkat_core::PeerCorrelationId,
    responder: PeerId,
    outcome: meerkat_core::PeerInputEndOutcome,
) {
    let state = match outcome {
        meerkat_core::PeerInputEndOutcome::EndedWithoutRun => PeerSendState::EndedWithoutRun,
        meerkat_core::PeerInputEndOutcome::EndedUnfinished => PeerSendState::EndedUnfinished,
        _ => return,
    };
    if let Err(error) = handle.observe_peer_send_state(corr_id, responder, state) {
        tracing::trace!(
            corr_id = %corr_id,
            error = %error,
            "an end answer for a send this session has no record of"
        );
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::input::{
        Input, InputDurability, InputHeader, InputOrigin, InputVisibility, PromptInput,
    };
    use meerkat_core::handles::PeerInteractionHandle;
    use meerkat_core::lifecycle::InputId;
    use meerkat_core::{PeerCorrelationId, PeerSendRecord};
    use std::time::Duration;

    /// The peer interaction handle of a registered session of a machine of
    /// its own, as a session's comms runtime holds it.
    async fn session_handle() -> (Arc<MeerkatMachine>, Arc<dyn PeerInteractionHandle>) {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let bindings = machine
            .prepare_bindings(SessionId::new())
            .await
            .expect("the session's bindings");
        let handle = Arc::clone(bindings.peer_interaction());
        (machine, handle)
    }

    fn row(
        phase: InputLifecycleState,
        attempt_count: u32,
        created_at: DateTime<Utc>,
    ) -> StoredInputState {
        let mut stored = StoredInputState::new_accepted(InputId::new());
        stored.seed.phase = phase;
        stored.seed.attempt_count = attempt_count;
        stored.state.created_at = created_at;
        stored
    }

    /// An input admitted under `key`, as the comms bridge keys a peer
    /// delivery.
    fn input_admitted_under(key: crate::identifiers::IdempotencyKey) -> Input {
        Input::Prompt(PromptInput {
            injected_context: Vec::new(),
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Operator,
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: Some(key),
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            content: "review the draft".into(),
            typed_turn_appends: Vec::new(),
            turn_metadata: None,
        })
    }

    /// Every phase a row can be in reads as exactly one state, and only a
    /// row that waits has an age: the difference of two readings of this
    /// host's clock. The row's public completion refines a consumed input
    /// (its outcome may be unknown after a recovery) and an input that
    /// ended after a run had taken it (the run may have failed); where no
    /// completion could be read, neither is claimed.
    #[test]
    fn every_phase_of_a_row_reads_as_one_state_and_only_a_waiting_row_has_an_age() {
        use CompletionClass as Class;
        use InputLifecycleState as Phase;
        use PeerSendState as State;
        let now = Utc::now();
        let admitted = now - chrono::Duration::milliseconds(1_500);
        let cases = [
            (Phase::Accepted, 0, None, State::Queued),
            (Phase::Queued, 0, None, State::Queued),
            // Back in the queue after an attempt: waiting again.
            (Phase::Queued, 2, None, State::Queued),
            (Phase::Staged, 1, None, State::Running),
            (Phase::Applied, 1, None, State::Running),
            (Phase::AppliedPendingConsumption, 1, None, State::Running),
            (Phase::Consumed, 1, None, State::Finished),
            (Phase::Consumed, 1, Some(Class::Completed), State::Finished),
            (
                Phase::Consumed,
                1,
                Some(Class::CompletedWithoutResult),
                State::Finished,
            ),
            (
                Phase::Consumed,
                1,
                Some(Class::CompletedWithFinalizationFailure),
                State::Finished,
            ),
            (
                Phase::Consumed,
                1,
                Some(Class::OutcomeUnknown),
                State::OutcomeUnknown,
            ),
            (Phase::Superseded, 0, None, State::Superseded),
            (Phase::Coalesced, 0, None, State::Coalesced),
            (Phase::Abandoned, 0, None, State::EndedWithoutRun),
            (
                Phase::Abandoned,
                1,
                Some(Class::AbandonedWithError),
                State::RunFailed,
            ),
            (
                Phase::Abandoned,
                3,
                Some(Class::AbandonedWithError),
                State::RunFailed,
            ),
            (Phase::Abandoned, 1, None, State::EndedUnfinished),
            (
                Phase::Abandoned,
                1,
                Some(Class::Abandoned),
                State::EndedUnfinished,
            ),
            (
                Phase::Abandoned,
                1,
                Some(Class::Cancelled),
                State::EndedUnfinished,
            ),
        ];
        for (phase, attempts, completion, expected) in cases {
            let status =
                received_peer_input_status(&row(phase, attempts, admitted), completion, now);
            assert_eq!(
                status.state, expected,
                "{phase:?} after {attempts} attempts with completion {completion:?}"
            );
            assert_eq!(
                status.queued_for_ms,
                (expected == State::Queued).then_some(1_500),
                "{phase:?}: only a waiting input has an age"
            );
        }
        // A clock that stepped back since the admission gives no negative age.
        let later = now + chrono::Duration::seconds(5);
        assert_eq!(
            received_peer_input_status(&row(Phase::Queued, 0, later), None, now).queued_for_ms,
            Some(0)
        );
    }

    /// The row of an input is found only under the peer it was admitted
    /// from. That peer reads it queued, with an age that grows; any other
    /// peer, any other id and any other session read "not known", and the
    /// read changes nothing in the session's ledger. Once the session is
    /// retired the same read says the input ended without a run.
    #[tokio::test]
    async fn a_peers_read_reaches_only_the_input_admitted_from_that_peer() {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        machine
            .register_session(session_id.clone())
            .await
            .expect("register the receiving session");
        let other_session = SessionId::new();
        machine
            .register_session(other_session.clone())
            .await
            .expect("register another session");

        let sender = PeerId::new();
        let other_peer = PeerId::new();
        let envelope_id = uuid::Uuid::new_v4();
        let input = input_admitted_under(crate::comms_bridge::peer_ingress_idempotency_key(
            sender,
            meerkat_core::InteractionId(envelope_id),
        ));
        let input_id = input.id().clone();
        <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(&machine, &session_id, input)
            .await
            .expect("the input is admitted");

        let source = machine.received_peer_input_status_source(&session_id);
        let first = source
            .received_peer_input_status(sender, envelope_id)
            .await
            .expect("the sending peer finds its input");
        assert_eq!(first.state, PeerSendState::Queued);
        let first_age = first.queued_for_ms.expect("a waiting input has an age");
        tokio::time::sleep(Duration::from_millis(20)).await;
        let second = source
            .received_peer_input_status(sender, envelope_id)
            .await
            .expect("the sending peer finds its input again");
        assert!(
            second.queued_for_ms.expect("still waiting") > first_age,
            "the age grows while the input waits: {first:?} then {second:?}"
        );

        assert_eq!(
            source
                .received_peer_input_status(other_peer, envelope_id)
                .await,
            None,
            "another peer does not reach the input under its id"
        );
        assert_eq!(
            source
                .received_peer_input_status(sender, uuid::Uuid::new_v4())
                .await,
            None,
            "an id nobody sent reads the same"
        );
        assert_eq!(
            machine
                .received_peer_input_status_source(&other_session)
                .received_peer_input_status(sender, envelope_id)
                .await,
            None,
            "another session of the machine holds no such row"
        );

        // The reads changed nothing: the one input is still active and waits.
        let active =
            <MeerkatMachine as SessionServiceRuntimeExt>::list_active_inputs(&machine, &session_id)
                .await
                .expect("the ledger is readable");
        assert_eq!(active, vec![input_id.clone()]);
        let stored = <MeerkatMachine as SessionServiceRuntimeExt>::input_state(
            &machine,
            &session_id,
            &input_id,
        )
        .await
        .expect("the row is readable")
        .expect("the row exists");
        assert_eq!(stored.seed.phase, InputLifecycleState::Queued);
        assert_eq!(stored.seed.attempt_count, 0);

        // The session is retired with the input still waiting.
        let report =
            <MeerkatMachine as SessionServiceRuntimeExt>::retire_runtime(&machine, &session_id)
                .await
                .expect("the session retires");
        assert_eq!(report.inputs_abandoned, 1);
        assert_eq!(
            source.received_peer_input_status(sender, envelope_id).await,
            Some(ReceivedPeerInputStatus {
                state: PeerSendState::EndedWithoutRun,
                queued_for_ms: None,
            }),
            "an input that ended before any run took it says so, and has no age"
        );

        // A source that outlives its machine answers "not known".
        drop(machine);
        assert_eq!(
            source.received_peer_input_status(sender, envelope_id).await,
            None
        );
    }

    /// The sending session's machine keeps one record per send, and a state
    /// only from the peer the send went to.
    #[tokio::test]
    async fn the_machine_keeps_one_record_per_send_and_a_state_only_from_its_addressee() {
        let (_machine, handle) = session_handle().await;
        let send = PeerCorrelationId::from_uuid(uuid::Uuid::new_v4());
        let addressee = PeerId::new();
        let other_peer = PeerId::new();
        assert_eq!(handle.peer_send_record(send), None);

        handle
            .record_peer_send(send, addressee, 1_700_000_000_123)
            .expect("the send is recorded");
        let recorded = PeerSendRecord {
            addressee,
            sent_at_ms: 1_700_000_000_123,
            last_state: None,
        };
        assert_eq!(handle.peer_send_record(send), Some(recorded));

        assert!(
            handle.record_peer_send(send, other_peer, 5).is_err(),
            "a second record under the same id is refused"
        );
        assert_eq!(handle.peer_send_record(send), Some(recorded));

        assert!(
            handle
                .observe_peer_send_state(send, other_peer, PeerSendState::Finished)
                .is_err(),
            "a state reported by a peer the send did not go to is refused"
        );
        assert_eq!(handle.peer_send_record(send), Some(recorded));

        handle
            .observe_peer_send_state(send, addressee, PeerSendState::Queued)
            .expect("the addressee's report is kept");
        assert_eq!(
            handle.peer_send_record(send).and_then(|r| r.last_state),
            Some(PeerSendState::Queued)
        );
        handle
            .observe_peer_send_state(send, addressee, PeerSendState::RunFailed)
            .expect("a later report replaces the earlier one");
        assert_eq!(
            handle.peer_send_record(send),
            Some(PeerSendRecord {
                last_state: Some(PeerSendState::RunFailed),
                ..recorded
            })
        );

        let never_sent = PeerCorrelationId::from_uuid(uuid::Uuid::new_v4());
        assert!(
            handle
                .observe_peer_send_state(never_sent, addressee, PeerSendState::Finished)
                .is_err(),
            "a state for a send this session did not record is refused"
        );
        assert_eq!(handle.peer_send_record(never_sent), None);

        // The record lives in the machine's state of one session: another
        // session's machine has none. (A session whose runtime started again
        // begins from such a fresh state; that restart is not run here.)
        let (_other_machine, other_session) = session_handle().await;
        assert_eq!(other_session.peer_send_record(send), None);
    }

    /// The end a send's addressee answered for it is kept as the last state
    /// that peer reported. The same answer from any other peer, and one for
    /// a send this session has no record of, changes nothing.
    #[tokio::test]
    async fn the_record_takes_the_end_only_the_sends_addressee_answered() {
        use meerkat_core::PeerInputEndOutcome;
        let (_machine, handle) = session_handle().await;
        let addressee = PeerId::new();
        let other_peer = PeerId::new();
        let message = PeerCorrelationId::from_uuid(uuid::Uuid::new_v4());
        let request = PeerCorrelationId::from_uuid(uuid::Uuid::new_v4());
        for send in [message, request] {
            handle
                .record_peer_send(send, addressee, 7)
                .expect("the send is recorded");
        }
        let last_state = |send| handle.peer_send_record(send).and_then(|r| r.last_state);

        record_peer_input_end_answer(
            handle.as_ref(),
            message,
            other_peer,
            PeerInputEndOutcome::EndedWithoutRun,
        );
        assert_eq!(
            last_state(message),
            None,
            "an end answered by a peer the send did not go to is not kept"
        );

        record_peer_input_end_answer(
            handle.as_ref(),
            message,
            addressee,
            PeerInputEndOutcome::EndedWithoutRun,
        );
        assert_eq!(last_state(message), Some(PeerSendState::EndedWithoutRun));
        record_peer_input_end_answer(
            handle.as_ref(),
            request,
            addressee,
            PeerInputEndOutcome::EndedUnfinished,
        );
        assert_eq!(last_state(request), Some(PeerSendState::EndedUnfinished));
        assert_eq!(
            last_state(message),
            Some(PeerSendState::EndedWithoutRun),
            "one send's end leaves another send's record alone"
        );

        let never_sent = PeerCorrelationId::from_uuid(uuid::Uuid::new_v4());
        record_peer_input_end_answer(
            handle.as_ref(),
            never_sent,
            addressee,
            PeerInputEndOutcome::EndedWithoutRun,
        );
        assert_eq!(
            handle.peer_send_record(never_sent),
            None,
            "an end for a send that is not on record records nothing"
        );
    }

    /// An end is not walked back. Once the addressee has reported that the
    /// input ended, a report that it is queued or running (a read answered
    /// before the end and observed after it) is refused and the end stays.
    /// Before an end, a later report replaces an earlier one either way (a
    /// running input may wait again), and one end may replace another. The
    /// rule holds in both generations of the record.
    #[tokio::test]
    async fn a_recorded_end_is_not_replaced_by_a_state_before_it() {
        let (_machine, handle) = session_handle().await;
        let addressee = PeerId::new();
        let fresh = || PeerCorrelationId::from_uuid(uuid::Uuid::new_v4());
        let in_first_generation = fresh();
        handle
            .record_peer_send(in_first_generation, addressee, 1)
            .expect("the send is recorded");
        for _ in 1..256 {
            handle
                .record_peer_send(fresh(), addressee, 1)
                .expect("the first generation fills");
        }
        let in_second_generation = fresh();
        handle
            .record_peer_send(in_second_generation, addressee, 2)
            .expect("the 257th send starts the second generation");

        for send in [in_first_generation, in_second_generation] {
            let last_state = || handle.peer_send_record(send).and_then(|r| r.last_state);
            for state in [
                PeerSendState::Running,
                PeerSendState::Queued,
                PeerSendState::Running,
            ] {
                handle
                    .observe_peer_send_state(send, addressee, state)
                    .expect("before an end a later report replaces an earlier one");
                assert_eq!(last_state(), Some(state));
            }
            handle
                .observe_peer_send_state(send, addressee, PeerSendState::EndedWithoutRun)
                .expect("the end is kept");
            for before_the_end in [PeerSendState::Queued, PeerSendState::Running] {
                assert!(
                    handle
                        .observe_peer_send_state(send, addressee, before_the_end)
                        .is_err(),
                    "{before_the_end:?} does not replace a recorded end"
                );
                assert_eq!(last_state(), Some(PeerSendState::EndedWithoutRun));
            }
            handle
                .observe_peer_send_state(send, addressee, PeerSendState::RunFailed)
                .expect("an end may replace an end");
            assert_eq!(last_state(), Some(PeerSendState::RunFailed));
        }
    }

    /// The record is bounded: it keeps at least the last 256 sends and never
    /// more than 512. An older send, and the last state kept for it, goes
    /// when its generation is started over.
    #[tokio::test]
    async fn the_record_keeps_at_least_the_last_256_sends_and_at_most_512() {
        let (_machine, handle) = session_handle().await;
        let addressee = PeerId::new();
        let sends: Vec<PeerCorrelationId> = (0..513)
            .map(|_| PeerCorrelationId::from_uuid(uuid::Uuid::new_v4()))
            .collect();
        let kept = |handle: &Arc<dyn PeerInteractionHandle>, sends: &[PeerCorrelationId]| {
            sends
                .iter()
                .filter(|send| handle.peer_send_record(**send).is_some())
                .count()
        };
        for (n, send) in sends[..512].iter().enumerate() {
            let sent_at_ms = u64::try_from(n).expect("a small count");
            handle
                .record_peer_send(*send, addressee, sent_at_ms)
                .expect("the send is recorded");
        }
        handle
            .observe_peer_send_state(sends[0], addressee, PeerSendState::Finished)
            .expect("the oldest send still takes a state");
        assert_eq!(kept(&handle, &sends), 512, "512 sends are all kept");

        handle
            .record_peer_send(sends[512], addressee, 512)
            .expect("the 513th send is recorded");
        assert_eq!(
            kept(&handle, &sends[..256]),
            0,
            "the older generation is gone"
        );
        assert_eq!(
            kept(&handle, &sends[256..]),
            257,
            "the last 257 sends are kept"
        );
        assert_eq!(
            handle.peer_send_record(sends[300]).map(|r| r.sent_at_ms),
            Some(300)
        );
        assert!(
            handle
                .observe_peer_send_state(sends[0], addressee, PeerSendState::Finished)
                .is_err(),
            "a forgotten send takes no state"
        );
    }
}
