//! One session's inputs as typed rows without content.
//!
//! The runtime's input ledger is the durable owner of what a session was
//! sent: each admitted input has a row with its lifecycle phase, the clock of
//! its admission and of its last transition, its place in the backlog and,
//! once it ended, how it ended. This module reads those rows for a whole
//! session at once: every input that has not ended, and a bounded tail of the
//! ended ones.
//!
//! A row holds no content: not the prompt, not a message body, not a result.
//! It holds where the input came from ([`InputOrigin`]) for as long as the
//! ledger still holds the input itself; a terminal commit retires that
//! payload, and the row then says that its origin is no longer held.
//!
//! The read changes nothing and decides nothing. Whether a caller may see a
//! session's inputs, or a given origin, is the surface's decision.

use chrono::{DateTime, Utc};
use meerkat_core::lifecycle::{InputId, RunId};

use crate::input::InputOrigin;
use crate::input_state::{InputLifecycleState, InputTerminalOutcome, StoredInputState};
use crate::terminal_status::TerminalWitnessSource;

/// How many ended inputs a read returns when the caller names no bound.
pub const SESSION_INPUTS_ENDED_TAIL_DEFAULT: usize = 64;

/// The most ended inputs one read returns, whatever the caller asks for.
pub const SESSION_INPUTS_ENDED_TAIL_MAX: usize = 512;

/// Where an input stands, for a reader of a session's inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SessionInputStanding {
    /// Admitted and not yet taken by a run.
    Waiting,
    /// Taken by a run that has not consumed it yet.
    Running,
    /// Ended: consumed, superseded, coalesced or abandoned.
    Ended,
}

impl SessionInputStanding {
    /// The standing a lifecycle phase reads as.
    pub const fn of(phase: InputLifecycleState) -> Self {
        match phase {
            InputLifecycleState::Accepted | InputLifecycleState::Queued => Self::Waiting,
            InputLifecycleState::Staged
            | InputLifecycleState::Applied
            | InputLifecycleState::AppliedPendingConsumption => Self::Running,
            InputLifecycleState::Consumed
            | InputLifecycleState::Superseded
            | InputLifecycleState::Coalesced
            | InputLifecycleState::Abandoned => Self::Ended,
        }
    }
}

/// One input of a session, as the ledger holds it. No content.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionInputRow {
    pub input_id: InputId,
    /// The machine's lifecycle phase of the input.
    pub phase: InputLifecycleState,
    /// The input's place in the machine's backlog order, where the machine
    /// gave it one. The session numbers its admitted inputs with one counter,
    /// whoever sent them: the difference between two rows' numbers counts
    /// every input admitted between them.
    pub admission_sequence: Option<u64>,
    /// Where the input came from. `None` once the ledger no longer holds the
    /// input itself (a terminal commit retires it): the row then cannot say.
    pub origin: Option<InputOrigin>,
    /// When the ledger admitted the input.
    pub created_at: DateTime<Utc>,
    /// When the row last changed.
    pub updated_at: DateTime<Utc>,
    /// How the input ended, once it ended.
    pub terminal_outcome: Option<InputTerminalOutcome>,
    /// The run that last took the input, if one did.
    pub last_run_id: Option<RunId>,
    /// How many runs took the input.
    pub attempt_count: u32,
}

impl SessionInputRow {
    /// A row in `phase`, admitted and last changed at `admitted_at`, that no
    /// run took: without a place in the backlog, an origin or an end. The
    /// caller sets the ones the input has.
    pub const fn new(
        input_id: InputId,
        phase: InputLifecycleState,
        admitted_at: DateTime<Utc>,
    ) -> Self {
        Self {
            input_id,
            phase,
            admission_sequence: None,
            origin: None,
            created_at: admitted_at,
            updated_at: admitted_at,
            terminal_outcome: None,
            last_run_id: None,
            attempt_count: 0,
        }
    }

