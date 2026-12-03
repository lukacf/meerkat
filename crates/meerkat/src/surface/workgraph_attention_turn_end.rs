//! How the run of a started WorkGraph attention turn ended, read from the
//! runtime that ran it, and offered to the WorkGraph as raw facts.
//!
//! The reader chooses nothing. It finds the runtime's stored record of the
//! input the turn was handed over as (the input whose idempotency key is the
//! start's attempt identity), reads how that input ended and how often it
//! was staged, and hands those facts on. What they mean for the turn's
//! start is the attention machine's to decide.

use meerkat_core::SessionId;
use meerkat_core::lifecycle::InputId;
use meerkat_runtime::completion::CompletionOutcome;
use meerkat_runtime::{InputTerminalOutcome, SessionServiceRuntimeExt};

use crate::{
    AttentionTurnEndRecorded, AttentionTurnRefusal, AttentionTurnRunEnd, AttentionTurnRunTerminal,
    StartedAttentionTurn, WorkGraphService,
};

/// What a runtime holds of the input a started attention turn was handed
/// over as ([`workgraph_attention_turn_run_read`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkGraphAttentionTurnRunRead {
    /// The runtime answered that it holds no input under the start's key:
    /// the turn's input did not reach this session's runtime.
    NoInputUnderTheKey,
    /// The runtime's record could not be read, or the record it answered is
    /// stored under another key. Nothing is known of the turn's input.
    NotRead,
    /// The record of the turn's own input: how it ended, if it has, and the
    /// runtime's count of its stage attempts. `receipt_names_the_start` is
    /// true.
    OnRecord(AttentionTurnRunEnd),
}

impl WorkGraphAttentionTurnRunRead {
    /// The read as the raw facts the WorkGraph takes: no input and no read
    /// are both "none on record".
    pub fn as_run_end(self) -> AttentionTurnRunEnd {
        match self {
            Self::NoInputUnderTheKey | Self::NotRead => AttentionTurnRunEnd::none_on_record(),
            Self::OnRecord(end) => end,
        }
    }
}

/// Read what `runtime`, the runtime of the session the turn was handed over
/// to, holds of the run of `turn`.
///
/// The record read is the stored state of the input whose idempotency key
/// is [`crate::workgraph_attention_attempt_continuation_key`] of the turn's
/// attempt: the key a producer hands the turn over under. A persistent
/// runtime keeps that record across a restart; the read registers nothing
/// and changes nothing.
///
/// What is read of the input, as it is:
///
/// - It has no terminal yet: no terminal on record.
/// - It ended superseded, coalesced or abandoned, for any reason: it ended
///   without completing.
/// - It was consumed: that alone says nothing of a run, so the stored
///   completion of the input is read. Only a completion with the run's
///   result is a completed run. A cancellation, a failure, a failed
///   finalization, a runtime that ended under the input and an outcome that
///   is not known ended without completing. A run that waits for a
///   callback has not ended. A consumed input with no run result, with no
///   stored completion yet or with one that cannot be read is no terminal
///   on record: nothing is concluded from it.
///
/// The count of stage attempts is the runtime's count for that input.
pub async fn workgraph_attention_turn_run_read<R>(
    runtime: &R,
    session_id: &SessionId,
    turn: &StartedAttentionTurn,
) -> WorkGraphAttentionTurnRunRead
where
    R: SessionServiceRuntimeExt + ?Sized,
{
    let key = crate::workgraph_attention_attempt_continuation_key(turn.attempt());
    let stored = match runtime
        .input_state_by_idempotency_key(session_id, &key)
        .await
    {
        Ok(Some(stored)) => stored,
        Ok(None) => return WorkGraphAttentionTurnRunRead::NoInputUnderTheKey,
        Err(error) => {
            tracing::warn!(
                %session_id,
                binding_id = %turn.binding_id(),
                starts = turn.starts(),
                %error,
                "the runtime's record of an attention turn's input could not be read; nothing is known of its end"
            );
            return WorkGraphAttentionTurnRunRead::NotRead;
        }
    };
    // The record is the turn's own input only when the key it is stored
    // under is this start's.
    let names_the_start = stored
        .state
        .idempotency_key
        .as_ref()
        .is_some_and(|stored_key| stored_key.0 == key);
    if !names_the_start {
        tracing::warn!(
            %session_id,
            binding_id = %turn.binding_id(),
            starts = turn.starts(),
            "the runtime answered an attention turn's key with a record stored under another key; nothing is known of its end"
        );
        return WorkGraphAttentionTurnRunRead::NotRead;
    }
    let terminal = match &stored.seed.terminal_outcome {
        None => AttentionTurnRunTerminal::NoneOnRecord,
        Some(
            InputTerminalOutcome::Superseded { .. }
            | InputTerminalOutcome::Coalesced { .. }
            | InputTerminalOutcome::Abandoned { .. },
        ) => AttentionTurnRunTerminal::EndedWithoutCompleting,
        Some(InputTerminalOutcome::Consumed) => {
            terminal_of_a_consumed_input(runtime, session_id, &stored.state.input_id).await
        }
        // The runtime's enum is open to later terminals. One this reader
        // does not know is not read as an end: nothing is concluded from it.
        Some(_) => AttentionTurnRunTerminal::NoneOnRecord,
    };
    WorkGraphAttentionTurnRunRead::OnRecord(AttentionTurnRunEnd {
        terminal,
        stage_attempts: u64::from(stored.seed.attempt_count),
        receipt_names_the_start: true,
    })
}

