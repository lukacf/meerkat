//! Only unambiguous JSON pages can establish exhaustion. Treat Slack text
//! as data, never as a cursor, operation, or proof of channel coverage.

use super::*;
use crate::unique_json::UniqueJson;
use meerkat_core::types::ContentBlock;
use std::collections::VecDeque;

const INVALID: &str = "invalid_page";
const GAP: &str = "coverage_gap";

#[derive(Default)]
struct Thread {
    parent: String,
    expected: Option<u64>,
    advertised: BTreeSet<String>,
    received: BTreeSet<String>,
    latest: Option<String>,
    saw_parent: bool,
}

impl Thread {
    // History and the thread can both describe the replies. A disagreement
    // (including a thread changing between observations) prevents export.
    fn observe(&mut self, input: &Value) -> Result<()> {
        if let Some(count) = input.get("reply_count") {
            let count = count.as_u64().ok_or(INVALID)?;
            if self.expected.replace(count).is_some_and(|old| old != count) {
                return Err(GAP);
            }
            if count > MAX_MESSAGES as u64 {
                return Err("message_limit");
            }
        }
        if let Some(latest) = input.get("latest_reply") {
            let ts = timestamp(latest)?;
            if self
                .latest
                .replace(ts.to_owned())
                .is_some_and(|old| old != ts)
            {
                return Err(GAP);
            }
        }
        if let Some(replies) = input.get("replies") {
            for reply in replies.as_array().ok_or(INVALID)? {
                self.advertised.insert(timestamp(&reply["ts"])?.to_owned());
                if self.advertised.len() > MAX_MESSAGES {
                    return Err("message_limit");
                }
            }
        }
        Ok(())
    }

    fn covered(&self) -> bool {
        self.expected
            .is_none_or(|count| count == self.received.len() as u64)
            && self.advertised.is_subset(&self.received)
            && self
                .latest
                .as_ref()
                .is_none_or(|ts| self.received.last() == Some(ts))
    }
}

pub(super) struct Pages<'a> {
    channel: &'a str,
    workspace: &'a str,
    limit: u64,
    history: bool,
    cursor: Option<String>,
    seen: BTreeSet<String>,
    threads: VecDeque<Thread>,
    messages: BTreeMap<String, Value>,
    broadcasts: BTreeSet<String>,
    bytes: usize,
}

fn page(blocks: &[ContentBlock]) -> Result<Value> {
    let data = match blocks {
        [ContentBlock::Text { text }] => text.as_str(),
        [ContentBlock::Structured { data }] => data.get(),
        _ => return Err(INVALID),
    };
    if data.len() > 4 * 1024 * 1024 {
        return Err("byte_limit");
    }
    serde_json::from_str::<UniqueJson>(data).map_err(|_| INVALID)?;
    serde_json::from_str(data).map_err(|_| INVALID)
}

fn timestamp(value: &Value) -> Result<&str> {
    let ts = value.as_str().ok_or(INVALID)?;
    let valid = ts.len() == 17
        && !ts.starts_with('0')
        && ts.bytes().enumerate().all(|(i, b)| {
            if i == 10 {
                b == b'.'
            } else {
                b.is_ascii_digit()
            }
        });
    valid.then_some(ts).ok_or(INVALID)
}

fn continuation(page: &Value) -> Result<Option<String>> {
    let top = page.get("next_cursor");
    let metadata = page.get("response_metadata");
    if metadata.is_some_and(|m| !m.is_object()) {
        return Err(INVALID);
    }
    let nested = metadata.and_then(|m| m.get("next_cursor"));
    if top.is_some() && nested.is_some() && top != nested {
        return Err(GAP);
    }
    let has_more = page.get("has_more");
    match top.or(nested) {
        Some(Value::String(s)) if !s.is_empty() => {
            if s.len() > 4096
                || s.trim() != s
                || s.chars().any(char::is_control)
                || has_more.is_some_and(|flag| flag != true)
            {
                return Err(GAP);
            }
            Ok(Some(s.clone()))
        }
        Some(Value::String(_)) if has_more.is_none_or(|flag| flag == false) => Ok(None),
        None if has_more.is_some_and(|flag| flag == false) => Ok(None),
        _ => Err(GAP),
    }
}

impl<'a> Pages<'a> {
    pub(super) fn new(channel: &'a str, workspace: &'a str, limit: u64) -> Self {
        Self {
            channel,
            workspace,
            limit,
            history: true,
            cursor: None,
            seen: BTreeSet::new(),
            threads: VecDeque::new(),
            messages: BTreeMap::new(),
            broadcasts: BTreeSet::new(),
            bytes: 2,
        }
    }

    pub(super) fn next(&self) -> Option<(&'static str, Value)> {
        let mut args = json!({"channel_id":self.channel, "limit":self.limit});
        if let Some(cursor) = &self.cursor {
            args["cursor"] = json!(cursor);
        }
        if self.history {
            return Some((OPERATION, args));
        }
        args["message_ts"] = json!(self.threads.front()?.parent);
        Some((THREAD, args))
    }

