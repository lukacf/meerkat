//! Tool-call arguments that are refused where they enter a session.
//!
//! The JSON layer reserves object keys that begin with
//! `$serde_json::private::` for values of its own: an object keyed that way
//! is not read back as the object it is. Arguments that use such a key, at
//! any depth, are refused where they enter: the call is not dispatched,
//! nothing of the arguments is stored, and the call is answered with an
//! invalid-arguments tool error. A call staged before a restart whose staged
//! arguments are refused when its run is resumed is answered as a call
//! whose outcome is unknown instead: the run that staged it may have
//! dispatched it.
//!
//! The check reads arguments as they are held, a JSON value or JSON text,
//! and builds no JSON value of them. A refusal holds nothing of the
//! arguments it refuses but their size.

use std::fmt;
use std::io;

use serde_json::Value;
use serde_json::value::RawValue;

/// The namespace of object keys the JSON layer reserves for itself.
const RESERVED_KEY_NAMESPACE: &str = crate::reserved_json_key::RESERVED_JSON_KEY_NAMESPACE;

/// Why a tool call's arguments were refused where they entered the session.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ToolArgumentsRefusal {
    /// An object in the arguments uses a key in the namespace the JSON layer
    /// reserves for itself.
    ReservedKey,
    /// The arguments could not be written as JSON text.
    NotJson,
}

impl ToolArgumentsRefusal {
    /// The refusal of arguments held as a JSON value: `Some` when an object
    /// in them, at any depth, uses a reserved key.
    pub fn of_value(arguments: &Value) -> Option<Self> {
        value_uses_reserved_key(arguments).then_some(Self::ReservedKey)
    }

    /// The refusal of arguments held as JSON text: `Some` when an object in
    /// them, at any depth and at any place among its keys, uses a reserved
    /// key. A key counts as written, with its escapes resolved.
    pub fn of_raw_json(arguments: &RawValue) -> Option<Self> {
        json_text_uses_reserved_key(arguments.get()).then_some(Self::ReservedKey)
    }

    /// The reason of the uncertain outcome that answers a staged call when
    /// the run that staged it is resumed and its staged arguments are
    /// refused. The run before the restart may have dispatched the call, so
    /// the reason says what was found and that the call was not run again,
    /// and nothing of whether it ran before.
    pub(crate) fn interrupted_staged_call_reason(&self) -> String {
        format!(
            "a host restart interrupted this call, and when the run resumed it was refused ({}). \
             It was not run again; whether it took effect before the restart is unknown",
            Finding(self)
        )
    }
}

/// What a refusal found in the arguments, without what became of the call.
struct Finding<'a>(&'a ToolArgumentsRefusal);

impl fmt::Display for Finding<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            ToolArgumentsRefusal::ReservedKey => write!(
                f,
                "the arguments use an object key that begins with `{RESERVED_KEY_NAMESPACE}`, \
                 which is reserved and cannot be passed to a tool"
            ),
            ToolArgumentsRefusal::NotJson => {
                f.write_str("the arguments could not be written as JSON")
            }
        }
    }
}

impl fmt::Display for ToolArgumentsRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}; the call was not run", Finding(self))
    }
}

impl std::error::Error for ToolArgumentsRefusal {}

/// One tool call whose arguments were refused where they entered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedToolArguments {
    tool_use_id: String,
    refusal: ToolArgumentsRefusal,
    arguments_bytes: usize,
}

impl RefusedToolArguments {
    /// The call `tool_use_id`, refused for `refusal`. `arguments_bytes` is
    /// the size of the refused arguments as JSON text.
    pub fn new(
        tool_use_id: impl Into<String>,
        refusal: ToolArgumentsRefusal,
        arguments_bytes: usize,
    ) -> Self {
        Self {
            tool_use_id: tool_use_id.into(),
            refusal,
            arguments_bytes,
        }
    }

