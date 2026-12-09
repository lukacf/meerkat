//! Object keys the JSON layer reserves for itself, in JSON that comes from
//! outside.
//!
//! The JSON layer keeps object keys that begin with `$serde_json::private::`
//! for values of its own: an object keyed that way is not read back as the
//! object it is. A value that holds such a key and is stored is replaced on
//! its way back, or cannot be read back at all. JSON from outside is checked
//! for such a key where it enters, before it is parsed: a request at a
//! surface, an input at the runtime's admission, and what a model or a tool
//! server writes that is kept as a free value. What a provider returns for a
//! tool it runs itself cannot be refused, since the turn it belongs to has
//! happened: such content is kept as its JSON text
//! ([`ReservedJsonKey::keep_provider_tool_content_as_text`]).
//!
//! The check is the walk that tool-call arguments are checked with
//! ([`crate::ToolArgumentsRefusal`]): one pass over the text or the value,
//! without recursion and without the JSON layer.

use std::fmt;

use serde::Serialize;
use serde_json::Value;

use crate::types::ServerToolKind;

/// The namespace of object keys the JSON layer reserves for itself.
pub const RESERVED_JSON_KEY_NAMESPACE: &str = "$serde_json::private::";

/// JSON that uses an object key that begins with
/// [`RESERVED_JSON_KEY_NAMESPACE`], at any depth and at any place among the
/// keys of its object.
///
/// It holds nothing of the JSON it was found in. Its `Display` is a phrase
/// that follows "uses": "a key that begins with `$serde_json::private::`,
/// which is reserved".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReservedJsonKey;

impl ReservedJsonKey {
    /// In the bytes of a request as it arrived. A key counts as written,
    /// with its escapes resolved. The bytes are walked as they are, valid
    /// JSON or not: the reader that takes them next refuses what is not
    /// JSON.
    pub fn in_request_bytes(bytes: &[u8]) -> Option<Self> {
        crate::tool_arguments_refusal::json_bytes_use_reserved_key(bytes).then_some(Self)
    }

    /// In JSON text ([`Self::in_request_bytes`]).
    pub fn in_json_text(text: &str) -> Option<Self> {
        Self::in_request_bytes(text.as_bytes())
    }

    /// In a JSON value.
    pub fn in_json_value(value: &Value) -> Option<Self> {
        crate::tool_arguments_refusal::value_uses_reserved_key(value).then_some(Self)
    }

    /// In a typed value as it would be written as JSON text, so that every
    /// free value it holds is walked without a list of its members. A value
    /// that cannot be written as JSON holds none: nothing of it can be
    /// stored as JSON either.
    pub fn in_serialized<T: Serialize + ?Sized>(value: &T) -> Option<Self> {
        let text = serde_json::to_vec(value).ok()?;
        Self::in_request_bytes(&text)
    }

    /// Keep provider tool content that uses such a key as its JSON text.
    ///
    /// The content of a tool that a provider runs itself is kept with the
    /// session as a free value, and it is written by the provider or, for
    /// such a tool's input, by the model. With such a key the value would
    /// not be read back as it was written. It is replaced by the JSON text
    /// it is written as, in a string: nothing of it is lost, and whatever
    /// reads the session later finds a string.
    ///
    /// Returns the size of that text in bytes when the content was
    /// replaced, and `None` when it holds no such key. It logs nothing:
    /// [`Self::warn_provider_tool_content_kept_as_text`] is the warning
    /// for it.
    pub fn keep_provider_tool_content_as_text(
        content: &mut Value,
    ) -> Result<Option<usize>, serde_json::Error> {
        if Self::in_json_value(content).is_none() {
            return Ok(None);
        }
        let text = serde_json::to_string(content)?;
        let content_bytes = text.len();
        *content = Value::String(text);
        Ok(Some(content_bytes))
    }

    /// Log that provider tool content was kept as its JSON text
    /// ([`Self::keep_provider_tool_content_as_text`]): the kind of tool and
    /// the size of the text, and nothing that the provider or the model
    /// wrote.
    pub fn warn_provider_tool_content_kept_as_text(kind: &ServerToolKind, content_bytes: usize) {
        let tool = match kind {
            ServerToolKind::WebSearch => "web_search",
            ServerToolKind::GoogleSearch => "google_search",
            ServerToolKind::ProviderNative { .. } => "provider_native",
        };
        tracing::warn!(
            tool,
            content_bytes,
            "provider tool content uses a key the JSON layer reserves for itself; it is kept \
             as its JSON text"
        );
    }
}

impl fmt::Display for ReservedJsonKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a key that begins with `{RESERVED_JSON_KEY_NAMESPACE}`, which is reserved"
        )
    }
}

impl std::error::Error for ReservedJsonKey {}

/// The walk for a reserved key over JSON text that arrives in pieces: a
/// request body read as a stream.
///
/// Fed the pieces of a text in order, it answers as
/// [`ReservedJsonKey::in_request_bytes`] answers for the whole text,
/// wherever the text is cut. Between the pieces it keeps one entry for each
/// array or object that is open and its place inside a string, and nothing
/// of the text.
#[derive(Debug, Default)]
pub struct ReservedJsonKeyWalk(crate::tool_arguments_refusal::ReservedKeyWalk);

impl ReservedJsonKeyWalk {
    /// A walk at the start of a text.
    pub fn new() -> Self {
        Self::default()
    }

    /// Walk the next piece. `Some` once a reserved key was read, in this
    /// piece or in an earlier one.
    pub fn feed(&mut self, bytes: &[u8]) -> Option<ReservedJsonKey> {
        self.0.feed(bytes).then_some(ReservedJsonKey)
    }
}