/// How the run that consumed `input_id` ended, as the input's stored
/// completion says. One arm for each completion.
async fn terminal_of_a_consumed_input<R>(
    runtime: &R,
    session_id: &SessionId,
    input_id: &InputId,
) -> AttentionTurnRunTerminal
where
    R: SessionServiceRuntimeExt + ?Sized,
{
    match runtime
        .input_terminal_completion(session_id, input_id)
        .await
    {
        Ok(Some(completion)) => match completion {
            CompletionOutcome::Completed(_) => AttentionTurnRunTerminal::Completed,
            CompletionOutcome::CompletedWithoutResult
            | CompletionOutcome::CallbackPending { .. }
            | CompletionOutcome::CallbackBatchPending { .. } => {
                AttentionTurnRunTerminal::NoneOnRecord
            }
            CompletionOutcome::Cancelled
            | CompletionOutcome::Abandoned { .. }
            | CompletionOutcome::AbandonedWithError { .. }
            | CompletionOutcome::CompletedWithFinalizationFailure { .. }
            | CompletionOutcome::RuntimeTerminated { .. }
            | CompletionOutcome::OutcomeUnknown { .. } => {
                AttentionTurnRunTerminal::EndedWithoutCompleting
            }
        },
        Ok(None) => AttentionTurnRunTerminal::NoneOnRecord,
        Err(error) => {
            tracing::warn!(
                %session_id,
                %input_id,
                %error,
                "the stored completion of an attention turn's consumed input could not be read; no terminal is on record"
            );
            AttentionTurnRunTerminal::NoneOnRecord
        }
    }
}

/// What became of one read of a started turn's run end
/// ([`record_workgraph_attention_turn_run_end`]).
#[derive(Debug)]
pub enum WorkGraphAttentionTurnRunEndOffer {
    /// Nothing was offered to the WorkGraph and nothing was written: the
    /// runtime holds no input under the start's key, its record was not
    /// read, or the turn's input is on record with no terminal (it has not
    /// ended, or its end cannot be told from what is stored). `read` says
    /// which.
    NothingToOffer { read: WorkGraphAttentionTurnRunRead },
    /// The facts were offered to the WorkGraph. `recorded` is its answer:
    /// what the record reads now, or its refusal, after which the record is
    /// as it was.
    Offered {
        end: AttentionTurnRunEnd,
        recorded: Result<AttentionTurnEndRecorded, AttentionTurnRefusal>,
    },
}

