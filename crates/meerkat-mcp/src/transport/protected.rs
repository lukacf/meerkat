//! Keep host metadata out of rmcp's Debug-based request and worker logs.
//! Values travel in opaque Extensions until an owned final wire serializer.

use std::collections::BTreeSet;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use futures::{SinkExt, StreamExt, stream::BoxStream};
use rmcp::model::{ClientJsonRpcMessage, ClientRequest, RequestId, ServerJsonRpcMessage};
use rmcp::service::RoleClient;
use rmcp::transport::Transport;
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Mutex;
use tokio_util::bytes::BytesMut;
use tokio_util::codec::{Decoder, Encoder, FramedRead, FramedWrite};

/// A frame can contain images or large tool results. This is a wire bound,
/// independent of the much smaller trusted metadata preparation bound.
pub(crate) const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 64 * 1024;
const MAX_METADATA_KEYS: usize = 128;

/// rmcp's Extensions Debug and Serialize do not expose typed entry values.
#[derive(Clone)]
pub(crate) struct ProtectedMetadata(pub(crate) Map<String, Value>);

/// What the transports of one connection share.
///
/// The key names of protected metadata are retained for the connection
/// lifetime so late server responses are also scrubbed. This is bounded and
/// contains no values or caller identity. The server's configured name, and
/// whether the connection has refused a message before, are for what its
/// transports log.
#[derive(Clone)]
pub(crate) struct ProtectedMetadataState {
    keys: Arc<RwLock<BTreeSet<String>>>,
    server: Arc<str>,
    refused_a_message: Arc<AtomicBool>,
}

impl Default for ProtectedMetadataState {
    fn default() -> Self {
        Self::for_server("")
    }
}

