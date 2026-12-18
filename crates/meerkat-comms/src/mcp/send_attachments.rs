//! What a message attaches, as the agent's own send tools read it.
//!
//! `send_message` and `reply_to_peer` take an optional `attachments`
//! argument. Required file pins travel in their own mark without metadata,
//! and are checked on the resolved route immediately before dispatch.
//! Legacy entries name blobs of the sending agent's own blob store.
//! The host reads the blob's media type and its size from that store, never
//! from the call, and the entry travels in the message's delivery marks as a
//! typed reference ([`PeerAttachment::blob`]): a few bytes whatever the
//! blob's size.
//!
//! An entry may ask to be carried in the message (`inline`, an image only).
//! It is then the inline image block a message carries today. When the
//! blob's own size is over the most one message to that peer carries, the
//! block is left out, the message is still sent, and the entry travels as
//! the typed fact that it was too large ([`PeerAttachment::too_large`]).
//! Each such entry is judged alone by its own size. A message that is too
//! large for any other reason is refused whole by the send itself, and
//! nothing is cut from it.
//!
//! A blob the store does not hold, a blob the store cannot read and a
//! sender with no blob store answer in the same words.

use meerkat_core::BlobId;
use meerkat_core::artifact::FileRevision;
use meerkat_core::comms::{
    MAX_PEER_ATTACHMENTS, PeerAttachment, PeerAttachmentContent, PeerAttachmentsRefusal, PeerId,
    PeerMessageMarks, check_peer_attachments,
};
use meerkat_core::types::HandlingMode;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::tools::{CommsToolCallError, CommsToolContentBlock, CommsToolImageReferenceSource};
use crate::Router;

/// The key of a send tool's result that lists what was left out of the
/// message as too large.
const LEFT_OUT_KEY: &str = "attachments_left_out";

/// One entry of the `attachments` argument of a send tool.
///
/// It states no media type and no size: both are the store's. The schema is
/// written in place so the argument's own schema names no other definition.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(inline)]
pub(super) struct BlobInput {
    /// Blob id of the file in your own blob store, for example the
    /// "sha256:..." id of a generated image. Its media type and its size are
    /// read from the store.
    #[schemars(with = "String")]
    blob_id: BlobId,
    /// Optional name the receiver is shown for the file. For display only.
    #[serde(default)]
    name: Option<String>,
    /// Optional, for an image only. true carries the image in the message
    /// itself; an image larger than one message to that peer carries is left
    /// out, the message is still sent, and the receiver is told its size and
    /// the limit. Leave it out to send a reference to the stored file.
    #[serde(default)]
    inline: bool,
}

/// Required file pins can never be inline or carry user-stated metadata.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(inline)]
pub(super) struct FileInput {
    #[schemars(schema_with = "file_schema")]
    file: FileRevision,
}

fn file_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let mut generator = schemars::generate::SchemaSettings::default()
        .with(|settings| settings.inline_subschemas = true)
        .into_generator();
    FileRevision::json_schema(&mut generator)
}

#[derive(Debug, Clone, JsonSchema)]
#[serde(untagged)]
#[schemars(inline)]
pub(super) enum SendAttachmentInput {
    Blob(BlobInput),
    File(FileInput),
}

impl<'de> Deserialize<'de> for SendAttachmentInput {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Dispatch by the typed field to keep the blob reader's detailed
        // diagnostics and reject entries specifying both kinds.
        let value = Value::deserialize(deserializer)?;
        if value.get("file").is_some() {
            serde_json::from_value(value).map(Self::File)
        } else {
            serde_json::from_value(value).map(Self::Blob)
        }
        .map_err(serde::de::Error::custom)
    }
}

/// What the sender's store holds for one entry.
struct StoredEntry {
    entry: BlobInput,
    media_type: String,
    size_bytes: u64,
}

fn refused(reason: String) -> CommsToolCallError {
    CommsToolCallError::InvalidArguments(reason)
}

/// The size in bytes of what the base64 text `data` encodes: a blob store
/// holds a blob's bytes as that text.
fn decoded_len(data: &str) -> u64 {
    let text = data.trim_end_matches('=');
    let len = u64::try_from(text.len()).unwrap_or(u64::MAX);
    (len / 4).saturating_mul(3)
        + match len % 4 {
            2 => 1,
            3 => 2,
            _ => 0,
        }
}

/// Whether `media_type` is a kind a message carries inline from a blob.
fn carried_inline(media_type: &str) -> bool {
    media_type
        .trim()
        .get(..6)
        .is_some_and(|head| head.eq_ignore_ascii_case("image/"))
}

