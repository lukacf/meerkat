pub use super::send_machine::SendState;
use super::send_machine::{
    ConsoleSendMachineAuthority, ConsoleSendMachineMutator, ConsoleSendMachineState, SendInput,
    SendPlan,
};
use super::types::ConsoleFrameStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendTransition {
    PersistAccepted,
    StartDispatch,
    MarkDelivered,
    MarkDeliveryFailed,
    /// A governed dispatch held past its door's budget submitted nothing:
    /// the send returns to accepted, its hold recorded, and a replay of its
    /// key dispatches it again. Only a dispatch before its submission is
    /// held.
    MarkHeld,
    /// A governed dispatch's bind answered bound, before its input is
    /// submitted.
    MarkSubmitted,
    /// A governed dispatch's submission answered unresolved: its native
    /// admission's answer was lost, and its input may have run. The send
    /// stays submitted, recording the answer, until the runtime's evidence
    /// settles it; it is neither failed nor held.
    MarkUnresolved,
    /// Read and apply against a particular revision. The driver builds
    /// this only from a frame and the operation it has evidence for.
    #[doc(hidden)]
    Checked(CheckedSend),
    /// Direct host receipt for a reserved interaction.
    ObserveAdmission,
    /// A host can refuse before dispatch, or report a dispatch failure.
    ReportRefusal,
    TakeHold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedSend {
    revision: u64,
    command: CheckedCommand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CheckedCommand {
    Start,
    Resume { pre_submission: bool },
    Delivered,
    Failed,
    Admitted,
    Hold,
    Submit,
    Unresolved,
    ReportRefusal,
    AbsentAfterRestart,
}

impl SendTransition {
    pub(super) fn checked(revision: u64, command: CheckedCommand) -> Self {
        Self::Checked(CheckedSend { revision, command })
    }

    pub(super) fn for_dispatch(self, revision: Option<u64>) -> Self {
        let Some(revision) = revision else {
            return self;
        };
        let command = match self {
            Self::StartDispatch => CheckedCommand::Start,
            Self::ObserveAdmission => CheckedCommand::Admitted,
            Self::ReportRefusal => CheckedCommand::ReportRefusal,
            Self::MarkSubmitted => CheckedCommand::Submit,
            Self::MarkUnresolved => CheckedCommand::Unresolved,
            Self::MarkHeld => CheckedCommand::Hold,
            _ => return self,
        };
        Self::checked(revision, command)
    }

    fn input(self, state: SendState, revision: u64) -> SendInput {
        let expected_revision = revision;
        match self {
            Self::TakeHold => SendInput::ClearHold { expected_revision },
            Self::PersistAccepted => SendInput::Reserve { expected_revision },
            Self::StartDispatch => SendInput::Begin { expected_revision },
            Self::MarkDelivered => SendInput::Accept { expected_revision },
            Self::MarkDeliveryFailed => SendInput::Refuse { expected_revision },
            Self::MarkHeld => SendInput::Hold { expected_revision },
            Self::MarkSubmitted => SendInput::Bound { expected_revision },
            Self::MarkUnresolved => SendInput::Ambiguous { expected_revision },
            Self::ObserveAdmission => SendEvidence::Admitted.input(expected_revision),
            Self::ReportRefusal if state == SendState::AcceptedPersisted => {
                SendInput::RefuseBeforeEntry { expected_revision }
            }
            Self::ReportRefusal => SendInput::Refuse { expected_revision },
            Self::Checked(CheckedSend {
                revision: expected_revision,
                command,
            }) => match command {
                CheckedCommand::Start => SendInput::Begin { expected_revision },
                CheckedCommand::Resume { pre_submission } => {
                    SendEvidence::Held { pre_submission }.input(expected_revision)
                }
                CheckedCommand::Delivered => SendInput::Accept { expected_revision },
                CheckedCommand::Failed => SendInput::Refuse { expected_revision },
                CheckedCommand::Admitted => SendEvidence::Admitted.input(expected_revision),
                CheckedCommand::Hold => SendInput::Hold { expected_revision },
                CheckedCommand::Submit => SendInput::Bound { expected_revision },
                CheckedCommand::Unresolved => SendInput::Ambiguous { expected_revision },
                CheckedCommand::ReportRefusal if state == SendState::AcceptedPersisted => {
                    SendInput::RefuseBeforeEntry { expected_revision }
                }
                CheckedCommand::ReportRefusal => SendInput::Refuse { expected_revision },
                CheckedCommand::AbsentAfterRestart => SendInput::AbsentAfterSubmit {
                    expected_revision,
                    unresolved_here: false,
                },
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendEffect {
    AppendFrame,
    UpdateFrameStatus,
    EmitFrame,
    DispatchSend,
}

impl SendPlan {
    fn effects(self) -> Vec<SendEffect> {
        use SendEffect::{AppendFrame, DispatchSend, EmitFrame, UpdateFrameStatus};
        match self {
            Self::AppendAndEmit => vec![AppendFrame, EmitFrame],
            Self::RecordAndDispatch | Self::ResumeDispatch => vec![UpdateFrameStatus, DispatchSend],
            Self::RecordAndEmit
            | Self::TakeHold
            | Self::RecordHold
            | Self::RecordBinding
            | Self::RecordUnresolved
            | Self::RecordFailure => vec![UpdateFrameStatus, EmitFrame],
            Self::DispatchAgain => vec![DispatchSend],
            Self::AwaitEvidence => Vec::new(),
        }
    }
}

impl SendState {
    fn step(self, revision: u64, input: SendInput) -> Result<(Self, SendPlan), &'static str> {
        const REFUSED: &str = "illegal send state transition";
        if revision >= i64::MAX as u64 {
            return Err(REFUSED);
        }
        let mut machine =
            ConsoleSendMachineAuthority::recover_from_state(ConsoleSendMachineState {
                send_phase: self,
                revision,
            })
            .map_err(|_| REFUSED)?;
        let [plan] = <[_; 1]>::try_from(machine.apply(input).map_err(|_| REFUSED)?.into_effects())
            .map_err(|_| REFUSED)?;
        Ok((machine.state().send_phase, plan))
    }

    pub(super) fn plan(
        self,
        revision: u64,
        transition: SendTransition,
    ) -> Result<(Self, SendPlan), &'static str> {
        self.step(revision, transition.input(self, revision))
    }

    /// Public state-only preview. Storage uses plan at the actual revision.
    pub fn apply(
        self,
        transition: SendTransition,
    ) -> Result<(Self, Vec<SendEffect>), &'static str> {
        // Compatibility view for callers asking which effects a phase
        // permits. The store passes the actual revision to plan().
        let revision = u64::from(self != Self::Requested);
        let (state, plan) = self.plan(revision, transition)?;
        Ok((state, plan.effects()))
    }

    /// The lifecycle state of a stored `user_input` send frame. A send
    /// accepted under a redacting host policy is stored `redacted` until its
    /// delivery settles, so it reads as accepted.
    pub(crate) fn from_send_frame_status(status: ConsoleFrameStatus) -> Option<Self> {
        match status {
            ConsoleFrameStatus::Accepted | ConsoleFrameStatus::Redacted => {
                Some(Self::AcceptedPersisted)
            }
            ConsoleFrameStatus::Dispatching => Some(Self::Dispatching),
            ConsoleFrameStatus::Submitted => Some(Self::Submitted),
            ConsoleFrameStatus::Delivered => Some(Self::Delivered),
            ConsoleFrameStatus::DeliveryFailed => Some(Self::DeliveryFailed),
            ConsoleFrameStatus::Completed | ConsoleFrameStatus::Unrecognized => None,
        }
    }

    /// The status a send frame records in this state; none before it is
    /// accepted.
    pub(crate) fn frame_status(self) -> Option<ConsoleFrameStatus> {
        match self {
            Self::Requested => None,
            Self::AcceptedPersisted => Some(ConsoleFrameStatus::Accepted),
            Self::Dispatching => Some(ConsoleFrameStatus::Dispatching),
            Self::Submitted => Some(ConsoleFrameStatus::Submitted),
            Self::Delivered => Some(ConsoleFrameStatus::Delivered),
            Self::DeliveryFailed => Some(ConsoleFrameStatus::DeliveryFailed),
        }
    }

    /// Whether the send has not settled: accepted, dispatching or submitted.
    pub(crate) fn is_unsettled(self) -> bool {
        matches!(
            self,
            Self::AcceptedPersisted | Self::Dispatching | Self::Submitted
        )
    }

    /// Reconcile an unsettled send, whose dispatch no live owner holds, from
    /// the runtime's admission evidence and the send's own hold. An admitted
    /// input is a delivery. An absent one is dispatched again under the
    /// send's own delivery identity, into the session it recorded; a held
    /// send is dispatched again on its hold, whatever the evidence short of
    /// an admission. A submitted send is never dispatched again, and an
    /// absent read of it is final only where no unresolved answer of its
    /// submission was seen: with no owner left to finish its submission and
    /// none of its input on the runtime, its outcome is unknown and it fails.
    /// In the process that saw its submission answer unresolved its input
    /// may still be admitted, so the read changes nothing: the send stays
    /// submitted, with no effect, until evidence of an admission settles it
    /// or a later process reads it absent.
    pub(crate) fn reconcile(
        self,
        expected_revision: u64,
        evidence: SendEvidence,
    ) -> Result<(Self, Vec<SendEffect>), &'static str> {
        let input = evidence.input(expected_revision);
        let (state, plan) = self
            .step(expected_revision, input)
            .map_err(|_| "illegal send reconciliation")?;
        Ok((state, plan.effects()))
    }
}

/// Native admission evidence, or the send's own hold, for one unsettled
/// console send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SendEvidence {
    /// The runtime holds an input as the send's own.
    Admitted,
    /// The runtime's read answered and holds no input as the send's own,
    /// read where [`AbsentRead`] says.
    Absent(AbsentRead),
    /// The runtime holds no input under the send's delivery keys, and the
    /// send's delivery is keyed and pinned to the session it recorded, so
    /// dispatching it again cannot duplicate or retarget it.
    AbsentRedispatchable,
    /// The send's frame records a hold, and the runtime's evidence shows no
    /// admission (it reads absent, or it cannot be read: the send recorded
    /// no session, no runtime serves it, the read failed or ran late). The
    /// hold is recorded only when a governed dispatch was held before it
    /// submitted anything, and it is taken (a compare-and-set) before any
    /// dispatch again, so it is the record that nothing was submitted since:
    /// the send is dispatched again under its own keyed input.
    Held { pre_submission: bool },
}

impl SendEvidence {
    fn input(self, expected_revision: u64) -> SendInput {
        match self {
            Self::Admitted => SendInput::NativeAdmission { expected_revision },
            Self::AbsentRedispatchable => SendInput::AbsentKeyed { expected_revision },
            Self::Held { pre_submission } => SendInput::Resume {
                expected_revision,
                pre_submission,
            },
            Self::Absent(read) => SendInput::AbsentAfterSubmit {
                expected_revision,
                unresolved_here: read == AbsentRead::SubmissionUnresolvedHere,
            },
        }
    }
}

/// Where an absent read of a send's input was made, against the answers of
/// the send's submission: the evidence on which the send machine decides
/// whether the absence is final ([`SendState::reconcile`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AbsentRead {
    /// In the process that saw the send's submission answer unresolved (its
    /// native admission's answer was lost): its input may still be admitted
    /// there.
    SubmissionUnresolvedHere,
    /// In a process that saw no unresolved answer of the send's submission:
    /// a later process, which starts with none, or one whose submission of
    /// it ended otherwise.
    NoUnresolvedAnswerHere,
}

