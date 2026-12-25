//! Short-lived transport correlation for Console. Preparing an offer,
//! receiving a signed callback or locating a session cannot admit a channel.
//! The live machine still owns activation.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use hmac::{Hmac, Mac};
use meerkat::experimental_gpt_live::{
    PublicGptLivePreparedConnection, parse_connected_webhook, valid_automatic_session_id,
};
use rand_core::{OsRng, RngCore};
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::sync::oneshot;

use super::{ConsoleVoiceController, VoiceError};

const MAX_PREPARATIONS: usize = 32;
const LOCAL_LIFETIME: u64 = 120;
const CALLBACK_WAIT: u64 = 8;
const SIGNATURE_WINDOW: u64 = 300;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn nonce() -> Result<String, VoiceError> {
    let mut bytes = [0_u8; 24];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| VoiceError::HostFailed)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

type Signature = Hmac<Sha256>;

/// One immutable correlation policy per host. An automatic host has no
/// signing key. A signed host never accepts a locator from the browser.
enum Startup {
    SignedWebhook(Box<Signature>),
    Automatic,
}

/// A preparation id is meaningful only with the original audience and offer.
pub(crate) struct InstantBook {
    startup: Startup,
    slots: Mutex<HashMap<String, Slot>>,
}

struct Slot {
    key: Vec<String>,
    reference: String,
    expires_at: u64,
    state: State,
}

enum State {
    Preparing,
    Prepared {
        ticket: PublicGptLivePreparedConnection,
        session: Option<String>,
    },
    Claimed(Option<oneshot::Sender<String>>),
}

/// Dropping a cancelled provider request or a waiting claim destroys its slot.
pub(crate) struct Reservation {
    book: Arc<InstantBook>,
    id: String,
    reference: String,
    armed: bool,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.armed {
            self.book
                .slots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&self.id);
        }
    }
}

impl Reservation {
    pub(crate) fn reference(&self) -> &str {
        &self.reference
    }

    pub(crate) fn commit(
        mut self,
        ticket: PublicGptLivePreparedConnection,
    ) -> Result<Value, VoiceError> {
        let mut slots = self.book.slots.lock().map_err(|_| VoiceError::HostFailed)?;
        let slot = slots.get_mut(&self.id).ok_or(VoiceError::Closed)?;
        slot.expires_at = slot.expires_at.min(ticket.expires_at());
        if slot.expires_at <= now() {
            return Err(VoiceError::Closed);
        }
        let mut answer = json!({
            "preparation_id": self.id,
            "answer_sdp": ticket.answer_sdp(),
            "expires_at": slot.expires_at,
        });
        if self.book.is_automatic() {
            answer["startup"] = json!("automatic");
        }
        slot.state = State::Prepared {
            ticket,
            session: None,
        };
        self.armed = false;
        Ok(answer)
    }
}

impl InstantBook {
    pub(crate) fn automatic() -> Arc<Self> {
        Arc::new(Self {
            startup: Startup::Automatic,
            slots: Mutex::new(HashMap::new()),
        })
    }

    pub(crate) fn is_automatic(&self) -> bool {
        matches!(self.startup, Startup::Automatic)
    }

    pub(crate) fn configured() -> Result<Arc<Self>, String> {
        let secret = std::env::var("MEERKAT_LIVE_WEBHOOK_SECRET")
            .map_err(|_| "Instant Connect requires MEERKAT_LIVE_WEBHOOK_SECRET".to_owned())?;
        let key = secret
            .strip_prefix("whsec_")
            .and_then(|key| STANDARD.decode(key).ok())
            .filter(|key| !key.is_empty())
            .ok_or_else(|| "Invalid Instant Connect signing secret".to_owned())?;
        Self::new(&key)
    }

    fn new(key: &[u8]) -> Result<Arc<Self>, String> {
        Ok(Arc::new(Self {
            startup: Startup::SignedWebhook(Box::new(
                Signature::new_from_slice(key).map_err(|_| "Invalid signing secret".to_owned())?,
            )),
            slots: Mutex::new(HashMap::new()),
        }))
    }

    #[cfg(test)]
    pub(crate) fn for_test() -> Result<Arc<Self>, String> {
        Self::new(b"test only")
    }

