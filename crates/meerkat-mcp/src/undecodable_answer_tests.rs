//! A line from a stdio tool server that this host does not decode.
//!
//! Over stdio each line of a server is one message. A line whose JSON text
//! uses an object key in the namespace the JSON layer reserves for itself is
//! not decoded at all, and a line can fail to decode for other reasons. When
//! such a line is an answer whose request this host can tell (one `id` that
//! is an integer or a string, and no `method`), that request ends at once
//! with a fixed error: a tool call fails with a fixed text, nothing of the
//! line reaches its caller or a log, nothing is written back, and the
//! connection goes on serving. Any other line this host does not decode ends
//! no request: it is refused as before with a parse error written back, one
//! warning tells its size, and the request it may have been meant for ends
//! when its caller stops waiting.
//!
//! Every stdio row that waits runs with the clock paused: a wait that
//! nothing can end is over at once, and a wait that something ends takes no
//! time.
//!
//! The last part of the file states the same for an answer over streamable
//! HTTP and over legacy SSE, through the production clients against scripted
//! servers on real sockets, where the clock cannot be paused.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::McpConnection;
use crate::McpError;
use crate::stdio_diagnostics::{classify_initialize_error, classify_service_error};
use crate::transport::protected::{ProtectedMetadataState, ProtectedStdioTransport};
use meerkat_core::McpServerConfig;
use meerkat_core::mcp_attachment::McpStdioSetupFailureClass;
use rmcp::ServiceExt;
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::Transport;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};

/// What a request is told whose answer this host did not decode.
const FIXED_TEXT: &str = "this host could not read the server's answer to this request and discarded it; \
     this does not undo anything the request did";
/// A marker inside every line this host must not decode: nothing may show it.
const SENTINEL: &str = "undecoded-line-sentinel";
/// The namespace of object keys the JSON layer reserves for itself.
const RESERVED_NAMESPACE: &str = "$serde_json::private::";
/// The key in that namespace that the JSON layer reads as a value of its own.
const RESERVED_KEY: &str = "$serde_json::private::RawValue";
const SERVER: &str = "scripted";
/// How long a row waits for what must happen, on the paused clock.
const LIMIT: Duration = Duration::from_mins(1);
/// How long a caller in a row waits for a call that nothing ends.
const CALLERS_BOUND: Duration = Duration::from_secs(5);

/// One line of a server, without its line end.
type Line = Vec<u8>;

/// What stands under a reserved key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Member {
    /// A text that is no JSON: the JSON layer cannot read the object.
    NoJson,
    /// A text that is JSON: the JSON layer reads the object as that JSON.
    Json,
}

impl Member {
    const ALL: [Self; 2] = [Self::NoJson, Self::Json];

    /// The member as it stands in a line: a JSON string.
    fn text(self) -> String {
        match self {
            Self::NoJson => format!("\"{SENTINEL} is no JSON\""),
            Self::Json => format!("\"{{\\\"replaced\\\":\\\"{SENTINEL}\\\"}}\""),
        }
    }
}

/// Where an answer uses a reserved key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// The structured content is the keyed object.
    StructuredContent,
    /// The keyed object is a member of the structured content.
    UnderAMember,
    /// The keyed object is several levels down.
    AtDepth,
    /// The keyed object is an element of an array.
    InAnArray,
    /// The key stands behind another key of its object.
    BehindAnotherKey,
    /// The key's first character is written as a `u` escape.
    Escaped,
    /// Another name in the reserved namespace.
    OtherName,
    /// The metadata of a content entry is the keyed object.
    ContentMetadata,
    /// The data of an error answer is the keyed object.
    ErrorData,
}

impl Place {
    const ALL: [Self; 9] = [
        Self::StructuredContent,
        Self::UnderAMember,
        Self::AtDepth,
        Self::InAnArray,
        Self::BehindAnotherKey,
        Self::Escaped,
        Self::OtherName,
        Self::ContentMetadata,
        Self::ErrorData,
    ];

    /// The answer to the request `id` that uses a reserved key at this
    /// place, with `member` under the key.
    fn answer(self, member: Member, id: &Value) -> Line {
        let key = match self {
            // Built here so that this file holds no such escape itself.
            Self::Escaped => ["\"", "\\", "u", "0024", &RESERVED_KEY[1..], "\""].concat(),
            Self::OtherName => format!("\"{RESERVED_NAMESPACE}Other\""),
            _ => format!("\"{RESERVED_KEY}\""),
        };
        let member = member.text();
        let keyed = format!("{{{key}:{member}}}");
        let structured = |content: String| {
            format!("\"result\":{{\"content\":[],\"structuredContent\":{content}}}")
        };
        let body = match self {
            Self::StructuredContent | Self::Escaped | Self::OtherName => structured(keyed),
            Self::UnderAMember => structured(format!("{{\"report\":{keyed}}}")),
            Self::AtDepth => structured(format!("{{\"a\":{{\"b\":[{{\"c\":{keyed}}}]}}}}")),
            Self::InAnArray => structured(format!("{{\"items\":[1,{keyed}]}}")),
            Self::BehindAnotherKey => {
                structured(format!("{{\"title\":\"report\",{key}:{member}}}"))
            }
            Self::ContentMetadata => format!(
                "\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"report\",\"_meta\":{keyed}}}]}}"
            ),
            Self::ErrorData => {
                format!("\"error\":{{\"code\":-32000,\"message\":\"refused\",\"data\":{keyed}}}")
            }
        };
        answer(id, &body)
    }

    /// The name of the tool the scripted server answers that way.
    fn tool(self, member: Member) -> String {
        format!("{self:?}_{member:?}")
    }
}

/// The answer to the request `id` whose other members are `body`.
fn answer(id: &Value, body: &str) -> Line {
    format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},{body}}}").into_bytes()
}

/// An answer to the request `id` that every reader decodes.
fn plain_answer(id: &Value, text: &str) -> Line {
    answer(
        id,
        &format!("\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"{text}\"}}]}}"),
    )
}

/// Answers to the request `id` that use no reserved key and still cannot be
/// decoded, each with its name: a version marker that is not the protocol's,
/// a value nested deeper than the JSON layer reads one, and a string value
/// that is no UTF-8.
fn other_undecodable_answers(id: &Value) -> Vec<(&'static str, Line)> {
    let deep = format!("{}\"{SENTINEL}\"{}", "[".repeat(200), "]".repeat(200));
    let mut no_utf8 = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"{SENTINEL}"
    )
    .into_bytes();
    no_utf8.extend_from_slice(&[0xff, 0xfe]);
    no_utf8.extend_from_slice(b"\"}]}}");
    vec![
        (
            "wrong_version",
            format!(
                "{{\"jsonrpc\":\"1.0\",\"id\":{id},\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"{SENTINEL}\"}}]}}}}"
            )
            .into_bytes(),
        ),
        (
            "nested_too_deep",
            answer(
                id,
                &format!("\"result\":{{\"content\":[],\"structuredContent\":{{\"deep\":{deep}}}}}"),
            ),
        ),
        ("string_value_that_is_no_utf8", no_utf8),
    ]
}

/// Lines this host does not decode that are no answer with a readable id,
/// each with its name. `id` is the id of a request that is waiting. The
/// first is no JSON; those that follow are JSON objects that use a reserved
/// key, so none of them is decoded; the next six are JSON and no object, the
/// waiting request's id among them, alone and as the first element of an
/// array; the last is an answer written as an array (see
/// [`answer_as_an_array`]) whose result uses a reserved key.
fn lines_that_end_no_request(id: &Value) -> Vec<(&'static str, Line)> {
    let keyed = format!("{{\"{RESERVED_KEY}\":{}}}", Member::NoJson.text());
    let result = format!("\"result\":{{\"content\":[],\"structuredContent\":{keyed}}}");
    // The waiting request's id as the text under a reserved key: read as a
    // JSON value, this id member would be that id.
    let id_text = serde_json::to_string(&id.to_string()).unwrap();
    let line = |text: String| text.into_bytes();
    vec![
        ("no_json", line(format!("{SENTINEL} is no JSON"))),
        (
            "id_that_is_an_object",
            line(format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{{\"n\":{id}}},{result}}}"
            )),
        ),
        (
            "id_that_is_an_object_under_a_reserved_key",
            line(format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{{\"{RESERVED_KEY}\":{id_text}}},\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"{SENTINEL}\"}}]}}}}"
            )),
        ),
        (
            "id_that_is_null",
            line(format!("{{\"jsonrpc\":\"2.0\",\"id\":null,{result}}}")),
        ),
        (
            "id_that_is_a_fraction",
            line(format!("{{\"jsonrpc\":\"2.0\",\"id\":7.5,{result}}}")),
        ),
        (
            "id_that_is_an_array",
            line(format!("{{\"jsonrpc\":\"2.0\",\"id\":[{id}],{result}}}")),
        ),
        (
            "two_ids",
            line(format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"id\":{id},{result}}}"
            )),
        ),
        ("no_id", line(format!("{{\"jsonrpc\":\"2.0\",{result}}}"))),
        (
            "method_that_is_null",
            line(format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":null,{result}}}"
            )),
        ),
        ("request_of_the_server", server_request(id)),
        (
            "notification_of_the_server",
            line(format!(
                "{{\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\",\"params\":{{\"level\":\"info\",\"data\":{keyed}}}}}"
            )),
        ),
        ("array_of_the_id", line(format!("[{id}]"))),
        ("array_of_the_id_and_null", line(format!("[{id},null]"))),
        (
            "array_of_an_object_with_the_id",
            line(format!("[{{\"id\":{id}}}]")),
        ),
        ("empty_array", line("[]".to_string())),
        ("the_id_alone", line(format!("{id}"))),
        ("null_alone", line("null".to_string())),
        (
            "answer_as_an_array_with_a_reserved_key",
            line(format!(
                "[\"2.0\",{id},{{\"content\":[],\"structuredContent\":{keyed}}}]"
            )),
        ),
    ]
}