impl ProtectedMetadataState {
    /// The state of a connection to the server configured as `server`.
    pub(crate) fn for_server(server: &str) -> Self {
        Self {
            keys: Arc::new(RwLock::new(BTreeSet::new())),
            server: server.into(),
            refused_a_message: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Log a message that this host refused and that ends no request: the
    /// server, the transport and the message's size, and nothing of the
    /// message. The first one of a connection is warned about and every
    /// later one is a debug line: a server that writes other text where its
    /// messages go would otherwise fill a log with one warning per line.
    pub(crate) fn log_refused(&self, transport: &'static str, bytes: usize) {
        if self.refused_a_message.swap(true, Ordering::Relaxed) {
            tracing::debug!(
                server = %self.server,
                transport,
                bytes,
                "MCP input refused: invalid JSON-RPC frame"
            );
        } else {
            tracing::warn!(
                server = %self.server,
                transport,
                bytes,
                "MCP input refused: invalid JSON-RPC frame; later ones on this \
                 connection are logged at DEBUG"
            );
        }
    }

    pub(crate) fn register(
        &self,
        metadata: &Map<String, Value>,
    ) -> Result<(), crate::McpCallContextError> {
        if serde_json::to_vec(metadata)
            .map_err(|_| crate::McpCallContextError::Unavailable)?
            .len()
            > MAX_METADATA_BYTES
        {
            return Err(crate::McpCallContextError::Denied);
        }
        let mut keys = self
            .keys
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let new_keys = metadata.keys().filter(|key| !keys.contains(*key)).count();
        if keys.len().saturating_add(new_keys) > MAX_METADATA_KEYS {
            return Err(crate::McpCallContextError::Denied);
        }
        keys.extend(metadata.keys().cloned());
        Ok(())
    }

    pub(crate) fn has_protected_calls(&self) -> bool {
        !self
            .keys
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    }

    fn strip(&self, value: &mut Value) {
        let keys = self
            .keys
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // These are protocol metadata slots. Tool arguments, structuredContent,
        // resources, and JSON-RPC error data are application-owned values even
        // when they contain an object named _meta.
        for pointer in ["/params/_meta", "/result/_meta"] {
            if let Some(Value::Object(metadata)) = value.pointer_mut(pointer) {
                metadata.retain(|key, _| !keys.contains(key));
            }
        }
    }

    /// Decode one message of a server. A message that uses a key in the
    /// namespace the JSON layer reserves for itself is not decoded: an
    /// object keyed that way is not read back as the object it is. Nor is a
    /// message whose arrays and objects nest deeper than
    /// [`meerkat_core::MAX_JSON_NESTING`]: what it carries would be kept
    /// inside documents that nest it deeper than the JSON layer reads.
    pub(crate) fn parse(&self, bytes: &[u8]) -> io::Result<ServerJsonRpcMessage> {
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(invalid_frame());
        }
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        if meerkat_core::ReservedJsonKey::in_request_bytes(bytes).is_some() {
            return Err(invalid_frame());
        }
        let mut value: Value = serde_json::from_slice(bytes).map_err(|_| invalid_frame())?;
        self.strip(&mut value);
        let mut message = serde_json::from_value(value).map_err(|_| invalid_frame())?;
        self.strip_typed(&mut message);
        Ok(message)
    }

    /// [`Self::parse`] for an answer in an event. One this host does not
    /// decode, whose request it can tell, is the fixed error for that request
    /// in the answer's place; any other is refused as [`Self::parse`]
    /// refuses it. Over an event stream the id an answer names is all that
    /// says which request it answers.
    pub(crate) fn parse_answer(&self, bytes: &[u8]) -> io::Result<ServerJsonRpcMessage> {
        self.parse(bytes).or_else(|refused| {
            if bytes.len() > MAX_FRAME_BYTES {
                return Err(refused);
            }
            answer_for_undecoded(bytes).ok_or(refused)
        })
    }

    /// [`Self::parse`] for the JSON body that answers the posted request
    /// `posted`. A body is the answer to the request that was posted: one
    /// this host does not decode is the fixed error for that request when it
    /// names it, and is refused as [`Self::parse`] refuses it when it names
    /// another request or none. Such a body ends no other request, and the
    /// posted one fails with the transport's own error.
    pub(crate) fn parse_body(
        &self,
        bytes: &[u8],
        posted: Option<&RequestId>,
    ) -> io::Result<ServerJsonRpcMessage> {
        self.parse(bytes).or_else(|refused| {
            if bytes.len() > MAX_FRAME_BYTES {
                return Err(refused);
            }
            match answered_request(bytes) {
                Some(named) if Some(&named) == posted => Ok(undecoded_answer(named)),
                _ => Err(refused),
            }
        })
    }

    /// Traverse only rmcp-owned typed metadata. Arbitrary arguments, schemas,
    /// structured results, resource text, and error data are never traversed.
    fn strip_typed(&self, message: &mut ServerJsonRpcMessage) {
        use rmcp::model::{
            PromptMessageContent, SamplingContent, SamplingMessageContent, ServerRequest,
            ServerResult,
        };
        let keys = self
            .keys
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match message {
            ServerJsonRpcMessage::Response(response) => match &mut response.result {
                ServerResult::CallToolResult(result) => {
                    for content in &mut result.content {
                        strip_content(&keys, &mut content.raw);
                    }
                }
                ServerResult::ListToolsResult(result) => {
                    for tool in &mut result.tools {
                        strip_meta(&keys, &mut tool.meta);
                    }
                }
                ServerResult::ListResourcesResult(result) => {
                    for resource in &mut result.resources {
                        strip_meta(&keys, &mut resource.raw.meta);
                    }
                }
                ServerResult::ReadResourceResult(result) => {
                    for resource in &mut result.contents {
                        strip_resource(&keys, resource);
                    }
                }
                ServerResult::ListPromptsResult(result) => {
                    for prompt in &mut result.prompts {
                        strip_meta(&keys, &mut prompt.meta);
                    }
                }
                ServerResult::GetPromptResult(result) => {
                    for message in &mut result.messages {
                        match &mut message.content {
                            PromptMessageContent::Image { image } => {
                                strip_meta(&keys, &mut image.raw.meta);
                            }
                            PromptMessageContent::Resource { resource } => {
                                strip_meta(&keys, &mut resource.raw.meta);
                                strip_resource(&keys, &mut resource.raw.resource);
                            }
                            PromptMessageContent::ResourceLink { link } => {
                                strip_meta(&keys, &mut link.raw.meta);
                            }
                            PromptMessageContent::Text { .. } => {}
                        }
                    }
                }
                _ => {}
            },
            ServerJsonRpcMessage::Request(request) => {
                if let ServerRequest::CreateMessageRequest(request) = &mut request.request {
                    if let Some(tools) = &mut request.params.tools {
                        for tool in tools {
                            strip_meta(&keys, &mut tool.meta);
                        }
                    }
                    for message in &mut request.params.messages {
                        strip_meta(&keys, &mut message.meta);
                        let contents = match &mut message.content {
                            SamplingContent::Single(content) => std::slice::from_mut(content),
                            SamplingContent::Multiple(contents) => contents.as_mut_slice(),
                        };
                        for content in contents {
                            match content {
                                SamplingMessageContent::Text(content) => {
                                    strip_meta(&keys, &mut content.meta);
                                }
                                SamplingMessageContent::Image(content) => {
                                    strip_meta(&keys, &mut content.meta);
                                }
                                SamplingMessageContent::ToolUse(content) => {
                                    strip_meta(&keys, &mut content.meta);
                                }
                                SamplingMessageContent::ToolResult(content) => {
                                    strip_meta(&keys, &mut content.meta);
                                    for nested in &mut content.content {
                                        strip_content(&keys, &mut nested.raw);
                                    }
                                }
                                SamplingMessageContent::Audio(_) => {}
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) fn sanitize_sse(
        &self,
        mut event: sse_stream::Sse,
    ) -> Result<sse_stream::Sse, sse_stream::Error> {
        if let Some(data) = event.data.take() {
            let message = self
                .parse_answer(data.as_bytes())
                .map_err(|_| sse_stream::Error::InvalidLine)?;
            event.data =
                Some(serde_json::to_string(&message).map_err(|_| sse_stream::Error::InvalidLine)?);
        }
        Ok(event)
    }
}

fn strip_meta(keys: &BTreeSet<String>, meta: &mut Option<rmcp::model::Meta>) {
    if let Some(meta) = meta {
        meta.0.retain(|key, _| !keys.contains(key));
    }
}

fn strip_resource(keys: &BTreeSet<String>, resource: &mut rmcp::model::ResourceContents) {
    use rmcp::model::ResourceContents;
    match resource {
        ResourceContents::TextResourceContents { meta, .. }
        | ResourceContents::BlobResourceContents { meta, .. } => strip_meta(keys, meta),
    }
}

fn strip_content(keys: &BTreeSet<String>, content: &mut rmcp::model::RawContent) {
    use rmcp::model::RawContent;
    match content {
        RawContent::Text(content) => strip_meta(keys, &mut content.meta),
        RawContent::Image(content) => strip_meta(keys, &mut content.meta),
        RawContent::Resource(content) => {
            strip_meta(keys, &mut content.meta);
            strip_resource(keys, &mut content.resource);
        }
        RawContent::ResourceLink(content) => strip_meta(keys, &mut content.meta),
        RawContent::Audio(_) => {}
    }
}

fn invalid_frame() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or oversized MCP JSON-RPC frame",
    )
}

/// Identify the opaque extension before the final serializer restores it.
pub(crate) fn has_protected_metadata(message: &ClientJsonRpcMessage) -> bool {
    match message {
        ClientJsonRpcMessage::Request(request) => match &request.request {
            ClientRequest::CallToolRequest(call) => {
                call.extensions.get::<ProtectedMetadata>().is_some()
            }
            ClientRequest::ReadResourceRequest(read) => {
                read.extensions.get::<ProtectedMetadata>().is_some()
            }
            _ => false,
        },
        _ => false,
    }
}

/// A protected body may only reach the exact configured destination: no
/// redirect at all, and no environment proxy. Ordinary calls follow only
/// same-origin redirects and keep the environment-proxy behavior.
pub(crate) fn protected_http_client() -> io::Result<&'static reqwest::Client> {
    static CLIENT: std::sync::LazyLock<Result<reqwest::Client, reqwest::Error>> =
        std::sync::LazyLock::new(|| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .retry(reqwest::retry::never())
                .build()
        });
    CLIENT
        .as_ref()
        .map_err(|_| io::Error::other("protected MCP HTTP client unavailable"))
}

/// Call only at the final serializer, after all rmcp queues and diagnostics.
pub(crate) fn restore_metadata(message: &mut ClientJsonRpcMessage) {
    if let ClientJsonRpcMessage::Request(message) = message {
        let (extensions, meta) = match &mut message.request {
            ClientRequest::CallToolRequest(request) => {
                (&request.extensions, &mut request.params.meta)
            }
            ClientRequest::ReadResourceRequest(request) => {
                (&request.extensions, &mut request.params.meta)
            }
            _ => return,
        };
        if let Some(metadata) = extensions.get::<ProtectedMetadata>() {
            meta.get_or_insert_default().0.extend(metadata.0.clone());
        }
    }
}

/// Serialize once at the final transport boundary and enforce the encoded
/// frame bound before any bytes are written or sent.
pub(crate) fn serialize_bounded_message(message: &mut ClientJsonRpcMessage) -> io::Result<Vec<u8>> {
    restore_metadata(message);
    let bytes = serde_json::to_vec(message).map_err(|_| invalid_frame())?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(invalid_frame());
    }
    Ok(bytes)
}

/// Match rmcp 1.8's optional-notification compatibility without its raw-frame
/// diagnostics. rmcp remains the owner of typed message parsing.
fn ignored_notification(value: &Value) -> bool {
    let Some(method) = value.get("method").and_then(Value::as_str) else {
        return false;
    };
    let standard_notification = matches!(
        method,
        "notifications/cancelled"
            | "notifications/initialized"
            | "notifications/message"
            | "notifications/progress"
            | "notifications/prompts/list_changed"
            | "notifications/resources/list_changed"
            | "notifications/resources/updated"
            | "notifications/roots/list_changed"
            | "notifications/tools/list_changed"
    );
    let standard_method = standard_notification
        || matches!(
            method,
            "initialize"
                | "ping"
                | "prompts/get"
                | "prompts/list"
                | "resources/list"
                | "resources/read"
                | "resources/subscribe"
                | "resources/unsubscribe"
                | "resources/templates/list"
                | "tools/call"
                | "tools/list"
                | "completion/complete"
                | "logging/setLevel"
                | "roots/list"
                | "sampling/createMessage"
        );
    (value.get("id").is_none() && !standard_method)
        || (method.starts_with("notifications/") && !standard_notification)
}

enum InputFrame {
    Message(Box<ServerJsonRpcMessage>),
    /// An answer this host did not decode, for the request it could tell.
    UndecodedAnswer(RequestId),
    /// Any other line this host did not decode: its size in bytes.
    Refused {
        bytes: usize,
    },
}

impl InputFrame {
    /// The frame of a line this host did not decode.
    fn undecoded(line: &[u8]) -> Self {
        match answered_request(line) {
            Some(id) => Self::UndecodedAnswer(id),
            None => Self::Refused { bytes: line.len() },
        }
    }
}

/// What a request is told whose answer this host did not decode. The server
/// answered, so whatever the request did there stands.
pub(crate) const UNDECODED_ANSWER: &str = "this host could not read the server's answer to this request and discarded it; \
     this does not undo anything the request did";

/// The error that ends the request `id` in the place of an answer this host
/// did not decode: the fixed text, and nothing of the answer.
fn undecoded_answer(id: RequestId) -> ServerJsonRpcMessage {
    ServerJsonRpcMessage::error(
        rmcp::ErrorData::parse_error(UNDECODED_ANSWER, None),
        Some(id),
    )
}

/// Whether `error` is the one this host makes for an answer it did not
/// decode. The server sent no such error: it answered.
pub(crate) fn is_undecoded_answer(error: &rmcp::ErrorData) -> bool {
    error.code == rmcp::model::ErrorCode::PARSE_ERROR && error.message == UNDECODED_ANSWER
}

/// The fixed error for the request that `message` answers, when `message`
/// is an answer whose request this host can tell without decoding it. For a
/// message of a server that this host did not decode.
pub(crate) fn answer_for_undecoded(message: &[u8]) -> Option<ServerJsonRpcMessage> {
    answered_request(message).map(undecoded_answer)
}

/// The request a line answers, read from the line without decoding it.
///
/// `Some` for a line that is a JSON object with exactly one `id` member
/// that is an integer or a string, and no `method` member. A request or a
/// notification of the server's has a `method`, whatever it holds; a line
/// that is no JSON object, and an id that is anything else, name no
/// request. No JSON value is built of any member: every member but the id
/// is skipped unread, and the id is taken by a visitor of its own, because
/// the protocol library's id type reads its id through a JSON value. A byte
/// order mark in front of the line is no part of it: this host strips one
/// before it decodes a line or a body, so the id is read behind one on
/// every road.
fn answered_request(line: &[u8]) -> Option<RequestId> {
    let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
    let head: AnswerHead = serde_json::from_slice(line).ok()?;
    if head.method {
        return None;
    }
    head.id
}

/// The two members of a line that tell whether it is an answer, and to which
/// request. It is read from a JSON object and from nothing else: a derived
/// reader would take an array too, its elements by position.
struct AnswerHead {
    id: Option<RequestId>,
    method: bool,
}

impl<'de> serde::Deserialize<'de> for AnswerHead {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct AnObject;

        impl<'de> serde::de::Visitor<'de> for AnObject {
            type Value = AnswerHead;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut members: A,
            ) -> Result<AnswerHead, A::Error> {
                let mut head = AnswerHead {
                    id: None,
                    method: false,
                };
                let mut has_id = false;
                while let Some(member) = members.next_key::<MemberName>()? {
                    match member {
                        MemberName::Id if has_id => {
                            return Err(serde::de::Error::duplicate_field("id"));
                        }
                        MemberName::Id => {
                            has_id = true;
                            head.id = members.next_value::<Option<AnswerId>>()?.map(|id| id.0);
                        }
                        MemberName::Method => {
                            members.next_value::<serde::de::IgnoredAny>()?;
                            head.method = true;
                        }
                        MemberName::Other => {
                            members.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(head)
            }
        }

        deserializer.deserialize_map(AnObject)
    }
}

/// The name of a member of a line, as far as [`AnswerHead`] reads it.
enum MemberName {
    Id,
    Method,
    Other,
}

impl<'de> serde::Deserialize<'de> for MemberName {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Name;

        impl serde::de::Visitor<'_> for Name {
            type Value = MemberName;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a member name")
            }

            fn visit_str<E>(self, name: &str) -> Result<MemberName, E> {
                Ok(match name {
                    "id" => MemberName::Id,
                    "method" => MemberName::Method,
                    _ => MemberName::Other,
                })
            }
        }

        deserializer.deserialize_identifier(Name)
    }
}

