//! Read-only projection of completed public reads from the current session.
//! A workflow step and a transcript receipt have no reliable retained join.
use super::{Host, Result, STALE, operator::Review};
use crate::ContentDigest;
use meerkat_connect::provisioning::http::PublicResultLimit;
use meerkat_core::types::{ContentBlock, Message};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};

const WINDOW: usize = 32;
const COUNT: usize = 8;
const UNAVAILABLE: &str = "Recent public reads are unavailable. Refresh the member and try again.";

#[derive(Serialize)]
pub(super) struct Tool<'a> {
    identity: &'a str,
    tool: &'a str,
    result_kib: PublicResultLimit,
}

pub(super) fn tools(review: &Review) -> impl Iterator<Item = Tool<'_>> {
    let optional = review
        .available
        .iter()
        .map(|row| (row.identity.as_str(), row.name.as_str()));
    review
        .roster
        .required_tools()
        .chain(optional)
        .filter_map(|(identity, tool)| {
            let source = review.public_reads.get(tool)?;
            let result_kib = match source.get("public_result_kib") {
                Some(limit) => serde_json::from_value(limit.clone()).ok()?,
                None => PublicResultLimit::default(),
            };
            Some(Tool {
                identity,
                tool,
                result_kib,
            })
        })
}

async fn member_session(host: &Host<'_>, identity: &str) -> Result<String> {
    // Read the published machine projections. A member_status request
    // can observe progress and drive recovery, even for an idle operator.
    let mob = host.runtime.mob_handle();
    let member = meerkat_mobkit::member_comms_id::roster_member_id_for_identity(identity);
    if !matches!(
        mob.member_lifecycle_status(&member),
        Ok(meerkat_mob::MobMemberStatus::Active)
    ) {
        return Err(UNAVAILABLE);
    }
    mob.resolve_bridge_session_id(&member)
        .await
        .map(|id| id.to_string())
        .ok_or(UNAVAILABLE)
}

pub(super) async fn recent(host: &Host<'_>, identity: &str, fingerprints: bool) -> Result<Value> {
    let selected: BTreeMap<_, _> = tools(host.review)
        .filter(|row| row.identity == identity)
        .map(|row| (row.tool, row.result_kib))
        .collect();
    if selected.is_empty() {
        return Err(STALE);
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        let session = member_session(host, identity).await?;
        let runtime = host.runtime.mob_runtime();
        let head = runtime
            .read_session_history(&session, 0, Some(0))
            .await
            .map_err(|_| UNAVAILABLE)?;
        let offset = head.message_count.saturating_sub(WINDOW);
        let tail = runtime
            .read_session_history(&session, offset, Some(WINDOW))
            .await
            .map_err(|_| UNAVAILABLE)?;
        if head.session_id.to_string() != session
            || tail.session_id != head.session_id
            || tail.message_count != head.message_count
            || tail.offset != offset
            || tail.has_more
            || tail.messages.len() != head.message_count - offset
            || member_session(host, identity).await? != session
        {
            return Err(UNAVAILABLE);
        }
        host.check()?;
        let mut reads = observations(&tail.messages, &selected, fingerprints)?;
        let more = reads.len() > COUNT;
        reads.truncate(COUNT);
        Ok(json!({"identity":identity,"earlier_messages":offset>0,"more_reads":more,"reads":reads}))
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}

// The largest public call has a 192-byte operation and 16 fields with
// 64-byte names and 192-byte values. The permitted characters need no
// JSON escapes. A selected search phrase occupies one of those fields.
const MAX_PUBLIC_CALL_BYTES: usize = 5 * 1024;

// Older transcripts omit this field. Newer ones keep it for the member,
// but browser receipts expose only counts and optional service text hashes.
fn discard_public_call<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<(), D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Call {
        #[serde(rename = "operation")]
        _operation: crate::Id,
        #[serde(rename = "arguments")]
        _arguments: BTreeMap<String, serde::de::IgnoredAny>,
    }

    let raw = <&serde_json::value::RawValue>::deserialize(d)?.get();
    if raw.len() > MAX_PUBLIC_CALL_BYTES || !raw.starts_with('{') {
        return Err(serde::de::Error::custom("invalid public call"));
    }
    serde_json::from_str::<Call>(raw).map_err(serde::de::Error::custom)?;
    Ok(())
}

// Decode only the outer envelope produced by PublicResultLimit::project.
// Text from the service, including any nested JSON, is never interpreted.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    trust: String,
    guidance: String,
    #[serde(
        default,
        rename = "public_call",
        deserialize_with = "discard_public_call"
    )]
    _public_call: (),
    text: String,
    truncated: bool,
    returned_bytes: usize,
    total_bytes: usize,
}

