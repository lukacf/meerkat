use crate::error::LlmError;
use crate::types::{LlmDoneOutcome, LlmEvent, LlmStream};
use futures::StreamExt;

/// `stream` with the error it ends with (an `Err` item, or a `Done` whose
/// outcome is an error) passed through `authorizer`'s
/// [`meerkat_core::HttpAuthorizer::redact_response_diagnostic`]
/// ([`LlmError::redact_diagnostics`]): the error keeps its class and loses
/// any credential the provider echoed. Successful content is left as it is.
/// Without an authorizer, `stream` is returned unchanged.
pub fn redact_stream_diagnostics<'a>(
    stream: LlmStream<'a>,
    authorizer: Option<&'a dyn meerkat_core::HttpAuthorizer>,
) -> LlmStream<'a> {
    let Some(authorizer) = authorizer else {
        return stream;
    };
    redact_stream_errors(stream, move |message: &mut String| {
        authorizer.redact_response_diagnostic(message);
    })
}

/// `stream` with the error it ends with (an `Err` item, or a `Done` whose
/// outcome is an error) run through `redact`
/// ([`LlmError::redact_diagnostics`]): the error keeps its class and loses
/// what `redact` removes. Successful content is left as it is. A provider
/// client passes its own redaction here, which covers a client that signs
/// requests with a key of its own and has no authorizer.
#[cfg(not(target_arch = "wasm32"))]
pub fn redact_stream_errors<'a>(
    stream: LlmStream<'a>,
    redact: impl Fn(&mut String) + Send + 'a,
) -> LlmStream<'a> {
    Box::pin(stream.map(move |item| redact_stream_item(item, &redact)))
}

/// `stream` with the error it ends with (an `Err` item, or a `Done` whose
/// outcome is an error) run through `redact`
/// ([`LlmError::redact_diagnostics`]): the error keeps its class and loses
/// what `redact` removes. Successful content is left as it is. A provider
/// client passes its own redaction here, which covers a client that signs
/// requests with a key of its own and has no authorizer.
#[cfg(target_arch = "wasm32")]
pub fn redact_stream_errors<'a>(
    stream: LlmStream<'a>,
    redact: impl Fn(&mut String) + 'a,
) -> LlmStream<'a> {
    Box::pin(stream.map(move |item| redact_stream_item(item, &redact)))
}

fn redact_stream_item(
    mut item: Result<LlmEvent, LlmError>,
    redact: &impl Fn(&mut String),
) -> Result<LlmEvent, LlmError> {
    match &mut item {
        Err(error)
        | Ok(LlmEvent::Done {
            outcome: LlmDoneOutcome::Error { error },
        }) => error.redact_diagnostics(redact),
        Ok(_) => {}
    }
    item
}

pub fn ensure_terminal_done(mut stream: LlmStream<'_>) -> LlmStream<'_> {
    Box::pin(async_stream::stream! {
        while let Some(item) = stream.next().await {
            match item {
                Ok(event) => {
                    if matches!(event, LlmEvent::Done { .. }) {
                        yield Ok(event);
                        return;
                    }
                    yield Ok(event);
                }
                Err(error) => {
                    yield Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::Error { error },
                    });
                    return;
                }
            }
        }

        yield Ok(LlmEvent::Done {
            outcome: LlmDoneOutcome::Error {
                error: LlmError::IncompleteResponse {
                    message: "Stream ended without Done event".to_string(),
                },
            },
        });
    })
}

/// Splits a streamed response body into lines and decodes each complete
/// line as strict UTF-8.
///
/// Network chunks can end anywhere, including inside a multi-byte
/// character, so a chunk is never decoded on its own: its bytes are kept
/// until a line is complete, and only whole lines are decoded. A complete
/// line that is not valid UTF-8 is a [`LlmError::StreamParseError`];
/// nothing is ever replaced with U+FFFD.
#[derive(Default)]
pub struct Utf8LineBuffer {
    bytes: Vec<u8>,
    /// The first unread byte. Skip consumed lines until the next push
    /// instead of shifting the rest of the chunk for each newline.
    start: usize,
    /// Bytes in `start..scanned` contain no `\n`. The next search
    /// starts there, so a long line that arrives in many chunks has each of
    /// its bytes searched once.
    scanned: usize,
}