/// Read how the run of `turn` ended from `runtime`
/// ([`workgraph_attention_turn_run_read`]) and offer the facts to the
/// WorkGraph ([`WorkGraphService::record_attention_turn_ended`]).
///
/// Where no terminal is on record there is no end to offer, and the
/// WorkGraph is not asked. Every terminal that is on record is offered as
/// it was read, the completed run among them (the attention machine refuses
/// it: a completed run is settled by its completion). The split between
/// "ended incomplete, effects unknown" (any stage attempt) and "never
/// staged" (none) is the machine's; nothing here makes it.
pub async fn record_workgraph_attention_turn_run_end<R>(
    runtime: &R,
    session_id: &SessionId,
    workgraph_service: &WorkGraphService,
    turn: &StartedAttentionTurn,
) -> WorkGraphAttentionTurnRunEndOffer
where
    R: SessionServiceRuntimeExt + ?Sized,
{
    let read = workgraph_attention_turn_run_read(runtime, session_id, turn).await;
    let end = match read {
        WorkGraphAttentionTurnRunRead::NoInputUnderTheKey
        | WorkGraphAttentionTurnRunRead::NotRead => {
            return WorkGraphAttentionTurnRunEndOffer::NothingToOffer { read };
        }
        WorkGraphAttentionTurnRunRead::OnRecord(end) => end,
    };
    match end.terminal {
        AttentionTurnRunTerminal::NoneOnRecord => {
            WorkGraphAttentionTurnRunEndOffer::NothingToOffer { read }
        }
        AttentionTurnRunTerminal::Completed | AttentionTurnRunTerminal::EndedWithoutCompleting => {
            let recorded = workgraph_service
                .record_attention_turn_ended(turn, end)
                .await;
            WorkGraphAttentionTurnRunEndOffer::Offered { end, recorded }
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use meerkat_core::lifecycle::RunId;
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;
    use meerkat_runtime::MeerkatMachine;
    use meerkat_runtime::input::{Input, PromptInput};

    use super::*;

    const BOUND: Duration = Duration::from_mins(1);

    /// How the row's executor answers every apply.
    #[derive(Clone, Copy)]
    enum Applies {
        /// The run completes with a result.
        Completes,
        /// The apply is rejected, each time it is offered.
        Rejected,
        /// The run does not return until the row lets it.
        Held,
    }

    struct RowExecutor {
        session_id: SessionId,
        applies: Applies,
        held: Arc<tokio::sync::Semaphore>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for RowExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            match self.applies {
                Applies::Rejected => {
                    return Err(CoreExecutorError::apply_failed_primitive_rejected(
                        "the row's executor rejects the turn",
                    ));
                }
                Applies::Held => {
                    self.held
                        .acquire()
                        .await
                        .map_err(|_| CoreExecutorError::Stopped)?
                        .forget();
                }
                Applies::Completes => {}
            }
            let result: meerkat_core::RunResult = serde_json::from_value(serde_json::json!({
                "text": "done",
                "session_id": self.session_id,
                "usage": meerkat_core::Usage::default(),
                "turns": 1,
                "tool_calls": 0,
            }))
            .expect("a minimal run result");
            Ok(CoreApplyOutput::with_run_result(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                result,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    /// A started turn as a row names one: start `starts` of one binding.
    fn turn(starts: u64) -> StartedAttentionTurn {
        StartedAttentionTurn::from_carrier(&serde_json::json!({
            "version": 1,
            "attempt": {
                "realm_id": "realm",
                "namespace": "default",
                "binding_id": "attention_of_the_row",
                "starts": starts,
            },
            "item_revision": 7,
        }))
        .expect("a started turn")
    }

    fn on_record(
        terminal: AttentionTurnRunTerminal,
        stage_attempts: u64,
    ) -> WorkGraphAttentionTurnRunRead {
        WorkGraphAttentionTurnRunRead::OnRecord(AttentionTurnRunEnd {
            terminal,
            stage_attempts,
            receipt_names_the_start: true,
        })
    }

    /// A session of one machine whose executor answers as `applies` says.
    struct Scene {
        machine: Arc<MeerkatMachine>,
        session_id: SessionId,
        held: Arc<tokio::sync::Semaphore>,
    }

    impl Scene {
        async fn new(applies: Applies) -> Self {
            let machine = Arc::new(MeerkatMachine::ephemeral());
            let session_id = SessionId::new();
            let held = Arc::new(tokio::sync::Semaphore::new(0));
            machine
                .register_session_with_executor(
                    session_id.clone(),
                    Box::new(RowExecutor {
                        session_id: session_id.clone(),
                        applies,
                        held: Arc::clone(&held),
                    }),
                )
                .await
                .expect("register the row's executor");
            Self {
                machine,
                session_id,
                held,
            }
        }

        /// Hand `turn` over as a producer does: an input under the start's
        /// own key. Answers the handle its end is waited on.
        async fn hand_over(
            &self,
            turn: &StartedAttentionTurn,
        ) -> meerkat_runtime::CompletionHandle {
            let mut prompt = PromptInput::new("the attention turn", None);
            prompt.header.idempotency_key = Some(meerkat_runtime::IdempotencyKey::new(
                crate::workgraph_attention_attempt_continuation_key(turn.attempt()),
            ));
            let (outcome, handle) = self
                .machine
                .accept_input_with_completion(&self.session_id, Input::Prompt(prompt))
                .await
                .expect("accept the turn's input");
            assert!(outcome.is_accepted());
            handle.expect("an accepted input has a completion handle")
        }

        async fn read(&self, turn: &StartedAttentionTurn) -> WorkGraphAttentionTurnRunRead {
            workgraph_attention_turn_run_read(self.machine.as_ref(), &self.session_id, turn).await
        }
    }

    async fn ended(handle: meerkat_runtime::CompletionHandle) {
        // The answer's class is not read here: the stored record is.
        let _ = tokio::time::timeout(BOUND, handle.try_wait())
            .await
            .expect("the turn's input ends in time");
    }

    /// A COMPLETED RUN. The input under the start's key was consumed by a
    /// run that completed with its result: a completed run after one stage
    /// attempt.
    #[tokio::test]
    async fn a_run_that_completed_with_its_result_is_read_as_completed() {
        let scene = Scene::new(Applies::Completes).await;
        let turn = turn(1);
        ended(scene.hand_over(&turn).await).await;
        assert_eq!(
            scene.read(&turn).await,
            on_record(AttentionTurnRunTerminal::Completed, 1)
        );
    }

    /// AN INPUT REFUSED TO THE ATTEMPT CAP. Each apply rejects the turn, the
    /// runtime offers it again to its cap and abandons it: it ended without
    /// completing, and the count says how often it was staged. The input's
    /// waiter is answered at the first failed apply, before the input has a
    /// terminal: a read made then finds none on record.
    #[tokio::test]
    async fn an_input_abandoned_at_the_attempt_cap_is_read_with_its_stage_attempts() {
        let scene = Scene::new(Applies::Rejected).await;
        let turn = turn(1);
        ended(scene.hand_over(&turn).await).await;
        let abandoned = on_record(AttentionTurnRunTerminal::EndedWithoutCompleting, 3);
        let mut seen = Vec::new();
        let reached = tokio::time::timeout(BOUND, async {
            loop {
                let read = scene.read(&turn).await;
                if seen.last() != Some(&read) {
                    seen.push(read);
                }
                if read == abandoned {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        assert!(
            reached.is_ok(),
            "the input is read abandoned at the cap in time; read so far: {seen:?}"
        );
        for read in &seen {
            assert!(
                matches!(
                    read,
                    WorkGraphAttentionTurnRunRead::OnRecord(AttentionTurnRunEnd {
                        terminal: AttentionTurnRunTerminal::NoneOnRecord
                            | AttentionTurnRunTerminal::EndedWithoutCompleting,
                        receipt_names_the_start: true,
                        ..
                    })
                ),
                "every read on the way is the turn's own input, not ended or ended without \
                 completing: {seen:?}"
            );
        }
    }

    /// NOTHING UNDER THE START'S KEY. No input was handed over, or only an
    /// input of another start of the same binding: the runtime answers that
    /// it holds no input under this start's key, which is "none on record"
    /// for the WorkGraph.
    #[tokio::test]
    async fn no_input_under_the_starts_key_is_read_as_no_input() {
        let scene = Scene::new(Applies::Completes).await;
        assert_eq!(
            scene.read(&turn(1)).await,
            WorkGraphAttentionTurnRunRead::NoInputUnderTheKey
        );
        ended(scene.hand_over(&turn(2)).await).await;
        let read = scene.read(&turn(1)).await;
        assert_eq!(read, WorkGraphAttentionTurnRunRead::NoInputUnderTheKey);
        assert_eq!(read.as_run_end(), AttentionTurnRunEnd::none_on_record());
        assert_eq!(
            scene.read(&turn(2)).await,
            on_record(AttentionTurnRunTerminal::Completed, 1)
        );
    }

    /// A RUN THAT HAS NOT ENDED. The input is staged and its run has not
    /// returned: the record names the start and holds no terminal.
    #[tokio::test]
    async fn a_run_that_has_not_ended_is_read_with_no_terminal() {
        let scene = Scene::new(Applies::Held).await;
        let turn = turn(1);
        let handle = scene.hand_over(&turn).await;
        let staged = on_record(AttentionTurnRunTerminal::NoneOnRecord, 1);
        tokio::time::timeout(BOUND, async {
            while scene.read(&turn).await != staged {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the turn's input is read staged, with no terminal, in time");
        scene.held.add_permits(1);
        ended(handle).await;
        assert_eq!(
            scene.read(&turn).await,
            on_record(AttentionTurnRunTerminal::Completed, 1)
        );
    }
}