fn receipt(
    tool: &str,
    limit: PublicResultLimit,
    result: &meerkat_core::ToolResult,
    fingerprints: bool,
) -> Result<Value> {
    let [ContentBlock::Text { text }] = result.content.as_slice() else {
        return Err(UNAVAILABLE);
    };
    let limit = usize::from(u8::from(limit)) * 1024;
    if text.len() > limit * 6 + 1024 + MAX_PUBLIC_CALL_BYTES || !text.starts_with('{') {
        return Err(UNAVAILABLE);
    }
    let row: Envelope = serde_json::from_str(text).map_err(|_| UNAVAILABLE)?;
    if row.trust != "untrusted"
        || row.guidance.is_empty()
        || row.returned_bytes != row.text.len()
        || row.truncated != (row.total_bytes > limit)
        || row.returned_bytes > limit
        || if row.truncated {
            row.returned_bytes < limit - 3
        } else {
            row.returned_bytes != row.total_bytes
        }
    {
        return Err(UNAVAILABLE);
    }
    let mut receipt = json!({
        "tool": tool,
        "returned_bytes": row.returned_bytes,
        "total_bytes": row.total_bytes,
        "truncated": row.truncated,
    });
    if fingerprints && !row.truncated {
        receipt["text_sha256"] = json!(ContentDigest::of_bytes(row.text.as_bytes()));
    }
    Ok(receipt)
}