/// Compatibility preview only. The live Console no longer advances this
/// table. Check the replay or backfill result from the event store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceIngestionState {
    Registered,
    Backfilling,
    CaughtUp,
    Live,
    GapDetected,
    ReplayUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceIngestionTransition {
    StartBackfill,
    BackfillComplete,
    StartLive,
    DetectGap,
    MarkReplayUnavailable,
    Recover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceIngestionEffect {
    QuerySourceHistory,
    AppendFrame,
    SubscribeLive,
    MarkReplayUnavailable,
}

impl SourceIngestionState {
    #[deprecated(note = "Preview only. Check the replay or backfill result from the event store.")]
    pub fn apply(
        self,
        transition: SourceIngestionTransition,
    ) -> Result<(Self, Vec<SourceIngestionEffect>), &'static str> {
        match (self, transition) {
            (Self::Registered, SourceIngestionTransition::StartBackfill) => Ok((
                Self::Backfilling,
                vec![SourceIngestionEffect::QuerySourceHistory],
            )),
            (Self::Backfilling, SourceIngestionTransition::BackfillComplete) => {
                Ok((Self::CaughtUp, vec![SourceIngestionEffect::AppendFrame]))
            }
            (Self::CaughtUp, SourceIngestionTransition::StartLive) => {
                Ok((Self::Live, vec![SourceIngestionEffect::SubscribeLive]))
            }
            (Self::Live, SourceIngestionTransition::DetectGap) => {
                Ok((Self::GapDetected, Vec::new()))
            }
            (Self::GapDetected, SourceIngestionTransition::Recover) => Ok((
                Self::Backfilling,
                vec![SourceIngestionEffect::QuerySourceHistory],
            )),
            (Self::GapDetected, SourceIngestionTransition::MarkReplayUnavailable) => Ok((
                Self::ReplayUnavailable,
                vec![SourceIngestionEffect::MarkReplayUnavailable],
            )),
            (Self::ReplayUnavailable, SourceIngestionTransition::Recover) => Ok((
                Self::Backfilling,
                vec![SourceIngestionEffect::QuerySourceHistory],
            )),
            _ => Err("illegal source ingestion state transition"),
        }
    }
}

