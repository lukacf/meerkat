//! JSON from outside that a store could not give back as it was written,
//! and that is therefore not taken as it is where it enters: an object key
//! the JSON layer reserves for itself, and arrays and objects nested deeper
//! than [`MAX_JSON_NESTING`].
//!
//! The JSON layer keeps object keys that begin with `$serde_json::private::`
//! for values of its own: an object keyed that way is not read back as the
//! object it is. A value that holds such a key and is stored is replaced on
//! its way back, or cannot be read back at all.
//!
//! The layer also reads a document only to a fixed depth of nested arrays
//! and objects, and it writes one of any depth. A value from outside is
//! taken at one depth and then kept inside a document that nests it deeper:
//! a row, a message, an event. A value nested near the depth the layer
//! reads is therefore written without a fault, and the document around it
//! cannot be read back. [`MAX_JSON_NESTING`] leaves room for every document
//! that keeps a value.
//!
//! JSON from outside is checked for both where it enters, before it is
//! parsed: a request at a surface, an input at the runtime's admission, and
//! what a model or a tool server writes that is kept as a free value. What a
//! provider returns for a tool it runs itself cannot be refused, since the
//! turn it belongs to has happened: such content is kept as its JSON text
//! ([`JsonEntryFault::keep_provider_tool_content_as_text`]).
//!
//! The check is the walk that tool-call arguments are checked with
//! ([`crate::ToolArgumentsRefusal`]): one pass over the text or the value,
//! without recursion and without the JSON layer. Each walk measures the
//! document it is given from that document's own root: a request body, an
//! input as it is written, the arguments of a call, the structured data of
//! a result. Nothing is checked where a stored document is read.

use std::fmt;

use serde::Serialize;
use serde_json::Value;

use crate::types::ServerToolKind;

/// The namespace of object keys the JSON layer reserves for itself.
pub const RESERVED_JSON_KEY_NAMESPACE: &str = "$serde_json::private::";

/// The deepest that arrays and objects may nest in JSON that is taken from
/// outside: a document whose arrays and objects nest deeper is not taken as
/// it is.
///
/// The JSON layer reads a document whose arrays and objects nest at most
/// 127 deep. A value that was taken is kept inside documents that add
/// levels of their own around it; the deepest of them, by the rows that
/// hold each stored kind, adds 12. The bound leaves those levels and more
/// than 8 to spare.
pub const MAX_JSON_NESTING: usize = 96;

/// Why JSON that comes from outside is not taken as it is.
///
/// It holds nothing of the JSON it was found in. Its `Display` is a phrase
/// that follows "uses": "a key that begins with `$serde_json::private::`,
/// which is reserved", or "arrays and objects nested more than 96 deep".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum JsonEntryFault {
    /// An object in it uses a key that begins with
    /// [`RESERVED_JSON_KEY_NAMESPACE`], at any depth and at any place among
    /// the keys of its object.
    ReservedKey,
    /// Its arrays and objects nest deeper than [`MAX_JSON_NESTING`].
    NestedTooDeep,
}

impl JsonEntryFault {
    /// In the bytes of a request as it arrived. A key counts as written,
    /// with its escapes resolved. The bytes are walked as they are, valid
    /// JSON or not: the reader that takes them next refuses what is not
    /// JSON. Where the bytes hold both faults, the one that comes first is
    /// named.
    pub fn in_request_bytes(bytes: &[u8]) -> Option<Self> {
        crate::tool_arguments_refusal::json_bytes_entry_fault(bytes)
    }

    /// In JSON text ([`Self::in_request_bytes`]).
    pub fn in_json_text(text: &str) -> Option<Self> {
        Self::in_request_bytes(text.as_bytes())
    }

    /// In a JSON value. The depth is that of the value itself, whatever
    /// text it was read from.
    pub fn in_json_value(value: &Value) -> Option<Self> {
        crate::tool_arguments_refusal::value_entry_fault(value)
    }

