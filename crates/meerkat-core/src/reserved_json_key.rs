//! Object keys the JSON layer reserves for itself, in JSON that comes from
//! outside.
//!
//! The JSON layer keeps object keys that begin with `$serde_json::private::`
//! for values of its own: an object keyed that way is not read back as the
//! object it is. A value that holds such a key and is stored is replaced on
//! its way back, or cannot be read back at all. JSON from outside is checked
//! for such a key where it enters, before it is parsed: a request at a
//! surface, an input at the runtime's admission, and what a model or a tool
//! server writes that is kept as a free value.
//!
//! The check is the walk that tool-call arguments are checked with
//! ([`crate::ToolArgumentsRefusal`]): one pass over the text or the value,
//! without recursion and without the JSON layer.

use std::fmt;

use serde::Serialize;
use serde_json::Value;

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

    #[test]
    fn the_phrase_names_the_namespace_and_nothing_else() {
        assert_eq!(
            ReservedJsonKey.to_string(),
            "a key that begins with `$serde_json::private::`, which is reserved"
        );
    }
}