    /// The call `tool_use_id` as refused, when its arguments, held as a JSON
    /// value, are ([`ToolArgumentsRefusal::of_value`]).
    pub fn of_value(tool_use_id: &str, arguments: &Value) -> Option<Self> {
        let refusal = ToolArgumentsRefusal::of_value(arguments)?;
        Some(Self::new(tool_use_id, refusal, json_text_len(arguments)))
    }

    /// The call `tool_use_id` as refused, when its arguments, held as JSON
    /// text, are ([`ToolArgumentsRefusal::of_raw_json`]).
    pub fn of_raw_json(tool_use_id: &str, arguments: &RawValue) -> Option<Self> {
        let refusal = ToolArgumentsRefusal::of_raw_json(arguments)?;
        Some(Self::new(tool_use_id, refusal, arguments.get().len()))
    }

    /// The call `tool_use_id` as refused because its arguments, held as a
    /// JSON value, could not be written as JSON text.
    pub fn not_json(tool_use_id: &str, arguments: &Value) -> Self {
        Self::new(
            tool_use_id,
            ToolArgumentsRefusal::NotJson,
            json_text_len(arguments),
        )
    }

    /// The id of the refused call.
    pub fn tool_use_id(&self) -> &str {
        &self.tool_use_id
    }

    /// Why its arguments were refused.
    pub fn refusal(&self) -> &ToolArgumentsRefusal {
        &self.refusal
    }

    /// The size in bytes of the refused arguments as JSON text.
    pub fn arguments_bytes(&self) -> usize {
        self.arguments_bytes
    }

    /// Write the one log line of this refusal: the fact and the size of the
    /// refused arguments, and nothing of the arguments themselves.
    pub(crate) fn log(&self) {
        tracing::warn!(
            arguments_bytes = self.arguments_bytes,
            reason = %self.refusal,
            "refused the arguments of a tool call where they entered; the call is answered \
             with a tool error"
        );
    }

    pub(crate) fn into_parts(self) -> (String, ToolArgumentsRefusal) {
        (self.tool_use_id, self.refusal)
    }
}

/// Whether an object in `value`, at any depth, has a reserved key. Walked
/// without recursion.
pub(crate) fn value_uses_reserved_key(value: &Value) -> bool {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Value::Object(entries) => {
                for (key, value) in entries {
                    if key.starts_with(RESERVED_KEY_NAMESPACE) {
                        return true;
                    }
                    pending.push(value);
                }
            }
            Value::Array(items) => pending.extend(items),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
        }
    }
    false
}

/// Whether an object in `text`, at any depth, has a reserved key, each key
/// taken as written with its escapes resolved.
///
/// One pass over the bytes, without recursion and without the JSON layer, so
/// the answer does not depend on how that layer is built or on what it does
/// with a reserved key. In JSON text the strings this takes for keys are
/// exactly the object keys: a string is a key when it follows the `{` of its
/// object, or a `,` directly inside an object. Text that is not JSON is
/// walked the same way; the reader that takes the text next refuses it.
fn json_text_uses_reserved_key(text: &str) -> bool {
    json_bytes_use_reserved_key(text.as_bytes())
}

/// [`json_text_uses_reserved_key`] for the bytes of JSON text as it arrived.
/// The walk reads bytes only, so bytes that are not UTF-8 are walked like
/// any others.
pub(crate) fn json_bytes_use_reserved_key(bytes: &[u8]) -> bool {
    // One entry per open array or object: whether it is an object.
    let mut open: Vec<bool> = Vec::new();
    let mut key_expected = false;
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        at += 1;
        match byte {
            b'{' => {
                open.push(true);
                key_expected = true;
            }
            b'[' => {
                open.push(false);
                key_expected = false;
            }
            b'}' | b']' => {
                open.pop();
                key_expected = false;
            }
            b',' => key_expected = open.last().copied().unwrap_or(false),
            b'"' => {
                let (after, reserved) = walk_string(bytes, at, key_expected);
                if reserved {
                    return true;
                }
                at = after;
                key_expected = false;
            }
            _ => {}
        }
    }
    false
}