    /// In a JSON value that is kept `enclosing` arrays or objects deep, so
    /// that it is counted as it is kept: a value that is one entry of a
    /// map stands one level down. The depth that is compared is the
    /// value's own nesting and those levels.
    pub fn in_json_value_kept_under(value: &Value, enclosing: usize) -> Option<Self> {
        crate::tool_arguments_refusal::value_entry_fault_under(value, enclosing)
    }

    /// In a typed value as it would be written as JSON text, so that every
    /// free value it holds is walked without a list of its members, and the
    /// depth is that of the whole written document. A value that cannot be
    /// written as JSON holds none: nothing of it can be stored as JSON
    /// either.
    pub fn in_serialized<T: Serialize + ?Sized>(value: &T) -> Option<Self> {
        let text = serde_json::to_vec(value).ok()?;
        Self::in_request_bytes(&text)
    }

    /// Keep provider tool content that has such a fault as its JSON text.
    ///
    /// The content of a tool that a provider runs itself is kept with the
    /// session as a free value, and it is written by the provider or, for
    /// such a tool's input, by the model. With a reserved key the value
    /// would not be read back as it was written, and nested deeper than
    /// [`MAX_JSON_NESTING`] the message that keeps it might not be read back
    /// at all. It is replaced by the JSON text it is written as, in a
    /// string: nothing of it is lost, and whatever reads the session later
    /// finds a string.
    ///
    /// Returns the fault and the size of that text in bytes when the
    /// content was replaced, and `None` when it has no such fault. It logs
    /// nothing: [`Self::warn_provider_tool_content_kept_as_text`] is the
    /// warning for it.
    pub fn keep_provider_tool_content_as_text(
        content: &mut Value,
    ) -> Result<Option<(Self, usize)>, serde_json::Error> {
        let Some(fault) = Self::in_json_value(content) else {
            return Ok(None);
        };
        let text = serde_json::to_string(content)?;
        let content_bytes = text.len();
        *content = Value::String(text);
        Ok(Some((fault, content_bytes)))
    }

    /// Log that provider tool content was kept as its JSON text
    /// ([`Self::keep_provider_tool_content_as_text`]): the kind of tool,
    /// the fault and the size of the text, and nothing that the provider or
    /// the model wrote.
    pub fn warn_provider_tool_content_kept_as_text(
        self,
        kind: &ServerToolKind,
        content_bytes: usize,
    ) {
        let tool = match kind {
            ServerToolKind::WebSearch => "web_search",
            ServerToolKind::GoogleSearch => "google_search",
            ServerToolKind::ProviderNative { .. } => "provider_native",
        };
        match self {
            Self::ReservedKey => tracing::warn!(
                tool,
                content_bytes,
                "provider tool content uses a key the JSON layer reserves for itself; it is \
                 kept as its JSON text"
            ),
            Self::NestedTooDeep => tracing::warn!(
                tool,
                content_bytes,
                max_nesting = MAX_JSON_NESTING,
                "provider tool content nests arrays and objects deeper than a session keeps; \
                 it is kept as its JSON text"
            ),
        }
    }
}

impl fmt::Display for JsonEntryFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReservedKey => write!(
                f,
                "a key that begins with `{RESERVED_JSON_KEY_NAMESPACE}`, which is reserved"
            ),
            Self::NestedTooDeep => write!(
                f,
                "arrays and objects nested more than {MAX_JSON_NESTING} deep"
            ),
        }
    }
}

impl std::error::Error for JsonEntryFault {}

/// The name [`JsonEntryFault`] was first exported under, when the check held
/// the reserved key alone. `ReservedJsonKey::in_request_bytes` is
/// [`JsonEntryFault::in_request_bytes`]: a caller that asks it of the bytes
/// of a frame is answered for both faults.
pub type ReservedJsonKey = JsonEntryFault;