/// Why a tool's result is not kept with its session.
///
/// A tool's structured data is kept as JSON text and is written in a
/// canonical form. Data in which an object uses a reserved key is not read
/// back as it was written, and some such data cannot be written in that
/// form at all; neither can data nested deeper than the JSON layer reads a
/// value. A tool that a host writes can hand over such data.
/// The tool has run by the time its result is seen, so its call is answered
/// with a tool error that says the result was not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnkeptToolResult {
    /// Its structured data uses a reserved key.
    ReservedKey(ReservedJsonKey),
    /// Its structured data cannot be written in the canonical form.
    NotWritable,
}

impl UnkeptToolResult {
    /// What keeps `result` from being kept, where something does.
    pub(crate) fn of(result: &crate::types::ToolResult) -> Option<Self> {
        result.content.iter().find_map(|block| {
            let data = block.structured_data()?;
            if let Some(found) = ReservedJsonKey::in_json_text(data.get()) {
                return Some(Self::ReservedKey(found));
            }
            crate::types::canonicalize_raw_json(data)
                .is_err()
                .then_some(Self::NotWritable)
        })
    }

    /// The tool error that answers the call in the result's place.
    pub(crate) fn into_tool_error(self) -> crate::error::ToolError {
        crate::error::ToolError::Other(self.to_string())
    }
}

impl fmt::Display for UnkeptToolResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReservedKey(found) => write!(
                f,
                "Tool result was not kept: its structured data uses {found}. This does not \
                 undo any entered tool execution."
            ),
            Self::NotWritable => f.write_str(
                "Tool result was not kept: its structured data cannot be written as the JSON a \
                 session keeps. This does not undo any entered tool execution.",
            ),
        }
    }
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

    #[test]
    fn a_reserved_key_is_found_in_request_bytes_wherever_it_stands() {
        for text in texts_with_a_reserved_key() {
            assert_eq!(
                ReservedJsonKey::in_request_bytes(text.as_bytes()),
                Some(ReservedJsonKey),
                "{text}"
            );
            assert_eq!(
                ReservedJsonKey::in_json_text(&text),
                Some(ReservedJsonKey),
                "{text}"
            );
        }
        for text in TEXTS_WITHOUT_A_RESERVED_KEY {
            assert_eq!(
                ReservedJsonKey::in_request_bytes(text.as_bytes()),
                None,
                "{text}"
            );
            assert_eq!(ReservedJsonKey::in_json_text(text), None, "{text}");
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
            ReservedJsonKey::in_request_bytes(&bytes),
            Some(ReservedJsonKey)
        );

        let mut without = br#"{"skipped":""#.to_vec();
        without.extend_from_slice(&[0xff, 0xfe]);
        without.extend_from_slice(br#"","kept":{"a":1}}"#);
        assert_eq!(ReservedJsonKey::in_request_bytes(&without), None);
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
                ReservedJsonKey::in_json_value(&free),
                Some(ReservedJsonKey),
                "{free:?}"
            );
            let first = Carrier {
                name: "x",
                free: free.clone(),
                list: Vec::new(),
            };
            assert_eq!(
                ReservedJsonKey::in_serialized(&first),
                Some(ReservedJsonKey),
                "{free:?}"
            );
            let listed = Carrier {
                name: "x",
                free: Value::Null,
                list: vec![serde_json::json!(1), free.clone()],
            };
            assert_eq!(
                ReservedJsonKey::in_serialized(&listed),
                Some(ReservedJsonKey),
                "{free:?}"
            );
        }

        for text in TEXTS_WITHOUT_A_RESERVED_KEY {
            let free: Value = serde_json::from_str(text).expect("the text parses");
            assert_eq!(ReservedJsonKey::in_json_value(&free), None, "{text}");
            let carrier = Carrier {
                name: "$serde_json::private::RawValue",
                free,
                list: vec![serde_json::json!("$serde_json::private::RawValue")],
            };
            assert_eq!(ReservedJsonKey::in_serialized(&carrier), None, "{text}");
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
            ReservedJsonKey::in_serialized(&keyed),
            Some(ReservedJsonKey)
        );

        let as_a_value = Labelled {
            labels: std::collections::BTreeMap::from([(
                "team".to_string(),
                "$serde_json::private::RawValue".to_string(),
            )]),
        };
        assert_eq!(ReservedJsonKey::in_serialized(&as_a_value), None);
    }

    /// A value that cannot be written as JSON holds no such key: a map
    /// keyed by something that is no string is one.
    #[test]
    fn a_value_that_cannot_be_written_as_json_holds_none() {
        let unwritable = std::collections::BTreeMap::from([((1_u8, 2_u8), "x")]);
        assert!(serde_json::to_vec(&unwritable).is_err());
        assert_eq!(ReservedJsonKey::in_serialized(&unwritable), None);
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
                ReservedJsonKey::keep_provider_tool_content_as_text(&mut kept)
                    .expect("a value is written as text"),
                Some(written.len()),
                "{content}"
            );
            assert_eq!(kept, Value::String(written.clone()), "{content}");
            // A second pass finds a string and leaves it.
            assert_eq!(
                ReservedJsonKey::keep_provider_tool_content_as_text(&mut kept)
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
                ReservedJsonKey::keep_provider_tool_content_as_text(&mut kept)
                    .expect("a value without the key is left as it is"),
                None,
                "{text}"
            );
            assert_eq!(kept, content, "{text}");
        }
    }

    #[test]
    fn the_phrase_names_the_namespace_and_nothing_else() {
        assert_eq!(
            ReservedJsonKey.to_string(),
            "a key that begins with `$serde_json::private::`, which is reserved"
        );
    }
}