/// Walk the string whose first byte after the opening quote is at `at`.
/// Yields the index after its closing quote, or, for a key that begins with
/// the reserved namespace, `true` as soon as the namespace is read.
fn walk_string(bytes: &[u8], mut at: usize, is_key: bool) -> (usize, bool) {
    let namespace = RESERVED_KEY_NAMESPACE.as_bytes();
    // How much of the namespace the key has matched; `None` once it differs.
    let mut matched = is_key.then_some(0_usize);
    loop {
        let Some(&byte) = bytes.get(at) else {
            return (at, false);
        };
        at += 1;
        // The character at this place of the string, where it can be one of
        // the namespace: a plain byte, or a `u` escape of four hex digits.
        // Every other escape stands for a character the namespace lacks.
        let unit = match byte {
            b'"' => return (at, false),
            b'\\' => {
                let Some(&escape) = bytes.get(at) else {
                    return (at, false);
                };
                at += 1;
                if escape == b'u' {
                    let unit = bytes.get(at..at.saturating_add(4)).and_then(hex_unit);
                    at = at.saturating_add(4).min(bytes.len());
                    unit
                } else {
                    None
                }
            }
            plain => Some(u16::from(plain)),
        };
        if let Some(count) = matched {
            matched = match (namespace.get(count), unit) {
                (Some(&expected), Some(unit)) if unit == u16::from(expected) => Some(count + 1),
                _ => None,
            };
            if matched == Some(namespace.len()) {
                return (at, true);
            }
        }
    }
}

/// The UTF-16 unit four hex digits stand for.
fn hex_unit(digits: &[u8]) -> Option<u16> {
    let mut unit = 0_u16;
    for &digit in digits {
        let value = match digit {
            b'0'..=b'9' => digit - b'0',
            b'a'..=b'f' => digit - b'a' + 10,
            b'A'..=b'F' => digit - b'A' + 10,
            _ => return None,
        };
        unit = (unit << 4) | u16::from(value);
    }
    Some(unit)
}

/// The walk of [`json_bytes_use_reserved_key`] for JSON text that arrives
/// in pieces: a request body read as a stream.
///
/// Fed the pieces of a text in order, it answers as the one-pass walk
/// answers for the whole text, wherever the text is cut: inside a key,
/// inside an escape, inside a character of several bytes. It is a walk of
/// its own beside the one-pass walk, which tool-call arguments are checked
/// with and which stays as it is; a row holds the two equal over a corpus
/// at every place a text can be cut.
///
/// What it keeps between the pieces: one entry for each array or object
/// that is open, whether a key is expected, and its place inside a string.
#[derive(Debug, Default)]
pub(crate) struct ReservedKeyWalk {
    /// One entry per open array or object: whether it is an object.
    open: Vec<bool>,
    key_expected: bool,
    /// The string the walk stands in, between its quotes.
    string: Option<StringWalk>,
    /// Set once a reserved key was read: the answer for every later piece.
    found: bool,
}

/// The walk's place inside a string.
#[derive(Debug)]
struct StringWalk {
    /// How much of the namespace a key has matched; `None` for a string
    /// that is no key, and for a key once it differs.
    matched: Option<usize>,
    escape: Escape,
}

/// The walk's place inside an escape of a string.
#[derive(Debug, Clone, Copy)]
enum Escape {
    /// Not in an escape.
    No,
    /// Behind a backslash.
    Begun,
    /// Behind `\u`: how many of the four places that follow were read, and
    /// the unit they stand for while each of them was a hex digit. The
    /// four places are taken whatever they hold, as the one-pass walk
    /// takes them.
    Unit { read: u8, unit: Option<u16> },
}