/// The walk of [`JsonEntryFault::in_request_bytes`] over JSON text that
/// arrives in pieces: a request body read as a stream.
///
/// Fed the pieces of a text in order, it answers as
/// [`JsonEntryFault::in_request_bytes`] answers for the whole text,
/// wherever the text is cut. Between the pieces it keeps one entry for each
/// array or object that is open, never more than the bound and one, and its
/// place inside a string, and nothing of the text.
#[derive(Debug, Default)]
pub struct JsonEntryWalk(crate::tool_arguments_refusal::EntryWalk);

impl JsonEntryWalk {
    /// A walk at the start of a text.
    pub fn new() -> Self {
        Self::default()
    }

    /// Walk the next piece. `Some` once a fault was read, in this piece or
    /// in an earlier one: the first the text holds.
    pub fn feed(&mut self, bytes: &[u8]) -> Option<JsonEntryFault> {
        self.0.feed(bytes)
    }
}

/// Why a tool's result is not kept with its session.
///
/// A tool's structured data is kept as JSON text and is written in a
/// canonical form. Data in which an object uses a reserved key is not read
/// back as it was written, and some such data cannot be written in that
/// form at all; data nested deeper than [`MAX_JSON_NESTING`] may be written
/// into a message that cannot be read back. The host data of a result is
/// kept with it as free values, never shown to a model, and the same holds
/// for it. The assistant blocks a tool appends beside its result are kept in
/// the transcript, and two kinds of block hold a free value: provider tool
/// content, and a tool use block with its raw arguments. The same holds for
/// those, and a tool use block's arguments are written in the canonical form
/// too, so arguments that have no such form cannot be written. A tool that a
/// host writes can hand over such data and such blocks.
/// The tool has run by the time its result is seen, so its call is answered
/// with a tool error that says the result was not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnkeptToolResult {
    /// Its structured data uses a reserved key or nests too deep.
    Fault(JsonEntryFault),
    /// Its structured data cannot be written in the canonical form.
    NotWritable,
    /// Its host data uses a reserved key or nests too deep. The depth is
    /// that of the host data as it is written, the map that holds it
    /// included.
    HostData(JsonEntryFault),
    /// An assistant block its outcome appends holds a free value that uses
    /// a reserved key or nests too deep: provider tool content, or the
    /// arguments of a tool use block, each counted alone.
    AppendedBlock(JsonEntryFault),
    /// A tool use block its outcome appends holds arguments that cannot be
    /// written in the canonical form.
    AppendedBlockNotWritable,
}

impl UnkeptToolResult {
    /// What keeps a dispatched outcome from being kept, where something
    /// does: its result ([`Self::of`]), or an assistant block among those
    /// its session effects append.
    ///
    /// The blocks are checked whatever the result holds. With a fault in
    /// one, every block the outcome appends is dropped from `effects`, as a
    /// withheld publication drops them; the outcome's other effects stand.
    /// Where the result and a block both have a fault, the result's is the
    /// one named.
    ///
    /// The blocks are checked here, where the outcome enters, and not where
    /// they are appended: a turn suspended for a callback keeps the effects
    /// of its round in the session document until the callback is answered.
    pub(crate) fn of_outcome(
        result: &crate::types::ToolResult,
        effects: &mut Vec<crate::ops::SessionEffect>,
    ) -> Option<Self> {
        let in_a_block = appended_block_unkept(effects);
        if in_a_block.is_some() {
            effects.retain(|effect| {
                !matches!(
                    effect,
                    crate::ops::SessionEffect::AppendAssistantBlocks { .. }
                )
            });
        }
        Self::of(result).or(in_a_block)
    }

    /// What keeps `result` from being kept, where something does.
    pub(crate) fn of(result: &crate::types::ToolResult) -> Option<Self> {
        let structured = result.content.iter().find_map(|block| {
            let data = block.structured_data()?;
            if let Some(fault) = JsonEntryFault::in_json_text(data.get()) {
                return Some(Self::Fault(fault));
            }
            crate::types::canonicalize_raw_json(data)
                .is_err()
                .then_some(Self::NotWritable)
        });
        if structured.is_some() || result.host_metadata.is_empty() {
            return structured;
        }
        JsonEntryFault::in_serialized(&result.host_metadata).map(Self::HostData)
    }

