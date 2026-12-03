//! Acknowledgement of an arrival by the id its notice shows: the authority
//! bound to one session that a host attaches to that session's
//! acknowledgement tool ([`SessionArrivalAcknowledger`], read from the
//! session's runtime bindings by [`session_arrival_acknowledger`]).
//!
//! A member is shown an arrival under one id, the `Delivery ID` line of its
//! notice: a peer message under its sender's envelope id, an urgent operator
//! notice under its own input id. The member acknowledges by that id. This
//! module reads which input of the bound session the id names and hands that
//! input to [`MeerkatMachine::acknowledge_input`], which decides.
//!
//! The read is the runtime's own: it looks at the inputs the session's live
//! ledger holds now and at nothing else. It is no machine member, it writes
//! nothing, and it never looks at another session.

use super::*;
use crate::input_acknowledgement::InputAcknowledgement;
use crate::input_ledger::InputLedger;

/// What the bound session answers when asked to acknowledge the arrival
/// shown as one id.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShownArrivalAcknowledgement {
    /// The id names one input of the session, and this is the machine's
    /// answer for it ([`MeerkatMachine::acknowledge_input`]).
    Answered(InputAcknowledgement),
    /// The id names more than one arrival the session holds now. Nothing was
    /// touched: one call acknowledges one arrival, and the id does not say
    /// which. Every arrival counted is the session's own.
    Ambiguous,
    /// The id names no arrival of the session that can be acknowledged: an id
    /// nobody holds, an id only another session holds, the id of an input
    /// that is shown under no `Delivery ID` (a request, a response, an
    /// ordinary prompt) and text that is no id at all read the same.
    NoSuchArrival,
}

/// What a shown id names among the inputs one session's live ledger holds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LedgerReading {
    /// One input: the session's own input of that id, or the one arrival
    /// shown under it.
    Names(InputId),
    /// More than one arrival is shown under the id.
    Ambiguous,
    /// The ledger holds an input of that id whose notice shows no such
    /// `Delivery ID`: it is not acknowledged by a shown id.
    NotShown,
    /// The ledger holds nothing under the id.
    NotHeld,
}

/// The id a peer message's notice shows `input` under, when `input` is a
/// peer message that shows one ([`crate::input::peer_message_delivery_id`]).
fn peer_delivery_shown(input: &Input) -> Option<uuid::Uuid> {
    match input {
        Input::Peer(peer) => {
            crate::input::peer_message_delivery_id(peer).map(|delivery| delivery.0)
        }
        _ => None,
    }
}

/// Read what `shown` names among the inputs `ledger` holds now.
///
/// Two id spaces are read, and never in one lookup:
///
/// 1. An input id of the session answers itself first. An urgent operator
///    notice is shown under its input id, so no peer envelope that carries
///    the same id can make the notice ambiguous or take its place.
/// 2. Only when the ledger holds no input of that id: the arrivals whose
///    notice shows the id as their `Delivery ID` (a peer message's sender
///    chooses its envelope id, so several can share one). One is it; more
///    than one is ambiguous.
///
/// A peer arrival counts while the ledger holds its original input. One that
/// has left the ledger, or whose original was retired after its turn's
/// obligations closed, no longer counts: a later arrival under a reused id
/// is then the only one, and can be acknowledged.
fn shown_arrival_among(ledger: &InputLedger, shown: uuid::Uuid) -> LedgerReading {
    let own = InputId::from_uuid(shown);
    if let Some(state) = ledger.get(&own) {
        // An input of that id is named by it in two cases only. An input
        // admitted as an urgent operator notice carries notice facts on its
        // row for as long as the row stands, and such a notice is shown
        // under its own id. A peer message whose envelope carried its input
        // id is shown under it while its original is retained. Every other
        // input (an ordinary prompt, a request, a response, a peer message
        // whose original is gone) is not named by its id: no notice shows,
        // or still shows, it under that id.
        let shown_under_its_own_id = state.operator_notice.is_some()
            || state
                .persisted_input
                .as_ref()
                .is_some_and(|input| peer_delivery_shown(input) == Some(shown));
        return if shown_under_its_own_id {
            LedgerReading::Names(own)
        } else {
            LedgerReading::NotShown
        };
    }
    let mut shown_under = ledger.iter().filter_map(|(input_id, state)| {
        let input = state.persisted_input.as_ref()?;
        (peer_delivery_shown(input) == Some(shown)).then_some(input_id)
    });
    match (shown_under.next(), shown_under.next()) {
        (None, _) => LedgerReading::NotHeld,
        (Some(input_id), None) => LedgerReading::Names(input_id.clone()),
        (Some(_), Some(_)) => LedgerReading::Ambiguous,
    }
}

