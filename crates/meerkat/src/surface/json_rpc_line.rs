//! A JSON-RPC line refused where it entered a surface, before the surface
//! parsed it, because it uses an object key the JSON layer reserves for
//! itself or nests arrays and objects deeper than a value is kept
//! ([`meerkat_core::JsonEntryFault`]).
//!
//! A surface that reads JSON-RPC lines asks [`RefusedJsonRpcLine::of`] for
//! each line it read and, for a refused line, writes
//! [`RefusedJsonRpcLine::answer`] where there is one. What answers the line
//! is read from it by a probe that reads its `id` and whether it has a
//! `method`, and skips every other member without building a value of it,
//! however deep that member nests.

use meerkat_core::JsonEntryFault;
use serde::Deserialize;
use serde_json::{Value, json};

/// The JSON-RPC code of an invalid request.
const INVALID_REQUEST: i64 = -32600;

/// The `id` of a JSON-RPC message: a number or a string.
#[derive(Deserialize)]
#[serde(untagged)]
enum LineId {
    Number(serde_json::Number),
    Text(String),
}

/// Whether a member is present, whatever its value.
#[derive(Default)]
struct Present(bool);

impl<'de> Deserialize<'de> for Present {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        serde::de::IgnoredAny::deserialize(deserializer)?;
        Ok(Self(true))
    }
}

/// The members that decide how a refused line is answered.
#[derive(Deserialize)]
struct LineProbe {
    #[serde(default)]
    id: Option<LineId>,
    #[serde(default)]
    method: Present,
}

/// What kind of JSON-RPC message a refused line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RefusedJsonRpcLineKind {
    /// It has a `method` and an `id`: it is answered under its id.
    Request,
    /// It has a `method` and no `id`: a notification gets no answer.
    Notification,
    /// It has no `method`: a response to a request this side sent.
    Response,
    /// Neither could be read: it is answered with a null id.
    Unreadable,
}

/// A JSON-RPC line refused for a reserved JSON key or for its nesting. It
/// holds the line's id and kind, and nothing else of the line.
#[derive(Debug, Clone, PartialEq)]
pub struct RefusedJsonRpcLine {
    id: Option<Value>,
    kind: RefusedJsonRpcLineKind,
    refusal: JsonEntryFault,
}

impl RefusedJsonRpcLine {
    /// The refusal of `line`: `Some` when the line uses a key that begins
    /// with `$serde_json::private::`, wherever the key stands, or when its
    /// arrays and objects nest deeper than
    /// [`meerkat_core::MAX_JSON_NESTING`], counted from the line's own
    /// root.
    pub fn of(line: &str) -> Option<Self> {
        let refusal = JsonEntryFault::in_json_text(line)?;
        let (id, kind) = match serde_json::from_str::<LineProbe>(line) {
            Ok(probe) => {
                let id = probe.id.map(|id| match id {
                    LineId::Number(number) => Value::Number(number),
                    LineId::Text(text) => Value::String(text),
                });
                let kind = match (probe.method.0, id.is_some()) {
                    (true, true) => RefusedJsonRpcLineKind::Request,
                    (true, false) => RefusedJsonRpcLineKind::Notification,
                    (false, _) => RefusedJsonRpcLineKind::Response,
                };
                (id, kind)
            }
            Err(_) => (None, RefusedJsonRpcLineKind::Unreadable),
        };
        Some(Self { id, kind, refusal })
    }

    /// What kind of message the line is.
    pub fn kind(&self) -> RefusedJsonRpcLineKind {
        self.kind
    }

    /// The line's `id`, a string or a number, when it has one.
    pub fn id(&self) -> Option<&Value> {
        self.id.as_ref()
    }

    /// Why the line was refused, as the message of its answer.
    pub fn message(&self) -> String {
        format!(
            "Invalid request: the message uses {}; it was not taken",
            self.refusal
        )
    }