    /// The tool error that answers the call in the result's place.
    pub(crate) fn into_tool_error(self) -> crate::error::ToolError {
        crate::error::ToolError::Other(self.to_string())
    }

    /// `result` as a session keeps it: itself, or, where something keeps
    /// it from being kept, the tool error that answers its call in its
    /// place, under the same call id and with its settlement failures.
    pub(crate) fn kept_or_tool_error(
        mut result: crate::types::ToolResult,
    ) -> crate::types::ToolResult {
        let Some(unkept) = Self::of(&result) else {
            return result;
        };
        let tool_use_id = result.tool_use_id.clone();
        let settlement_failures = std::mem::take(&mut result.settlement_failures);
        crate::ops::terminal_tool_outcome_for_error(
            tool_use_id,
            unkept
                .into_tool_error()
                .with_settlement_failures(settlement_failures),
        )
        .result
    }
}

impl fmt::Display for UnkeptToolResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fault(fault) => write!(
                f,
                "Tool result was not kept: its structured data uses {fault}. This does not \
                 undo any entered tool execution."
            ),
            Self::NotWritable => f.write_str(
                "Tool result was not kept: its structured data cannot be written as the JSON a \
                 session keeps. This does not undo any entered tool execution.",
            ),
            Self::HostData(fault) => write!(
                f,
                "Tool result was not kept: its host data uses {fault}. This does not undo any \
                 entered tool execution."
            ),
            Self::AppendedBlock(fault) => write!(
                f,
                "Tool result was not kept: an assistant block it appends uses {fault}. This \
                 does not undo any entered tool execution."
            ),
            Self::AppendedBlockNotWritable => f.write_str(
                "Tool result was not kept: an assistant block it appends holds arguments that \
                 cannot be written as the JSON a session keeps. This does not undo any entered \
                 tool execution.",
            ),
        }
    }
}