/// The tool the scripted server answers with [`answer_as_an_array`].
const ANSWER_AS_AN_ARRAY: &str = "answer_as_an_array";

/// An answer to the request `id` written as an array of an answer's members
/// in the protocol's order: the version marker, the id, the result. The
/// protocol library's answer type is read from an array by position, so such
/// a line is decoded as the answer it holds, and always was.
fn answer_as_an_array(id: &Value) -> Line {
    format!("[\"2.0\",{id},{{\"content\":[{{\"type\":\"text\",\"text\":\"kept\"}}]}}]").into_bytes()
}

/// Answers this host does not decode that name another request than `id`,
/// each with its name: a number that no request has, and `id` written as a
/// string, each under a version marker that is not the protocol's and with
/// a result that uses a reserved key.
fn undecodable_answers_to_another_request(id: &Value) -> Vec<(&'static str, Line)> {
    let nobodys = json!(id.as_i64().unwrap_or_default() + 1000);
    let as_a_string = json!(id.to_string());
    let wrong_version = |named: &Value| {
        format!("{{\"jsonrpc\":\"9.9\",\"id\":{named},\"result\":{{}}}}").into_bytes()
    };
    vec![
        (
            "wrong_version_for_a_number_nobody_has",
            wrong_version(&nobodys),
        ),
        (
            "wrong_version_for_the_id_as_a_string",
            wrong_version(&as_a_string),
        ),
        (
            "reserved_key_for_a_number_nobody_has",
            Place::StructuredContent.answer(Member::NoJson, &nobodys),
        ),
        (
            "reserved_key_for_the_id_as_a_string",
            Place::StructuredContent.answer(Member::NoJson, &as_a_string),
        ),
    ]
}

/// The tool the scripted server answers with
/// [`answer_with_a_reserved_key_behind_a_mark`].
const RESERVED_KEY_BEHIND_A_MARK: &str = "reserved_key_behind_a_byte_order_mark";

/// An answer to the request `id` that uses a reserved key, with a byte order
/// mark in front of it.
fn answer_with_a_reserved_key_behind_a_mark(id: &Value) -> Line {
    let mut line = b"\xef\xbb\xbf".to_vec();
    line.extend_from_slice(&Place::StructuredContent.answer(Member::NoJson, id));
    line
}

/// A request of the server's own under the id `id` that uses a reserved key.
fn server_request(id: &Value) -> Line {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"sampling/createMessage\",\"params\":{{\"messages\":[],\"maxTokens\":1,\"note\":{{\"{RESERVED_KEY}\":{}}}}}}}",
        Member::NoJson.text()
    )
    .into_bytes()
}

/// Answers that only mention the reserved namespace, each with its name: in
/// a string value, in a longer key, in a shorter key, and inside the text of
/// a content entry. None of them uses a reserved key.
fn answers_that_only_mention_the_namespace(id: &Value) -> Vec<(&'static str, Line)> {
    let structured = |content: String| {
        answer(
            id,
            &format!(
                "\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"kept\"}}],\"structuredContent\":{content}}}"
            ),
        )
    };
    vec![
        (
            "in_a_string_value",
            structured(format!(
                "{{\"note\":\"{RESERVED_KEY}\",\"list\":[\"{RESERVED_KEY}\"]}}"
            )),
        ),
        (
            "in_a_longer_key",
            structured(format!("{{\"my{RESERVED_KEY}\":\"kept\"}}")),
        ),
        (
            "in_a_shorter_key",
            structured("{\"$serde_json::private\":\"kept\"}".to_string()),
        ),
        (
            "in_the_text_of_a_content_entry",
            plain_answer(id, &format!("kept {{\\\"{RESERVED_KEY}\\\":\\\"x\\\"}}")),
        ),
    ]
}

/// What the code under a row logs while this is held, at a level and above.
struct Logged {
    written: Arc<Mutex<Vec<u8>>>,
    _held: tracing::subscriber::DefaultGuard,
}