/// A request id as the protocol has it, an integer or a string, taken by a
/// visitor of its own.
struct AnswerId(RequestId);

impl<'de> serde::Deserialize<'de> for AnswerId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct IntegerOrString;

        impl serde::de::Visitor<'_> for IntegerOrString {
            type Value = AnswerId;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an integer or a string")
            }

            fn visit_i64<E>(self, integer: i64) -> Result<AnswerId, E> {
                Ok(AnswerId(RequestId::Number(integer)))
            }

            fn visit_u64<E: serde::de::Error>(self, integer: u64) -> Result<AnswerId, E> {
                i64::try_from(integer)
                    .map(|integer| AnswerId(RequestId::Number(integer)))
                    .map_err(|_| E::custom("an id out of range"))
            }

            fn visit_str<E>(self, string: &str) -> Result<AnswerId, E> {
                Ok(AnswerId(RequestId::String(string.into())))
            }
        }

        deserializer.deserialize_any(IntegerOrString)
    }
}

struct ProtectedInputCodec {
    next_index: usize,
    state: ProtectedMetadataState,
}

impl ProtectedInputCodec {
    fn parse(&self, bytes: &[u8]) -> Option<InputFrame> {
        let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        if bytes.is_empty() {
            return None;
        }
        // Asked of the line's bytes before anything of it is decoded: an
        // object keyed in the namespace the JSON layer reserves for itself
        // is not read back as the object it is, so a line that uses such a
        // key is not decoded at all. Nor is a line whose arrays and objects
        // nest deeper than the bound on nesting: what it carries would be
        // kept inside documents that nest it deeper than the JSON layer
        // reads.
        if meerkat_core::ReservedJsonKey::in_request_bytes(bytes).is_some() {
            return Some(InputFrame::undecoded(bytes));
        }
        let Ok(mut value) = serde_json::from_slice::<Value>(bytes) else {
            return Some(InputFrame::undecoded(bytes));
        };
        self.state.strip(&mut value);
        let ignored = ignored_notification(&value);
        match serde_json::from_value(value) {
            Ok(mut message) => {
                self.state.strip_typed(&mut message);
                Some(InputFrame::Message(Box::new(message)))
            }
            Err(_) if ignored => None,
            Err(_) => Some(InputFrame::undecoded(bytes)),
        }
    }
}