    /// The row of one stored input. Takes the facts and none of the content.
    pub fn from_stored(stored: &StoredInputState) -> Self {
        Self {
            input_id: stored.state.input_id.clone(),
            phase: stored.seed.phase,
            admission_sequence: stored.seed.admission_sequence,
            origin: stored
                .state
                .persisted_input
                .as_ref()
                .map(|input| input.header().source.clone()),
            created_at: stored.state.created_at,
            updated_at: stored.state.updated_at,
            terminal_outcome: stored.seed.terminal_outcome.clone(),
            last_run_id: stored.seed.last_run_id.clone(),
            attempt_count: stored.seed.attempt_count,
        }
    }

    /// Where the input stands.
    pub const fn standing(&self) -> SessionInputStanding {
        SessionInputStanding::of(self.phase)
    }

    /// The canonical comms peer id of the input's origin, when it came from a
    /// peer and the row still holds its origin.
    pub fn origin_peer_id(&self) -> Option<&str> {
        match self.origin.as_ref()? {
            InputOrigin::Peer { peer_id, .. } => Some(peer_id.as_str()),
            _ => None,
        }
    }
}

/// The inputs one origin peer sent, counted over the rows of one read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionInputPeerCounts {
    /// Canonical comms peer id of the origin.
    pub peer_id: String,
    /// Inputs of this peer that wait for a run.
    pub waiting: usize,
    /// Inputs of this peer a run has taken and not consumed yet.
    pub running: usize,
    /// Inputs of this peer among the read's ended rows whose origin the
    /// ledger still holds. An ended row without an origin is counted for no
    /// peer: see [`SessionInputsRead::ended_without_origin`].
    pub ended: usize,
}

/// One session's inputs: every one that has not ended, and a bounded tail of
/// the ended ones.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionInputsRead {
    /// Where the rows were read from: the live runtime, or the durable store
    /// of a session that is not registered.
    pub source: TerminalWitnessSource,
    /// Inputs that wait for a run, in the machine's backlog order: by
    /// admission sequence, then by admission clock for a row without one.
    pub waiting: Vec<SessionInputRow>,
    /// Inputs a run has taken and not consumed yet, in the same order.
    pub running: Vec<SessionInputRow>,
    /// The inputs that ended most recently, oldest first: at most the bound
    /// the read was asked for.
    pub ended_tail: Vec<SessionInputRow>,
    /// How many ended inputs the ledger holds beyond the tail.
    pub ended_beyond_tail: usize,
    /// How many rows of `ended_tail` no longer hold their origin.
    pub ended_without_origin: usize,
    /// Counts per origin peer over the rows above, ordered by peer id.
    pub peer_counts: Vec<SessionInputPeerCounts>,
}

impl SessionInputsRead {
    /// The read of a session's stored inputs.
    pub fn from_witnesses(
        source: TerminalWitnessSource,
        witnesses: &[StoredInputState],
        ended_tail: usize,
    ) -> Self {
        Self::from_rows(
            source,
            witnesses.iter().map(SessionInputRow::from_stored).collect(),
            ended_tail,
        )
    }