    /// The JSON-RPC error that answers the line: under the line's own id
    /// for a request, with a null id for a line whose id and method could
    /// not be read, and none for a notification or a response.
    pub fn answer(&self) -> Option<Value> {
        let id = match self.kind {
            RefusedJsonRpcLineKind::Request => self.id.clone()?,
            RefusedJsonRpcLineKind::Unreadable => Value::Null,
            RefusedJsonRpcLineKind::Notification | RefusedJsonRpcLineKind::Response => return None,
        };
        Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": INVALID_REQUEST, "message": self.message() }
        }))
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The dollar sign as a `u` escape, built here so that this file holds
    /// no such escape itself.
    fn escaped_dollar() -> String {
        ["\\", "u", "0024"].concat()
    }

    fn objects_with_a_reserved_key() -> Vec<String> {
        let escaped = escaped_dollar();
        vec![
            r#"{"$serde_json::private::RawValue":"{}","item":"private-notes"}"#.to_string(),
            r#"{"$serde_json::private::RawValue":"{\"item\":\"private-notes\"}"}"#.to_string(),
            r#"{"item":"private-notes","$serde_json::private::RawValue":"{}"}"#.to_string(),
            format!(
                r#"{{"item":"private-notes","{escaped}serde_json::private::RawValue":"{{}}"}}"#
            ),
            r#"{"items":[1,{"item":"private-notes","$serde_json::private::Other":"x"}]}"#
                .to_string(),
        ]
    }

    /// A request line with such a key is answered as an invalid request
    /// under its own id, a number or a string, with the namespace named and
    /// nothing of the line.
    #[test]
    fn a_refused_request_is_answered_under_its_own_id() {
        for object in objects_with_a_reserved_key() {
            for (id_text, id) in [("7", json!(7)), (r#""req-7""#, json!("req-7"))] {
                let line = format!(
                    r#"{{"jsonrpc":"2.0","id":{id_text},"method":"tools/call","params":{{"name":"t","arguments":{object}}}}}"#
                );
                let refused = RefusedJsonRpcLine::of(&line).expect("the line is refused");
                assert_eq!(refused.kind(), RefusedJsonRpcLineKind::Request, "{line}");
                assert_eq!(refused.id(), Some(&id), "{line}");
                let answer = refused.answer().expect("a request is answered");
                assert_eq!(answer["id"], id, "{line}");
                assert_eq!(answer["error"]["code"], -32600, "{line}");
                let said = answer.to_string();
                assert!(
                    said.contains("a key that begins with `$serde_json::private::`"),
                    "{line}: {said}"
                );
                assert!(
                    !said.contains("private-notes") && !said.contains("RawValue"),
                    "{line}: {said}"
                );
            }
        }
    }

    /// A notification and a response get no answer; a line whose id and
    /// method cannot be read is answered with a null id.
    #[test]
    fn a_refused_notification_or_response_gets_no_answer() {
        let object = r#"{"item":"private-notes","$serde_json::private::RawValue":"{}"}"#;

        let notification = format!(r#"{{"jsonrpc":"2.0","method":"note","params":{object}}}"#);
        let refused = RefusedJsonRpcLine::of(&notification).expect("refused");
        assert_eq!(refused.kind(), RefusedJsonRpcLineKind::Notification);
        assert_eq!(refused.answer(), None);

        let response = format!(r#"{{"jsonrpc":"2.0","id":"cb-1","result":{object}}}"#);
        let refused = RefusedJsonRpcLine::of(&response).expect("refused");
        assert_eq!(refused.kind(), RefusedJsonRpcLineKind::Response);
        assert_eq!(refused.id(), Some(&json!("cb-1")));
        assert_eq!(refused.answer(), None);

        for unreadable in [
            format!("[{object}]"),
            format!(r#"{{"jsonrpc":"2.0","id":{object},"method":"m"}}"#),
            format!(r#"{{"id":1,"method":"m","params":{object}"#),
        ] {
            let refused = RefusedJsonRpcLine::of(&unreadable).expect("refused");
            assert_eq!(
                refused.kind(),
                RefusedJsonRpcLineKind::Unreadable,
                "{unreadable}"
            );
            let answer = refused.answer().expect("answered with a null id");
            assert_eq!(answer["id"], Value::Null, "{unreadable}");
            assert_eq!(answer["error"]["code"], -32600, "{unreadable}");
        }
    }

    /// A line that only resembles one with such a key is not refused.
    #[test]
    fn a_line_that_only_resembles_a_reserved_key_is_not_refused() {
        for object in [
            r#"{"$serde_json":1,"$serde_json::private":2,"$serde_json::private:":3}"#,
            r#"{"$SERDE_JSON::PRIVATE::RawValue":4}"#,
            r#"{"text":"$serde_json::private::RawValue","list":["$serde_json::private::"]}"#,
        ] {
            let line = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"m","params":{object}}}"#);
            assert_eq!(RefusedJsonRpcLine::of(&line), None, "{line}");
        }
    }

    /// A line whose arrays and objects nest deeper than a value is kept is
    /// refused like one with a reserved key: a request is answered as an
    /// invalid request under its own id, with the bound named and nothing
    /// of the line. The probe reads the id of a line however deep the line
    /// nests. A line nested to the bound is not refused.
    #[test]
    fn a_line_nested_past_the_bound_is_refused_under_its_own_id() {
        /// The deepest nesting of arrays and objects that is taken.
        const NESTING_BOUND: usize = meerkat_core::MAX_JSON_NESTING;

        /// A request line that nests `depth` deep: the line's object and
        /// arrays in its params.
        fn line_nested(depth: usize) -> String {
            format!(
                r#"{{"jsonrpc":"2.0","id":7,"method":"m","params":{}1{}}}"#,
                "[".repeat(depth - 1),
                "]".repeat(depth - 1)
            )
        }

        assert_eq!(RefusedJsonRpcLine::of(&line_nested(NESTING_BOUND)), None);
        for depth in [NESTING_BOUND + 1, 128, 100_000] {
            let refused = RefusedJsonRpcLine::of(&line_nested(depth))
                .unwrap_or_else(|| panic!("a line nested {depth} deep is refused"));
            assert_eq!(
                refused.kind(),
                RefusedJsonRpcLineKind::Request,
                "nested {depth} deep"
            );
            assert_eq!(refused.id(), Some(&json!(7)), "nested {depth} deep");
            let answer = refused.answer().expect("a request is answered");
            assert_eq!(answer["id"], json!(7), "nested {depth} deep");
            assert_eq!(answer["error"]["code"], -32600, "nested {depth} deep");
            let said = answer.to_string();
            assert!(
                said.contains(&format!(
                    "arrays and objects nested more than {NESTING_BOUND} deep"
                )),
                "nested {depth} deep: {said}"
            );
            assert!(!said.contains("[["), "nested {depth} deep: {said}");
        }
    }
}