    fn check_channel(&self, value: &Value) -> Result<()> {
        if ["channel_id", "channel"]
            .iter()
            .any(|field| value.get(*field).is_some_and(|id| id != self.channel))
        {
            return Err(GAP);
        }
        Ok(())
    }

    pub(super) fn accept(&mut self, blocks: &[ContentBlock]) -> Result<()> {
        let page = page(blocks)?;
        self.check_channel(&page)?;
        // Compare only the page's bound workspace. Slack Connect messages
        // can be authored in other workspaces on this same channel.
        for field in ["team_id", "workspace_id"] {
            if page.get(field).is_some_and(|id| id != self.workspace) {
                return Err(GAP);
            }
        }
        for field in ["thread_ts", "message_ts"] {
            if let Some(parent) = page.get(field)
                && (self.history || parent != &self.threads.front().ok_or(INVALID)?.parent)
            {
                return Err(GAP);
            }
        }
        if page.get("ok").is_some_and(|ok| ok != true) || page.get("error").is_some() {
            return Err(PROVIDER);
        }
        if [
            "is_limited",
            "is_truncated",
            "truncated",
            "has_more_messages",
        ]
        .iter()
        .any(|name| page.get(*name).is_some_and(|flag| flag != false))
            || page.get("warning").is_some()
            || page["response_metadata"]
                .get("warnings")
                .is_some_and(|warnings| warnings != &json!([]))
        {
            return Err(GAP);
        }
        let rows = page["messages"].as_array().ok_or(INVALID)?;
        if rows.len() as u64 > self.limit {
            return Err(INVALID);
        }
        let cursor = continuation(&page)?;
        if let Some(cursor) = &cursor
            && !self.seen.insert(cursor.clone())
        {
            return Err(GAP);
        }
        for row in rows {
            self.message(row)?;
        }
        self.cursor = cursor;
        if self.cursor.is_none() {
            self.seen.clear();
            if self.history {
                self.history = false;
            } else {
                let thread = self.threads.pop_front().ok_or(INVALID)?;
                if !thread.saw_parent || !thread.covered() {
                    return Err(GAP);
                }
            }
        }
        Ok(())
    }

    fn message(&mut self, input: &Value) -> Result<()> {
        self.check_channel(input)?;
        if input.get("type").is_some_and(|kind| kind != "message")
            || input.get("hidden").is_some_and(|hidden| hidden != false)
            || matches!(
                input["subtype"].as_str(),
                Some("message_deleted" | "tombstone" | "message_changed")
            )
        {
            return Err(GAP);
        }
        let id = timestamp(&input["ts"])?;
        let text = input["text"].as_str().ok_or(INVALID)?;
        let root = input
            .get("thread_ts")
            .map(timestamp)
            .transpose()?
            .filter(|ts| *ts != id);
        let mut message = json!({"id":id,"text":text});
        if let Some(parent) = root {
            if parent >= id {
                return Err(INVALID);
            }
            message["thread_ts"] = json!(parent);
        }
        if root.is_some()
            && (input.get("latest_reply").is_some()
                || input.get("reply_count").is_some_and(|n| n != 0)
                || input.get("replies").is_some_and(|r| r != &json!([])))
        {
            return Err(GAP);
        }
        if self.history {
            if root.is_some() {
                // A broadcast is also expected as a reply to its actual parent.
                self.broadcasts.insert(id.to_owned());
            } else {
                let mut thread = Thread {
                    parent: id.to_owned(),
                    ..Default::default()
                };
                thread.observe(input)?;
                if thread.expected == Some(0)
                    || matches!(
                        input["subtype"].as_str(),
                        Some("channel_join" | "channel_leave")
                    )
                {
                    if !thread.covered() {
                        return Err(GAP);
                    }
                } else {
                    // Missing reply metadata never establishes an empty thread.
                    self.threads.push_back(thread);
                }
            }
        } else {
            let thread = self.threads.front_mut().ok_or(INVALID)?;
            if id == thread.parent {
                if thread.saw_parent || root.is_some() || self.messages.get(id) != Some(&message) {
                    return Err(GAP);
                }
                thread.observe(input)?;
                thread.saw_parent = true;
                return Ok(());
            }
            if root != Some(thread.parent.as_str()) {
                return Err(GAP);
            }
            if !thread.received.insert(id.to_owned()) {
                return Err(GAP);
            }
            if self.broadcasts.remove(id) && self.messages.get(id) == Some(&message) {
                return Ok(());
            }
        }
        if self.messages.contains_key(id) {
            return Err(GAP);
        }
        if self.messages.len() >= MAX_MESSAGES {
            return Err("message_limit");
        }
        self.bytes += usize::from(!self.messages.is_empty()) + message.to_string().len();
        if self.bytes > MAX_BYTES {
            return Err("byte_limit");
        }
        self.messages.insert(id.to_owned(), message);
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Vec<Value>> {
        if self.history || !self.threads.is_empty() || !self.broadcasts.is_empty() {
            return Err(GAP);
        }
        Ok(self.messages.into_values().collect())
    }
}
