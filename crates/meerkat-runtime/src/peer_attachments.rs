//! What a receiving host shows its agent of a peer message's attachments.
//!
//! A peer message's claim holds the delivery marks an authenticated sender
//! put on it. For what the marks say the message attaches, the drain
//! derives one line each from the typed facts and attaches the lines to the
//! message's input as host context, which the runtime shows before the
//! message's own notice. The lines are this host's: nothing in them is the
//! sender's text beyond the bounded name and media type each typed fact
//! holds, and nothing is ever read back from them. The typed facts stay on
//! the input's row ([`crate::input_state::InputState::message_marks`]).
//!
//! A reference to a stored blob is checked against the blob store this host
//! has. The check has two answers and no more: the blob is readable here, or
//! it is not. A blob the store does not hold, a blob the store cannot read
//! and a host with no blob store at all are the second answer, in one line
//! shown to the agent and one log line, so the receiver learns nothing about
//! a store it may not read.
//!
//! The lines are shown for a queued message. A steered message keeps its
//! attachments on its row and is shown no line (see
//! [`attach_notice_lines`]).

use std::sync::Arc;

use meerkat_core::BlobStore;
use meerkat_core::comms::{
    MAX_PEER_ATTACHMENTS, PeerAttachment, PeerAttachmentContent, PeerMessageMarks,
    peer_attachment_notice_lines,
};
use meerkat_core::types::{ContentInput, HandlingMode};

use crate::input::Input;

/// The first line of the host context: it says whose statement the lines
/// under it are.
const HEAD_LINE: &str = "Attachments of the peer message that follows, stated by this host:";

/// Attach to the peer message `input` the lines this host shows for what
/// `marks` say the message attaches, as one more entry of the input's host
/// context. An input that is not a peer input, and marks without
/// attachments, are left as they are.
///
/// A steered message is left as it is too: the runtime refuses host context
/// on a steered peer input, because a steer is realized as live context with
/// no place before it for host context to stand in. Its attachments stay on
/// its row as typed facts and no line is shown for them; a sender of this
/// release does not send them on a steered message.
pub(crate) async fn attach_notice_lines(
    blob_store: Option<&Arc<dyn BlobStore>>,
    input: &mut Input,
    marks: &PeerMessageMarks,
) {
    let Input::Peer(peer) = input else {
        return;
    };
    let Some(attachments) = marks.attachments.as_deref().filter(|list| !list.is_empty()) else {
        return;
    };
    if peer.handling_mode == Some(HandlingMode::Steer) {
        tracing::debug!(
            "comms_drain: a steered peer message names attachments; they are kept on its row and not shown as lines"
        );
        return;
    }
    // The store is asked once for each attachment that is shown, in order,
    // before the lines are written.
    let mut readable = Vec::with_capacity(attachments.len().min(MAX_PEER_ATTACHMENTS));
    for (index, attachment) in attachments.iter().take(MAX_PEER_ATTACHMENTS).enumerate() {
        let is_readable = readable_here(blob_store, attachment).await;
        if !is_readable {
            // One line for every reason, with no blob id and no cause.
            tracing::debug!(
                attachment = index,
                "comms_drain: the blob of a peer attachment is not readable here"
            );
        }
        readable.push(is_readable);
    }
    let mut answers = readable.into_iter();
    let lines = peer_attachment_notice_lines(attachments, |_| answers.next().unwrap_or(false));
    let mut text = String::from(HEAD_LINE);
    for line in lines {
        text.push('\n');
        text.push_str(&line);
    }
    peer.injected_context.push(ContentInput::Text(text));
}

/// Whether `attachment` needs no blob of this host or names one its blob
/// store can read. Every failure of the read, and a host without a blob
/// store, is `false`.
async fn readable_here(
    blob_store: Option<&Arc<dyn BlobStore>>,
    attachment: &PeerAttachment,
) -> bool {
    let PeerAttachmentContent::Blob { blob_id } = &attachment.content else {
        return true;
    };
    match blob_store {
        Some(store) => matches!(store.exists(blob_id).await, Ok(true)),
        None => false,
    }
}