impl MeerkatMachine {
    /// Acknowledge, for the member of `session_id`, the arrival its turn
    /// showed as `shown_id` (the `Delivery ID` line of the arrival's notice,
    /// as the member wrote it).
    ///
    /// Only `session_id` is read. The id is looked up among the inputs the
    /// session's live ledger holds now ([`shown_arrival_among`]); the input
    /// it names is then acknowledged by [`Self::acknowledge_input`], whose
    /// answer is returned.
    ///
    /// An id the ledger does not hold is asked of the machine only when the
    /// session's stored row of that input id carries the typed fact that it
    /// was admitted as an urgent operator notice: such a notice is shown
    /// under its own id, and its stored row still answers for it (already
    /// acknowledged, or closed). The stored row of any other input does not
    /// answer by its id, since no notice showed it under that id; and a peer
    /// arrival that has left answers
    /// [`ShownArrivalAcknowledgement::NoSuchArrival`], since nothing kept
    /// names it by its envelope's id. A machine without a store has no such
    /// row to read.
    ///
    /// Like [`Self::acknowledge_input`], the call never loads, wakes or
    /// attaches a session and never waits for a run.
    ///
    /// # Errors
    /// Those of [`Self::acknowledge_input`], and the stored row's read.
    pub(crate) async fn acknowledge_shown_arrival(
        &self,
        session_id: &SessionId,
        shown_id: &str,
    ) -> Result<ShownArrivalAcknowledgement, RuntimeDriverError> {
        let Ok(shown) = uuid::Uuid::parse_str(shown_id.trim()) else {
            return Ok(ShownArrivalAcknowledgement::NoSuchArrival);
        };
        let driver = {
            let sessions = self.sessions.read().await;
            sessions.get(session_id).map(|entry| entry.driver.clone())
        };
        let registered = driver.is_some();
        let reading = match driver {
            Some(driver) => {
                let driver_guard = driver.lock().await;
                shown_arrival_among(driver_guard.ledger(), shown)
            }
            // No registration in this process: nothing is held live.
            None => LedgerReading::NotHeld,
        };
        let input_id = match reading {
            LedgerReading::Names(input_id) => input_id,
            LedgerReading::Ambiguous => return Ok(ShownArrivalAcknowledgement::Ambiguous),
            LedgerReading::NotShown => return Ok(ShownArrivalAcknowledgement::NoSuchArrival),
            LedgerReading::NotHeld => {
                let own = InputId::from_uuid(shown);
                // The same stored rows `acknowledge_input` answers from: an
                // attached session's own store, or, with no registration
                // here, the session's durable row.
                let stored = if registered {
                    self.durable_input_witness_by_id(session_id, &own).await?
                } else {
                    self.durable_session_input_witness_by_id(session_id, &own)
                        .await?
                };
                let stored_as_a_notice =
                    stored.is_some_and(|row| row.state.operator_notice.is_some());
                if !stored_as_a_notice {
                    return Ok(ShownArrivalAcknowledgement::NoSuchArrival);
                }
                own
            }
        };
        Ok(match self.acknowledge_input(session_id, &input_id).await? {
            Some(answer) => ShownArrivalAcknowledgement::Answered(answer),
            None => ShownArrivalAcknowledgement::NoSuchArrival,
        })
    }
}

/// The acknowledgement authority of the session `bindings` were prepared
/// for, when a [`MeerkatMachine`] prepared them: what a host attaches to
/// that session's acknowledgement tool.
///
/// `None` for bindings no machine prepared (a standalone build's): such a
/// session has no runtime that holds its arrivals, and its tool stays
/// unavailable. The authority is bound to the bindings' own session; no
/// argument names a session.
#[must_use]
pub fn session_arrival_acknowledger(
    bindings: &meerkat_core::SessionRuntimeBindings,
) -> Option<SessionArrivalAcknowledger> {
    let authority = crate::validated_session_runtime_bindings_authority(bindings).ok()?;
    Some(SessionArrivalAcknowledger {
        machine: authority.machine.clone(),
        session_id: authority.session_id.clone(),
    })
}

/// The acknowledgement authority of one session
/// ([`session_arrival_acknowledger`]).
///
/// It holds the session it was made for and a weak reference to that
/// session's runtime owner: it keeps no machine alive, and no call can name
/// another session. It has no public constructor: the only way to one is
/// from runtime bindings a machine prepared for that session.
#[derive(Clone)]
pub struct SessionArrivalAcknowledger {
    machine: std::sync::Weak<MeerkatMachineShared>,
    session_id: SessionId,
}

impl std::fmt::Debug for SessionArrivalAcknowledger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionArrivalAcknowledger")
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

impl SessionArrivalAcknowledger {
    /// The session this authority is bound to.
    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    /// Acknowledge the arrival the bound session's turn showed as
    /// `shown_id`, the `Delivery ID` line of the arrival's notice as the
    /// member wrote it.
    ///
    /// Only the bound session is read. The id is looked up among the inputs
    /// its live ledger holds now: an input id of the session names that
    /// input first; otherwise the arrivals shown under the id are counted,
    /// and one is it. The input named is then acknowledged by
    /// [`MeerkatMachine::acknowledge_input`], whose answer is returned. An
    /// id the ledger does not hold is asked of the machine only when the
    /// session's stored row of that input id says it was admitted as an
    /// urgent operator notice, so that such a notice still answers as its
    /// row does once the row has left the live ledger; a peer arrival that
    /// has left, and every input no notice shows under its own id, answers
    /// [`ShownArrivalAcknowledgement::NoSuchArrival`].
    ///
    /// The call never loads, wakes or attaches a session and never waits
    /// for a run.
    ///
    /// # Errors
    /// [`RuntimeDriverError::Destroyed`] when the session's runtime owner is
    /// gone; otherwise those of [`MeerkatMachine::acknowledge_input`].
    pub async fn acknowledge(
        &self,
        shown_id: &str,
    ) -> Result<ShownArrivalAcknowledgement, RuntimeDriverError> {
        let Some(shared) = self.machine.upgrade() else {
            return Err(RuntimeDriverError::Destroyed);
        };
        MeerkatMachine { shared }
            .acknowledge_shown_arrival(&self.session_id, shown_id)
            .await
    }
}
