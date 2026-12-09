//! Object keys the JSON layer reserves for itself, in JSON that comes from
//! outside.
//!
//! The JSON layer keeps object keys that begin with `$serde_json::private::`
//! for values of its own: an object keyed that way is not read back as the
//! object it is.
//!
//! The check is the walk that tool-call arguments are checked with
//! ([`crate::ToolArgumentsRefusal`]): one pass over the bytes, without
//! recursion and without the JSON layer.

/// JSON that uses an object key that begins with `$serde_json::private::`,
/// at any depth and at any place among the keys of its object.
///
/// It holds nothing of the JSON it was found in.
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
        }
        for text in TEXTS_WITHOUT_A_RESERVED_KEY {
            assert_eq!(
                ReservedJsonKey::in_request_bytes(text.as_bytes()),
                None,
                "{text}"
            );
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
}
