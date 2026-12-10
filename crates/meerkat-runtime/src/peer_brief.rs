//! A brief at the receiving session: a peer message its sender marked as its
//! latest word on a topic.
//!
//! The session keys a brief by the sender its transport established and by
//! the brief's typed topic, never by a name or by anything the message's
//! content says. That key is the input's supersession key, so the machine's
//! admission decides whether the brief supersedes the same sender's earlier
//! one: only while that one is unread.
//!
//! The mark comes from the queue claim, which keeps a message's marks only
//! for a sender whose authentication was established. A message of any
//! other sender has no mark here and so no key.

use meerkat_core::comms::PeerMessageMarks;

use crate::identifiers::SupersessionKey;
use crate::input::{Input, InputOrigin, PeerConvention};

#[cfg(test)]
mod plan_rows;

/// The prefix of the supersession key of a brief. No other input is given a
/// key that starts with it.
const BRIEF_KEY_PREFIX: &str = "peer-brief:";

/// Gives `input` the supersession key of a brief when `marks`, the marks of
/// the queue claim it was projected from, hold a brief and `input` is a
/// plain peer message with a peer origin. Every other input is left as it
/// is: a request, a response or an event takes no key from a mark.
///
/// The key names the sender by the peer id the ingress projection wrote as
/// the input's origin, and the topic after it. That id has one fixed form,
/// so the topic, whatever characters it holds, never changes which sender a
/// key names: two senders never share a key.
pub(crate) fn key_a_brief(input: &mut Input, marks: &PeerMessageMarks) {
    let Some(brief) = &marks.brief else {
        return;
    };
    let Input::Peer(peer) = input else {
        return;
    };
    if !matches!(peer.convention, Some(PeerConvention::Message)) {
        return;
    }
    let InputOrigin::Peer { peer_id, .. } = &peer.header.source else {
        return;
    };
    if peer_id.trim().is_empty() {
        return;
    }
    peer.header.supersession_key = Some(SupersessionKey::new(format!(
        "{BRIEF_KEY_PREFIX}{peer_id}:{}",
        brief.topic
    )));
}

/// Whether `existing`, an unread input under `input`'s supersession key, is
/// left out of what admission may supersede for `input`.
///
/// Nothing is left out for an input that is not a peer message. A peer
/// message supersedes only another peer message, and never one admitted
/// under another authority batch: the two then stay side by side, and the
/// later one is not refused for it. An authority fact that cannot be read
/// supersedes nothing.
pub(crate) fn left_in_place(input: &Input, existing: &Input) -> bool {
    let a_peer_message = |candidate: &Input| {
        matches!(
            candidate,
            Input::Peer(peer) if matches!(peer.convention, Some(PeerConvention::Message))
        )
    };
    if !a_peer_message(input) {
        return false;
    }
    if !a_peer_message(existing) {
        return true;
    }
    match (
        crate::input_authority::generated_binding(input),
        crate::input_authority::generated_binding(existing),
    ) {
        (Ok((_, batch)), Ok((_, existing_batch))) => batch != existing_batch,
        _ => true,
    }
}