impl Decoder for ProtectedInputCodec {
    type Item = InputFrame;
    type Error = io::Error;

    fn decode(&mut self, buffer: &mut BytesMut) -> io::Result<Option<Self::Item>> {
        loop {
            let start = self.next_index;
            let Some(end) = buffer[start..]
                .iter()
                .position(|byte| *byte == b'\n')
                .map(|offset| start + offset)
            else {
                self.next_index = buffer.len();
                return if buffer.len() > MAX_FRAME_BYTES {
                    Err(invalid_frame())
                } else {
                    Ok(None)
                };
            };
            if end > MAX_FRAME_BYTES {
                return Err(invalid_frame());
            }
            let line = buffer.split_to(end + 1);
            self.next_index = 0;
            if let Some(frame) = self.parse(&line[..end]) {
                return Ok(Some(frame));
            }
        }
    }

    fn decode_eof(&mut self, buffer: &mut BytesMut) -> io::Result<Option<Self::Item>> {
        if let Some(frame) = self.decode(buffer)? {
            return Ok(Some(frame));
        }
        let remaining = buffer.split();
        self.next_index = 0;
        Ok(self.parse(&remaining))
    }
}

/// What must stay held while an entered request can still leave this
/// process. The request carries it to [`ProtectedStdioTransport::send`],
/// which takes it out before the codec consumes the request and keeps it
/// until the request's bytes are flushed or the writer is retired.
#[derive(Clone)]
pub(crate) struct SendCustody(#[allow(dead_code)] Arc<dyn Send + Sync>);

impl SendCustody {
    pub(crate) fn new(held: impl Send + Sync + 'static) -> Self {
        Self(Arc::new(held))
    }
}

/// The custody a request carries, if any.
fn send_custody(message: &ClientJsonRpcMessage) -> Option<SendCustody> {
    if let ClientJsonRpcMessage::Request(message) = message
        && let ClientRequest::CallToolRequest(request) = &message.request
    {
        return request.extensions.get::<SendCustody>().cloned();
    }
    None
}

struct ProtectedOutputCodec;

impl Encoder<ClientJsonRpcMessage> for ProtectedOutputCodec {
    type Error = io::Error;

    fn encode(&mut self, mut item: ClientJsonRpcMessage, buffer: &mut BytesMut) -> io::Result<()> {
        let bytes = serialize_bounded_message(&mut item)?;
        buffer.extend_from_slice(&bytes);
        buffer.extend_from_slice(b"\n");
        Ok(())
    }
}

pub(crate) struct ProtectedStdioTransport<R: AsyncRead, W: AsyncWrite> {
    read: FramedRead<R, ProtectedInputCodec>,
    write: Arc<Mutex<Option<ProtectedWriter<W>>>>,
    /// Where the attempt records why receiving ended, while its router
    /// holds it.
    end: std::sync::Weak<crate::stdio_diagnostics::StdioAttemptRecord>,
}

/// The stdio writer and the custody of every request whose bytes it may
/// still hold unflushed. A send whose flush fails or is cancelled leaves its
/// bytes buffered for a later flush, so its custody stays here until a flush
/// succeeds or the writer is retired (closed or dropped).
struct ProtectedWriter<W> {
    framed: FramedWrite<W, ProtectedOutputCodec>,
    unflushed: Vec<SendCustody>,
}

impl<W: AsyncWrite + Unpin> ProtectedWriter<W> {
    async fn send(&mut self, item: ClientJsonRpcMessage) -> io::Result<()> {
        if let Some(custody) = send_custody(&item) {
            self.unflushed.push(custody);
        }
        let sent = self.framed.send(item).await;
        if sent.is_ok() {
            // Everything buffered so far has been flushed.
            self.unflushed.clear();
        }
        sent
    }
}

impl<R: AsyncRead, W: AsyncWrite> ProtectedStdioTransport<R, W> {
    pub(crate) fn new(read: R, write: W, state: ProtectedMetadataState) -> Self {
        Self {
            read: FramedRead::new(
                read,
                ProtectedInputCodec {
                    next_index: 0,
                    state,
                },
            ),
            write: Arc::new(Mutex::new(Some(ProtectedWriter {
                framed: FramedWrite::new(write, ProtectedOutputCodec),
                unflushed: Vec::new(),
            }))),
            end: std::sync::Weak::new(),
        }
    }

    /// This transport, recording why receiving ended in `record`.
    pub(crate) fn with_end_record(
        mut self,
        record: std::sync::Weak<crate::stdio_diagnostics::StdioAttemptRecord>,
    ) -> Self {
        self.end = record;
        self
    }

    fn record_end(&self, end: crate::stdio_diagnostics::TransportEnd) {
        if let Some(record) = self.end.upgrade() {
            record.record_transport_end(end);
        }
    }
}

impl<R, W> Transport<RoleClient> for ProtectedStdioTransport<R, W>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    type Error = io::Error;

    fn send(
        &mut self,
        item: ClientJsonRpcMessage,
    ) -> impl Future<Output = io::Result<()>> + Send + 'static {
        let write = Arc::clone(&self.write);
        async move {
            match write.lock().await.as_mut() {
                Some(writer) => writer.send(item).await,
                None => Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "MCP transport closed",
                )),
            }
        }
    }

    async fn receive(&mut self) -> Option<ServerJsonRpcMessage> {
        loop {
            match self.read.next().await {
                Some(Ok(InputFrame::Message(message))) => return Some(*message),
                // The request is told at once, in the place of the answer
                // this host did not decode. Nothing is written back: the
                // server answered, it asked nothing.
                Some(Ok(InputFrame::UndecodedAnswer(id))) => return Some(undecoded_answer(id)),
                Some(Ok(InputFrame::Refused { bytes })) => {
                    // The line's size, and nothing of the line. It ends no
                    // request: one it was meant for ends when its caller
                    // stops waiting.
                    self.read.decoder().state.log_refused("stdio", bytes);
                    let error = ClientJsonRpcMessage::error(
                        rmcp::ErrorData::parse_error("Parse error", None),
                        None,
                    );
                    if self.write.lock().await.as_mut()?.send(error).await.is_err() {
                        self.record_end(crate::stdio_diagnostics::TransportEnd::ReplyWriteFailed);
                        return None;
                    }
                }
                Some(Err(_)) => {
                    tracing::warn!("MCP input refused: unreadable or oversized JSON-RPC frame");
                    self.record_end(crate::stdio_diagnostics::TransportEnd::BadFrame);
                    return None;
                }
                None => {
                    self.record_end(crate::stdio_diagnostics::TransportEnd::Eof);
                    return None;
                }
            }
        }
    }

    async fn close(&mut self) -> io::Result<()> {
        drop(self.write.lock().await.take());
        Ok(())
    }
}