/// What keeps the assistant blocks `effects` append from being kept, where
/// something does: the first among their free values. The arguments of a
/// tool use block are JSON text: a fault in them, or text that cannot be
/// written in the canonical form a session writes them in (a number the
/// JSON layer cannot hold as a value is one case). Provider tool content is
/// a value: a fault in it. Each is counted alone, as in a provider's
/// response. Every other block is typed.
fn appended_block_unkept(effects: &[crate::ops::SessionEffect]) -> Option<UnkeptToolResult> {
    use crate::ops::SessionEffect;
    use crate::types::AssistantBlock;

    effects
        .iter()
        .filter_map(|effect| match effect {
            SessionEffect::AppendAssistantBlocks { blocks } => Some(blocks),
            SessionEffect::ReplaceMobToolAuthorityContext { .. }
            | SessionEffect::RequestDeferredTools { .. } => None,
        })
        .flatten()
        .find_map(|block| match block {
            AssistantBlock::ToolUse { args, .. } => JsonEntryFault::in_json_text(args.get())
                .map(UnkeptToolResult::AppendedBlock)
                .or_else(|| {
                    crate::types::canonicalize_raw_json(args)
                        .is_err()
                        .then_some(UnkeptToolResult::AppendedBlockNotWritable)
                }),
            AssistantBlock::ServerToolContent { content, .. } => {
                JsonEntryFault::in_json_value(content).map(UnkeptToolResult::AppendedBlock)
            }
            AssistantBlock::Text { .. }
            | AssistantBlock::Transcript { .. }
            | AssistantBlock::Reasoning { .. }
            | AssistantBlock::Image { .. } => None,
        })
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The dollar sign as a `u` escape. Built here so that this file holds
    /// no such escape itself.
    fn escaped_dollar() -> String {
        ["\\", "u", "0024"].concat()
    }

    /// The texts a request can hold such a key in: first with another key,
    /// alone, behind another key, written with an escape, inside an array,
    /// nested, behind a key that sorts before it, and under other names of
    /// the namespace.
    fn texts_with_a_reserved_key() -> Vec<String> {
        let escaped = escaped_dollar();
        vec![
            r#"{"$serde_json::private::RawValue":"{}","item":"x"}"#.to_string(),
            r#"{"$serde_json::private::RawValue":"{\"item\":\"x\"}"}"#.to_string(),
            r#"{"$serde_json::private::RawValue":"not json"}"#.to_string(),
            r#"{"item":"x","$serde_json::private::RawValue":"{}"}"#.to_string(),
            format!(r#"{{"item":"x","{escaped}serde_json::private::RawValue":"{{}}"}}"#),
            r#"{"items":[1,{"item":"x","$serde_json::private::RawValue":"x"}]}"#.to_string(),
            r#"{"outer":{"$serde_json::private::RawValue":"{}","item":"x"}}"#.to_string(),
            r#"{"!item":"x","$serde_json::private::RawValue":"{}"}"#.to_string(),
            r#"{"$serde_json::private::Other":"x"}"#.to_string(),
            r#"{"$serde_json::private::":"x"}"#.to_string(),
        ]
    }

    /// Texts that only resemble one with such a key: shorter prefixes of
    /// the namespace, another case, and the key's text in a string value.
    const TEXTS_WITHOUT_A_RESERVED_KEY: [&str; 6] = [
        "{}",
        r#"{"$serde_json":1}"#,
        r#"{"$serde_json::private":2}"#,
        r#"{"$serde_json::private:":3}"#,
        r#"{"$SERDE_JSON::PRIVATE::RawValue":4}"#,
        r#"{"text":"$serde_json::private::RawValue","list":["$serde_json::private::"]}"#,
    ];

    /// `depth` arrays around a number.
    fn arrays(depth: usize) -> String {
        format!("{}1{}", "[".repeat(depth), "]".repeat(depth))
    }

    #[test]
    fn a_reserved_key_is_found_in_request_bytes_wherever_it_stands() {
        for text in texts_with_a_reserved_key() {
            assert_eq!(
                JsonEntryFault::in_request_bytes(text.as_bytes()),
                Some(JsonEntryFault::ReservedKey),
                "{text}"
            );
            assert_eq!(
                JsonEntryFault::in_json_text(&text),
                Some(JsonEntryFault::ReservedKey),
                "{text}"
            );
        }
        for text in TEXTS_WITHOUT_A_RESERVED_KEY {
            assert_eq!(
                JsonEntryFault::in_request_bytes(text.as_bytes()),
                None,
                "{text}"
            );
            assert_eq!(JsonEntryFault::in_json_text(text), None, "{text}");
        }
    }

    /// Bytes that are not UTF-8 are walked like any others: a byte that no
    /// JSON reader takes elsewhere in a request does not hide a key.
    #[test]
    fn a_reserved_key_is_found_in_bytes_that_are_not_utf8() {
        let mut bytes = br#"{"skipped":""#.to_vec();
        bytes.extend_from_slice(&[0xff, 0xfe]);
        bytes.extend_from_slice(br#"","kept":{"a":1,"$serde_json::private::RawValue":"{}"}}"#);
        assert!(std::str::from_utf8(&bytes).is_err());
        assert_eq!(
            JsonEntryFault::in_request_bytes(&bytes),
            Some(JsonEntryFault::ReservedKey)
        );

        let mut without = br#"{"skipped":""#.to_vec();
        without.extend_from_slice(&[0xff, 0xfe]);
        without.extend_from_slice(br#"","kept":{"a":1}}"#);
        assert_eq!(JsonEntryFault::in_request_bytes(&without), None);
    }

    #[test]
    fn a_reserved_key_is_found_in_a_value_and_in_a_typed_value_as_written() {
        #[derive(Serialize)]
        struct Carrier {
            name: &'static str,
            free: Value,
            list: Vec<Value>,
        }

        for free in [
            serde_json::json!({ "$serde_json::private::RawValue": "{}" }),
            serde_json::json!({ "a": 1, "$serde_json::private::RawValue": "{}" }),
            serde_json::json!({ "a": [0, { "b": { "$serde_json::private::Other": 1 } }] }),
        ] {
            assert_eq!(
                JsonEntryFault::in_json_value(&free),
                Some(JsonEntryFault::ReservedKey),
                "{free:?}"
            );
            let first = Carrier {
                name: "x",
                free: free.clone(),
                list: Vec::new(),
            };
            assert_eq!(
                JsonEntryFault::in_serialized(&first),
                Some(JsonEntryFault::ReservedKey),
                "{free:?}"
            );
            let listed = Carrier {
                name: "x",
                free: Value::Null,
                list: vec![serde_json::json!(1), free.clone()],
            };
            assert_eq!(
                JsonEntryFault::in_serialized(&listed),
                Some(JsonEntryFault::ReservedKey),
                "{free:?}"
            );
        }

        for text in TEXTS_WITHOUT_A_RESERVED_KEY {
            let free: Value = serde_json::from_str(text).expect("the text parses");
            assert_eq!(JsonEntryFault::in_json_value(&free), None, "{text}");
            let carrier = Carrier {
                name: "$serde_json::private::RawValue",
                free,
                list: vec![serde_json::json!("$serde_json::private::RawValue")],
            };
            assert_eq!(JsonEntryFault::in_serialized(&carrier), None, "{text}");
        }
    }

    /// A typed map is written as an object, so a map whose key is in the
    /// namespace is found; one that holds the key's text as a value is not.
    #[test]
    fn a_reserved_key_is_found_as_the_key_of_a_typed_map() {
        #[derive(Serialize)]
        struct Labelled {
            labels: std::collections::BTreeMap<String, String>,
        }

        let keyed = Labelled {
            labels: std::collections::BTreeMap::from([
                ("team".to_string(), "x".to_string()),
                (
                    "$serde_json::private::RawValue".to_string(),
                    "{}".to_string(),
                ),
            ]),
        };
        assert_eq!(
            JsonEntryFault::in_serialized(&keyed),
            Some(JsonEntryFault::ReservedKey)
        );

        let as_a_value = Labelled {
            labels: std::collections::BTreeMap::from([(
                "team".to_string(),
                "$serde_json::private::RawValue".to_string(),
            )]),
        };
        assert_eq!(JsonEntryFault::in_serialized(&as_a_value), None);
    }

    /// A value that cannot be written as JSON holds no fault: a map keyed
    /// by something that is no string is one.
    #[test]
    fn a_value_that_cannot_be_written_as_json_holds_none() {
        let unwritable = std::collections::BTreeMap::from([((1_u8, 2_u8), "x")]);
        assert!(serde_json::to_vec(&unwritable).is_err());
        assert_eq!(JsonEntryFault::in_serialized(&unwritable), None);
    }

    /// Nesting to the bound is taken in every form, and one level more is
    /// the fault in every form: bytes, text, a value, and a typed value as
    /// it is written, where the depth is that of the whole written
    /// document, the levels of the type that holds the free value included.
    #[test]
    fn nesting_past_the_bound_is_found_in_every_form() {
        #[derive(Serialize)]
        struct Carrier {
            name: &'static str,
            free: Value,
        }

        let to_the_bound = arrays(MAX_JSON_NESTING);
        assert_eq!(
            JsonEntryFault::in_request_bytes(to_the_bound.as_bytes()),
            None
        );
        assert_eq!(JsonEntryFault::in_json_text(&to_the_bound), None);
        let value: Value = serde_json::from_str(&to_the_bound).expect("the text parses");
        assert_eq!(JsonEntryFault::in_json_value(&value), None);

        let past_the_bound = arrays(MAX_JSON_NESTING + 1);
        assert_eq!(
            JsonEntryFault::in_request_bytes(past_the_bound.as_bytes()),
            Some(JsonEntryFault::NestedTooDeep)
        );
        assert_eq!(
            JsonEntryFault::in_json_text(&past_the_bound),
            Some(JsonEntryFault::NestedTooDeep)
        );
        let value: Value = serde_json::from_str(&past_the_bound).expect("the text parses");
        assert_eq!(
            JsonEntryFault::in_json_value(&value),
            Some(JsonEntryFault::NestedTooDeep)
        );

        // The carrier is one level of the written document: a free value
        // one level under the bound is the deepest it holds.
        let under: Value =
            serde_json::from_str(&arrays(MAX_JSON_NESTING - 1)).expect("the text parses");
        assert_eq!(
            JsonEntryFault::in_serialized(&Carrier {
                name: "x",
                free: under,
            }),
            None
        );
        let at: Value = serde_json::from_str(&to_the_bound).expect("the text parses");
        assert_eq!(
            JsonEntryFault::in_serialized(&Carrier {
                name: "x",
                free: at,
            }),
            Some(JsonEntryFault::NestedTooDeep)
        );
    }

    /// A value that is kept some levels down is counted with those levels:
    /// kept as one entry of a map, a value one level under the bound is the
    /// deepest that is taken, and it is the same answer the map as written
    /// gets. With no levels around it the answer is the value's own. A
    /// reserved key is found whatever the levels.
    #[test]
    fn a_value_kept_under_other_levels_is_counted_with_them() {
        let under: Value =
            serde_json::from_str(&arrays(MAX_JSON_NESTING - 1)).expect("the text parses");
        let at: Value = serde_json::from_str(&arrays(MAX_JSON_NESTING)).expect("the text parses");

        assert_eq!(JsonEntryFault::in_json_value_kept_under(&at, 0), None);
        assert_eq!(JsonEntryFault::in_json_value_kept_under(&under, 1), None);
        assert_eq!(
            JsonEntryFault::in_json_value_kept_under(&at, 1),
            Some(JsonEntryFault::NestedTooDeep)
        );
        assert_eq!(
            JsonEntryFault::in_json_value_kept_under(&under, 2),
            Some(JsonEntryFault::NestedTooDeep)
        );
        // A value with no array or object adds no level of its own.
        assert_eq!(
            JsonEntryFault::in_json_value_kept_under(
                &serde_json::json!("text"),
                MAX_JSON_NESTING + 5
            ),
            None
        );

        // The same answers as for the map as it is written.
        for (value, fault) in [(under, None), (at, Some(JsonEntryFault::NestedTooDeep))] {
            let mut kept = serde_json::Map::new();
            kept.insert("entry".to_string(), value.clone());
            assert_eq!(JsonEntryFault::in_serialized(&kept), fault);
            assert_eq!(JsonEntryFault::in_json_value_kept_under(&value, 1), fault);
        }

        let keyed = serde_json::json!({ "a": [{ "$serde_json::private::RawValue": 1 }] });
        assert_eq!(
            JsonEntryFault::in_json_value_kept_under(&keyed, 3),
            Some(JsonEntryFault::ReservedKey)
        );
    }

    /// The bound leaves the room it is documented to leave: the JSON layer
    /// reads a document nested 127 deep and no deeper, and the bound, the
    /// 12 levels of the deepest document that keeps a value and 8 more fit
    /// under that.
    #[test]
    fn the_bound_leaves_room_under_what_the_json_layer_reads() {
        assert!(serde_json::from_str::<Value>(&arrays(127)).is_ok());
        assert!(serde_json::from_str::<Value>(&arrays(128)).is_err());
        const { assert!(MAX_JSON_NESTING + 12 + 8 <= 127) };
    }

    /// Provider tool content with such a key becomes the JSON text it is
    /// written as, in a string, and that text reads as the content again.
    /// Content without one is left as the value it is.
    #[test]
    fn provider_tool_content_with_a_reserved_key_becomes_its_json_text() {
        for content in [
            serde_json::json!({ "query": "x", "$serde_json::private::RawValue": "{}" }),
            serde_json::json!({ "!query": "x", "$serde_json::private::RawValue": "{}" }),
            serde_json::json!({ "results": [{ "$serde_json::private::Other": 1 }] }),
        ] {
            let written = serde_json::to_string(&content).expect("a value is written as text");
            let mut kept = content.clone();
            assert_eq!(
                JsonEntryFault::keep_provider_tool_content_as_text(&mut kept)
                    .expect("a value is written as text"),
                Some((JsonEntryFault::ReservedKey, written.len())),
                "{content}"
            );
            assert_eq!(kept, Value::String(written.clone()), "{content}");
            // A second pass finds a string and leaves it.
            assert_eq!(
                JsonEntryFault::keep_provider_tool_content_as_text(&mut kept)
                    .expect("a string is left as it is"),
                None,
                "{content}"
            );
            assert_eq!(kept, Value::String(written), "{content}");
        }

        for text in TEXTS_WITHOUT_A_RESERVED_KEY {
            let content: Value = serde_json::from_str(text).expect("the text parses");
            let mut kept = content.clone();
            assert_eq!(
                JsonEntryFault::keep_provider_tool_content_as_text(&mut kept)
                    .expect("a value without the key is left as it is"),
                None,
                "{text}"
            );
            assert_eq!(kept, content, "{text}");
        }
    }

    /// Provider tool content nested to the bound is left as the value it
    /// is; nested one level deeper it becomes the JSON text it is written
    /// as, in a string, which nests nothing.
    #[test]
    fn provider_tool_content_nested_past_the_bound_becomes_its_json_text() {
        let to_the_bound: Value =
            serde_json::from_str(&arrays(MAX_JSON_NESTING)).expect("the text parses");
        let mut kept = to_the_bound.clone();
        assert_eq!(
            JsonEntryFault::keep_provider_tool_content_as_text(&mut kept)
                .expect("a value within the bound is left as it is"),
            None
        );
        assert_eq!(kept, to_the_bound);

        let text = arrays(MAX_JSON_NESTING + 1);
        let mut kept: Value = serde_json::from_str(&text).expect("the text parses");
        assert_eq!(
            JsonEntryFault::keep_provider_tool_content_as_text(&mut kept)
                .expect("a value is written as text"),
            Some((JsonEntryFault::NestedTooDeep, text.len()))
        );
        assert_eq!(kept, Value::String(text));
        assert_eq!(
            JsonEntryFault::keep_provider_tool_content_as_text(&mut kept)
                .expect("a string is left as it is"),
            None
        );
    }

    /// The check is also reachable under the name it was first exported
    /// under, and answers for both faults there: a caller that asks only
    /// whether a frame's bytes are taken gets the bound with the key.
    #[test]
    fn the_earlier_name_of_the_check_answers_for_both_faults() {
        assert_eq!(
            ReservedJsonKey::in_request_bytes(br#"{"a":1,"$serde_json::private::RawValue":1}"#),
            Some(JsonEntryFault::ReservedKey)
        );
        assert_eq!(
            ReservedJsonKey::in_request_bytes(arrays(MAX_JSON_NESTING + 1).as_bytes()),
            Some(JsonEntryFault::NestedTooDeep)
        );
        assert!(ReservedJsonKey::in_request_bytes(arrays(MAX_JSON_NESTING).as_bytes()).is_none());
    }

    #[test]
    fn each_phrase_names_its_fault_and_nothing_else() {
        assert_eq!(
            JsonEntryFault::ReservedKey.to_string(),
            "a key that begins with `$serde_json::private::`, which is reserved"
        );
        assert_eq!(
            JsonEntryFault::NestedTooDeep.to_string(),
            format!("arrays and objects nested more than {MAX_JSON_NESTING} deep")
        );
    }
}
