//! A blob id is a content hash, not an access grant. Download only through
//! a typed reference in a frame currently visible to this caller. A send
//! can attach only an image this token uploaded to this mob. No additional
//! store or durable secrets are needed for upload receipts.
use std::sync::LazyLock;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{hmac, rand::SystemRandom};
use rmcp::{ErrorData, model::JsonObject};
use serde_json::{Value, json};

use super::{ConsoleTools, DoorCaller};
use crate::console_aggregator::ConsoleCursor;

static RECEIPTS: LazyLock<Option<hmac::Key>> =
    LazyLock::new(|| hmac::Key::generate(hmac::HMAC_SHA256, &SystemRandom::new()).ok());

pub(super) fn content_schema() -> Value {
    json!({
        "description":"Message text, or text blocks and the exact content_block values from meta_upload_image.",
        "oneOf":[{"type":"string"},{"type":"array","minItems":1,"items":{"oneOf":[
            {"type":"object","properties":{"type":{"const":"text"},"text":{"type":"string"}},
                "additionalProperties":false,"required":["type","text"]},
            {"type":"object","properties":{
                "type":{"const":"image"},"media_type":{"type":"string"},"source":{"const":"blob"},
                "blob_id":{"type":"string"},"upload_receipt":{"type":"string"}
            },"additionalProperties":false,"required":["type","media_type","source","blob_id","upload_receipt"]}
        ]}}]
    })
}

pub(super) struct Upload {
    token_id: String,
    mob: Option<String>,
}

impl Upload {
    pub(super) fn of(caller: &DoorCaller, args: &JsonObject) -> Result<Self, ErrorData> {
        let id = caller
            .auth_context
            .verification
            .as_ref()
            .and_then(crate::runtime::ConsoleCallerVerification::mcp_token_id)
            .ok_or_else(Self::invalid)?;
        Ok(Self {
            token_id: id.to_owned(),
            mob: args
                .get("mob_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }

    fn key() -> Result<&'static hmac::Key, ErrorData> {
        RECEIPTS
            .as_ref()
            .ok_or_else(|| ErrorData::internal_error("Upload signing is unavailable.", None))
    }

    fn invalid() -> ErrorData {
        ErrorData::invalid_params(
            "Use meta_upload_image on this team and copy its content_block unchanged. Re-upload after a restart or token change.",
            None,
        )
    }

    fn payload(&self, image: &Value) -> Result<Vec<u8>, ErrorData> {
        let id = image["blob_id"].as_str().ok_or_else(Self::invalid)?;
        let mime = image["media_type"].as_str().ok_or_else(Self::invalid)?;
        serde_json::to_vec(&(&self.token_id, &self.mob, id, mime)).map_err(|_| Self::invalid())
    }

    pub(super) fn sign(&self, image: &mut Value) -> Result<(), ErrorData> {
        let tag = hmac::sign(Self::key()?, &self.payload(image)?);
        image["content_block"] = json!({
            "type":"image","source":"blob","media_type":image["media_type"],"blob_id":image["blob_id"],
            "upload_receipt":URL_SAFE_NO_PAD.encode(tag.as_ref())
        });
        Ok(())
    }

    pub(super) fn verify(&self, args: &mut JsonObject) -> Result<(), ErrorData> {
        let Some(blocks) = args.get_mut("content").and_then(Value::as_array_mut) else {
            return Ok(());
        };
        for block in blocks {
            if block["type"] == "text" {
                continue;
            }
            if block["type"] != "image" || block["source"] != "blob" {
                return Err(Self::invalid());
            }
            let receipt = block
                .as_object_mut()
                .and_then(|b| b.remove("upload_receipt"))
                .ok_or_else(Self::invalid)?;
            let bytes = URL_SAFE_NO_PAD
                .decode(receipt.as_str().ok_or_else(Self::invalid)?)
                .map_err(|_| Self::invalid())?;
            hmac::verify(Self::key()?, &self.payload(block)?, &bytes)
                .map_err(|_| Self::invalid())?;
        }
        Ok(())
    }
}

fn references(frame: &Value, id: &str) -> bool {
    let payload = &frame["payload"];
    match frame["kind"].as_str() {
        Some("user_input") => payload["content"].as_array().is_some_and(|blocks| {
            blocks.iter().any(|block| {
                block["type"] == "image" && block["source"] == "blob" && block["blob_id"] == id
            })
        }),
        Some("assistant_image") => {
            let image = payload.get("image").unwrap_or(payload);
            image["blob_id"] == id || image["blob_ref"]["blob_id"] == id
        }
        _ => false,
    }
}

impl ConsoleTools {
    pub(super) async fn visible_image(
        &self,
        caller: DoorCaller,
        params: &mut JsonObject,
    ) -> Result<usize, ErrorData> {
        let hidden = || {
            ErrorData::invalid_params(
                "Image unavailable. Use the identity, frame cursor and image blob_id from a currently visible timeline.",
                None,
            )
        };
        let cursor = params
            .remove("frame_cursor")
            .and_then(|value| value.as_str().map(str::to_owned))
            .map(ConsoleCursor::from)
            .ok_or_else(hidden)?;
        let seq = cursor
            .seq()
            .and_then(|seq| seq.checked_sub(1))
            .ok_or_else(hidden)?;
        let offset = params
            .remove("offset")
            .map_or(Some(0), |n| {
                n.as_u64().and_then(|x| usize::try_from(x).ok())
            })
            .filter(|n| n % 4 == 0)
            .ok_or_else(|| {
                ErrorData::invalid_params("Use next_offset from the preceding image chunk.", None)
            })?;
        let identity = params.remove("identity").ok_or_else(hidden)?;
        let id = params
            .get("blob_id")
            .and_then(Value::as_str)
            .ok_or_else(hidden)?;
        let mut query = json!({"identity":identity, "mode":"since", "after":ConsoleCursor::from_seq(seq),"limit":1});
        if let Some(mob) = params.get("mob_id") {
            query["mob_id"] = mob.clone();
        }
        let visible = self
            .dispatch(caller, "meta/console/query_timeline", query, json!(1))
            .await;
        let frame = &visible["result"]["frames"][0];
        if frame["cursor"] != cursor.as_str()
            || frame["identity"] != identity
            || !references(frame, id)
        {
            return Err(hidden());
        }
        Ok(offset)
    }
}

/// Keep even a large attachment out of a client's context until requested.
/// Offsets count ASCII characters and preserve whole base64 groups.
pub(super) fn chunk(result: &mut Value, offset: usize) -> Result<(), ErrorData> {
    let data = result["data"].take();
    let data = data
        .as_str()
        .ok_or_else(|| ErrorData::internal_error("Image data missing.", None))?;
    let end = offset.saturating_add(16_384).min(data.len());
    let bytes = data
        .get(offset..end)
        .filter(|b| !b.is_empty())
        .ok_or_else(|| ErrorData::invalid_params("Offset outside image data.", None))?;
    result["data"] = json!(bytes);
    result["next_offset"] = json!((end < data.len()).then_some(end));
    Ok(())
}