// Only expose unread bytes, as before the buffer retained a consumed prefix.
impl std::fmt::Debug for Utf8LineBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Utf8LineBuffer")
            .field("bytes", &&self.bytes[self.start..])
            .field("scanned", &(self.scanned - self.start))
            .finish()
    }
}

impl Utf8LineBuffer {
    /// An empty buffer with room for `capacity` bytes.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
            start: 0,
            scanned: 0,
        }
    }

    /// Append one network chunk.
    pub fn push(&mut self, chunk: &[u8]) {
        self.compact();
        self.bytes.extend_from_slice(chunk);
    }

    fn compact(&mut self) {
        if self.start != 0 {
            self.bytes.drain(..self.start);
            self.scanned -= self.start;
            self.start = 0;
        }
    }

    /// The next complete line, without its `\n`, or `None` while no
    /// complete line is buffered.
    pub fn next_line(&mut self) -> Option<Result<String, LlmError>> {
        self.next_line_str().map(|line| line.map(str::to_owned))
    }

    // SSE fields can be inspected in place. Only event data needs to outlive
    // the next read.
    fn next_line_str(&mut self) -> Option<Result<&str, LlmError>> {
        let Some(offset) = self.bytes[self.scanned..]
            .iter()
            .position(|byte| *byte == b'\n')
        else {
            self.scanned = self.bytes.len();
            return None;
        };
        let end = self.scanned + offset;
        let line = &self.bytes[self.start..end];
        self.start = end + 1;
        self.scanned = self.start;
        Some(std::str::from_utf8(line).map_err(invalid_line))
    }

    /// At the end of the stream: the bytes after the last `\n`, decoded
    /// strictly as one final line, or `None` when nothing is left. A
    /// character cut off by the end of the stream is an error, like any
    /// other invalid line.
    pub fn finish(&mut self) -> Result<Option<String>, LlmError> {
        let rest = self.take_partial_line();
        if rest.is_empty() {
            return Ok(None);
        }
        decode_stream_line(rest).map(Some)
    }

    /// At the end of the stream, for a reader that only reports what was
    /// left: the bytes after the last `\n`, undecoded, leaving the buffer
    /// empty. [`Self::finish`] is the strict form that decodes them as one
    /// final line.
    pub fn take_partial_line(&mut self) -> Vec<u8> {
        self.compact();
        self.scanned = 0;
        std::mem::take(&mut self.bytes)
    }
}

fn decode_stream_line(line: Vec<u8>) -> Result<String, LlmError> {
    String::from_utf8(line).map_err(|error| invalid_line(error.utf8_error()))
}

fn invalid_line(error: std::str::Utf8Error) -> LlmError {
    LlmError::StreamParseError {
        message: format!(
            "stream line is not valid UTF-8 at byte {}",
            error.valid_up_to()
        ),
    }
}

/// One step of an [`SseEventReader`]: a complete line that ended no event,
/// or the data of an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseStep {
    /// A complete line that ended no event: a field line, a comment, or a
    /// blank line with no `data` field before it.
    Line,
    /// The data of one event: the values of its `data` fields joined with
    /// `\n`.
    Event(String),
}

/// Reads a Server-Sent Events body as the format defines its events: an
/// event is the lines up to a blank line, and its data is the values of its
/// `data` fields joined with `\n` (each value without the one space that may
/// follow the colon). A blank line with no `data` field before it ends no
/// event. Comments (`:`) and other fields (`event`, `id`, `retry`) are read
/// and end nothing.
///
/// Lines end with `\n`; whitespace around a line is ignored, which drops the
/// `\r` of a `\r\n` (a lone `\r` does not end a line). Lines decode as strict
/// UTF-8 ([`Utf8LineBuffer`]). Once the body ended ([`Self::end`]), its last
/// line counts even without a line break, and an event whose blank line
/// never came is still read.
#[derive(Debug, Default)]
pub struct SseEventReader {
    lines: Utf8LineBuffer,
    /// The data of the event being read, once it has a `data` field.
    data: Option<String>,
    ended: bool,
}