impl ReservedKeyWalk {
    /// Walk the next piece of the text. `true` once a reserved key was
    /// read, in this piece or in an earlier one.
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> bool {
        if self.found {
            return true;
        }
        let namespace = RESERVED_KEY_NAMESPACE.as_bytes();
        for &byte in bytes {
            let Some(string) = self.string.as_mut() else {
                match byte {
                    b'{' => {
                        self.open.push(true);
                        self.key_expected = true;
                    }
                    b'[' => {
                        self.open.push(false);
                        self.key_expected = false;
                    }
                    b'}' | b']' => {
                        self.open.pop();
                        self.key_expected = false;
                    }
                    b',' => self.key_expected = self.open.last().copied().unwrap_or(false),
                    b'"' => {
                        self.string = Some(StringWalk {
                            matched: self.key_expected.then_some(0),
                            escape: Escape::No,
                        });
                    }
                    _ => {}
                }
                continue;
            };
            // The character at this place of the string, where it can be
            // one of the namespace: a plain byte, or a `u` escape of four
            // hex digits. Every other escape stands for a character the
            // namespace lacks.
            let unit = match string.escape {
                Escape::No => match byte {
                    b'"' => {
                        self.string = None;
                        self.key_expected = false;
                        continue;
                    }
                    b'\\' => {
                        string.escape = Escape::Begun;
                        continue;
                    }
                    plain => Some(u16::from(plain)),
                },
                Escape::Begun => {
                    if byte == b'u' {
                        string.escape = Escape::Unit {
                            read: 0,
                            unit: Some(0),
                        };
                        continue;
                    }
                    string.escape = Escape::No;
                    None
                }
                Escape::Unit { read, unit } => {
                    let unit = match (unit, hex_digit(byte)) {
                        (Some(unit), Some(digit)) => Some((unit << 4) | u16::from(digit)),
                        _ => None,
                    };
                    if read < 3 {
                        string.escape = Escape::Unit {
                            read: read + 1,
                            unit,
                        };
                        continue;
                    }
                    string.escape = Escape::No;
                    unit
                }
            };
            if let Some(count) = string.matched {
                string.matched = match (namespace.get(count), unit) {
                    (Some(&expected), Some(unit)) if unit == u16::from(expected) => Some(count + 1),
                    _ => None,
                };
                if string.matched == Some(namespace.len()) {
                    self.found = true;
                    return true;
                }
            }
        }
        false
    }
}