    pub(crate) fn reserve(self: &Arc<Self>, key: Vec<String>) -> Result<Reservation, VoiceError> {
        let id = nonce()?;
        let reference = nonce()?;
        let mut slots = self.slots.lock().map_err(|_| VoiceError::HostFailed)?;
        let current = now();
        slots.retain(|_, slot| slot.expires_at > current);
        if slots.len() >= MAX_PREPARATIONS {
            return Err(VoiceError::RequestCapacity);
        }
        slots.insert(
            id.clone(),
            Slot {
                key,
                reference: reference.clone(),
                expires_at: current + LOCAL_LIFETIME,
                state: State::Preparing,
            },
        );
        Ok(Reservation {
            book: Arc::clone(self),
            id,
            reference,
            armed: true,
        })
    }

    /// No lock is held across the callback wait. Cancellation cannot put a
    /// consumed offer back into circulation.
    pub(crate) async fn claim(
        self: &Arc<Self>,
        id: &str,
        key: &[String],
        offer_sdp: &str,
        browser_locator: Option<String>,
    ) -> Result<(PublicGptLivePreparedConnection, String), VoiceError> {
        match (&self.startup, browser_locator.as_deref()) {
            (Startup::SignedWebhook(_), None) => {}
            (Startup::Automatic, Some(id)) if valid_automatic_session_id(id) => {}
            _ => return Err(VoiceError::InvalidRequest),
        }
        let (ticket, expiry, result, _guard) = {
            let mut slots = self.slots.lock().map_err(|_| VoiceError::HostFailed)?;
            let slot = slots.get_mut(id).ok_or(VoiceError::RequestConflict)?;
            if slot.key != key
                || slot.expires_at <= now()
                || !matches!(&slot.state, State::Prepared {ticket, ..} if ticket.matches_offer(offer_sdp))
            {
                return Err(VoiceError::RequestConflict);
            }
            // Consume even on later verification failure. This untrusted id
            // locates a sideband only. The provider must match the ticket's
            // unique marker before releasing any private context.
            if let Some(locator) = browser_locator {
                let Some(Slot {
                    state: State::Prepared { ticket, .. },
                    ..
                }) = slots.remove(id)
                else {
                    return Err(VoiceError::RequestConflict);
                };
                return Ok((ticket, locator));
            }
            let (tx, rx) = oneshot::channel();
            let State::Prepared { ticket, session } =
                std::mem::replace(&mut slot.state, State::Claimed(Some(tx)))
            else {
                return Err(VoiceError::RequestConflict);
            };
            let guard = Reservation {
                book: Arc::clone(self),
                id: id.to_owned(),
                reference: slot.reference.clone(),
                armed: true,
            };
            if let Some(session) = session {
                drop(slots);
                return Ok((ticket, session));
            }
            (ticket, slot.expires_at, rx, guard)
        };
        let wait = Duration::from_secs(CALLBACK_WAIT.min(expiry.saturating_sub(now())));
        let session = tokio::time::timeout(wait, result)
            .await
            .map_err(|_| VoiceError::HostFailed)?
            .map_err(|_| VoiceError::Closed)?;
        if expiry <= now() {
            return Err(VoiceError::Closed);
        }
        Ok((ticket, session))
    }

    /// One callback per random app reference. Retries and unrelated signed
    /// events are acknowledged without allocating anything or restarting work.
    pub(crate) fn connected(&self, reference: &str, session_id: String) {
        if self.is_automatic() {
            return;
        }
        let Ok(mut slots) = self.slots.lock() else {
            return;
        };
        let Some(slot) = slots.values_mut().find(|slot| slot.reference == reference) else {
            return;
        };
        if slot.expires_at <= now() {
            return;
        }
        match &mut slot.state {
            State::Prepared { session, .. } if session.is_none() => *session = Some(session_id),
            State::Claimed(tx) => {
                if let Some(tx) = tx.take() {
                    let _ = tx.send(session_id);
                }
            }
            State::Preparing | State::Prepared { .. } => {}
        }
    }