#[derive(Clone)]
struct LogWriter(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogWriter {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

impl Logged {
    fn from(level: tracing::Level) -> Self {
        let written = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(level)
            .with_ansi(false)
            .with_writer(LogWriter(Arc::clone(&written)))
            .finish();
        Self {
            written,
            _held: tracing::subscriber::set_default(subscriber),
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.written.lock().unwrap()).into_owned()
    }

    /// The warnings about a line this host did not decode.
    fn warnings_about_a_line(&self) -> Vec<String> {
        self.lines_about_a_line("WARN")
    }

    /// The debug lines about a line this host did not decode.
    fn debug_lines_about_a_line(&self) -> Vec<String> {
        self.lines_about_a_line("DEBUG")
    }

    /// The logged lines of `level` that a transport of this crate wrote
    /// about a line. A logged line's level is its second word, after its
    /// time; its origin follows, behind the names of the spans it was
    /// logged in.
    fn lines_about_a_line(&self, level: &str) -> Vec<String> {
        self.text()
            .lines()
            .filter(|line| {
                line.split_whitespace().nth(1) == Some(level)
                    && line.contains(" meerkat_mcp::transport")
                    && line.contains("transport=")
            })
            .map(str::to_string)
            .collect()
    }

    /// Nothing of a line this host did not decode was logged.
    fn assert_holds_nothing_of_a_line(&self) {
        let text = self.text();
        assert!(
            !text.contains(SENTINEL) && !text.contains(RESERVED_NAMESPACE),
            "a log line holds part of a line this host did not decode:\n{text}"
        );
    }

    /// What this crate logged, for a failure's message.
    fn of_this_crate(&self) -> String {
        self.text()
            .lines()
            .filter(|line| line.contains(" meerkat_mcp::"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Nothing of a line this host did not decode was logged by this crate.
    /// For a row over real sockets, where the scripted server's own HTTP
    /// stack logs too.
    fn assert_this_crate_logged_nothing_of_a_line(&self) {
        let text = self.text();
        let told: Vec<&str> = text
            .lines()
            .filter(|line| line.contains(" meerkat_mcp::"))
            .filter(|line| line.contains(SENTINEL) || line.contains(RESERVED_NAMESPACE))
            .collect();
        assert!(
            told.is_empty(),
            "a log line of this crate holds part of a line this host did not decode:\n{}",
            told.join("\n")
        );
    }
}

/// What this host's stdio transport made of a server's lines.
struct Outcome {
    /// The messages it handed on, as JSON.
    handed_on: Vec<Value>,
    /// The frames it wrote back to the server.
    written_back: Vec<Value>,
}

/// Run `lines` through this host's stdio transport, to the end of the
/// server's output.
async fn through_the_stdio_transport(lines: &[Line]) -> Outcome {
    let (client, server) = tokio::io::duplex(1024 * 1024);
    let (read, write) = tokio::io::split(client);
    let (server_read, mut server_write) = tokio::io::split(server);
    let mut transport =
        ProtectedStdioTransport::new(read, write, ProtectedMetadataState::for_server(SERVER));
    for line in lines {
        server_write.write_all(line).await.unwrap();
        server_write.write_all(b"\n").await.unwrap();
    }
    server_write.shutdown().await.unwrap();
    let mut handed_on = Vec::new();
    while let Some(message) = tokio::time::timeout(LIMIT, transport.receive())
        .await
        .expect("the transport reads to the end of the server's output")
    {
        handed_on.push(serde_json::to_value(message).unwrap());
    }
    transport.close().await.unwrap();
    drop(transport);
    let mut written = String::new();
    tokio::time::timeout(
        LIMIT,
        BufReader::new(server_read).read_to_string(&mut written),
    )
    .await
    .expect("the server reads to the end of this host's output")
    .unwrap();
    Outcome {
        handed_on,
        written_back: written
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect(),
    }
}

/// Whether `message` is the fixed error that ends the request `id`, and
/// nothing else; else what it is instead.
fn fixed_error(message: &Value, id: &Value) -> Result<(), String> {
    let shown = message.to_string();
    let fixed = message["id"] == *id
        && message["error"]["code"] == -32700
        && message["error"]["message"] == FIXED_TEXT
        && message["error"].get("data").is_none()
        && message.get("result").is_none();
    if !fixed {
        return Err(format!("not the fixed error for the request {id}: {shown}"));
    }
    if shown.contains(SENTINEL) || shown.contains(RESERVED_NAMESPACE) {
        return Err(format!("the error holds part of the line: {shown}"));
    }
    Ok(())
}

/// Whether the transport, given an answer and then the plain answer `next`,
/// ended the answer's request `id` with the fixed error, handed `next` on
/// and wrote nothing back; else what it did instead.
fn ended_its_request(outcome: &Outcome, id: &Value, next: &Value) -> Result<(), String> {
    match outcome.handed_on.as_slice() {
        [first, second] if second == next && outcome.written_back.is_empty() => {
            fixed_error(first, id)
        }
        _ => Err(format!(
            "handed on {:?}, wrote back {:?}",
            outcome.handed_on, outcome.written_back
        )),
    }
}

/// `frame` is the parse error this host writes back for a line it refuses.
fn assert_parse_error_written_back(what: &str, frame: &Value) {
    assert_eq!(frame["error"]["code"], -32700, "{what}: {frame}");
    assert_eq!(frame["error"]["message"], "Parse error", "{what}: {frame}");
    assert!(frame["id"].is_null(), "{what}: {frame}");
    let shown = frame.to_string();
    assert!(
        !shown.contains(SENTINEL) && !shown.contains(RESERVED_NAMESPACE),
        "{what}: the refusal holds part of the line: {shown}"
    );
}

/// An answer that uses a reserved key is not decoded: its request ends with
/// the fixed error, whatever stands under the key and wherever the key is,
/// for an id that is an integer and for one that is a string. The line that
/// follows is handed on as before, nothing is written back, and nothing is
/// logged of the line: its request's failure tells of it.
#[tokio::test(start_paused = true)]
async fn an_answer_that_uses_a_reserved_key_is_not_decoded_and_ends_its_request() {
    let logged = Logged::from(tracing::Level::TRACE);
    let next = plain_answer(&json!(99), "next");
    let next_as_json: Value = serde_json::from_slice(&next).unwrap();
    let mut wrong = Vec::new();
    let mut lines = 0;
    for id in [json!(7), json!("seven")] {
        for place in Place::ALL {
            for member in Member::ALL {
                lines += 1;
                let outcome =
                    through_the_stdio_transport(&[place.answer(member, &id), next.clone()]).await;
                if let Err(instead) = ended_its_request(&outcome, &id, &next_as_json) {
                    wrong.push(format!("{place:?}, {member:?}, id {id}: {instead}"));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {lines} answers did not end their request:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert_eq!(logged.warnings_about_a_line(), Vec::<String>::new());
    logged.assert_holds_nothing_of_a_line();
}

/// The same for a line with a byte order mark in front and a carriage return
/// behind: the check and the decode read the same bytes.
#[tokio::test(start_paused = true)]
async fn an_answer_with_a_byte_order_mark_and_a_carriage_return_is_checked_as_the_line_it_is() {
    let id = json!(7);
    let next = plain_answer(&json!(99), "next");
    let next_as_json: Value = serde_json::from_slice(&next).unwrap();
    let mut wrong = Vec::new();
    for member in Member::ALL {
        let mut line = b"\xef\xbb\xbf".to_vec();
        line.extend_from_slice(&Place::UnderAMember.answer(member, &id));
        line.push(b'\r');
        let outcome = through_the_stdio_transport(&[line, next.clone()]).await;
        if let Err(instead) = ended_its_request(&outcome, &id, &next_as_json) {
            wrong.push(format!("{member:?}: {instead}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "these marked answers did not end their request:\n{}",
        wrong.join("\n")
    );
}

/// An answer that uses no reserved key and cannot be decoded for another
/// reason ends its request the same way.
#[tokio::test(start_paused = true)]
async fn an_answer_that_cannot_be_decoded_for_another_reason_ends_its_request() {
    let logged = Logged::from(tracing::Level::TRACE);
    let next = plain_answer(&json!(99), "next");
    let next_as_json: Value = serde_json::from_slice(&next).unwrap();
    let mut wrong = Vec::new();
    for id in [json!(7), json!("seven")] {
        for (name, line) in other_undecodable_answers(&id) {
            let outcome = through_the_stdio_transport(&[line, next.clone()]).await;
            if let Err(instead) = ended_its_request(&outcome, &id, &next_as_json) {
                wrong.push(format!("{name}, id {id}: {instead}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "these answers did not end their request:\n{}",
        wrong.join("\n")
    );
    assert_eq!(logged.warnings_about_a_line(), Vec::<String>::new());
    logged.assert_holds_nothing_of_a_line();
}

/// A line this host does not decode that is no answer with a readable id
/// ends no request: nothing is handed on for it, one parse error without an
/// id is written back as before, and one warning names the server, the
/// transport and the line's size, and nothing of the line (each line here is
/// the first such line of a connection of its own). That holds for a
/// line that is no JSON, for an id that is no integer and no string (an
/// object, also one under a reserved key whose text is a waiting request's
/// id, null, a fraction, an array), for two ids, for no id, for a `method`
/// member whatever it holds, for a request or a notification of the
/// server's, and for a line that is JSON and no object, also an array whose
/// first element is a waiting request's id. Each for a waiting request
/// whose id is an integer and for one whose id is a string.
#[tokio::test(start_paused = true)]
async fn a_line_that_is_no_answer_with_a_readable_id_ends_no_request_and_is_refused_as_before() {
    let next = plain_answer(&json!(99), "next");
    let next_as_json: Value = serde_json::from_slice(&next).unwrap();
    let mut wrong = Vec::new();
    let lines = [json!(7), json!("seven")].into_iter().flat_map(|id| {
        lines_that_end_no_request(&id)
            .into_iter()
            .map(move |(name, line)| (format!("{name}, id {id}"), line))
    });
    for (name, line) in lines {
        let name = name.as_str();
        let logged = Logged::from(tracing::Level::TRACE);
        let outcome = through_the_stdio_transport(&[line.clone(), next.clone()]).await;
        if outcome.handed_on != vec![next_as_json.clone()] {
            wrong.push(format!("{name}: handed on {:?}", outcome.handed_on));
            continue;
        }
        if outcome.written_back.len() != 1 {
            wrong.push(format!("{name}: wrote back {:?}", outcome.written_back));
            continue;
        }
        assert_parse_error_written_back(name, &outcome.written_back[0]);
        let warnings = logged.warnings_about_a_line();
        let size = format!("bytes={}", line.len());
        let server = format!("server={SERVER}");
        if warnings.len() != 1
            || !warnings[0].contains("transport=\"stdio\"")
            || !warnings[0].split_whitespace().any(|field| field == size)
            || !warnings[0].split_whitespace().any(|field| field == server)
        {
            wrong.push(format!(
                "{name}: no single warning with {server} and {size}: {warnings:?}"
            ));
        }
        logged.assert_holds_nothing_of_a_line();
    }
    assert!(
        wrong.is_empty(),
        "these lines were not refused as a line that ends no request:\n{}",
        wrong.join("\n")
    );
}

/// Only the first such line of a connection is warned about. The warning
/// says that later ones are logged at debug, and the second line is: a
/// server that writes other text to its standard output does not fill a log
/// with one warning per line. Both lines name the server, the transport and
/// their line's size, and nothing of a line; both are refused with a parse
/// error.
#[tokio::test(start_paused = true)]
async fn the_first_refused_line_of_a_connection_is_warned_about_and_later_ones_are_debug_lines() {
    let lines = lines_that_end_no_request(&json!(7));
    let (first, second) = (lines[0].1.clone(), lines[1].1.clone());
    assert_ne!(
        first.len(),
        second.len(),
        "the two sizes tell the lines apart"
    );
    let logged = Logged::from(tracing::Level::TRACE);
    let outcome = through_the_stdio_transport(&[first.clone(), second.clone()]).await;
    assert_eq!(outcome.handed_on, Vec::<Value>::new());
    assert_eq!(outcome.written_back.len(), 2, "{:?}", outcome.written_back);
    for frame in &outcome.written_back {
        assert_parse_error_written_back("a refused line", frame);
    }
    let server = format!("server={SERVER}");
    let names_its_line = |logged_line: &str, line: &Line| {
        let size = format!("bytes={}", line.len());
        logged_line.contains("transport=\"stdio\"")
            && logged_line.split_whitespace().any(|field| field == size)
            && logged_line.split_whitespace().any(|field| field == server)
    };
    let warnings = logged.warnings_about_a_line();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(names_its_line(&warnings[0], &first), "{warnings:?}");
    assert!(
        warnings[0].contains("logged at DEBUG"),
        "the warning says where the later lines go: {warnings:?}"
    );
    let later = logged.debug_lines_about_a_line();
    assert_eq!(later.len(), 1, "{later:?}");
    assert!(names_its_line(&later[0], &second), "{later:?}");
    logged.assert_holds_nothing_of_a_line();
}

/// An answer that only mentions the reserved namespace (in a string value,
/// in a longer or a shorter key, in the text of a content entry) uses no
/// reserved key: it is decoded and handed on as it was written.
#[tokio::test(start_paused = true)]
async fn an_answer_that_only_mentions_the_reserved_namespace_is_decoded_as_before() {
    let logged = Logged::from(tracing::Level::WARN);
    for (name, line) in answers_that_only_mention_the_namespace(&json!(7)) {
        let as_json: Value = serde_json::from_slice(&line).unwrap();
        let outcome = through_the_stdio_transport(&[line]).await;
        assert_eq!(outcome.handed_on, vec![as_json], "{name}");
        assert_eq!(outcome.written_back, Vec::<Value>::new(), "{name}");
    }
    assert_eq!(logged.warnings_about_a_line(), Vec::<String>::new());
}

/// A known limit, pinned: a line that is an answer written as an array of
/// its members in the protocol's order is decoded as the answer it holds, as
/// before, and nothing is written back.
#[tokio::test(start_paused = true)]
async fn a_line_that_is_an_answer_as_an_array_is_decoded_as_the_answer_it_holds_as_before() {
    let id = json!(7);
    let as_an_object: Value = serde_json::from_slice(&plain_answer(&id, "kept")).unwrap();
    let outcome = through_the_stdio_transport(&[answer_as_an_array(&id)]).await;
    assert_eq!(outcome.handed_on, vec![as_an_object]);
    assert_eq!(outcome.written_back, Vec::<Value>::new());
}

/// What the scripted server does besides answering tool calls.
#[derive(Clone, Copy, Default)]
struct Script {
    /// The method whose answer uses a reserved key, if one does.
    keyed_answer_to: Option<&'static str>,
    /// The method the server answers with a parse error of its own, if any.
    own_parse_error_to: Option<&'static str>,
}

/// The text of the parse error the scripted server sends of its own.
const OWN_PARSE_ERROR: &str = "the server could not parse this request";

const QUICK: &str = "quick";
/// Answered with a request of the server's own under the call's id that
/// uses a reserved key, and then with the call's real answer.
const REQUEST_FIRST: &str = "request_first";
/// Answered with an answer that uses a reserved key under an id that no
/// request of this host has, and then with the call's real answer.
const STRAY_FIRST: &str = "stray_first";

/// The scripted server's lines for one request of this host, each with its
/// line end; `None` for a notification and for anything that is no request.
fn scripted_answer(request: &Value, script: Script) -> Option<Vec<u8>> {
    let id = request.get("id").filter(|id| !id.is_null())?;
    let method = request.get("method")?.as_str()?;
    let lines = if script.own_parse_error_to == Some(method) {
        vec![answer(
            id,
            &format!("\"error\":{{\"code\":-32700,\"message\":\"{OWN_PARSE_ERROR}\"}}"),
        )]
    } else if script.keyed_answer_to == Some(method) {
        vec![answer(
            id,
            &format!(
                "\"result\":{{\"note\":{{\"{RESERVED_KEY}\":{}}}}}",
                Member::NoJson.text()
            ),
        )]
    } else {
        match method {
            "initialize" => vec![
                json!({"jsonrpc": "2.0", "id": id, "result": {
                    "protocolVersion": request["params"]["protocolVersion"],
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": SERVER, "version": "1"},
                }})
                .to_string()
                .into_bytes(),
            ],
            "tools/list" => vec![
                json!({"jsonrpc": "2.0", "id": id, "result": {"tools": [{
                    "name": QUICK,
                    "inputSchema": {"type": "object", "properties": {}},
                }]}})
                .to_string()
                .into_bytes(),
            ],
            "tools/call" => tool_answer(request["params"]["name"].as_str().unwrap_or_default(), id),
            _ => vec![answer(id, "\"result\":{}")],
        }
    };
    Some(
        lines
            .into_iter()
            .flat_map(|mut line| {
                line.push(b'\n');
                line
            })
            .collect(),
    )
}

/// The scripted server's lines for a call of `tool` under the id `id`: every
/// line of the tables above is the answer to the tool of its name.
fn tool_answer(tool: &str, id: &Value) -> Vec<Line> {
    for place in Place::ALL {
        for member in Member::ALL {
            if place.tool(member) == tool {
                return vec![place.answer(member, id)];
            }
        }
    }
    let named = other_undecodable_answers(id)
        .into_iter()
        .chain(lines_that_end_no_request(id))
        .chain(answers_that_only_mention_the_namespace(id))
        .chain(undecodable_answers_to_another_request(id))
        .find(|(name, _)| *name == tool);
    match named {
        Some((_, line)) => vec![line],
        None if tool == ANSWER_AS_AN_ARRAY => vec![answer_as_an_array(id)],
        None if tool == RESERVED_KEY_BEHIND_A_MARK => {
            vec![answer_with_a_reserved_key_behind_a_mark(id)]
        }
        None if tool == REQUEST_FIRST => vec![server_request(id), plain_answer(id, "done")],
        None if tool == STRAY_FIRST => {
            let nobodys = json!(id.as_i64().unwrap_or_default() + 1000);
            vec![
                Place::UnderAMember.answer(Member::NoJson, &nobodys),
                plain_answer(id, "done"),
            ]
        }
        None => vec![plain_answer(id, "done")],
    }
}

/// What this host wrote to the scripted server that is no request and no
/// notification: the errors it wrote back.
#[derive(Clone, Default)]
struct WrittenBack(Arc<Mutex<Vec<Value>>>);

impl WrittenBack {
    fn frames(&self) -> Vec<Value> {
        self.0.lock().unwrap().clone()
    }
}

type StdioTransport =
    ProtectedStdioTransport<tokio::io::ReadHalf<DuplexStream>, tokio::io::WriteHalf<DuplexStream>>;

/// This host's stdio transport to a scripted server.
fn scripted_stdio(script: Script) -> (StdioTransport, WrittenBack) {
    let (client, server) = tokio::io::duplex(1024 * 1024);
    let (read, write) = tokio::io::split(client);
    let written_back = WrittenBack::default();
    let recorded = written_back.clone();
    tokio::spawn(async move {
        let (server_read, mut server_write) = tokio::io::split(server);
        let mut lines = BufReader::new(server_read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match scripted_answer(&frame, script) {
                Some(answer) => {
                    if server_write.write_all(&answer).await.is_err() {
                        break;
                    }
                }
                None if frame.get("error").is_some() => recorded.0.lock().unwrap().push(frame),
                None => {}
            }
        }
    });
    (
        ProtectedStdioTransport::new(read, write, ProtectedMetadataState::for_server(SERVER)),
        written_back,
    )
}

/// A connection over this host's stdio transport to a scripted server.
async fn stdio_connection(script: Script) -> (McpConnection, WrittenBack) {
    let (transport, written_back) = scripted_stdio(script);
    let service: RunningService<RoleClient, ()> =
        ().serve(transport).await.expect("client handshake");
    let connection = McpConnection {
        config: McpServerConfig::stdio(SERVER, "unused-duplex", vec![], Default::default()),
        connection_id: crate::McpConnectionId::allocate().unwrap(),
        standard_tools: Default::default(),
        protected_metadata: Default::default(),
        service: service.into(),
        stdio_child: None,
        session_expiry: Default::default(),
        oauth_target: None,
        attempt: None,
        account: Arc::new(meerkat_core::OperationAccount::Unavailable),
        service_secret_launch: None,
        credential_source: None,
    };
    (connection, written_back)
}

/// The failure of a call of `tool`, which must end at once as the failed
/// tool call with the fixed text and nothing of the answer; else what
/// happened instead.
async fn fixed_failure_of(connection: &McpConnection, tool: &str) -> Result<McpError, String> {
    fixed_failure_within(connection, tool, LIMIT).await
}

/// [`fixed_failure_of`] for a call that must end within `limit`.
async fn fixed_failure_within(
    connection: &McpConnection,
    tool: &str,
    limit: Duration,
) -> Result<McpError, String> {
    let args = json!({});
    let Ok(outcome) = tokio::time::timeout(limit, connection.call_tool(tool, &args)).await else {
        return Err(format!("{tool}: the call was still waiting"));
    };
    let error = match outcome {
        Ok(blocks) => return Err(format!("{tool}: the call returned {blocks:?}")),
        Err(error) => error,
    };
    let McpError::ToolCallFailed {
        tool: named,
        reason,
    } = &error
    else {
        return Err(format!("{tool}: not a failed tool call: {error:?}"));
    };
    if named != tool || !reason.contains(FIXED_TEXT) {
        return Err(format!("{tool}: another failure: {error}"));
    }
    let shown = format!("{error} {error:?}");
    if shown.contains(SENTINEL) || shown.contains(RESERVED_NAMESPACE) {
        return Err(format!(
            "{tool}: the failure holds part of the answer: {shown}"
        ));
    }
    Ok(error)
}

/// The connection still serves: a call is answered.
async fn assert_still_serving(connection: &McpConnection) {
    let answered = tokio::time::timeout(LIMIT, connection.call_tool(QUICK, &json!({})))
        .await
        .expect("the next call is answered")
        .expect("the next call succeeds");
    assert_eq!(meerkat_core::types::text_content(&answered), "done");
}

/// A tool call whose answer uses a reserved key fails at once with the fixed
/// text, whatever stands under the key and wherever the key is. Nothing of
/// the answer is in the failure or in a log line, nothing is written back
/// to the server, and the connection goes on serving after each.
#[tokio::test(start_paused = true)]
async fn a_tool_call_whose_answer_uses_a_reserved_key_fails_at_once_with_the_fixed_text() {
    let logged = Logged::from(tracing::Level::TRACE);
    let (connection, written_back) = stdio_connection(Script::default()).await;
    let mut wrong = Vec::new();
    let mut calls = 0;
    for place in Place::ALL {
        for member in Member::ALL {
            calls += 1;
            if let Err(what) = fixed_failure_of(&connection, &place.tool(member)).await {
                wrong.push(what);
            }
            assert_still_serving(&connection).await;
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {calls} calls did not fail at once with the fixed text:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert_eq!(written_back.frames(), Vec::<Value>::new());
    logged.assert_holds_nothing_of_a_line();
    let _ = tokio::time::timeout(LIMIT, connection.close()).await;
}

/// The same for an answer that cannot be decoded for another reason.
#[tokio::test(start_paused = true)]
async fn a_tool_call_whose_answer_cannot_be_decoded_for_another_reason_fails_at_once() {
    let logged = Logged::from(tracing::Level::TRACE);
    let (connection, written_back) = stdio_connection(Script::default()).await;
    let mut wrong = Vec::new();
    for (tool, _) in other_undecodable_answers(&json!(0)) {
        if let Err(what) = fixed_failure_of(&connection, tool).await {
            wrong.push(what);
        }
        assert_still_serving(&connection).await;
    }
    assert!(
        wrong.is_empty(),
        "these calls did not fail at once with the fixed text:\n{}",
        wrong.join("\n")
    );
    assert_eq!(written_back.frames(), Vec::<Value>::new());
    logged.assert_holds_nothing_of_a_line();
    let _ = tokio::time::timeout(LIMIT, connection.close()).await;
}

/// A tool call that is answered with a line that is no answer with a
/// readable id is not ended by that line: it is still waiting when its
/// caller stops waiting, as a tool call is at its time limit, and the
/// connection goes on serving. The line is refused with one parse error.
#[tokio::test(start_paused = true)]
async fn a_tool_call_answered_with_a_line_that_ends_no_request_waits_for_its_callers_bound() {
    let (connection, written_back) = stdio_connection(Script::default()).await;
    let mut wrong = Vec::new();
    let lines = lines_that_end_no_request(&json!(0));
    for (tool, _) in &lines {
        let args = json!({});
        let waited = tokio::time::timeout(CALLERS_BOUND, connection.call_tool(tool, &args)).await;
        if let Ok(ended) = waited {
            wrong.push(format!("{tool}: the call ended by itself: {ended:?}"));
        }
        assert_still_serving(&connection).await;
    }
    assert!(
        wrong.is_empty(),
        "these calls did not wait for their caller's bound:\n{}",
        wrong.join("\n")
    );
    let refused = written_back.frames();
    assert_eq!(refused.len(), lines.len(), "{refused:?}");
    for frame in &refused {
        assert_parse_error_written_back("a line that ends no request", frame);
    }
    let _ = tokio::time::timeout(LIMIT, connection.close()).await;
}

/// A request of the server's own that uses a reserved key is no answer: it
/// ends no call, even under the id of a call that is waiting, and that call
/// gets its real answer. The request is refused with one parse error.
#[tokio::test(start_paused = true)]
async fn a_request_of_the_server_that_uses_a_reserved_key_ends_no_call() {
    let (connection, written_back) = stdio_connection(Script::default()).await;
    let answered = tokio::time::timeout(LIMIT, connection.call_tool(REQUEST_FIRST, &json!({})))
        .await
        .expect("the call is answered")
        .expect("with its real answer");
    assert_eq!(meerkat_core::types::text_content(&answered), "done");
    let refused = written_back.frames();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_parse_error_written_back("a request of the server's", &refused[0]);
    let _ = tokio::time::timeout(LIMIT, connection.close()).await;
}

/// An answer this host does not decode that names a request nobody is
/// waiting for ends nothing: the call that is waiting gets its real answer,
/// nothing is written back, and the connection goes on serving.
#[tokio::test(start_paused = true)]
async fn an_undecoded_answer_to_a_request_nobody_waits_for_ends_nothing() {
    let (connection, written_back) = stdio_connection(Script::default()).await;
    let answered = tokio::time::timeout(LIMIT, connection.call_tool(STRAY_FIRST, &json!({})))
        .await
        .expect("the call is answered")
        .expect("with its real answer");
    assert_eq!(meerkat_core::types::text_content(&answered), "done");
    assert_eq!(written_back.frames(), Vec::<Value>::new());
    assert_still_serving(&connection).await;
    let _ = tokio::time::timeout(LIMIT, connection.close()).await;
}

/// An answer to the handshake that this host does not decode fails the
/// setup at once, and what the setup establishes is a protocol error: the
/// server answered, but not with a response this host can read. It is not
/// reported as a request the server rejected.
#[tokio::test(start_paused = true)]
async fn an_answer_to_the_handshake_that_is_not_decoded_fails_the_setup_as_a_protocol_error() {
    let (transport, _written_back) = scripted_stdio(Script {
        keyed_answer_to: Some("initialize"),
        ..Script::default()
    });
    let served: Result<RunningService<RoleClient, ()>, _> =
        tokio::time::timeout(LIMIT, ().serve(transport))
            .await
            .expect("the handshake ends when its answer arrives");
    let Err(error) = served else {
        panic!("the handshake succeeded");
    };
    assert_eq!(
        classify_initialize_error(&error, None),
        McpStdioSetupFailureClass::ProtocolError,
        "{error}"
    );
    let shown = format!("{error} {error:?}");
    assert!(shown.contains(FIXED_TEXT), "{shown}");
    assert!(
        !shown.contains(SENTINEL) && !shown.contains(RESERVED_NAMESPACE),
        "{shown}"
    );
}

/// The same for an answer to tool discovery.
#[tokio::test(start_paused = true)]
async fn an_answer_to_tool_discovery_that_is_not_decoded_fails_the_setup_as_a_protocol_error() {
    let (transport, _written_back) = scripted_stdio(Script {
        keyed_answer_to: Some("tools/list"),
        ..Script::default()
    });
    let service: RunningService<RoleClient, ()> =
        ().serve(transport).await.expect("client handshake");
    let established = Mutex::new(None);
    let listed = tokio::time::timeout(
        LIMIT,
        crate::protocol::list_all_standard_tools_with(&service, SERVER, |error| {
            *established.lock().unwrap() = Some(classify_service_error(error, None));
            crate::protocol::list_tools_failed(error)
        }),
    )
    .await
    .expect("tool discovery ends when its answer arrives");
    let Err(error) = listed else {
        panic!("tool discovery succeeded");
    };
    assert_eq!(
        *established.lock().unwrap(),
        Some(McpStdioSetupFailureClass::ProtocolError),
        "{error}"
    );
    let shown = format!("{error} {error:?}");
    assert!(shown.contains(FIXED_TEXT), "{shown}");
    assert!(
        !shown.contains(SENTINEL) && !shown.contains(RESERVED_NAMESPACE),
        "{shown}"
    );
}

/// A parse error that a server sends itself, with a text of its own, keeps
/// the class it had at the handshake and at tool discovery: a request the
/// server rejected.
#[tokio::test(start_paused = true)]
async fn a_parse_error_of_the_servers_own_keeps_the_rejected_class_in_both_setup_steps() {
    let rejected = McpStdioSetupFailureClass::Rejected { code: -32700 };

    let (transport, _written_back) = scripted_stdio(Script {
        own_parse_error_to: Some("initialize"),
        ..Script::default()
    });
    let served: Result<RunningService<RoleClient, ()>, _> =
        tokio::time::timeout(LIMIT, ().serve(transport))
            .await
            .expect("the handshake ends when its answer arrives");
    let Err(error) = served else {
        panic!("the handshake succeeded");
    };
    assert!(error.to_string().contains(OWN_PARSE_ERROR), "{error}");
    assert_eq!(classify_initialize_error(&error, None), rejected, "{error}");

    let (transport, _written_back) = scripted_stdio(Script {
        own_parse_error_to: Some("tools/list"),
        ..Script::default()
    });
    let service: RunningService<RoleClient, ()> =
        ().serve(transport).await.expect("client handshake");
    let established = Mutex::new(None);
    let listed = tokio::time::timeout(
        LIMIT,
        crate::protocol::list_all_standard_tools_with(&service, SERVER, |error| {
            assert!(error.to_string().contains(OWN_PARSE_ERROR), "{error}");
            *established.lock().unwrap() = Some(classify_service_error(error, None));
            crate::protocol::list_tools_failed(error)
        }),
    )
    .await
    .expect("tool discovery ends when its answer arrives");
    assert!(listed.is_err(), "tool discovery succeeded");
    assert_eq!(*established.lock().unwrap(), Some(rejected));
}

/// Only this host's own error is classed so. A parse error that a server
/// sends itself with a text of its own is still a request the server
/// rejected, and so is an error of another code with this host's text. The
/// class is told by the code together with the fixed text, so the one error
/// it cannot tell from this host's own is a parse error that a server sends
/// with exactly that text.
#[test]
fn an_error_of_the_servers_own_is_still_classed_as_a_rejection() {
    use rmcp::service::ClientInitializeError;
    for error in [
        rmcp::ErrorData::parse_error("Parse error", None),
        rmcp::ErrorData::internal_error(FIXED_TEXT, None),
    ] {
        let rejected = McpStdioSetupFailureClass::Rejected { code: error.code.0 };
        assert_eq!(
            classify_initialize_error(&ClientInitializeError::JsonRpcError(error.clone()), None),
            rejected,
            "{error}"
        );
        assert_eq!(
            classify_service_error(&rmcp::ServiceError::McpError(error.clone()), None),
            rejected,
            "{error}"
        );
    }
    let same_text = rmcp::ErrorData::parse_error(FIXED_TEXT, None);
    assert_eq!(
        classify_initialize_error(
            &ClientInitializeError::JsonRpcError(same_text.clone()),
            None
        ),
        McpStdioSetupFailureClass::ProtocolError
    );
    assert_eq!(
        classify_service_error(&rmcp::ServiceError::McpError(same_text), None),
        McpStdioSetupFailureClass::ProtocolError
    );
}

/// Tool calls over stdio whose answers this host did not decode, each with
/// its failure: an answer that uses a reserved key over a text that is no
/// JSON, one over a text that is JSON, and one with another cause. For the
/// row that follows such a failure to what a model is given.
pub(crate) async fn tool_calls_failed_over_stdio() -> Vec<(String, McpError)> {
    let (connection, _written_back) = stdio_connection(Script::default()).await;
    let mut failed = Vec::new();
    for tool in [
        Place::UnderAMember.tool(Member::NoJson),
        Place::StructuredContent.tool(Member::Json),
        "wrong_version".to_string(),
    ] {
        let error = fixed_failure_of(&connection, &tool)
            .await
            .unwrap_or_else(|what| panic!("{what}"));
        failed.push((tool, error));
    }
    let _ = tokio::time::timeout(LIMIT, connection.close()).await;
    failed
}

/// The fixed text such a failure tells.
pub(crate) const TOLD: &str = FIXED_TEXT;
/// What no such failure may show.
pub(crate) const NEVER_SHOWN: [&str; 2] = [SENTINEL, RESERVED_NAMESPACE];

// Streamable HTTP and legacy SSE.
//
// The rows below run through the production clients against scripted servers
// on real sockets, so their waits are real. A call that must end at once has
// `AT_ONCE`, far below any tool time limit and far above what a loaded host
// needs; the calls of a row are made together, so a row whose calls all wait
// takes one such wait.

/// How long a call may take that must end at once.
const AT_ONCE: Duration = Duration::from_secs(20);
/// How long a caller waits for a call that nothing ends.
const CALLERS_REAL_BOUND: Duration = Duration::from_secs(2);

/// The road a tool call's answer takes to this host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Road {
    /// Streamable HTTP, the call answered with an event stream that stays
    /// open, as a server holds it until it has answered.
    EventStream,
    /// Streamable HTTP, the call answered with a JSON body.
    JsonBody,
    /// Legacy SSE: every answer comes over the connection's one event stream.
    LegacySse,
    /// Legacy SSE, the answers to tool calls in events of a kind that is not
    /// the protocol's. The legacy transport decodes the data of every event,
    /// whatever its kind, and always has.
    LegacySseOtherKind,
}

/// An event kind that is not the protocol's.
const OTHER_KIND: &str = "other";

impl Road {
    /// The transport's name in what this host logs.
    fn transport(self) -> &'static str {
        match self {
            Self::EventStream | Self::JsonBody => "streamable-http",
            Self::LegacySse | Self::LegacySseOtherKind => "sse",
        }
    }

    /// Whether every answer comes over the connection's one event stream.
    fn is_legacy(self) -> bool {
        matches!(self, Self::LegacySse | Self::LegacySseOtherKind)
    }
}

/// The lines of a scripted answer, without their line ends.
fn lines_of(answer: &[u8]) -> impl Iterator<Item = &[u8]> {
    answer
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
}

/// A connection through the production client of `road` to a scripted
/// server. Over streamable HTTP the handshake and tool discovery are answered
/// with JSON bodies and the server has no stream of its own (GET answers
/// 405).
async fn http_connection(road: Road) -> McpConnection {
    use axum::response::IntoResponse;
    use futures::StreamExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let authority = listener.local_addr().unwrap().to_string();
    let url = format!("http://{authority}/mcp");
    let app = if road.is_legacy() {
        let endpoint_event = format!("event: endpoint\ndata: http://{authority}/mcp/messages\n\n");
        let (answers, unanswered) =
            tokio::sync::mpsc::unbounded_channel::<(&'static str, Vec<u8>)>();
        let unanswered = Arc::new(Mutex::new(Some(unanswered)));
        axum::Router::new().fallback(move |method: axum::http::Method, body: axum::body::Bytes| {
            let answers = answers.clone();
            let unanswered = unanswered.clone();
            let endpoint_event = endpoint_event.clone();
            async move {
                if method == axum::http::Method::GET {
                    let Some(pending) = unanswered.lock().unwrap().take() else {
                        return axum::http::StatusCode::CONFLICT.into_response();
                    };
                    let messages = futures::stream::unfold(pending, |mut pending| async move {
                        let (kind, line) = pending.recv().await?;
                        let mut event = format!("event: {kind}\ndata: ").into_bytes();
                        event.extend_from_slice(&line);
                        event.extend_from_slice(b"\n\n");
                        Some((event, pending))
                    });
                    let events = futures::stream::once(async move { endpoint_event.into_bytes() })
                        .chain(messages)
                        .map(Ok::<_, std::convert::Infallible>);
                    return (
                        [("content-type", "text/event-stream")],
                        axum::body::Body::from_stream(events),
                    )
                        .into_response();
                }
                if let Ok(request) = serde_json::from_slice::<Value>(&body)
                    && let Some(answer) = scripted_answer(&request, Script::default())
                {
                    // The handshake and tool discovery are answered in
                    // events of the protocol's kind on either legacy road.
                    let kind =
                        if road == Road::LegacySseOtherKind && request["method"] == "tools/call" {
                            OTHER_KIND
                        } else {
                            "message"
                        };
                    for line in lines_of(&answer) {
                        let _ = answers.send((kind, line.to_vec()));
                    }
                }
                axum::http::StatusCode::ACCEPTED.into_response()
            }
        })
    } else {
        let post = move |body: axum::body::Bytes| async move {
            let request: Value = serde_json::from_slice(&body).unwrap();
            let Some(answer) = scripted_answer(&request, Script::default()) else {
                return axum::http::StatusCode::ACCEPTED.into_response();
            };
            let session = ("mcp-session-id", "s-1");
            if road == Road::EventStream && request["method"] == "tools/call" {
                let mut events = Vec::new();
                for line in lines_of(&answer) {
                    events.extend_from_slice(b"data: ");
                    events.extend_from_slice(line);
                    events.extend_from_slice(b"\n\n");
                }
                let held_open = futures::stream::once(async move { events })
                    .chain(futures::stream::pending())
                    .map(Ok::<_, std::convert::Infallible>);
                (
                    [("content-type", "text/event-stream"), session],
                    axum::body::Body::from_stream(held_open),
                )
                    .into_response()
            } else {
                let body = lines_of(&answer).next().unwrap_or_default().to_vec();
                ([("content-type", "application/json"), session], body).into_response()
            }
        };
        axum::Router::new().route(
            "/mcp",
            axum::routing::post(post)
                .get(|| async { axum::http::StatusCode::METHOD_NOT_ALLOWED })
                .delete(|| async { axum::http::StatusCode::OK }),
        )
    };
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let config = if road.is_legacy() {
        McpServerConfig::sse(SERVER, url, Default::default())
    } else {
        McpServerConfig::streamable_http(SERVER, url, Default::default())
    };
    tokio::time::timeout(LIMIT, McpConnection::connect(&config))
        .await
        .expect("the connection is made")
        .expect("the server accepts the handshake")
}

/// The names of the tools the scripted server answers with a reserved key:
/// the answers of the table, and one behind a byte order mark.
fn keyed_tools() -> Vec<String> {
    Place::ALL
        .into_iter()
        .flat_map(|place| Member::ALL.map(|member| place.tool(member)))
        .chain([RESERVED_KEY_BEHIND_A_MARK.to_string()])
        .collect()
}

/// What each call of `tools`, made together, did instead of failing at once
/// with the fixed text.
async fn not_failed_at_once(connection: &McpConnection, tools: &[String]) -> Vec<String> {
    futures::future::join_all(
        tools
            .iter()
            .map(|tool| fixed_failure_within(connection, tool, AT_ONCE)),
    )
    .await
    .into_iter()
    .filter_map(Result::err)
    .collect()
}

/// Which calls of `tools`, made together, ended by themselves before their
/// caller stopped waiting, each with how it ended.
async fn ended_by_themselves(connection: &McpConnection, tools: &[&'static str]) -> Vec<String> {
    let args = json!({});
    futures::future::join_all(tools.iter().map(|tool| {
        let args = &args;
        async move {
            tokio::time::timeout(CALLERS_REAL_BOUND, connection.call_tool(tool, args))
                .await
                .ok()
                .map(|ended| format!("{tool}: the call ended by itself: {ended:?}"))
        }
    }))
    .await
    .into_iter()
    .flatten()
    .collect()
}

/// Every answer in `tools` ends its call at once with the fixed failure on
/// `road`, and the connection goes on serving.
async fn every_answer_ends_its_call_on(road: Road, tools: Vec<String>) {
    let connection = http_connection(road).await;
    let wrong = not_failed_at_once(&connection, &tools).await;
    assert!(
        wrong.is_empty(),
        "{road:?}: {} of {} calls did not fail at once with the fixed text:\n{}",
        wrong.len(),
        tools.len(),
        wrong.join("\n")
    );
    assert_still_serving(&connection).await;
    let _ = tokio::time::timeout(LIMIT, connection.close()).await;
}

/// Over a streamable HTTP event stream, a tool call whose answer uses a
/// reserved key fails at once with the fixed text, whatever stands under the
/// key and wherever the key is. So does one whose answer nests deeper than
/// the bound on nesting: this host refuses that event too before the
/// protocol library is handed it.
#[tokio::test]
async fn an_answer_that_uses_a_reserved_key_ends_its_call_on_a_streamable_http_event_stream() {
    let mut tools = keyed_tools();
    tools.push("nested_too_deep".to_string());
    every_answer_ends_its_call_on(Road::EventStream, tools).await;
}

/// Over a streamable HTTP JSON body, which this host decodes itself, the
/// same holds for an answer that uses a reserved key and for one that cannot
/// be decoded for another reason.
#[tokio::test]
async fn an_answer_this_host_does_not_decode_ends_its_call_on_a_streamable_http_json_body() {
    let mut tools = keyed_tools();
    tools.extend(
        other_undecodable_answers(&json!(0))
            .into_iter()
            .map(|(name, _)| name.to_string()),
    );
    every_answer_ends_its_call_on(Road::JsonBody, tools).await;
}

/// Over legacy SSE, whose events this host decodes itself, the same holds
/// for an answer that uses a reserved key and for one that cannot be decoded
/// for another reason. (An event is text, so the cause that is no UTF-8 does
/// not arise.)
#[tokio::test]
async fn an_answer_this_host_does_not_decode_ends_its_call_over_legacy_sse() {
    let mut tools = keyed_tools();
    tools.extend(["wrong_version".to_string(), "nested_too_deep".to_string()]);
    every_answer_ends_its_call_on(Road::LegacySse, tools).await;
}

/// A known limit, pinned: the events of a streamable HTTP event stream are
/// decoded by the protocol library, and an event that uses no reserved key,
/// nests no deeper than the bound on nesting and that it cannot decode for
/// another reason is dropped there, as before. Its call ends when its
/// caller stops waiting.
#[tokio::test]
async fn an_event_the_protocol_library_cannot_decode_for_another_reason_still_ends_no_call() {
    let connection = http_connection(Road::EventStream).await;
    let ended = ended_by_themselves(&connection, &["wrong_version", "array_of_the_id"]).await;
    assert_eq!(ended, Vec::<String>::new());
    assert_still_serving(&connection).await;
    let _ = tokio::time::timeout(LIMIT, connection.close()).await;
}

/// The names of the lines that use a reserved key and name no request.
fn keyed_lines_that_end_no_request() -> Vec<&'static str> {
    lines_that_end_no_request(&json!(0))
        .into_iter()
        .filter(|(_, line)| String::from_utf8_lossy(line).contains(RESERVED_NAMESPACE))
        .map(|(name, _)| name)
        .collect()
}

/// An event that names no request this host can end ends no call on `road`:
/// each call of `tools` is still waiting when its caller stops waiting, and
/// the connection goes on serving. The first such event of the connection is
/// warned about and every later one is a debug line, each with the server's
/// name, the transport and the event's size, and nothing of the event.
async fn events_that_name_no_request_end_no_call_on(road: Road, tools: Vec<&'static str>) {
    let logged = Logged::from(tracing::Level::DEBUG);
    let connection = http_connection(road).await;
    let ended = ended_by_themselves(&connection, &tools).await;
    assert_eq!(ended, Vec::<String>::new(), "{road:?}");
    assert_still_serving(&connection).await;
    let _ = tokio::time::timeout(LIMIT, connection.close()).await;

    let warnings = logged.warnings_about_a_line();
    let later = logged.debug_lines_about_a_line();
    let all = logged.of_this_crate();
    assert_eq!(warnings.len(), 1, "{road:?}: {warnings:?}\n{all}");
    assert!(warnings[0].contains("logged at DEBUG"), "{warnings:?}");
    assert_eq!(later.len(), tools.len() - 1, "{road:?}: {later:?}\n{all}");
    let server = format!("server={SERVER}");
    let transport = format!("transport=\"{}\"", road.transport());
    for line in warnings.iter().chain(&later) {
        let size = line
            .split_whitespace()
            .find_map(|field| field.strip_prefix("bytes="))
            .and_then(|size| size.parse::<usize>().ok());
        assert!(
            line.split_whitespace().any(|field| field == server)
                && line.split_whitespace().any(|field| field == transport)
                && size.is_some_and(|size| size > 0),
            "{road:?}: {line}"
        );
    }
    logged.assert_this_crate_logged_nothing_of_a_line();
}

/// Over a streamable HTTP event stream, an event that uses a reserved key
/// and names no request ends no call and is not handed to the protocol
/// library.
#[tokio::test]
async fn an_event_that_names_no_request_ends_no_call_on_a_streamable_http_event_stream() {
    events_that_name_no_request_end_no_call_on(
        Road::EventStream,
        keyed_lines_that_end_no_request(),
    )
    .await;
}

/// Over legacy SSE, an event that names no request ends no call, whether it
/// uses a reserved key or is no JSON at all.
#[tokio::test]
async fn an_event_that_names_no_request_ends_no_call_over_legacy_sse() {
    let tools = lines_that_end_no_request(&json!(0))
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    events_that_name_no_request_end_no_call_on(Road::LegacySse, tools).await;
}

/// The legacy SSE transport decodes the data of every event, whatever its
/// kind. An answer that uses a reserved key and comes in an event of a kind
/// that is not the protocol's is not decoded either, and ends its call the
/// same way.
#[tokio::test]
async fn an_answer_that_uses_a_reserved_key_ends_its_call_in_an_event_of_another_kind() {
    every_answer_ends_its_call_on(Road::LegacySseOtherKind, keyed_tools()).await;
}

/// Over legacy SSE, an event of another kind that uses a reserved key and
/// names no request ends no call, is not decoded, and is logged like an
/// event of the protocol's kind.
#[tokio::test]
async fn an_event_of_another_kind_that_names_no_request_ends_no_call_over_legacy_sse() {
    events_that_name_no_request_end_no_call_on(
        Road::LegacySseOtherKind,
        keyed_lines_that_end_no_request(),
    )
    .await;
}

/// As before, over legacy SSE: an event of another kind that uses no
/// reserved key is a message when its data decodes as one, and is passed
/// over without a word when it does not. Nothing says that such an event
/// was meant as a message, so it ends no call, even where its data has the
/// shape of an answer.
#[tokio::test]
async fn an_event_of_another_kind_without_a_reserved_key_is_read_as_before_over_legacy_sse() {
    let logged = Logged::from(tracing::Level::DEBUG);
    let connection = http_connection(Road::LegacySseOtherKind).await;
    let tools: Vec<&'static str> = lines_that_end_no_request(&json!(0))
        .into_iter()
        .filter(|(_, line)| !String::from_utf8_lossy(line).contains(RESERVED_NAMESPACE))
        .map(|(name, _)| name)
        .chain(["wrong_version"])
        .collect();
    let ended = ended_by_themselves(&connection, &tools).await;
    assert_eq!(ended, Vec::<String>::new());
    // The answer to this call comes in an event of the other kind too.
    assert_still_serving(&connection).await;
    let _ = tokio::time::timeout(LIMIT, connection.close()).await;

    let all = logged.of_this_crate();
    assert_eq!(
        logged.warnings_about_a_line(),
        Vec::<String>::new(),
        "{all}"
    );
    assert_eq!(
        logged.debug_lines_about_a_line(),
        Vec::<String>::new(),
        "{all}"
    );
}

/// Each call of `tools`, answered with a streamable HTTP JSON body, fails at
/// once as such a body failed its call before: with the transport's own
/// failure, not with the fixed text, and with nothing of the body in it. The
/// connection goes on serving.
async fn bodies_fail_their_call_with_the_transports_own_text(tools: Vec<&'static str>) {
    let connection = http_connection(Road::JsonBody).await;
    let args = json!({});
    let outcomes = futures::future::join_all(tools.iter().map(|tool| {
        let (connection, args) = (&connection, &args);
        async move {
            let ended = tokio::time::timeout(AT_ONCE, connection.call_tool(tool, args)).await;
            (*tool, ended)
        }
    }))
    .await;
    let mut wrong = Vec::new();
    for (tool, ended) in outcomes {
        let shown = match ended {
            Err(_) => {
                wrong.push(format!("{tool}: the call was still waiting"));
                continue;
            }
            Ok(Ok(blocks)) => {
                wrong.push(format!("{tool}: the call returned {blocks:?}"));
                continue;
            }
            Ok(Err(error)) => format!("{error} {error:?}"),
        };
        if !shown.contains("invalid MCP JSON-RPC response")
            || shown.contains(FIXED_TEXT)
            || shown.contains(SENTINEL)
            || shown.contains(RESERVED_NAMESPACE)
        {
            wrong.push(format!("{tool}: {shown}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "these bodies did not fail their call as before:\n{}",
        wrong.join("\n")
    );
    assert_still_serving(&connection).await;
    let _ = tokio::time::timeout(LIMIT, connection.close()).await;
}

/// A streamable HTTP JSON body that names no request fails its call as
/// before: the call ends with the transport's own failure, not with the
/// fixed text, and nothing of the body is in it. That holds also for a body
/// whose id is an object under a reserved key with a waiting request's id
/// as its text.
#[tokio::test]
async fn a_json_body_that_names_no_request_fails_its_call_as_before() {
    let tools: Vec<&'static str> = lines_that_end_no_request(&json!(0))
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    bodies_fail_their_call_with_the_transports_own_text(tools).await;
}

/// A streamable HTTP JSON body is the answer to the request that was posted.
/// One this host does not decode that names another request (a number no
/// request has, or the posted id written as a string) fails the posted call
/// as before, with the transport's own failure: it is not taken for an
/// answer to the request it names, and the posted call is not left waiting.
#[tokio::test]
async fn a_json_body_that_names_another_request_fails_the_posted_call_as_before() {
    let tools: Vec<&'static str> = undecodable_answers_to_another_request(&json!(0))
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    bodies_fail_their_call_with_the_transports_own_text(tools).await;
}

/// The events the stream of a transport hands on of an event stream with
/// the body `body`, served over a real socket; an error when the stream
/// hands on one.
async fn handed_on(
    body: String,
    state: ProtectedMetadataState,
    legacy: bool,
) -> Result<Vec<sse_stream::Sse>, String> {
    use futures::StreamExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/events", listener.local_addr().unwrap());
    let app = axum::Router::new().fallback(move || {
        let body = body.clone();
        async move { ([("content-type", "text/event-stream")], body) }
    });
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let response = reqwest::get(&url).await.unwrap();
    let events: Vec<_> = tokio::time::timeout(
        LIMIT,
        crate::transport::protected::protected_sse_stream(response, state, legacy).collect(),
    )
    .await
    .expect("the stream ends with its body");
    events
        .into_iter()
        .collect::<Result<_, _>>()
        .map_err(|error| format!("the stream handed on an error: {error:?}"))
}

/// What a stream hands on where the stream itself or the protocol library is
/// the next to decode a message event: on a streamable HTTP stream, and on
/// either stream once its connection has sent protected metadata. An answer
/// that uses a reserved key is handed on as the fixed error for its request.
/// Of an event that uses one and names no request, nothing of the data is
/// handed on. An answer that uses none is handed on as the message it is.
/// Each of the three events is handed on under its own id, so the stream's
/// resumption cursor moves as it did before. (On a legacy SSE stream without
/// protected metadata the transport asks for itself before it decodes; the
/// rows above run that.)
#[tokio::test]
async fn a_stream_hands_on_no_message_event_that_uses_a_reserved_key_where_it_is_decoded_next() {
    let (keyed_id, plain_id) = (json!(7), json!(8));
    let keyed_answer = Place::StructuredContent.answer(Member::Json, &keyed_id);
    let names_no_request = lines_that_end_no_request(&keyed_id)
        .into_iter()
        .find(|(name, _)| *name == "notification_of_the_server")
        .expect("the table has the line")
        .1;
    let plain = plain_answer(&plain_id, "kept");
    let event_ids = ["first", "second", "third"];
    let mut body = String::new();
    for (event_id, line) in event_ids
        .into_iter()
        .zip([&keyed_answer, &names_no_request, &plain])
    {
        body.push_str("event: message\nid: ");
        body.push_str(event_id);
        body.push_str("\ndata: ");
        body.push_str(&String::from_utf8_lossy(line));
        body.push_str("\n\n");
    }
    let having_sent_protected_metadata = || {
        let state = ProtectedMetadataState::for_server(SERVER);
        let metadata = serde_json::Map::from_iter([("example.test/key".to_string(), json!("v"))]);
        state.register(&metadata).expect("the metadata is taken");
        state
    };
    let streams = [
        (
            "streamable HTTP",
            ProtectedMetadataState::for_server(SERVER),
            false,
        ),
        (
            "streamable HTTP, protected metadata sent",
            having_sent_protected_metadata(),
            false,
        ),
        (
            "legacy SSE, protected metadata sent",
            having_sent_protected_metadata(),
            true,
        ),
    ];
    for (stream, state, legacy) in streams {
        let events = handed_on(body.clone(), state, legacy)
            .await
            .unwrap_or_else(|error| panic!("{stream}: {error}"));
        let handed_on_ids: Vec<&str> = events
            .iter()
            .map(|event| event.id.as_deref().unwrap_or_default())
            .collect();
        assert_eq!(handed_on_ids, event_ids, "{stream}");
        let message = |event: &sse_stream::Sse| -> Value {
            serde_json::from_str(event.data.as_deref().unwrap_or_default())
                .unwrap_or_else(|error| panic!("{stream}: {error}"))
        };
        assert_eq!(
            fixed_error(&message(&events[0]), &keyed_id),
            Ok(()),
            "{stream}"
        );
        assert_eq!(events[1].data, None, "{stream}");
        let kept = message(&events[2]);
        assert_eq!(kept["id"], plain_id, "{stream}");
        assert_eq!(kept["result"]["content"][0]["text"], "kept", "{stream}");
    }
}

/// On every road of this part, an answer that only mentions the reserved
/// namespace (in a string value, in a longer key, in a shorter key, in the
/// text of a content entry) uses no reserved key, and is delivered as the
/// answer it is.
#[tokio::test]
async fn an_answer_that_only_mentions_the_reserved_namespace_is_delivered_on_every_road() {
    let args = json!({});
    for road in [
        Road::EventStream,
        Road::JsonBody,
        Road::LegacySse,
        Road::LegacySseOtherKind,
    ] {
        let connection = http_connection(road).await;
        for (name, _) in answers_that_only_mention_the_namespace(&json!(0)) {
            let delivered = tokio::time::timeout(AT_ONCE, connection.call_tool(name, &args)).await;
            let Ok(Ok(blocks)) = delivered else {
                panic!("{road:?} {name}: {delivered:?}");
            };
            let shown = format!("{blocks:?}");
            assert!(
                shown.contains("$serde_json::private"),
                "{road:?} {name}: {shown}"
            );
        }
        let _ = tokio::time::timeout(LIMIT, connection.close()).await;
    }
}

/// A known limit, pinned: an answer written as an array of its members in
/// the protocol's order is decoded as the answer it holds on every road of
/// this part, as before, by the protocol library and by this host's own
/// decodes alike. (The same array with a result that uses a reserved key is
/// one of the lines that end no request.)
#[tokio::test]
async fn an_answer_as_an_array_is_decoded_as_the_answer_it_holds_on_every_road() {
    let args = json!({});
    for road in [
        Road::EventStream,
        Road::JsonBody,
        Road::LegacySse,
        Road::LegacySseOtherKind,
    ] {
        let connection = http_connection(road).await;
        let delivered =
            tokio::time::timeout(AT_ONCE, connection.call_tool(ANSWER_AS_AN_ARRAY, &args)).await;
        let Ok(Ok(blocks)) = delivered else {
            panic!("{road:?}: {delivered:?}");
        };
        let shown = format!("{blocks:?}");
        assert!(shown.contains("kept"), "{road:?}: {shown}");
        let _ = tokio::time::timeout(LIMIT, connection.close()).await;
    }
}

/// The decoder that a JSON body and a sanitized event go through. A message
/// that uses a reserved key is refused undecoded, as is one that cannot be
/// decoded for another reason. Read as an answer in an event, such a message
/// is the fixed error for the request it names, and is refused when it names
/// none. Read as the JSON body that answers a posted request, it is the
/// fixed error only when it names that request, and is refused when it names
/// another or none, so that it makes no message at all. A message that only
/// mentions the namespace is decoded as it was written, and an answer
/// written as an array in the protocol's order is decoded as the answer it
/// holds, as before.
#[test]
fn the_shared_decoder_refuses_what_it_does_not_decode_and_answers_for_an_answer() {
    use rmcp::model::RequestId;
    let state = ProtectedMetadataState::default();
    let id = json!(7);
    let (posted, another) = (RequestId::Number(7), RequestId::Number(8));
    let undecoded = Place::ALL
        .into_iter()
        .flat_map(|place| Member::ALL.map(|member| (place.tool(member), place.answer(member, &id))))
        .chain(
            other_undecodable_answers(&id)
                .into_iter()
                .map(|(name, line)| (name.to_string(), line)),
        )
        .chain([(
            RESERVED_KEY_BEHIND_A_MARK.to_string(),
            answer_with_a_reserved_key_behind_a_mark(&id),
        )]);
    for (name, line) in undecoded {
        assert!(state.parse(&line).is_err(), "{name}");
        for in_its_place in [
            state.parse_answer(&line),
            state.parse_body(&line, Some(&posted)),
        ] {
            let in_its_place = in_its_place.unwrap_or_else(|_| panic!("{name}"));
            let in_its_place = serde_json::to_value(in_its_place).unwrap();
            assert_eq!(fixed_error(&in_its_place, &id), Ok(()), "{name}");
        }
        assert!(state.parse_body(&line, Some(&another)).is_err(), "{name}");
        assert!(state.parse_body(&line, None).is_err(), "{name}");
    }
    for (name, line) in lines_that_end_no_request(&id) {
        assert!(state.parse(&line).is_err(), "{name}");
        assert!(state.parse_answer(&line).is_err(), "{name}");
        assert!(state.parse_body(&line, Some(&posted)).is_err(), "{name}");
    }
    for (name, line) in undecodable_answers_to_another_request(&id) {
        assert!(state.parse(&line).is_err(), "{name}");
        assert!(state.parse_body(&line, Some(&posted)).is_err(), "{name}");
    }
    for (name, line) in answers_that_only_mention_the_namespace(&id) {
        let as_written: Value = serde_json::from_slice(&line).unwrap();
        for decoded in [
            state.parse(&line),
            state.parse_answer(&line),
            state.parse_body(&line, Some(&posted)),
        ] {
            let decoded = decoded.unwrap_or_else(|_| panic!("{name}"));
            assert_eq!(serde_json::to_value(decoded).unwrap(), as_written, "{name}");
        }
    }
    let as_an_array = answer_as_an_array(&id);
    let as_an_object: Value = serde_json::from_slice(&plain_answer(&id, "kept")).unwrap();
    for decoded in [
        state.parse(&as_an_array),
        state.parse_answer(&as_an_array),
        state.parse_body(&as_an_array, Some(&posted)),
    ] {
        let decoded = decoded.expect("an answer as an array is decoded");
        assert_eq!(serde_json::to_value(decoded).unwrap(), as_an_object);
    }
}