/// Compatibility preview only. The live Console no longer advances this
/// table. Use the snapshot, gap and live events on the subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaySubscriptionState {
    Snapshotting,
    Live,
    Lagged,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaySubscriptionTransition {
    SnapshotComplete,
    MarkLagged,
    RecoverLive,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaySubscriptionEffect {
    EmitSnapshotStarted,
    EmitReplayFrames,
    EmitSnapshotComplete,
    EmitLagged,
    CloseStream,
}

impl ReplaySubscriptionState {
    #[deprecated(note = "Preview only. Use the snapshot, gap and live events on the subscription.")]
    pub fn apply(
        self,
        transition: ReplaySubscriptionTransition,
    ) -> Result<(Self, Vec<ReplaySubscriptionEffect>), &'static str> {
        match (self, transition) {
            (Self::Snapshotting, ReplaySubscriptionTransition::SnapshotComplete) => Ok((
                Self::Live,
                vec![
                    ReplaySubscriptionEffect::EmitSnapshotStarted,
                    ReplaySubscriptionEffect::EmitReplayFrames,
                    ReplaySubscriptionEffect::EmitSnapshotComplete,
                ],
            )),
            (Self::Live, ReplaySubscriptionTransition::MarkLagged) => {
                Ok((Self::Lagged, vec![ReplaySubscriptionEffect::EmitLagged]))
            }
            (Self::Lagged, ReplaySubscriptionTransition::RecoverLive) => {
                Ok((Self::Live, Vec::new()))
            }
            (_, ReplaySubscriptionTransition::Close) if self != Self::Closed => {
                Ok((Self::Closed, vec![ReplaySubscriptionEffect::CloseStream]))
            }
            _ => Err("illegal replay subscription state transition"),
        }
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn send_reducer_allows_happy_path() {
        let (state, effects) = SendState::Requested
            .apply(SendTransition::PersistAccepted)
            .expect("requested -> accepted should be legal");
        assert_eq!(state, SendState::AcceptedPersisted);
        assert!(effects.contains(&SendEffect::AppendFrame));

        let (state, effects) = state
            .apply(SendTransition::StartDispatch)
            .expect("accepted -> dispatching should be legal");
        assert_eq!(state, SendState::Dispatching);
        assert!(effects.contains(&SendEffect::DispatchSend));

        let (state, effects) = state
            .apply(SendTransition::MarkDelivered)
            .expect("dispatching -> delivered should be legal");
        assert_eq!(state, SendState::Delivered);
        assert!(effects.contains(&SendEffect::UpdateFrameStatus));
    }

    #[test]
    fn send_reconciliation_settles_only_unsettled_sends_from_evidence() {
        for unsettled in [SendState::AcceptedPersisted, SendState::Dispatching] {
            assert_eq!(
                unsettled.reconcile(4, SendEvidence::Admitted),
                Ok((
                    SendState::Delivered,
                    vec![SendEffect::UpdateFrameStatus, SendEffect::EmitFrame]
                ))
            );
            assert_eq!(
                unsettled.reconcile(4, SendEvidence::AbsentRedispatchable),
                Ok((unsettled, vec![SendEffect::DispatchSend]))
            );
            assert_eq!(
                unsettled.reconcile(
                    4,
                    SendEvidence::Held {
                        pre_submission: true
                    }
                ),
                Ok((
                    SendState::Dispatching,
                    vec![SendEffect::UpdateFrameStatus, SendEffect::DispatchSend]
                ))
            );
            for read in [
                AbsentRead::NoUnresolvedAnswerHere,
                AbsentRead::SubmissionUnresolvedHere,
            ] {
                assert_eq!(
                    unsettled.reconcile(4, SendEvidence::Absent(read)),
                    Err("illegal send reconciliation"),
                    "{unsettled:?} {read:?}: absent alone settles nothing before a submission"
                );
            }
        }
        // A submitted send is delivered on an admission, fails on a read
        // that found none of its input where no unresolved answer of its
        // submission was seen, and is never dispatched again.
        assert_eq!(
            SendState::Submitted.reconcile(4, SendEvidence::Admitted),
            Ok((
                SendState::Delivered,
                vec![SendEffect::UpdateFrameStatus, SendEffect::EmitFrame]
            ))
        );
        assert_eq!(
            SendState::Submitted
                .reconcile(4, SendEvidence::Absent(AbsentRead::NoUnresolvedAnswerHere)),
            Ok((
                SendState::DeliveryFailed,
                vec![SendEffect::UpdateFrameStatus, SendEffect::EmitFrame]
            ))
        );
        for evidence in [
            SendEvidence::AbsentRedispatchable,
            SendEvidence::Held {
                pre_submission: true,
            },
        ] {
            assert_eq!(
                SendState::Submitted.reconcile(4, evidence),
                Err("illegal send reconciliation"),
                "{evidence:?}"
            );
        }
        for settled in [
            SendState::Requested,
            SendState::Delivered,
            SendState::DeliveryFailed,
        ] {
            for evidence in [
                SendEvidence::Admitted,
                SendEvidence::Absent(AbsentRead::NoUnresolvedAnswerHere),
                SendEvidence::Absent(AbsentRead::SubmissionUnresolvedHere),
                SendEvidence::AbsentRedispatchable,
                SendEvidence::Held {
                    pre_submission: true,
                },
            ] {
                assert_eq!(
                    settled.reconcile(4, evidence),
                    Err("illegal send reconciliation"),
                    "{settled:?} {evidence:?}"
                );
            }
        }
    }

    /// Whether an absent read of a submitted send is final is the send
    /// machine's own rule, on where the read was made. In the process that
    /// saw the send's submission answer unresolved, its input may still be
    /// admitted: the read changes nothing, with no effect. Anywhere else no
    /// submission of it can still be admitted: it fails.
    #[test]
    fn an_absent_read_is_final_only_where_no_unresolved_answer_was_seen() {
        assert_eq!(
            SendState::Submitted.reconcile(
                4,
                SendEvidence::Absent(AbsentRead::SubmissionUnresolvedHere)
            ),
            Ok((SendState::Submitted, Vec::new())),
            "an absent read where the submission answered unresolved is not final"
        );
        assert_eq!(
            SendState::Submitted
                .reconcile(4, SendEvidence::Absent(AbsentRead::NoUnresolvedAnswerHere)),
            Ok((
                SendState::DeliveryFailed,
                vec![SendEffect::UpdateFrameStatus, SendEffect::EmitFrame]
            )),
            "an absent read anywhere else is final"
        );
    }

    #[test]
    fn send_frame_statuses_map_to_send_states() {
        assert_eq!(
            SendState::from_send_frame_status(ConsoleFrameStatus::Accepted),
            Some(SendState::AcceptedPersisted)
        );
        assert_eq!(
            SendState::from_send_frame_status(ConsoleFrameStatus::Redacted),
            Some(SendState::AcceptedPersisted)
        );
        assert_eq!(
            SendState::from_send_frame_status(ConsoleFrameStatus::Dispatching),
            Some(SendState::Dispatching)
        );
        assert_eq!(
            SendState::from_send_frame_status(ConsoleFrameStatus::Submitted),
            Some(SendState::Submitted)
        );
        assert_eq!(
            SendState::from_send_frame_status(ConsoleFrameStatus::Delivered),
            Some(SendState::Delivered)
        );
        assert_eq!(
            SendState::from_send_frame_status(ConsoleFrameStatus::DeliveryFailed),
            Some(SendState::DeliveryFailed)
        );
        assert_eq!(
            SendState::from_send_frame_status(ConsoleFrameStatus::Completed),
            None
        );
        assert!(SendState::AcceptedPersisted.is_unsettled());
        assert!(SendState::Dispatching.is_unsettled());
        assert!(SendState::Submitted.is_unsettled());
        assert!(!SendState::Delivered.is_unsettled());
        assert!(!SendState::DeliveryFailed.is_unsettled());
        for state in [
            SendState::AcceptedPersisted,
            SendState::Dispatching,
            SendState::Submitted,
            SendState::Delivered,
            SendState::DeliveryFailed,
        ] {
            let status = state.frame_status().expect("a send frame's status");
            assert_eq!(SendState::from_send_frame_status(status), Some(state));
        }
        assert_eq!(SendState::Requested.frame_status(), None);
    }

    #[test]
    fn send_reducer_rejects_terminal_to_dispatch() {
        assert_eq!(
            SendState::Delivered.apply(SendTransition::StartDispatch),
            Err("illegal send state transition")
        );
    }

    /// A hold is recorded only on a dispatch held before it
    /// submitted anything. `MarkHeld` leaves only `Dispatching`, back to
    /// accepted; from every state before a dispatch began, and from every
    /// state a submission settles (delivered, failed), it is refused.
    #[test]
    fn mark_held_is_refused_from_every_state_but_a_dispatch_in_flight() {
        assert_eq!(
            SendState::Dispatching.apply(SendTransition::MarkHeld),
            Ok((
                SendState::AcceptedPersisted,
                vec![SendEffect::UpdateFrameStatus, SendEffect::EmitFrame]
            ))
        );
        for state in [
            SendState::Requested,
            SendState::AcceptedPersisted,
            SendState::Submitted,
            SendState::Delivered,
            SendState::DeliveryFailed,
        ] {
            assert_eq!(
                state.apply(SendTransition::MarkHeld),
                Err("illegal send state transition"),
                "{state:?}"
            );
        }
    }

    /// A governed dispatch is submitted only from `Dispatching`,
    /// when its bind answered bound; a submitted send is delivered or fails.
    #[test]
    fn a_submitted_send_comes_only_from_a_dispatch_and_settles_delivered_or_failed() {
        assert_eq!(
            SendState::Dispatching.apply(SendTransition::MarkSubmitted),
            Ok((
                SendState::Submitted,
                vec![SendEffect::UpdateFrameStatus, SendEffect::EmitFrame]
            ))
        );
        for state in [
            SendState::Requested,
            SendState::AcceptedPersisted,
            SendState::Submitted,
            SendState::Delivered,
            SendState::DeliveryFailed,
        ] {
            assert_eq!(
                state.apply(SendTransition::MarkSubmitted),
                Err("illegal send state transition"),
                "{state:?}"
            );
        }
        for (transition, settled) in [
            (SendTransition::MarkDelivered, SendState::Delivered),
            (
                SendTransition::MarkDeliveryFailed,
                SendState::DeliveryFailed,
            ),
        ] {
            assert_eq!(
                SendState::Submitted.apply(transition),
                Ok((
                    settled,
                    vec![SendEffect::UpdateFrameStatus, SendEffect::EmitFrame]
                ))
            );
        }
    }

    /// A submitted send whose submission answered unresolved (its input may
    /// have run) stays submitted, recording that answer: it is neither
    /// failed nor held, and the runtime's evidence settles it. From every
    /// other state the mark is refused.
    ///
    /// RED before the fix: the mark is refused from `Submitted` too.
    #[test]
    fn an_unresolved_submission_keeps_the_send_submitted() {
        assert_eq!(
            SendState::Submitted.apply(SendTransition::MarkUnresolved),
            Ok((
                SendState::Submitted,
                vec![SendEffect::UpdateFrameStatus, SendEffect::EmitFrame]
            ))
        );
        for state in [
            SendState::Requested,
            SendState::AcceptedPersisted,
            SendState::Dispatching,
            SendState::Delivered,
            SendState::DeliveryFailed,
        ] {
            assert_eq!(
                state.apply(SendTransition::MarkUnresolved),
                Err("illegal send state transition"),
                "{state:?}"
            );
        }
    }

    #[allow(
        deprecated,
        reason = "The compatibility preview remains callable during migration"
    )]
    #[test]
    fn source_ingestion_reducer_models_backfill_to_live() {
        let (state, _) = SourceIngestionState::Registered
            .apply(SourceIngestionTransition::StartBackfill)
            .expect("registered -> backfilling");
        let (state, _) = state
            .apply(SourceIngestionTransition::BackfillComplete)
            .expect("backfilling -> caught up");
        let (state, effects) = state
            .apply(SourceIngestionTransition::StartLive)
            .expect("caught up -> live");
        assert_eq!(state, SourceIngestionState::Live);
        assert!(effects.contains(&SourceIngestionEffect::SubscribeLive));
    }

    #[allow(
        deprecated,
        reason = "The compatibility preview remains callable during migration"
    )]
    #[test]
    fn replay_subscription_reducer_emits_snapshot_boundary() {
        let (state, effects) = ReplaySubscriptionState::Snapshotting
            .apply(ReplaySubscriptionTransition::SnapshotComplete)
            .expect("snapshotting -> live");
        assert_eq!(state, ReplaySubscriptionState::Live);
        assert_eq!(
            effects,
            vec![
                ReplaySubscriptionEffect::EmitSnapshotStarted,
                ReplaySubscriptionEffect::EmitReplayFrames,
                ReplaySubscriptionEffect::EmitSnapshotComplete,
            ]
        );
    }
}
