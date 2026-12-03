//! Acknowledgement of an input by the member of its session
//! ([`MeerkatMachine::acknowledge_input`]).

use super::*;
use crate::input_acknowledgement::InputAcknowledgement;
use crate::input_state::StoredInputState;

/// A registration replaced between the lookup and the gate is looked up
/// again this many times before the call reports the replacement.
const ACKNOWLEDGE_REGISTRATION_PASSES: u32 = 3;

impl MeerkatMachine {
    /// Record that the member of `session_id` acknowledges the input
    /// `input_id`: an arrival it was told of, an urgent operator notice.
    ///
    /// The caller is the session's own agent, through its acknowledgement
    /// tool: the session is the host's binding, never an argument of the
    /// tool, and the id is the one the turn that took the input shows.
    /// Nothing else is read.
    ///
    /// The machine decides (`AcknowledgeInput`), under the session's
    /// mutation gate and driver, and holds the fact as one set of
    /// acknowledged input ids; the input's stored row keeps the time.
    ///
    /// - [`InputAcknowledgement::Acknowledged`]: a run of the session had
    ///   taken the input and it is now acknowledged, durably on a persistent
    ///   machine.
    /// - [`InputAcknowledgement::AlreadyAcknowledged`]: nothing is touched;
    ///   the time is the first acknowledgement's, read from the live ledger
    ///   or, once the row is archived and after a restart, from the store.
    /// - [`InputAcknowledgement::NotTold`]: no run of the session holds the
    ///   input (it waits, also when a failed run returned it to the queue,
    ///   or it ended without running), and it is not an urgent operator
    ///   notice a turn showed. Nothing is touched.
    /// - [`InputAcknowledgement::Closed`]: the input's row has left the live
    ///   machine without an acknowledgement, or the runtime that holds it
    ///   is not serving. Nothing is written.
    /// - `Ok(None)`: the session holds no such input (an input of another
    ///   session included). A machine without a store keeps no row once an
    ///   input's terminal leaves the live machine, so there an input it no
    ///   longer holds answers `Ok(None)` too, acknowledged or not.
    ///
    /// An acknowledgement is taken from the turn that took the input until
    /// the input's terminal row leaves the live machine; from then on the
    /// stored row's time is the fact, and a row without one answers
    /// `Closed`.
    ///
    /// The call never loads, wakes or attaches a session, and it never waits
    /// for a run: it is safe to make inside the turn it acknowledges.
    ///
    /// # Errors
    /// For a session with no registration in this process: the durable row
    /// decides when it is terminal or absent; a row that is not terminal is
    /// refused [`RuntimeDriverError::NotReady`] with
    /// [`crate::RuntimeState::Destroyed`], since the input lives in a machine
    /// that is not loaded. Otherwise: the refusal of a registration that
    /// needs a durability reload or whose unregister is owed or running, and
    /// the commit's own errors.
    pub async fn acknowledge_input(
        &self,
        session_id: &SessionId,
        input_id: &InputId,
    ) -> Result<Option<InputAcknowledgement>, RuntimeDriverError> {
        // Process-owned, like the queued-input recall: a caller that drops
        // this future after the machine answered cannot strand the row's
        // commit.
        let machine = self.clone();
        let session_id = session_id.clone();
        let input_id = input_id.clone();
        let cleanup_spawner = MachineCleanupTaskSpawner::acquire()?;
        let completion = cleanup_spawner.spawn(async move {
            machine
                .acknowledge_input_owned(&session_id, &input_id)
                .await
        });
        completion.await.map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "owned input acknowledgement ended without a result: {error}"
            ))
        })?
    }

    async fn acknowledge_input_owned(
        &self,
        session_id: &SessionId,
        input_id: &InputId,
    ) -> Result<Option<InputAcknowledgement>, RuntimeDriverError> {
        let mut pass: u32 = 0;
        loop {
            pass += 1;
            let driver = {
                let sessions = self.sessions.read().await;
                sessions.get(session_id).map(|entry| entry.driver.clone())
            };
            let Some(driver) = driver else {
                // No registration in this process: the durable row decides
                // what it can, and nothing is loaded for the rest.
                let stored = self
                    .durable_session_input_witness_by_id(session_id, input_id)
                    .await?;
                return Self::acknowledgement_from_durable_row(input_id, stored, true);
            };
            let authority = match self
                .lock_current_session_driver_gate(session_id, &driver)
                .await
            {
                Ok(authority) => authority,
                Err(
                    error @ (RuntimeDriverError::NotReady {
                        state: RuntimeState::Destroyed,
                    }
                    | RuntimeDriverError::Destroyed),
                ) => {
                    // The registration ended or was replaced while this call
                    // waited for its gate: resolve the session again.
                    if pass < ACKNOWLEDGE_REGISTRATION_PASSES {
                        continue;
                    }
                    return Err(error);
                }
                Err(error) => return Err(error),
            };
            if let Some(refusal) = self
                .lifecycle_mutation_refused_by_unregister(session_id)
                .await
            {
                return Err(refusal);
            }
            let answer = {
                let mut driver_guard = driver.lock().await;
                driver_guard
                    .acknowledge_input(input_id, chrono::Utc::now())
                    .await?
            };
            if answer.is_some() {
                return Ok(answer);
            }
            // Terminal rows leave the live machine once their durable
            // obligations close; an attached session reads them from its
            // store.
            drop(authority);
            let stored = self
                .durable_input_witness_by_id(session_id, input_id)
                .await?;
            return Self::acknowledgement_from_durable_row(input_id, stored, false);
        }
    }

    /// The answer the durable row of an input gives when the live machine
    /// does not hold the input: no row is the unknown input; a row that
    /// carries the time answers the first acknowledgement; a terminal row
    /// without one is closed. A row that is not terminal cannot be answered
    /// from the store: its phase is a machine's. With no registration
    /// (`unregistered`) that machine is not loaded, so the acknowledgement
    /// is refused until the session serves again; under a live registration
    /// it means another owner wrote the row, and the caller's view is stale.
    fn acknowledgement_from_durable_row(
        input_id: &InputId,
        stored: Option<StoredInputState>,
        unregistered: bool,
    ) -> Result<Option<InputAcknowledgement>, RuntimeDriverError> {
        let Some(stored) = stored else {
            return Ok(None);
        };
        if let Some(acknowledged_at) = stored.state.acknowledged_at {
            return Ok(Some(InputAcknowledgement::AlreadyAcknowledged {
                input_id: input_id.clone(),
                acknowledged_at,
            }));
        }
        match stored.seed.terminal_outcome {
            Some(_) => Ok(Some(InputAcknowledgement::Closed {
                input_id: input_id.clone(),
            })),
            None if unregistered => Err(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            }),
            None => Err(RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "input {input_id} is not terminal in the store and is not held by the \
                     session's live runtime"
                ),
            }),
        }
    }
}