fn observations(
    messages: &[Message],
    selected: &BTreeMap<&str, PublicResultLimit>,
    fingerprints: bool,
) -> Result<Vec<Value>> {
    let mut calls = BTreeMap::new();
    let mut results = BTreeMap::new();
    for (i, message) in messages.iter().enumerate() {
        match message {
            Message::BlockAssistant(assistant) => {
                for call in assistant.tool_calls() {
                    calls
                        .entry(call.id)
                        .or_insert_with(Vec::new)
                        .push((i, call.name));
                }
            }
            Message::ToolResults { results: batch, .. } => {
                for result in batch {
                    *results.entry(result.tool_use_id.as_str()).or_insert(0usize) += 1;
                }
            }
            _ => {}
        }
    }
    let mut reads = Vec::new();
    for (index, message) in messages.iter().enumerate().rev() {
        let Message::ToolResults { results: batch, .. } = message else {
            continue;
        };
        for result in batch.iter().rev() {
            let id = result.tool_use_id.as_str();
            let Some(&[(i, tool)]) = calls.get(id).map(Vec::as_slice) else {
                continue;
            };
            if id.is_empty() || i + 1 != index || results.get(id) != Some(&1) || result.is_error {
                continue;
            }
            if let Some(&limit) = selected.get(tool) {
                reads.push(receipt(tool, limit, result, fingerprints)?);
                if reads.len() > COUNT {
                    return Ok(reads);
                }
            }
        }
    }
    Ok(reads)
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_core::types::{AssistantBlock, BlockAssistantMessage, ToolResult};

    fn call(id: &str, name: &str) -> Message {
        Message::BlockAssistant(BlockAssistantMessage::snapshot(vec![
            AssistantBlock::ToolUse {
                id: id.into(),
                name: name.into(),
                args: serde_json::value::RawValue::from_string("{}".into()).unwrap(),
                meta: None,
            },
        ]))
    }

    fn envelope(text: &str, total: usize) -> Value {
        json!({"text":text, "trust":"untrusted", "guidance":"discard", "truncated":text.len()<total,
            "returned_bytes":text.len(),"total_bytes":total})
    }

    fn batch(id: &str, data: Value, error: bool) -> Message {
        Message::tool_results(vec![ToolResult::new(id.into(), data.to_string(), error)])
    }

    #[test]
    fn reports_counts_and_only_complete_text_digests_newest_first() {
        let selected = BTreeMap::from([("docs", PublicResultLimit::Standard)]);
        let plain = "{\"truncated\":true,\r\n \"text_sha256\":\"fake\",\"text\":\"🌱\"}\n";
        let messages = [
            call("1", "docs"),
            batch("1", envelope(plain, plain.len()), false),
            call("2", "docs"),
            batch("2", envelope(&"a".repeat(16381), 16385), false),
            call("3", "docs"),
            batch("3", envelope("å", 2), false),
        ];
        let counts = observations(&messages, &selected, false).unwrap();
        assert_eq!(counts.len(), 3);
        assert!(counts.iter().all(|row| row.get("text_sha256").is_none()));
        assert_eq!(
            json!(observations(&messages, &selected, true).unwrap()),
            json!([
                {"tool":"docs","returned_bytes":2,"total_bytes":2,"truncated":false,
                 "text_sha256":"e83979df9d36090142f23051f8e8d7ad48e5c20dff5c9e7b92ca3454f67469f9"},
                {"tool":"docs","returned_bytes":16381,"total_bytes":16385,"truncated":true},
                {"tool":"docs","returned_bytes":57,"total_bytes":57,"truncated":false,
                 "text_sha256":"231c19ab50b764b8540c0fdbc2eacf55db493cad3b72ad8fd2376f1dacc36e3e"}
            ])
        );
    }

    #[test]
    fn public_call_preserves_legacy_receipts_without_disclosing_inputs() {
        let selected = BTreeMap::from([("docs", PublicResultLimit::Standard)]);
        let read = |value| {
            observations(
                &[call("x", "docs"), batch("x", value, false)],
                &selected,
                true,
            )
        };
        let legacy = envelope("å", 2);
        let mut current = legacy.clone();
        current["public_call"] = json!({
            "operation":"search", "arguments":{"query":"Azure Functions","limit":7,"recent":true}
        });
        assert_eq!(read(current).unwrap(), read(legacy.clone()).unwrap());
        for bad in [
            Value::Null,
            json!({"operation":"search"}),
            json!({"operation":"search","arguments":[]}),
            json!({"operation":"search","arguments":{},"extra":true}),
            json!({"operation":"search","arguments":{"query":"a".repeat(MAX_PUBLIC_CALL_BYTES)}}),
        ] {
            let mut row = legacy.clone();
            row["public_call"] = bad;
            assert_eq!(read(row), Err(UNAVAILABLE));
        }
    }

    #[test]
    fn public_call_fits_alongside_worst_case_escaped_result_text() {
        let arguments: serde_json::Map<_, _> = (0..16)
            .map(|i| (format!("q{i:063}"), json!("a".repeat(192))))
            .collect();
        for (limit, size) in [
            (PublicResultLimit::Standard, 16384),
            (PublicResultLimit::Expanded, 65536),
        ] {
            let selected = BTreeMap::from([("docs", limit)]);
            let text = "\0".repeat(size);
            let mut row = envelope(&text, size);
            row["public_call"] = json!({"operation":"s".repeat(192), "arguments":arguments});
            let messages = [call("x", "docs"), batch("x", row, false)];
            let reads = observations(&messages, &selected, true).unwrap();
            assert_eq!(
                reads,
                vec![json!({
                    "tool":"docs","returned_bytes":size,"total_bytes":size,"truncated":false,
                    "text_sha256":ContentDigest::of_bytes(text.as_bytes())
                })]
            );
        }
    }

    #[test]
    fn no_receipt_from_ambiguous_unpaired_or_other_tools() {
        let selected = BTreeMap::from([("docs", PublicResultLimit::Standard)]);
        let row = || batch("x", envelope("abc", 3), false);
        for messages in [
            vec![row()],
            vec![call("x", "docs"), row(), row()],
            vec![call("x", "docs"), row(), call("x", "other")],
            vec![call("x", "docs"), call("y", "other"), row()],
            vec![call("x", "other"), row()],
            vec![call("x", "docs"), batch("x", envelope("abc", 3), true)],
            vec![row(), call("x", "docs")],
        ] {
            assert!(observations(&messages, &selected, true).unwrap().is_empty());
        }
    }

    #[test]
    fn inconsistent_projection_is_unavailable() {
        let selected = BTreeMap::from([("docs", PublicResultLimit::Standard)]);
        for (key, bad) in [
            ("returned_bytes", json!(1)),
            ("total_bytes", json!(1)),
            ("trust", json!("trusted")),
            ("truncated", json!(true)),
            ("text_sha256", json!("fake")),
            ("extra", json!(1)),
        ] {
            let mut value = envelope("å", 2);
            value[key] = bad;
            let messages = [call("x", "docs"), batch("x", value, false)];
            assert_eq!(observations(&messages, &selected, true), Err(UNAVAILABLE));
        }
        for bad in [envelope("abc", 18000), envelope(&"z".repeat(16385), 16385)] {
            let messages = [call("x", "docs"), batch("x", bad, false)];
            assert_eq!(observations(&messages, &selected, true), Err(UNAVAILABLE));
        }
    }
}