    // Standard Webhooks signs the exact bytes. Verify before JSON decoding.
    fn valid(&self, headers: &HeaderMap, body: &[u8], current: u64) -> bool {
        let header = |name: &'static str| {
            let mut values = headers.get_all(name).iter();
            let value = values.next()?.to_str().ok()?;
            (!value.is_empty() && values.next().is_none()).then_some(value)
        };
        let (Some(id), Some(timestamp), Some(signatures)) = (
            header("webhook-id"),
            header("webhook-timestamp"),
            header("webhook-signature"),
        ) else {
            return false;
        };
        if !timestamp
            .parse::<u64>()
            .is_ok_and(|ts| ts.abs_diff(current) <= SIGNATURE_WINDOW)
        {
            return false;
        }
        let Startup::SignedWebhook(signing) = &self.startup else {
            return false;
        };
        let mut mac = signing.as_ref().clone();
        mac.update(id.as_bytes());
        mac.update(b".");
        mac.update(timestamp.as_bytes());
        mac.update(b".");
        mac.update(body);
        signatures
            .split_ascii_whitespace()
            .filter_map(|entry| entry.strip_prefix("v1,"))
            .filter_map(|value| STANDARD.decode(value).ok())
            .any(|value| mac.clone().verify_slice(&value).is_ok())
    }
}

pub(crate) async fn webhook(
    controller: Option<axum::Extension<ConsoleVoiceController>>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let Some(book) = controller.as_ref().and_then(|voice| voice.instant_book()) else {
        return StatusCode::NOT_FOUND;
    };
    if book.is_automatic() {
        return StatusCode::NOT_FOUND;
    }
    if !book.valid(&headers, &body, now()) {
        return StatusCode::UNAUTHORIZED;
    }
    match parse_connected_webhook(&body) {
        Ok(Some((reference, session))) => book.connected(&reference, session),
        Ok(None) => {}
        Err(_) => return StatusCode::BAD_REQUEST,
    }
    StatusCode::NO_CONTENT
}

#[cfg(test)]
#[cfg(any(
    not(feature = "unit-split"),
    feature = "unit-part-1",
    feature = "unit-voice"
))]
mod tests {
    use super::*;

    #[test]
    fn instant_connect_signature_covers_original_bytes_and_timestamp()
    -> Result<(), Box<dyn std::error::Error>> {
        let book = InstantBook::for_test()?;
        let body = b"{ \"event\": true }";
        let mut mac = Signature::new_from_slice(b"test only").map_err(|_| "fixture key")?;
        mac.update(b"event.1000.");
        mac.update(body);
        let signed = format!(
            "v2,other v1,{}",
            STANDARD.encode(mac.finalize().into_bytes())
        );
        let mut headers = HeaderMap::new();
        headers.insert("webhook-id", "event".parse()?);
        headers.insert("webhook-timestamp", "1000".parse()?);
        headers.insert("webhook-signature", signed.parse()?);
        assert!(book.valid(&headers, body, 1000));
        assert!(!InstantBook::automatic().valid(&headers, body, 1000));
        assert!(!book.valid(&headers, b"{}", 1000));
        assert!(!book.valid(&headers, body, 1301));
        assert!(!book.valid(&headers, body, 699));
        headers.append("webhook-id", "event".parse()?);
        assert!(!book.valid(&headers, body, 1000));
        Ok(())
    }

    #[test]
    fn instant_connect_reservations_are_bounded_and_dropped_on_cancel() -> Result<(), String> {
        let book = InstantBook::for_test()?;
        let mut reservations: Vec<_> = (0..MAX_PREPARATIONS)
            .map(|_| book.reserve(vec![]))
            .collect::<Result<_, _>>()
            .map_err(|err| format!("reserving available slot: {err:?}"))?;
        assert!(matches!(
            book.reserve(vec![]),
            Err(VoiceError::RequestCapacity)
        ));
        let removed = reservations.pop().ok_or("no reservation to cancel")?;
        let id = removed.id.clone();
        assert_ne!(removed.reference(), id);
        drop(removed);
        let _next = book
            .reserve(vec![])
            .map_err(|err| format!("reclaiming slot: {err:?}"))?;
        assert!(
            !book
                .slots
                .lock()
                .map_err(|_| "poisoned slots")?
                .contains_key(&id)
        );
        Ok(())
    }
}