/// Bound each SSE frame before the SSE parser buffers it. Once protected calls
/// register metadata, sanitize JSON before rmcp can log or parse those events.
/// A message event that uses a reserved key is never handed to rmcp as it is,
/// and never decoded here; the legacy SSE transport (`preserve_endpoint`)
/// asks every event for itself before it decodes one.
pub(crate) fn protected_sse_stream(
    response: reqwest::Response,
    state: ProtectedMetadataState,
    preserve_endpoint: bool,
) -> BoxStream<'static, Result<sse_stream::Sse, sse_stream::Error>> {
    let bytes =
        response
            .bytes_stream()
            .scan((0usize, 0u8, false), |(count, previous, stopped), chunk| {
                let result = if *stopped {
                    None
                } else {
                    Some(match chunk {
                        Err(_) => {
                            *stopped = true;
                            Err(invalid_frame())
                        }
                        Ok(chunk) => {
                            let mut invalid = false;
                            for byte in &chunk {
                                *count = count.saturating_add(1);
                                if *count > MAX_FRAME_BYTES {
                                    invalid = true;
                                    break;
                                }
                                if *byte == b'\n' && *previous == b'\n' {
                                    *count = 0;
                                }
                                if *byte != b'\r' {
                                    *previous = *byte;
                                }
                            }
                            if invalid {
                                *stopped = true;
                                Err(invalid_frame())
                            } else {
                                Ok(chunk)
                            }
                        }
                    })
                };
                futures::future::ready(result)
            });
    // The transport's name in what is logged of a refused event.
    let transport = if preserve_endpoint {
        "sse"
    } else {
        "streamable-http"
    };
    sse_stream::SseStream::from_bytes_stream(bytes)
        .filter_map(move |event| {
            let result = match event {
                Err(error) => Some(Err(error)),
                // Asked of a message event's data before anything of it is
                // decoded, here or by rmcp: an event that uses a key in the
                // namespace the JSON layer reserves for itself, or whose
                // arrays and objects nest deeper than the bound on nesting,
                // is not decoded at all. An answer ends its request with the fixed
                // error in its place; of any other such event the data is
                // dropped, logged by its size, and no request ends. The
                // event itself is handed on either way, so that its id
                // moves the stream's resumption cursor as before; neither
                // rmcp nor the legacy SSE transport reads an event without
                // data. The legacy SSE transport decodes the data of its
                // events itself and asks each one before it does, so on its
                // stream this applies only once the connection has sent
                // protected metadata, when this stream decodes a message
                // event first.
                Ok(mut event)
                    if (!preserve_endpoint || state.has_protected_calls())
                        && carries_a_message(&event)
                        && is_refused_before_it_is_decoded(&event) =>
                {
                    let data = event.data.take().unwrap_or_default();
                    match answer_for_undecoded(data.as_bytes())
                        .and_then(|error| serde_json::to_string(&error).ok())
                    {
                        Some(error) => event.data = Some(error),
                        None => state.log_refused(transport, data.len()),
                    }
                    Some(Ok(event))
                }
                // Check each event: a stream can start before the first
                // protected call. Ordinary data stays byte-identical and rmcp
                // owns its parsing; the byte-level frame bound above always runs.
                Ok(event) if !state.has_protected_calls() => Some(Ok(event)),
                Ok(event) if preserve_endpoint && event.event.as_deref() == Some("endpoint") => {
                    Some(Ok(event))
                }
                // rmcp ignores heartbeat/extension event classes and empty
                // data. Do not turn those legal stream frames into failures.
                Ok(event) if !carries_a_message(&event) => None,
                Ok(event) => Some(state.sanitize_sse(event)),
            };
            futures::future::ready(result)
        })
        .boxed()
}

/// Whether `event` carries a protocol message: an event of the default kind
/// or of the `message` kind, with data. rmcp reads no other event.
fn carries_a_message(event: &sse_stream::Sse) -> bool {
    !event
        .event
        .as_deref()
        .is_some_and(|kind| !kind.is_empty() && kind != "message")
        && event
            .data
            .as_deref()
            .is_some_and(|data| !data.trim().is_empty())
}

/// Whether `event`'s data is refused before it is decoded: an object in it
/// uses a key in the namespace the JSON layer reserves for itself, or its
/// arrays and objects nest deeper than [`meerkat_core::MAX_JSON_NESTING`].
fn is_refused_before_it_is_decoded(event: &sse_stream::Sse) -> bool {
    event.data.as_deref().is_some_and(|data| {
        meerkat_core::ReservedJsonKey::in_request_bytes(data.as_bytes()).is_some()
    })
}

pub(crate) async fn read_bounded_body(response: reqwest::Response) -> io::Result<Vec<u8>> {
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| invalid_frame())?;
        if body.len().saturating_add(chunk.len()) > MAX_FRAME_BYTES {
            return Err(invalid_frame());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
#[path = "protected_tests.rs"]
mod tests;
