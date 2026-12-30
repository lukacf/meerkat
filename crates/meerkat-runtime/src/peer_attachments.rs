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
//! has. The check has two answers and no more: the store holds a blob of
//! that id, or it is not readable here. A blob the store does not hold, a
//! store that cannot answer and a host with no blob store at all are the
//! second answer, in one line shown to the agent and one log line, so the
//! receiver learns nothing about a store it may not read. The host asks for
//! the blob within a size of nothing and never for the blob whole; what the
//! store reads to answer is the store's (see `readable_here`). The answer
//! is about the id: the host does not vouch for what the blob holds.
//!
//! The lines are shown for a queued message. A steered message keeps its
//! attachments on its row and is shown no line (see
//! [`attach_notice_lines`]).

use std::sync::Arc;

use meerkat_core::comms::{
    MAX_PEER_ATTACHMENTS, PeerAttachment, PeerAttachmentContent, PeerFileAccess, PeerFileMetadata,
    PeerFileRefusal, PeerId, PeerMessageMarks, check_peer_files, peer_attachment_notice_lines,
    resolve_peer_file,
};
use meerkat_core::types::{ContentInput, HandlingMode};
use meerkat_core::{BlobStore, BlobStoreError};

use crate::input::Input;
use meerkat_core::artifact::FileRevision;

/// The machine may already have running sessions when Meta binds its
/// launch mob. This holds only the host interface, never grants or metadata.
#[derive(Default)]
pub(crate) struct PeerFileHost(std::sync::RwLock<Option<std::sync::Weak<dyn PeerFileAccess>>>);

impl PeerFileHost {
    pub(crate) fn install(&self, host: std::sync::Weak<dyn PeerFileAccess>) {
        *self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(host);
    }
}

#[async_trait::async_trait]
impl PeerFileAccess for PeerFileHost {
    async fn stat(
        &self,
        peer: &PeerId,
        file: &FileRevision,
    ) -> Result<PeerFileMetadata, PeerFileRefusal> {
        let host = self
            .0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .ok_or(PeerFileRefusal::Unsupported)?;
        host.stat(peer, file).await
    }
}

/// Project metadata once on admission. A refused projection keeps the
/// message text and reports the unavailable attachment without naming it.
/// The delivery mark carries only the pin, never a right to read a file.
pub(crate) async fn attach_file_notices(
    host: &dyn PeerFileAccess,
    parties: Option<(PeerId, PeerId)>,
    input: &mut Input,
    marks: &PeerMessageMarks,
) {
    let (Input::Peer(peer), Some(files)) = (input, &marks.files) else {
        return;
    };
    if peer.handling_mode == Some(HandlingMode::Steer) {
        return;
    }
    let unavailable = "[required peer file unavailable]";
    let mut lines = Vec::new();
    if let Some((sender, recipient)) = parties
        && check_peer_files(files, marks.attachments.as_ref().map_or(0, Vec::len)).is_ok()
    {
        for file in files {
            match resolve_peer_file(host, &sender, &recipient, file).await {
                Ok(metadata) => {
                    // JSON escaping keeps all file labels data and preserves
                    // the exact unmodified revision for subsequent tool calls.
                    let projection = serde_json::json!({"file": file, "metadata": metadata});
                    lines.push(format!("Peer file (untrusted labels): {projection}"));
                }
                Err(_) => lines.push(unavailable.to_string()),
            }
        }
    } else {
        lines.push(unavailable.to_string());
    }
    peer.injected_context
        .push(ContentInput::Text(lines.join("\n")));
}

/// The first line of the host context: it says whose statement the lines
/// under it are, and that a name in them is the sender's word. The facts
/// are this host's reading of the message's marks; a name is what the
/// sender called the attachment.
const HEAD_LINE: &str = "Attachments of the peer message that follows, stated by this host (a name in quotes is the sender's own word):";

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
/// store holds. Every failure of the store's answer, and a host without a
/// blob store, is `false`.
///
/// The store is asked for the blob within a size of nothing, never for the
/// blob whole. A store that holds a blob larger than nothing answers that
/// it is larger, and a blob of no bytes is handed back. What the store
/// reads to give that answer is its own: the memory store reads nothing;
/// the disk store answers for a file over 64 KiB from the file's size and
/// reads a file of 64 KiB or less; a store without a bounded read of its
/// own reads the blob to answer. The answer says that the store holds a
/// blob of that id, not that its content is sound: the disk store names a
/// file over 64 KiB that is not a stored blob.
async fn readable_here(
    blob_store: Option<&Arc<dyn BlobStore>>,
    attachment: &PeerAttachment,
) -> bool {
    let PeerAttachmentContent::Blob { blob_id } = &attachment.content else {
        return true;
    };
    match blob_store {
        Some(store) => matches!(
            store.get_with_encoded_limit(blob_id, 0).await,
            Ok(_) | Err(BlobStoreError::ReadLimitExceeded { .. })
        ),
        None => false,
    }
}