/// What a message with `handling_mode` to `peer` attaches, read from the
/// store of the runtime that sends through `router`, before anything is
/// sent.
///
/// Returns `marks` with the attachments the message names: a reference for
/// each entry that is not inline, and the too-large fact for each inline
/// entry whose own size is over the most one message to `peer` carries. An
/// inline entry within that is appended to `blocks` as the blob-backed image
/// block a message carries today, and is not named.
///
/// # Errors
/// The call is refused, with nothing sent, when the message is steered,
/// when it names more attachments than a message may, when a blob is not
/// readable in the sender's store (one wording for every reason, asked
/// before any size is looked at), when an entry that is not an image asks to
/// be inline, and when a name or a stored media type is longer than an
/// attachment may state.
pub(super) async fn attach(
    router: &Router,
    peer: &PeerId,
    handling_mode: HandlingMode,
    marks: PeerMessageMarks,
    attachments: Option<Vec<SendAttachmentInput>>,
    blocks: &mut Option<Vec<CommsToolContentBlock>>,
) -> Result<PeerMessageMarks, CommsToolCallError> {
    let entries = attachments.unwrap_or_default();
    if entries.is_empty() {
        return Ok(marks);
    }
    if handling_mode == HandlingMode::Steer {
        // A receiving host shows a message's attachments beside the message
        // at a turn boundary; a steered message has none to show them at.
        return Err(refused(
            "invalid attachments: attachments travel with a queued message; send it with handling_mode \"queue\"; nothing was sent"
                .to_string(),
        ));
    }
    if entries.len() > MAX_PEER_ATTACHMENTS {
        let refusal = PeerAttachmentsRefusal::TooMany {
            count: entries.len(),
        };
        return Err(refused(format!(
            "invalid attachments: {refusal}; nothing was sent"
        )));
    }

    // Every entry is read before any is judged: a blob that is not readable
    // refuses the call whatever the entry asks and whatever its size.
    let store = router.attachment_blob_store();
    let mut stored = Vec::with_capacity(entries.len());
    let mut files = Vec::new();
    for (index, entry) in entries.into_iter().enumerate() {
        let entry = match entry {
            SendAttachmentInput::File(pin) => {
                files.push(pin.file);
                continue;
            }
            SendAttachmentInput::Blob(blob) => blob,
        };
        let payload = match &store {
            Some(store) => store.get(&entry.blob_id).await.ok(),
            None => None,
        };
        let Some(payload) = payload else {
            return Err(refused(format!(
                "attachment_not_readable: attachment {index} is not readable here; nothing was sent"
            )));
        };
        stored.push(StoredEntry {
            entry,
            size_bytes: decoded_len(&payload.data),
            media_type: payload.media_type,
        });
    }
    // What an attachment states is held to its bounds for every entry, at
    // the entry's place in the call's list and whatever the route: an image
    // that will travel in the message is held to them as a reference is.
    let stated: Vec<PeerAttachment> = stored
        .iter()
        .map(|stored| {
            PeerAttachment::blob(
                stored.entry.name.clone(),
                stored.media_type.clone(),
                stored.size_bytes,
                stored.entry.blob_id.clone(),
            )
        })
        .collect();
    check_peer_attachments(&stated)
        .map_err(|refusal| refused(format!("invalid attachments: {refusal}; nothing was sent")))?;
    if let Some(index) = stored
        .iter()
        .position(|stored| stored.entry.inline && !carried_inline(&stored.media_type))
    {
        return Err(refused(format!(
            "invalid attachments: attachment {index} cannot be carried in the message: only an image is; nothing was sent"
        )));
    }

    let bound = router.one_message_bound(peer);
    let mut named = Vec::new();
    for StoredEntry {
        entry,
        media_type,
        size_bytes,
    } in stored
    {
        if !entry.inline {
            named.push(PeerAttachment::blob(
                entry.name,
                media_type,
                size_bytes,
                entry.blob_id,
            ));
        } else if let Some(limit_bytes) = bound.filter(|limit_bytes| size_bytes > *limit_bytes) {
            named.push(PeerAttachment::too_large(
                entry.name,
                media_type,
                size_bytes,
                limit_bytes,
            ));
        } else {
            blocks
                .get_or_insert_with(Vec::new)
                .push(CommsToolContentBlock::ImageRef {
                    source: CommsToolImageReferenceSource::Blob,
                    index: None,
                    blob_id: Some(entry.blob_id),
                    media_type: Some(media_type),
                });
        }
    }
    let marks = if files.is_empty() {
        marks
    } else {
        marks.with_files(files)
    };
    if named.is_empty() {
        return Ok(marks);
    }
    Ok(marks.with_attachments(named))
}

/// What `marks` say was left out of their message as too large, as the
/// sender's own tool result lists it: for each such attachment its name, its
/// media type, its size and the limit. `None` when nothing was left out.
pub(super) fn left_out(marks: &PeerMessageMarks) -> Option<Value> {
    let left_out: Vec<Value> = marks
        .attachments
        .iter()
        .flatten()
        .filter_map(|attachment| match &attachment.content {
            PeerAttachmentContent::TooLarge { limit_bytes } => Some(json!({
                "name": attachment.name,
                "media_type": attachment.media_type,
                "size_bytes": attachment.size_bytes,
                "limit_bytes": limit_bytes,
            })),
            _ => None,
        })
        .collect();
    (!left_out.is_empty()).then_some(Value::Array(left_out))
}

/// `sent`, the result of a send that was made, with what was left out of
/// the message beside it.
pub(super) fn with_left_out(mut sent: Value, left_out: Option<Value>) -> Value {
    if let (Some(left_out), Value::Object(result)) = (left_out, &mut sent) {
        result.insert(LEFT_OUT_KEY.to_string(), left_out);
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The size is the size of the bytes, whatever padding the text has.
    #[test]
    fn the_size_of_a_blob_is_the_size_of_the_bytes_its_text_encodes() {
        for (data, bytes) in [
            ("", 0),
            ("QQ==", 1),
            ("QUI=", 2),
            ("QUJD", 3),
            ("QUJDRA==", 4),
            ("QUJDRA", 4),
            ("iVBORw0KGgo=", 8),
        ] {
            assert_eq!(decoded_len(data), bytes, "{data}");
        }
    }

    /// Only an image is a kind a message carries inline from a blob.
    #[test]
    fn only_an_image_is_carried_inline() {
        assert!(carried_inline("image/png"));
        assert!(carried_inline(" IMAGE/JPEG"));
        assert!(!carried_inline("video/mp4"));
        assert!(!carried_inline("application/pdf"));
        assert!(!carried_inline("image"));
    }
}