/// The value of one hex digit.
fn hex_digit(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

/// The size in bytes of `value` written as JSON text.
fn json_text_len(value: &Value) -> usize {
    struct Count(usize);
    impl io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self.0.saturating_add(bytes.len());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    // The count is of what was written, whether or not the write ended well.
    let _ = serde_json::to_writer(&mut count, value);
    count.0
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const TOKEN: &str = "$serde_json::private::RawValue";

    fn raw(text: &str) -> Box<RawValue> {
        RawValue::from_string(text.to_string()).expect("the text is JSON the layer carries")
    }

    /// One character of a key, written as a `u` escape. Built here so that
    /// this file holds no such escape itself.
    fn escaped(character: char, upper: bool) -> String {
        let hex = format!("{:04x}", u32::from(character));
        let hex = if upper { hex.to_uppercase() } else { hex };
        ["\\", "u", &hex].concat()
    }

    /// Arguments without a reserved key are not refused, in either form:
    /// the namespace inside a string value or inside a longer key is no
    /// reserved key, and neither is text of a string value that looks like
    /// an object with one, nor a string that follows a comma inside an
    /// array, also right after an object that closed there.
    #[test]
    fn arguments_without_a_reserved_key_are_not_refused() {
        for text in [
            "{}",
            r#"{"path":"notes.txt","lines":[1,2.5,null,true,-3e2],"nested":{"deep":[{"k":"v"}]}}"#,
            r#"{"note":"$serde_json::private::RawValue"}"#,
            r#"{"my$serde_json::private::RawValue":1}"#,
            r#"{"$serde_json::private:":1,"$serde_json::privat":2}"#,
            r#"{"note":"}{\"$serde_json::private::RawValue\":1,\\","list":["$serde_json::private::RawValue"]}"#,
            r#"[["$serde_json::private::RawValue","x"],{"a":["$serde_json::private::RawValue"]}]"#,
            r#"["x","$serde_json::private::RawValue"]"#,
            r#"{"list":["x","$serde_json::private::RawValue"],"b":1}"#,
            r#"[{"a":1},"$serde_json::private::RawValue"]"#,
        ] {
            assert!(!json_text_uses_reserved_key(text), "{text}");
            assert_eq!(
                ToolArgumentsRefusal::of_raw_json(&raw(text)),
                None,
                "{text}"
            );
            let value: Value = serde_json::from_str(text).expect("the text parses");
            assert_eq!(ToolArgumentsRefusal::of_value(&value), None, "{text}");
        }
    }

    /// A reserved key is found in text wherever it is: first or later among
    /// the keys of its object, at any depth, inside an array, after a string
    /// that holds quotes and braces, after an array or an object that closed
    /// in its object, and under any name in the namespace.
    #[test]
    fn a_reserved_key_in_json_text_is_refused_wherever_it_is() {
        for text in [
            r#"{"$serde_json::private::RawValue":"{}"}"#,
            r#"{"a":1,"$serde_json::private::RawValue":"{}"}"#,
            r#"{ "a" : 1 , "$serde_json::private::RawValue" : "{}" }"#,
            r#"{"a":{"b":[0,{"c":true,"$serde_json::private::RawValue":1}]}}"#,
            r#"{"a":"}\"{","$serde_json::private::RawValue":1}"#,
            r#"[1,[2,{"$serde_json::private::RawValue":1}]]"#,
            r#"{"a":1,"$serde_json::private::Number":"1"}"#,
            r#"{"a":1,"$serde_json::private::RawValueAndMore":"{}"}"#,
            r#"{"a":1,"$serde_json::private::":0}"#,
            r#"{"a":[1],"$serde_json::private::RawValue":1}"#,
            r#"{"a":[[1],[2,3]],"b":{"c":[]},"$serde_json::private::RawValue":1}"#,
        ] {
            assert!(json_text_uses_reserved_key(text), "{text}");
        }
        // The same through the public form, for text the layer carries.
        assert_eq!(
            ToolArgumentsRefusal::of_raw_json(&raw(
                r#"{"a":1,"$serde_json::private::RawValue":"{}"}"#
            )),
            Some(ToolArgumentsRefusal::ReservedKey)
        );
    }

    /// What the JSON layer itself does with its own token as the first key
    /// of an object, which is why such an object never reaches a check as a
    /// value or as carried text: read as a value, the object is replaced by
    /// the JSON its string holds, or the read fails; as text to carry, it is
    /// refused, also when it is captured inside a larger document.
    #[test]
    fn the_json_layer_reads_its_own_token_as_a_first_key_itself() {
        let replaced = format!("{{\"{TOKEN}\":\"{{\\\"path\\\":\\\"notes.txt\\\"}}\"}}");
        assert_eq!(
            serde_json::from_str::<Value>(&replaced).expect("the layer reads the string"),
            serde_json::json!({ "path": "notes.txt" })
        );
        let not_a_string = format!("{{\"{TOKEN}\":5}}");
        assert!(serde_json::from_str::<Value>(&not_a_string).is_err());
        for text in [replaced, not_a_string] {
            assert!(RawValue::from_string(text.clone()).is_err(), "{text}");
            assert!(
                serde_json::from_str::<Box<RawValue>>(&text).is_err(),
                "{text}"
            );
            // The walk of this module does not depend on any of that.
            assert!(json_text_uses_reserved_key(&text), "{text}");
        }
    }

    /// A key counts as written, with its escapes resolved: a reserved key
    /// with any of its characters written as a `u` escape, in either case of
    /// the hex digits, is found like one written plainly. A key that only
    /// resembles the namespace through another escape is none.
    #[test]
    fn a_reserved_key_written_with_escapes_is_refused() {
        let dollar = escaped('$', false);
        let colon_lower = escaped(':', false);
        let colon_upper = escaped(':', true);
        let underscore = escaped('_', true);
        for key in [
            format!("{dollar}serde_json::private::RawValue"),
            format!("$serde_json{colon_lower}{colon_upper}private::RawValue"),
            format!("$serde{underscore}json::private{colon_upper}:RawValue"),
            TOKEN.chars().map(|c| escaped(c, false)).collect::<String>(),
        ] {
            for text in [
                format!("{{\"{key}\":\"{{}}\"}}"),
                format!("{{\"a\":1,\"{key}\":\"{{}}\"}}"),
                format!("{{\"a\":[{{\"b\":0,\"{key}\":1}}]}}"),
            ] {
                assert!(json_text_uses_reserved_key(&text), "{text}");
            }
        }
        for key in [
            // A newline escape where the namespace has its first colon.
            ["$serde_json", "\\", "n", ":private::RawValue"].concat(),
            // An escaped solidus is no dollar sign.
            ["\\", "/", "serde_json::private::RawValue"].concat(),
            // Four characters that are no hex digits.
            ["\\", "u", "00zz", "serde_json::private::RawValue"].concat(),
        ] {
            let text = format!("{{\"a\":1,\"{key}\":1}}");
            assert!(!json_text_uses_reserved_key(&text), "{text}");
        }
    }

    /// The walk agrees with the JSON layer on which strings are keys: for
    /// text with a reserved key that is not the first of its object, the
    /// value the layer reads has the key too.
    #[test]
    fn the_text_walk_and_the_value_walk_agree() {
        for (text, reserved) in [
            (r#"{"a":1,"$serde_json::private::RawValue":"{}"}"#, true),
            (r#"{"a":[{"b":0,"$serde_json::private::Other":1}]}"#, true),
            (r#"{"a":"$serde_json::private::RawValue"}"#, false),
            (
                r#"{"a":["$serde_json::private::RawValue",{"b":"c"}]}"#,
                false,
            ),
        ] {
            let value: Value = serde_json::from_str(text).expect("the text parses");
            assert_eq!(json_text_uses_reserved_key(text), reserved, "{text}");
            assert_eq!(
                ToolArgumentsRefusal::of_value(&value).is_some(),
                reserved,
                "{text}"
            );
        }
    }

    /// The same for arguments held as a value, where a reserved key can be
    /// the only key of its object.
    #[test]
    fn a_reserved_key_in_a_json_value_is_refused_wherever_it_is() {
        for value in [
            serde_json::json!({ TOKEN: "{}" }),
            serde_json::json!({ "a": 1, TOKEN: "{}" }),
            serde_json::json!({ "a": { "b": [0, { TOKEN: 1 }] } }),
            serde_json::json!([1, [2, { "$serde_json::private::Other": 1 }]]),
        ] {
            assert_eq!(
                ToolArgumentsRefusal::of_value(&value),
                Some(ToolArgumentsRefusal::ReservedKey),
                "{value:?}"
            );
        }
    }

    /// Text nested far deeper than the JSON reader goes is walked to its
    /// end: the walk does not recurse.
    #[test]
    fn deeply_nested_text_is_walked_to_its_end() {
        let depth = 200_000;
        let open = "[".repeat(depth);
        let close = "]".repeat(depth);
        let with_key = format!("{open}{{\"a\":1,\"{TOKEN}\":1}}{close}");
        let without = format!("{open}{{\"a\":1}}{close}");
        assert!(json_text_uses_reserved_key(&with_key));
        assert!(!json_text_uses_reserved_key(&without));
    }

    /// Text that is not JSON is walked without a fault, whatever it is.
    #[test]
    fn text_that_is_not_json_is_walked_without_a_fault() {
        let lone_escape = ["{\"a", "\\"].concat();
        let cut_escape = ["{\"", "\\", "u", "00"].concat();
        for text in [
            "",
            "\"",
            "{\"a",
            lone_escape.as_str(),
            cut_escape.as_str(),
            "}}}}]]",
            "{,,,\"a\"",
            "{\"a\":1,",
        ] {
            let _ = json_text_uses_reserved_key(text);
        }
        // A key cut off inside the namespace is no reserved key; one cut off
        // after it is.
        assert!(!json_text_uses_reserved_key("{\"$serde_json::priv"));
        assert!(json_text_uses_reserved_key("{\"$serde_json::private::"));
    }

    /// A refusal says what was refused and holds nothing of the arguments
    /// but their size: neither a value of them nor the key that was found.
    #[test]
    fn a_refusal_names_the_namespace_and_holds_nothing_of_the_arguments() {
        let arguments = serde_json::json!({
            "path": "private-notes.txt",
            "$serde_json::private::RawValueWithATail": "{}",
        });
        let refused = RefusedToolArguments::of_value("call-1", &arguments)
            .expect("the arguments use a reserved key");
        assert_eq!(refused.tool_use_id(), "call-1");
        assert_eq!(refused.refusal(), &ToolArgumentsRefusal::ReservedKey);
        assert_eq!(
            refused.arguments_bytes(),
            serde_json::to_string(&arguments)
                .expect("a value is written as text")
                .len()
        );
        let said = format!("{} {refused:?}", refused.refusal());
        assert!(said.contains("`$serde_json::private::`"), "{said}");
        assert!(!said.contains("private-notes"), "{said}");
        assert!(!said.contains("WithATail"), "{said}");

        let text = raw(r#"{"path":"private-notes.txt","$serde_json::private::RawValue":"{}"}"#);
        let refused = RefusedToolArguments::of_raw_json("call-2", &text)
            .expect("the arguments use a reserved key");
        assert_eq!(refused.arguments_bytes(), text.get().len());
        assert_eq!(
            RefusedToolArguments::of_raw_json("call-3", &raw("{}")),
            None
        );
        assert_eq!(
            RefusedToolArguments::of_value("call-3", &serde_json::json!({})),
            None
        );

        let not_json = RefusedToolArguments::not_json("call-4", &serde_json::json!({ "a": 1 }));
        assert_eq!(not_json.refusal(), &ToolArgumentsRefusal::NotJson);
        assert_eq!(not_json.arguments_bytes(), r#"{"a":1}"#.len());
        assert!(
            not_json
                .refusal()
                .to_string()
                .contains("could not be written as JSON")
        );
    }

    /// The walk that takes its text in pieces answers as the one-pass walk
    /// answers for the whole text, wherever the text is cut. Each text of
    /// the corpus is fed whole, in two pieces at every place it can be cut,
    /// and one byte at a time. The corpus holds the key first, behind
    /// another key, at depth and inside an array; the key's escape forms,
    /// which a cut can split inside the escape; characters of several
    /// bytes, which a cut can split in two; keys that only resemble a
    /// reserved one; and texts that are no JSON, which both walks read the
    /// same way.
    #[test]
    fn the_walk_in_pieces_answers_as_the_one_pass_walk_wherever_a_text_is_cut() {
        // `KEY` stands for the layer's own key, `DOLLAR` and `COLON` for
        // those characters written as `u` escapes (lower and upper hex).
        let dollar = escaped('$', false);
        let colon = escaped(':', true);
        let text = |template: &str| {
            template
                .replace("KEY", TOKEN)
                .replace("DOLLAR", &dollar)
                .replace("COLON", &colon)
                .into_bytes()
        };
        let mut corpus: Vec<Vec<u8>> = vec![
            // The key in its places: first, behind another key, at depth,
            // inside an array, and under other names of the namespace.
            text(r#"{"KEY":"{}","item":"x"}"#),
            text(r#"{"item":"x","KEY":"{}"}"#),
            text(r#"{"a":{"b":{"c":[1,{"item":"x","KEY":1}]}}}"#),
            text(r#"[[[{"item":"x","$serde_json::private::Other":1}]]]"#),
            text(r#"{"item":[],"$serde_json::private::":1}"#),
            // Its escape forms: one character and several.
            text(r#"{"item":"x","DOLLARserde_json::private::RawValue":1}"#),
            text(r#"{"DOLLARserde_jsonCOLONCOLONprivateCOLONCOLONRawValue":1}"#),
            text(r#"{"a":[{"b":"c","DOLLARserde_json::privateCOLON:x":[]}]}"#),
            // An escape that stands for no character of the namespace.
            text(r#"{"\nKEY":1,"\\KEY":2,"\"KEY":3}"#),
            // Characters of several bytes around keys and in values.
            text(r#"{"é":"ü","日本":[1,"𝄞"],"KEY":"é"}"#),
            text(r#"{"éKEY":1,"名前":"KEY","𝄞":{"KEY":"日本"}}"#),
            text(r#"{"é":"ü","日本":[1,"𝄞"],"名前":"KEY"}"#),
            // Keys that only resemble a reserved one.
            text(r#"{"$serde_json":1,"$serde_json::private":2,"$serde_json::private:":3}"#),
            text(r#"{"$SERDE_JSON::PRIVATE::RawValue":4,"myKEY":5}"#),
            text(r#"{"text":"KEY","list":["$serde_json::private::",{"k":"v"},"KEY"]}"#),
            text(r#"{"note":"}{\"KEY\":1,\\","list":["KEY"]}"#),
            text(r#"{"DOLLARserde_json::privateCOLON":1,"DOLLARSERDE_JSON::private::x":2}"#),
            // Texts that are no JSON: cut short, with an escape cut short,
            // with brackets that do not match, with an escape whose four
            // places hold a quote.
            text(r#"{"item":"x","KEY"#),
            text(r#"{"item":"x","$serde_json::priv"#),
            text(r#"{"a":"\u00"#),
            text(r#"{"a\"#),
            text(r#"}}]{"KEY":1"#),
            text(r#"{"\u12"3KEY":1,"KEY":2}"#),
            text(r#"{"\u12"3KEY":1,"b":2}"#),
            Vec::new(),
        ];
        // Bytes that are not UTF-8, in front of a key and of none.
        for tail in [
            text(r#"","kept":{"a":1,"KEY":"{}"}}"#),
            text(r#"","kept":{"a":1}}"#),
        ] {
            let mut bytes = br#"{"skipped":""#.to_vec();
            bytes.extend_from_slice(&[0xff, 0xfe]);
            bytes.extend_from_slice(&tail);
            corpus.push(bytes);
        }

        let mut with_a_key = 0;
        let mut without = 0;
        for bytes in &corpus {
            let shown = String::from_utf8_lossy(bytes);
            let expected = json_bytes_use_reserved_key(bytes);
            if expected {
                with_a_key += 1;
            } else {
                without += 1;
            }

            let mut whole = ReservedKeyWalk::default();
            assert_eq!(whole.feed(bytes), expected, "fed whole: {shown}");
            assert_eq!(
                whole.feed(b""),
                expected,
                "the answer stays for a later piece: {shown}"
            );

            for cut in 0..=bytes.len() {
                let mut walk = ReservedKeyWalk::default();
                let in_the_first = walk.feed(&bytes[..cut]);
                let at_the_end = walk.feed(&bytes[cut..]);
                assert_eq!(at_the_end, expected, "cut at {cut}: {shown}");
                assert!(
                    !in_the_first || at_the_end,
                    "a key read in the first piece stays read, cut at {cut}: {shown}"
                );
            }

            let mut walk = ReservedKeyWalk::default();
            let mut found = false;
            for byte in bytes {
                found = walk.feed(std::slice::from_ref(byte));
            }
            assert_eq!(found, expected, "fed one byte at a time: {shown}");
        }
        assert!(
            with_a_key >= 10 && without >= 10,
            "the corpus holds texts of both kinds: {with_a_key} with a key, {without} without"
        );
    }
}