impl SseEventReader {
    /// An empty reader with room for `capacity` bytes.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            lines: Utf8LineBuffer::with_capacity(capacity),
            data: None,
            ended: false,
        }
    }

    /// Append one network chunk.
    pub fn push(&mut self, chunk: &[u8]) {
        self.lines.push(chunk);
    }

    /// The body ended: [`Self::next_step`] then reads its last line and the event
    /// still open.
    pub fn end(&mut self) {
        self.ended = true;
    }

    /// The next step, or `None` until more of the body arrives (after
    /// [`Self::end`]: once everything is read). A line that is not valid
    /// UTF-8 is a [`LlmError::StreamParseError`].
    pub fn next_step(&mut self) -> Option<Result<SseStep, LlmError>> {
        if let Some(line) = self.lines.next_line_str() {
            return Some(line.map(|line| Self::read_line(&mut self.data, line)));
        }
        if !self.ended {
            return None;
        }
        match self.lines.finish() {
            Err(error) => return Some(Err(error)),
            Ok(Some(line)) => return Some(Ok(Self::read_line(&mut self.data, &line))),
            Ok(None) => {}
        }
        self.data.take().map(|data| Ok(SseStep::Event(data)))
    }

    fn read_line(pending: &mut Option<String>, line: &str) -> SseStep {
        let line = line.trim();
        if line.is_empty() {
            return pending.take().map_or(SseStep::Line, SseStep::Event);
        }
        if line.starts_with(':') {
            return SseStep::Line;
        }
        let (field, value) = line.split_once(':').map_or((line, ""), |(field, value)| {
            (field, value.strip_prefix(' ').unwrap_or(value))
        });
        if field == "data" {
            match pending {
                Some(data) => {
                    data.push('\n');
                    data.push_str(value);
                }
                None => *pending = Some(value.to_owned()),
            }
        }
        SseStep::Line
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod sse_event_tests {
    use super::*;

    /// Every step of `body` read in chunks of `chunk_len` bytes, the end of
    /// the body included.
    fn read(body: &str, chunk_len: usize) -> Vec<SseStep> {
        let mut reader = SseEventReader::with_capacity(8);
        let mut steps = Vec::new();
        for chunk in body.as_bytes().chunks(chunk_len) {
            reader.push(chunk);
            while let Some(step) = reader.next_step() {
                steps.push(step.expect("a valid line"));
            }
        }
        reader.end();
        while let Some(step) = reader.next_step() {
            steps.push(step.expect("a valid line"));
        }
        steps
    }

    fn events(steps: &[SseStep]) -> Vec<&str> {
        steps
            .iter()
            .filter_map(|step| match step {
                SseStep::Event(data) => Some(data.as_str()),
                SseStep::Line => None,
            })
            .collect()
    }

    /// An event ends at its blank line; its `data` fields join with `\n`;
    /// comments, other fields and a blank line with no data end nothing;
    /// `\r\n` line ends read like `\n`. The chunking never matters.
    #[test]
    fn events_end_at_blank_lines_and_join_their_data_lines() {
        let body =
            ": keepalive\n\nevent: delta\ndata: {\"a\":\ndata:1}\n\nid: 7\r\ndata: [DONE]\r\n\r\n";
        for chunk_len in 1..=body.len() {
            let steps = read(body, chunk_len);
            assert_eq!(
                events(&steps),
                vec!["{\"a\":\n1}", "[DONE]"],
                "chunks of {chunk_len} bytes"
            );
            // One step per line, and nothing more: the body ends on a line
            // break with no event open.
            assert_eq!(steps.len(), body.matches('\n').count());
        }
    }

    /// At the end of the body the last line counts without its line break,
    /// and an event whose blank line never came is read.
    #[test]
    fn the_end_of_the_body_reads_the_last_line_and_the_open_event() {
        assert_eq!(
            events(&read("data: one\n\ndata: two", 4)),
            vec!["one", "two"]
        );
        assert_eq!(events(&read("data: one\n", 4)), vec!["one"]);
        assert_eq!(events(&read(": only a comment", 4)), Vec::<&str>::new());
    }

    /// An empty `data` field is an event with empty data; a line that is not
    /// valid UTF-8 is a parse error.
    #[test]
    fn empty_data_is_an_event_and_invalid_utf8_is_an_error() {
        assert_eq!(events(&read("data:\n\n", 3)), vec![""]);
        let mut reader = SseEventReader::default();
        reader.push(b"data: \xFF\n");
        assert!(matches!(
            reader.next_step(),
            Some(Err(LlmError::StreamParseError { .. }))
        ));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod utf8_line_tests {
    use super::*;

    const TEXT: &str = "data: don\u{2019}t panic \u{1F642}\n\ndata: next\n";

    /// Lines come out whole and exact however the bytes were chunked, a
    /// chunk boundary inside a character included.
    #[test]
    fn lines_are_decoded_whole_whatever_the_chunk_boundaries() {
        let expected = vec![
            "data: don\u{2019}t panic \u{1F642}".to_owned(),
            String::new(),
            "data: next".to_owned(),
        ];
        let bytes = TEXT.as_bytes();
        for chunk_len in 1..=bytes.len() {
            let mut lines = Utf8LineBuffer::with_capacity(8);
            let mut decoded = Vec::new();
            for chunk in bytes.chunks(chunk_len) {
                lines.push(chunk);
                while let Some(line) = lines.next_line() {
                    decoded.push(line.expect("valid line"));
                }
            }
            assert_eq!(decoded, expected, "chunks of {chunk_len} bytes");
            assert_eq!(lines.finish().expect("nothing left"), None);
        }
    }

    /// A complete line that is not valid UTF-8 is a stream parse error, and
    /// so is a final line cut off inside a character; nothing is replaced.
    #[test]
    fn invalid_or_truncated_lines_are_stream_parse_errors() {
        let mut lines = Utf8LineBuffer::default();
        lines.push(b"data: bad \xFF byte\ndata: ok\n");
        assert!(matches!(
            lines.next_line(),
            Some(Err(LlmError::StreamParseError { .. }))
        ));
        assert_eq!(
            lines.next_line().map(|line| line.expect("valid line")),
            Some("data: ok".to_owned())
        );

        let mut truncated = Utf8LineBuffer::default();
        truncated.push("data: don".as_bytes());
        truncated.push(&"\u{2019}".as_bytes()[..2]);
        assert!(truncated.next_line().is_none());
        assert!(matches!(
            truncated.finish(),
            Err(LlmError::StreamParseError { .. })
        ));

        let mut tail = Utf8LineBuffer::default();
        tail.push("data: last \u{1F642}".as_bytes());
        assert_eq!(
            tail.finish().expect("a whole final line"),
            Some("data: last \u{1F642}".to_owned())
        );
        assert_eq!(tail.finish().expect("nothing left"), None);
    }

    #[test]
    fn pushing_between_reads_preserves_complete_lines_and_partial_utf8() {
        let mut lines = Utf8LineBuffer::default();
        lines.push(b"one\n\ntwo\n\xE2");
        assert_eq!(lines.next_line().unwrap().unwrap(), "one");
        lines.push(b"\x82");
        assert_eq!(lines.next_line().unwrap().unwrap(), "");
        assert_eq!(lines.next_line().unwrap().unwrap(), "two");
        assert!(lines.next_line().is_none());
        lines.push(b"\xAC\nend");
        assert_eq!(lines.next_line().unwrap().unwrap(), "€");
        assert_eq!(lines.take_partial_line(), b"end");
    }

    /// The bytes after the last line break come back undecoded for a reader
    /// that only reports them; the buffer is empty after, and reads on.
    #[test]
    fn debug_only_shows_unread_bytes_and_their_scan_position() {
        let mut lines = Utf8LineBuffer::default();
        lines.push(b"consumed\nnext");
        assert_eq!(lines.next_line().unwrap().unwrap(), "consumed");
        assert!(lines.next_line().is_none());
        let mut fresh = Utf8LineBuffer::default();
        fresh.push(b"next");
        assert!(fresh.next_line().is_none());
        assert_eq!(format!("{lines:?}"), format!("{fresh:?}"));
    }

    #[test]
    fn a_partial_line_is_taken_undecoded() {
        let mut lines = Utf8LineBuffer::default();
        lines.push(b"data: one\ndata: cut \xE2\x80");
        assert_eq!(
            lines.next_line().map(|line| line.expect("valid line")),
            Some("data: one".to_owned())
        );
        assert!(lines.next_line().is_none());
        assert_eq!(lines.take_partial_line(), b"data: cut \xE2\x80".to_vec());
        assert_eq!(lines.finish().expect("nothing left"), None);
        lines.push(b"next\n");
        assert_eq!(
            lines.next_line().map(|line| line.expect("valid line")),
            Some("next".to_owned())
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use meerkat_core::StopReason;

    #[tokio::test]
    async fn test_ensure_terminal_done_converts_error_to_done() {
        let inner = Box::pin(futures::stream::iter([
            Ok(LlmEvent::TextDelta {
                delta: "hi".to_string(),
                meta: None,
            }),
            Err(LlmError::ConnectionReset),
        ]));

        let mut stream = ensure_terminal_done(inner);
        let mut saw_done = false;

        while let Some(item) = stream.next().await {
            let event = item.expect("wrapper should not yield Err");
            match event {
                LlmEvent::TextDelta { .. } => {}
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::Error { error },
                } => {
                    assert!(matches!(error, LlmError::ConnectionReset));
                    saw_done = true;
                }
                other => panic!("Unexpected event: {other:?}"),
            }
        }

        assert!(saw_done, "Expected terminal Done event");
    }

    #[tokio::test]
    async fn test_ensure_terminal_done_appends_incomplete_done() {
        let inner = Box::pin(futures::stream::iter([Ok(LlmEvent::TextDelta {
            delta: "hi".to_string(),
            meta: None,
        })]));

        let mut stream = ensure_terminal_done(inner);
        let mut done_count = 0;

        while let Some(item) = stream.next().await {
            let event = item.expect("wrapper should not yield Err");
            if let LlmEvent::Done { outcome } = event {
                done_count += 1;
                match outcome {
                    LlmDoneOutcome::Error { error } => {
                        assert!(matches!(error, LlmError::IncompleteResponse { .. }));
                    }
                    LlmDoneOutcome::Success { .. } => panic!("Expected error outcome"),
                }
            }
        }

        assert_eq!(done_count, 1, "Expected exactly one Done event");
    }

    #[tokio::test]
    async fn test_ensure_terminal_done_stops_after_success_done() {
        let inner = Box::pin(futures::stream::iter([
            Ok(LlmEvent::TextDelta {
                delta: "hi".to_string(),
                meta: None,
            }),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(StopReason::EndTurn),
            }),
            Ok(LlmEvent::TextDelta {
                delta: "later".to_string(),
                meta: None,
            }),
        ]));

        let mut stream = ensure_terminal_done(inner);
        let mut done_count = 0;
        let mut saw_later_delta = false;

        while let Some(item) = stream.next().await {
            let event = item.expect("wrapper should not yield Err");
            match event {
                LlmEvent::TextDelta { delta, .. } => {
                    if delta == "later" {
                        saw_later_delta = true;
                    }
                }
                LlmEvent::Done { outcome } => {
                    done_count += 1;
                    assert!(matches!(outcome, LlmDoneOutcome::Success { .. }));
                }
                _ => {}
            }
        }

        assert_eq!(done_count, 1, "Expected exactly one Done event");
        assert!(
            !saw_later_delta,
            "Expected stream to stop yielding events after Done"
        );
    }
}