    /// The read over rows already taken from the ledger.
    pub fn from_rows(
        source: TerminalWitnessSource,
        rows: Vec<SessionInputRow>,
        ended_tail: usize,
    ) -> Self {
        let ended_tail = ended_tail.min(SESSION_INPUTS_ENDED_TAIL_MAX);
        let mut waiting = Vec::new();
        let mut running = Vec::new();
        let mut ended = Vec::new();
        for row in rows {
            match row.standing() {
                SessionInputStanding::Waiting => waiting.push(row),
                SessionInputStanding::Running => running.push(row),
                SessionInputStanding::Ended => ended.push(row),
            }
        }
        // The machine's backlog order: by admission sequence; a row the
        // machine gave none stands after the placed ones, by its admission
        // clock. The input id breaks a tie so that the order is stable.
        let backlog_order = |row: &SessionInputRow| {
            (
                row.admission_sequence.is_none(),
                row.admission_sequence,
                row.created_at,
                row.input_id.to_string(),
            )
        };
        waiting.sort_by_key(backlog_order);
        running.sort_by_key(backlog_order);
        // Oldest end first; the tail is the most recent ones.
        ended.sort_by_key(|row| (row.updated_at, row.input_id.to_string()));
        let ended_beyond_tail = ended.len().saturating_sub(ended_tail);
        let ended_tail: Vec<SessionInputRow> = ended.into_iter().skip(ended_beyond_tail).collect();
        let ended_without_origin = ended_tail.iter().filter(|row| row.origin.is_none()).count();

        let mut peer_counts: std::collections::BTreeMap<String, SessionInputPeerCounts> =
            std::collections::BTreeMap::new();
        let groups = [
            (&waiting, SessionInputStanding::Waiting),
            (&running, SessionInputStanding::Running),
            (&ended_tail, SessionInputStanding::Ended),
        ];
        for (group, standing) in groups {
            for row in group {
                let Some(peer_id) = row.origin_peer_id() else {
                    continue;
                };
                let counts = peer_counts.entry(peer_id.to_string()).or_insert_with(|| {
                    SessionInputPeerCounts {
                        peer_id: peer_id.to_string(),
                        waiting: 0,
                        running: 0,
                        ended: 0,
                    }
                });
                let count = match standing {
                    SessionInputStanding::Waiting => &mut counts.waiting,
                    SessionInputStanding::Running => &mut counts.running,
                    SessionInputStanding::Ended => &mut counts.ended,
                };
                *count = count.saturating_add(1);
            }
        }

        Self {
            source,
            waiting,
            running,
            ended_tail,
            ended_beyond_tail,
            ended_without_origin,
            peer_counts: peer_counts.into_values().collect(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::MeerkatMachine;
    use crate::input::Input;
    use crate::input_state::InputAbandonReason;
    use crate::service_ext::SessionServiceRuntimeExt;
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;
    use meerkat_core::types::SessionId;
    use std::sync::Arc;
    use std::time::Duration;

    fn peer(peer_id: &str) -> InputOrigin {
        InputOrigin::Peer {
            peer_id: peer_id.to_string(),
            display_identity: Some(format!("name-of-{peer_id}")),
            runtime_id: None,
        }
    }

    /// A row in `phase`, admitted `created_secs` and last changed
    /// `updated_secs` after a fixed instant.
    fn row(
        phase: InputLifecycleState,
        admission_sequence: Option<u64>,
        origin: Option<InputOrigin>,
        created_secs: i64,
        updated_secs: i64,
    ) -> SessionInputRow {
        let base = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).expect("a fixed instant");
        SessionInputRow {
            input_id: InputId::new(),
            phase,
            admission_sequence,
            origin,
            created_at: base + chrono::Duration::seconds(created_secs),
            updated_at: base + chrono::Duration::seconds(updated_secs),
            terminal_outcome: match phase {
                InputLifecycleState::Consumed => Some(InputTerminalOutcome::Consumed),
                InputLifecycleState::Abandoned => Some(InputTerminalOutcome::Abandoned {
                    reason: InputAbandonReason::Cancelled,
                }),
                _ => None,
            },
            last_run_id: None,
            attempt_count: 0,
        }
    }

    /// Rows are grouped by where the input stands, the waiting ones stand in
    /// backlog order, the ended ones are a bounded tail with the rest counted,
    /// and the counts per origin peer cover exactly the rows of the read.
    #[test]
    fn a_read_groups_the_rows_orders_the_backlog_bounds_the_ended_tail_and_counts_by_origin_peer() {
        use InputLifecycleState as Phase;
        let waiting_late = row(Phase::Queued, Some(7), Some(peer("b")), 1, 1);
        let waiting_first = row(Phase::Queued, Some(2), Some(peer("a")), 5, 5);
        let waiting_unplaced = row(Phase::Accepted, None, Some(InputOrigin::Operator), 0, 0);
        let running = row(Phase::Applied, Some(1), Some(peer("a")), 0, 3);
        let ended_old = row(Phase::Consumed, Some(0), Some(peer("a")), 0, 10);
        let ended_mid = row(Phase::Abandoned, None, None, 0, 20);
        let ended_new = row(Phase::Consumed, None, Some(peer("b")), 0, 30);
        let rows = vec![
            ended_new.clone(),
            waiting_late.clone(),
            ended_old.clone(),
            running.clone(),
            waiting_unplaced.clone(),
            ended_mid.clone(),
            waiting_first.clone(),
        ];

        let read = SessionInputsRead::from_rows(TerminalWitnessSource::LiveRuntime, rows, 2);

        // Backlog order: by admission sequence; a row without one stands last.
        assert_eq!(
            read.waiting,
            vec![waiting_first, waiting_late, waiting_unplaced]
        );
        assert_eq!(read.running, vec![running]);
        // The two that ended last, oldest first; the third is counted, not listed.
        assert_eq!(read.ended_tail, vec![ended_mid, ended_new]);
        assert_eq!(read.ended_beyond_tail, 1);
        assert_eq!(read.ended_without_origin, 1);
        // Per origin peer, over the rows of the read only: the ended row of
        // peer a is beyond the tail and is counted for nobody.
        assert_eq!(
            read.peer_counts,
            vec![
                SessionInputPeerCounts {
                    peer_id: "a".to_string(),
                    waiting: 1,
                    running: 1,
                    ended: 0,
                },
                SessionInputPeerCounts {
                    peer_id: "b".to_string(),
                    waiting: 1,
                    running: 0,
                    ended: 1,
                },
            ]
        );
        let _ = ended_old;
    }

    struct PendingExecutor;

    #[async_trait::async_trait]
    impl CoreExecutor for PendingExecutor {
        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            std::future::pending::<()>().await;
            Err(CoreExecutorError::Stopped)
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

    fn prompt(text: &str) -> Input {
        Input::Prompt(crate::input::PromptInput {
            injected_context: Vec::new(),
            header: crate::input::InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Operator,
                durability: crate::input::InputDurability::Durable,
                visibility: crate::input::InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            content: text.into(),
            typed_turn_appends: Vec::new(),
            turn_metadata: None,
        })
    }

    /// Through the runtime's own read: a session whose first input a run has
    /// taken and whose next two wait is read as one running row and two
    /// waiting rows in admission order, each with its origin and its clocks,
    /// and no row holds what was sent.
    #[tokio::test]
    async fn the_runtime_lists_a_sessions_running_and_waiting_inputs_without_content() {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        machine
            .register_session_with_executor(session_id.clone(), Box::new(PendingExecutor))
            .await
            .expect("runtime executor registration");

        let mut ids = Vec::new();
        for text in ["private text one", "private text two", "private text three"] {
            let input = prompt(text);
            ids.push(input.id().clone());
            let outcome = <MeerkatMachine as SessionServiceRuntimeExt>::accept_input(
                &machine,
                &session_id,
                input,
            )
            .await
            .expect("the prompt is accepted");
            assert!(outcome.is_accepted());
        }

        let read = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let read = <MeerkatMachine as SessionServiceRuntimeExt>::list_session_inputs(
                    &machine,
                    &session_id,
                    SESSION_INPUTS_ENDED_TAIL_DEFAULT,
                )
                .await
                .expect("the runtime lists the session's inputs");
                if read.running.len() == 1 && read.waiting.len() == 2 {
                    break read;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("one input is taken by the run and two wait, within 10 s");

        assert_eq!(read.source, TerminalWitnessSource::LiveRuntime);
        assert_eq!(read.running[0].input_id, ids[0]);
        assert!(read.running[0].last_run_id.is_some());
        assert_eq!(
            read.waiting
                .iter()
                .map(|row| row.input_id.clone())
                .collect::<Vec<_>>(),
            vec![ids[1].clone(), ids[2].clone()],
            "the waiting inputs stand in the order they were admitted"
        );
        assert!(read.ended_tail.is_empty());
        assert_eq!(read.ended_beyond_tail, 0);
        for row in read.running.iter().chain(&read.waiting) {
            assert_eq!(row.origin, Some(InputOrigin::Operator));
            assert!(row.created_at <= row.updated_at);
            assert!(row.terminal_outcome.is_none());
        }
        assert!(read.peer_counts.is_empty(), "no input came from a peer");
        let said = format!("{read:?}");
        assert!(
            !said.contains("private text"),
            "a row holds no content: {said}"
        );
    }
}
