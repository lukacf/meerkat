//! Bounded capture and compact rendering of shell command output.
//!
//! Foreground calls and background jobs share one policy. Each stream keeps
//! its head and its tail within a character cap. A cut moves to a line
//! boundary when the line it lands in fits the cap, so neither side starts or
//! ends mid-line. The marker between the two sides names the omitted lines,
//! the line where the head ends and the line where the tail starts, so the
//! model can page the middle with a narrower command.

use std::collections::VecDeque;

use tokio::io::AsyncReadExt;

/// Character caps for one command's streams: stdout gets the configured cap
/// and stderr half of it. Each keeps at least one character per side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct OutputCaps {
    pub(super) stdout_chars: usize,
    pub(super) stderr_chars: usize,
}

impl OutputCaps {
    pub(super) fn from_max_output_chars(max_output_chars: usize) -> Self {
        let stdout_chars = max_output_chars.max(2);
        Self {
            stdout_chars,
            stderr_chars: (stdout_chars / 2).max(2),
        }
    }
}

/// Bytes captured per side of a stream for a character cap: a UTF-8
/// character is at most four bytes.
pub(super) fn capture_bytes_for_chars(max_chars: usize) -> usize {
    max_chars.saturating_mul(4)
}

fn is_utf8_continuation(byte: u8) -> bool {
    (byte & 0b1100_0000) == 0b1000_0000
}

/// Drop leading UTF-8 continuation bytes so a tail cut mid-character decodes
/// cleanly.
fn skip_utf8_continuation(bytes: &[u8]) -> &[u8] {
    let skip = bytes
        .iter()
        .take(3)
        .take_while(|byte| is_utf8_continuation(**byte))
        .count();
    &bytes[skip..]
}

/// Drop a character that a cut left incomplete at the end of `bytes`, so a
/// head cut mid-character decodes cleanly. Invalid bytes are left alone.
fn trim_partial_utf8_suffix(bytes: &[u8]) -> &[u8] {
    for back in 1..=bytes.len().min(4) {
        let index = bytes.len() - back;
        let byte = bytes[index];
        if is_utf8_continuation(byte) {
            continue;
        }
        let width = match byte {
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => return bytes,
        };
        return if width > back { &bytes[..index] } else { bytes };
    }
    bytes
}

/// The bytes a stream ended with, read as whole characters: an end the
/// launch made can fall inside a character, as a cut can, and that partial
/// character is left out, so a value's first characters there are found. A
/// command's own end is read as it is, and so is every end of a launch that
/// keeps no value out: its output is decoded as the bytes are.
fn whole_at_end<'a>(bytes: &'a [u8], ended_by_launch: bool, values: &[String]) -> &'a [u8] {
    if ended_by_launch && values.iter().any(|value| !value.is_empty()) {
        trim_partial_utf8_suffix(bytes)
    } else {
        bytes
    }
}

/// What replaces a value a launch keeps out of its output.
pub(super) const REDACTED: &str = "[REDACTED]";

/// `value` without the line ends it ends with, when it ends with one and
/// holds more than line ends. A command substitution, and a reader that
/// takes a line, hand a value on in that form, so a launch keeps it out of
/// its output beside the value itself.
pub(super) fn without_trailing_line_ends(value: &str) -> Option<&str> {
    let kept = value.trim_end_matches(['\r', '\n']);
    (!kept.is_empty() && kept.len() < value.len()).then_some(kept)
}

/// `text` with every occurrence of every one of `values` replaced by
/// [`REDACTED`]; occurrences that touch or overlap are replaced once.
///
/// `cut_start` and `cut_end` say that `text` was cut out of a longer stream
/// at that end. A value the cut split is left there as its last characters
/// (at the start of `text`) or its first characters (at its end), which no
/// longer match the value: the longest such part is replaced too. The rule
/// cannot tell a split value from text that only happens to end with a
/// value's first characters, so that is replaced as well, at an end that
/// was cut and nowhere else.
///
/// An end the command did not make is a cut end too: where the launch ended
/// the stream (it stopped the command at a timeout, or a monitor's frame
/// completed it), the command may have been writing a value, and `text`
/// then ends with that value's first characters.
///
/// Exact text only.
pub(super) fn redact_values(
    text: &str,
    values: &[String],
    cut_start: bool,
    cut_end: bool,
) -> String {
    if values.iter().all(String::is_empty) {
        return text.to_owned();
    }
    let mut kept_out = occurrences(text, values);
    if cut_end {
        let part = values
            .iter()
            .map(|value| proper_start_at_end(text, value))
            .max()
            .unwrap_or(0);
        kept_out[text.len() - part..].fill(true);
    }
    if cut_start {
        let part = values
            .iter()
            .map(|value| proper_end_at_start(text, value))
            .max()
            .unwrap_or(0);
        kept_out[..part].fill(true);
    }
    with_runs_replaced(text, &kept_out)
}

/// One line of a stream that is read line by line, with every one of
/// `values` replaced by [`REDACTED`]: the line as its reader hands it,
/// without its line end and without a carriage return before that.
///
/// A value that holds a line end stands on no single line. The split of the
/// stream at its line ends leaves the value's first line at the end of one
/// line, each line between them as a whole line, and its last line at the
/// start of a later one, and each is replaced where the split left it. As at
/// a cut ([`redact_values`]), the rule cannot tell such a line of a value
/// from a line that only happens to end, read or start with the same text,
/// so that is replaced as well, at those three places and nowhere else.
pub(super) fn redact_line(line: &str, values: &[String]) -> String {
    if values.iter().all(String::is_empty) {
        return line.to_owned();
    }
    let mut kept_out = occurrences(line, values);
    for value in values.iter().filter(|value| value.contains('\n')) {
        let parts: Vec<&str> = value.split('\n').collect();
        let last = parts.len() - 1;
        for (index, part) in parts.iter().enumerate() {
            // A part a line end follows is read without the carriage return
            // before that line end.
            let read = if index < last {
                part.strip_suffix('\r').unwrap_or(part)
            } else {
                part
            };
            if read.is_empty() {
                continue;
            }
            if index == 0 {
                if line.ends_with(read) {
                    kept_out[line.len() - read.len()..].fill(true);
                }
            } else if index < last {
                if line == read {
                    kept_out.fill(true);
                }
            } else if line.starts_with(read) {
                kept_out[..read.len()].fill(true);
            } else if read.strip_suffix('\r').is_some_and(|ended| line == ended) {
                // The value's last line ends with a carriage return and the
                // stream's next byte was a line end: the reader dropped it.
                kept_out.fill(true);
            }
        }
    }
    with_runs_replaced(line, &kept_out)
}

/// One flag per byte of `text`: this byte belongs to an occurrence of one of
/// `values`.
fn occurrences(text: &str, values: &[String]) -> Vec<bool> {
    let mut kept_out = vec![false; text.len()];
    for value in values.iter().filter(|value| !value.is_empty()) {
        let mut from = 0;
        while let Some(found) = text[from..].find(value.as_str()) {
            let start = from + found;
            kept_out[start..start + value.len()].fill(true);
            // The next search starts one character on, so an occurrence
            // that overlaps this one is found too.
            from = start + text[start..].chars().next().map_or(1, char::len_utf8);
        }
    }
    kept_out
}

/// `text` with each run of flagged bytes replaced by one [`REDACTED`].
fn with_runs_replaced(text: &str, kept_out: &[bool]) -> String {
    let mut redacted = String::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        let run_start = index;
        let run_is_kept_out = kept_out[index];
        while index < text.len() && kept_out[index] == run_is_kept_out {
            index += 1;
        }
        if run_is_kept_out {
            redacted.push_str(REDACTED);
        } else {
            redacted.push_str(&text[run_start..index]);
        }
    }
    redacted
}

/// Bytes of the longest proper start of `value` that `text` ends with.
fn proper_start_at_end(text: &str, value: &str) -> usize {
    value
        .char_indices()
        .rev()
        .map(|(index, _)| index)
        .filter(|index| *index > 0)
        .find(|index| text.ends_with(&value[..*index]))
        .unwrap_or(0)
}

/// Bytes of the longest proper end of `value` that `text` starts with.
fn proper_end_at_start(text: &str, value: &str) -> usize {
    value
        .char_indices()
        .map(|(index, _)| index)
        .filter(|index| *index > 0)
        .find(|index| text.starts_with(&value[*index..]))
        .map_or(0, |index| value.len() - index)
}

/// The last `max_bytes` bytes, as text, of the bytes kept of a stream, with
/// every one of `values` replaced before the cut, so the cut never falls
/// inside a value and the result is never longer than `max_bytes`.
///
/// `lost_start` says that `data` is not the stream from its start: a value
/// split there is replaced as [`redact_values`] does at a cut start. A
/// character the cut would split is left out.
///
/// `ended_by_launch` says that the launch ended the stream, not the
/// command: a value the command was writing then is replaced as
/// [`redact_values`] does at a cut end, and where there is a value to keep
/// out a character that end left incomplete is left out first, so the text
/// ends with what was written whole.
pub(super) fn redacted_tail(
    data: &[u8],
    lost_start: bool,
    ended_by_launch: bool,
    max_bytes: usize,
    values: &[String],
) -> String {
    let data = if lost_start {
        skip_utf8_continuation(data)
    } else {
        data
    };
    let data = whole_at_end(data, ended_by_launch, values);
    let redacted = redact_values(
        &String::from_utf8_lossy(data),
        values,
        lost_start,
        ended_by_launch,
    );
    let mut start = redacted.len().saturating_sub(max_bytes);
    while !redacted.is_char_boundary(start) {
        start += 1;
    }
    redacted[start..].to_owned()
}

struct TailBuffer {
    buffer: VecDeque<u8>,
    max_bytes: usize,
}

impl TailBuffer {
    fn new(max_bytes: usize) -> Self {
        Self {
            buffer: VecDeque::new(),
            max_bytes,
        }
    }

    fn extend(&mut self, data: &[u8]) {
        if self.max_bytes == 0 {
            return;
        }

        if data.len() >= self.max_bytes {
            self.buffer.clear();
            self.buffer
                .extend(data[data.len() - self.max_bytes..].iter().copied());
            return;
        }

        let overflow = (self.buffer.len() + data.len()).saturating_sub(self.max_bytes);
        if overflow > 0 {
            self.buffer.drain(0..overflow);
        }
        self.buffer.extend(data.iter().copied());
    }

    fn into_vec(self) -> Vec<u8> {
        self.buffer.into_iter().collect()
    }
}

/// Incremental capture of one stream: its first and last `side_bytes` bytes,
/// plus totals counted over every byte. Memory stays bounded however long
/// the stream runs.
pub(super) struct HeadTailCapture {
    side_bytes: usize,
    head: Vec<u8>,
    tail: TailBuffer,
    total_bytes: u64,
    total_chars: u64,
    total_newlines: u64,
    last_byte: Option<u8>,
}

impl HeadTailCapture {
    pub(super) fn new(side_bytes: usize) -> Self {
        Self {
            side_bytes,
            head: Vec::new(),
            tail: TailBuffer::new(side_bytes),
            total_bytes: 0,
            total_chars: 0,
            total_newlines: 0,
            last_byte: None,
        }
    }

    pub(super) fn push(&mut self, data: &[u8]) {
        let Some(&last_byte) = data.last() else {
            return;
        };
        self.total_bytes = self.total_bytes.saturating_add(data.len() as u64);
        // One pass counts characters (UTF-8 lead bytes) and line ends.
        let (chars, newlines) = data.iter().fold((0u64, 0u64), |(chars, newlines), byte| {
            (
                chars + u64::from(!is_utf8_continuation(*byte)),
                newlines + u64::from(*byte == b'\n'),
            )
        });
        self.total_chars = self.total_chars.saturating_add(chars);
        self.total_newlines = self.total_newlines.saturating_add(newlines);
        self.last_byte = Some(last_byte);
        let head_room = self.side_bytes.saturating_sub(self.head.len());
        self.head
            .extend_from_slice(&data[..head_room.min(data.len())]);
        // The tail sees every byte, so it always holds the stream's last
        // `side_bytes`, even where they overlap the head.
        self.tail.extend(data);
    }

    pub(super) fn finish(self) -> CapturedStream {
        let cut = self.total_bytes > self.head.len() as u64;
        CapturedStream {
            head: self.head,
            tail: if cut {
                self.tail.into_vec()
            } else {
                Vec::new()
            },
            total_bytes: self.total_bytes,
            total_chars: self.total_chars,
            total_newlines: self.total_newlines,
            ends_with_newline: self.last_byte == Some(b'\n'),
        }
    }
}

/// Read a stream to its end, keeping its first and last `side_bytes` bytes
/// and its totals.
pub(super) async fn read_stream_head_tail<R>(
    mut reader: R,
    side_bytes: usize,
) -> std::io::Result<CapturedStream>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut capture = HeadTailCapture::new(side_bytes);
    let mut chunk = [0u8; 8192];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        capture.push(&chunk[..read]);
    }
    Ok(capture.finish())
}

/// One stream's output as captured: the first bytes, the last bytes, and
/// totals over the whole stream. When the stream fit in `head`, `tail` is
/// empty. Characters are counted as UTF-8 lead bytes.
#[derive(Debug, Default)]
pub(super) struct CapturedStream {
    head: Vec<u8>,
    tail: Vec<u8>,
    total_bytes: u64,
    total_chars: u64,
    total_newlines: u64,
    ends_with_newline: bool,
}

impl CapturedStream {
    /// Whether the stream ran past the head buffer.
    fn is_cut(&self) -> bool {
        self.total_bytes > self.head.len() as u64
    }

    fn head_bytes(&self) -> &[u8] {
        if self.is_cut() {
            trim_partial_utf8_suffix(&self.head)
        } else {
            &self.head
        }
    }

    fn tail_bytes(&self) -> &[u8] {
        skip_utf8_continuation(&self.tail)
    }

    /// Whether the captured bytes hold invalid UTF-8. A character split by a
    /// capture cut is not invalid output and does not count.
    pub(super) fn lossy(&self) -> bool {
        std::str::from_utf8(self.head_bytes()).is_err()
            || std::str::from_utf8(self.tail_bytes()).is_err()
    }

    fn total_lines(&self) -> u64 {
        self.total_newlines
            .saturating_add(u64::from(self.total_bytes > 0 && !self.ends_with_newline))
    }

    /// The stream bounded to `max_chars` characters of output.
    ///
    /// Output within the cap is returned whole. Longer output keeps up to
    /// half the cap from its start and the rest from its end, with a marker
    /// between them. Losing the head of a diff or a file is as harmful as
    /// losing its tail, so neither end is dropped.
    #[cfg(test)]
    pub(super) fn bounded_text(&self, max_chars: usize) -> String {
        self.bounded_text_redacted(max_chars, &[], false)
    }

    /// The stream bounded to `max_chars` characters as `bounded_text` bounds
    /// it, with every one of `values` replaced before the
    /// text is bounded: each shown end is cut out of the replaced text, so
    /// neither holds a part of a value, and each stays within its share of
    /// the cap. Where the capture itself dropped the middle of the stream, a
    /// value split by that gap is replaced on both sides of it. The marker's
    /// character counts are of the shown, replaced text.
    ///
    /// `ended_by_launch` says that the launch ended the stream, not the
    /// command: the stream's own end is then a cut end too
    /// ([`redact_values`]), and where there is a value to keep out a
    /// character it left incomplete is left out as at the capture's cut.
    pub(super) fn bounded_text_redacted(
        &self,
        max_chars: usize,
        values: &[String],
        ended_by_launch: bool,
    ) -> String {
        let cut = self.is_cut();
        // The head ends at the capture's gap when the stream was cut, and at
        // the stream's own end when it was not.
        let head_text = redact_values(
            &String::from_utf8_lossy(whole_at_end(self.head_bytes(), ended_by_launch, values)),
            values,
            false,
            cut || ended_by_launch,
        );
        if !cut && head_text.chars().count() <= max_chars {
            return head_text;
        }
        let head_budget = max_chars / 2;
        let tail_budget = max_chars - head_budget;
        let tail_text;
        let (tail_source, tail_source_starts_stream) = if cut {
            tail_text = redact_values(
                &String::from_utf8_lossy(whole_at_end(self.tail_bytes(), ended_by_launch, values)),
                values,
                true,
                ended_by_launch,
            );
            (tail_text.as_str(), false)
        } else {
            (head_text.as_str(), true)
        };
        let head = cut_head(&head_text, head_budget, !cut);
        let (tail, tail_starts_mid_line) =
            cut_tail(tail_source, tail_budget, tail_source_starts_stream);
        let marker = self.omission_marker(head, tail, tail_starts_mid_line);
        let separator = if head.is_empty() || head.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        format!("{head}{separator}{marker}\n{tail}")
    }

    fn omission_marker(&self, head: &str, tail: &str, tail_starts_mid_line: bool) -> String {
        let total_lines = self.total_lines();
        let head_ends_mid_line = !head.is_empty() && !head.ends_with('\n');
        let head_end_line = count_newlines(head) + u64::from(head_ends_mid_line);
        let tail_lines =
            count_newlines(tail) + u64::from(!tail.is_empty() && !tail.ends_with('\n'));
        let tail_start_line = total_lines.saturating_sub(tail_lines) + 1;
        let first_omitted = if head_ends_mid_line {
            head_end_line
        } else {
            head_end_line + 1
        };
        let last_omitted = if tail_starts_mid_line {
            tail_start_line
        } else {
            tail_start_line.saturating_sub(1)
        }
        .max(first_omitted);
        let shown_chars = (head.chars().count() + tail.chars().count()) as u64;
        let omitted_chars = self.total_chars.saturating_sub(shown_chars);
        let total_chars = self.total_chars;
        let omitted = line_range(first_omitted, last_omitted);
        if !head_ends_mid_line && !tail_starts_mid_line {
            let omitted_lines = last_omitted - first_omitted + 1;
            let lines = if omitted_lines == 1 { "line" } else { "lines" };
            return format!(
                "[... {omitted} of {total_lines} omitted ({omitted_lines} {lines}, {omitted_chars} of {total_chars} characters); the head ends at line {head_end_line} and the tail starts at line {tail_start_line}. To see them, re-run the command piped through `sed -n '{first_omitted},{last_omitted}p'`, or narrow it with `grep -n`. ...]"
            );
        }
        let head_end = if head_ends_mid_line { "inside" } else { "at" };
        let tail_start = if tail_starts_mid_line { "inside" } else { "at" };
        format!(
            "[... {omitted_chars} of {total_chars} characters omitted from {omitted} of {total_lines}; the head ends {head_end} line {head_end_line} and the tail starts {tail_start} line {tail_start_line}, because a line there is longer than the cap. To see the omitted part, narrow the command, for example with `grep -n PATTERN`, or split long lines with `fold -w 200`. ...]"
        )
    }
}

fn count_newlines(text: &str) -> u64 {
    text.matches('\n').count() as u64
}

fn line_range(first: u64, last: u64) -> String {
    if first == last {
        format!("line {first}")
    } else {
        format!("lines {first}-{last}")
    }
}

/// Byte offset just past the first `chars` characters of `text`.
fn byte_offset_after_chars(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(offset, _)| offset)
}

/// The shown head: at most `budget` characters from the start of `text`.
/// When the cut lands inside a line that itself fits the budget, the head
/// ends at the end of the previous line instead. `text_is_whole_stream`
/// says whether `text` runs to the end of the stream.
fn cut_head(text: &str, budget: usize, text_is_whole_stream: bool) -> &str {
    let cut = byte_offset_after_chars(text, budget);
    let shown = &text[..cut];
    if cut == text.len() || shown.is_empty() || shown.ends_with('\n') {
        return shown;
    }
    let Some(line_start) = shown.rfind('\n').map(|index| index + 1) else {
        // The first line alone is longer than the budget.
        return shown;
    };
    let line_end = match text[cut..].find('\n') {
        Some(index) => cut + index + 1,
        None if text_is_whole_stream => text.len(),
        // The line runs past the captured head, far beyond the budget.
        None => return shown,
    };
    if text[line_start..line_end].chars().count() <= budget {
        &text[..line_start]
    } else {
        shown
    }
}

/// The shown tail: at most `budget` characters from the end of `text`, and
/// whether it starts inside a line. When the cut lands inside a line that
/// itself fits the budget, the tail starts at the next line instead.
/// `text_starts_stream` says whether `text` begins at the stream's start.
fn cut_tail(text: &str, budget: usize, text_starts_stream: bool) -> (&str, bool) {
    let total = text.chars().count();
    if total <= budget {
        return (text, !text_starts_stream);
    }
    let start = byte_offset_after_chars(text, total - budget);
    let shown = &text[start..];
    if text[..start].ends_with('\n') {
        return (shown, false);
    }
    let Some(newline) = shown.find('\n') else {
        return (shown, true);
    };
    let next_line = start + newline + 1;
    if next_line == text.len() {
        // The last line alone is longer than the budget.
        return (shown, true);
    }
    let line_start = match text[..start].rfind('\n') {
        Some(index) => index + 1,
        None if text_starts_stream => 0,
        // The line starts before the captured tail, far beyond the budget.
        None => return (shown, true),
    };
    if text[line_start..next_line].chars().count() <= budget {
        (&text[next_line..], false)
    } else {
        (shown, true)
    }
}

/// The status phrase for a process that ran to an exit status.
pub(super) fn exit_status_phrase(exit_code: Option<i32>, duration_secs: f64) -> String {
    match exit_code {
        Some(code) => format!("exit code {code} ({duration_secs:.1}s)"),
        None => format!("terminated by a signal, no exit code ({duration_secs:.1}s)"),
    }
}

/// Append a command's streams to `text`: stdout as is, then stderr under a
/// `[stderr]` line, each only when non-empty, or `(no output)` when both are
/// empty.
pub(super) fn push_streams(text: &mut String, stdout: &str, stderr: &str) {
    if stdout.is_empty() && stderr.is_empty() {
        text.push_str("\n(no output)");
        return;
    }
    if !stdout.is_empty() {
        text.push('\n');
        text.push_str(stdout.trim_end_matches('\n'));
    }
    if !stderr.is_empty() {
        text.push_str("\n[stderr]\n");
        text.push_str(stderr.trim_end_matches('\n'));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn capture(bytes: &[u8], side_bytes: usize) -> CapturedStream {
        let mut capture = HeadTailCapture::new(side_bytes);
        // Feed in uneven chunks so the head/tail split does not line up with
        // a single write.
        for chunk in bytes.chunks(777) {
            capture.push(chunk);
        }
        capture.finish()
    }

    fn numbered_lines(range: std::ops::Range<usize>, line: impl Fn(usize) -> String) -> String {
        range.map(line).collect::<Vec<_>>().concat()
    }

    /// The text after the marker line.
    fn tail_of(bounded: &str) -> &str {
        let marker = bounded.find("[... ").unwrap();
        let after = &bounded[marker..];
        &after[after.find("...]\n").unwrap() + 5..]
    }

    /// The text before the marker line.
    fn head_of(bounded: &str) -> &str {
        &bounded[..bounded.find("[... ").unwrap()]
    }

    #[test]
    fn output_within_the_cap_is_returned_whole() {
        let captured = capture(b"short output\n", 1024);
        assert_eq!(captured.bounded_text(100), "short output\n");
        assert_eq!(CapturedStream::default().bounded_text(100), "");
    }

    #[test]
    fn long_output_keeps_both_ends_cut_at_line_boundaries() {
        let text = numbered_lines(0..1000, |i| format!("line {i}\n"));
        let captured = capture(text.as_bytes(), text.len());
        let bounded = captured.bounded_text(200);
        let head = head_of(&bounded);
        let tail = tail_of(&bounded);
        assert!(head.starts_with("line 0\nline 1\n"), "{bounded}");
        assert!(head.ends_with('\n'), "head must end on a line: {head:?}");
        assert!(
            tail.starts_with("line "),
            "tail must start a line: {tail:?}"
        );
        assert!(tail.ends_with("line 999\n"), "{bounded}");
        assert!(head.chars().count() <= 100 && tail.chars().count() <= 100);
    }

    #[test]
    fn marker_names_the_omitted_lines_and_where_each_side_stops() {
        // 1000 lines of 9 characters ("line NNN\n").
        let text = numbered_lines(0..1000, |i| format!("line {i:03}\n"));
        let captured = capture(text.as_bytes(), 256);
        assert!(captured.is_cut());
        let bounded = captured.bounded_text(100);
        // 50 characters per side hold 5 whole lines each.
        assert_eq!(
            head_of(&bounded),
            numbered_lines(0..5, |i| format!("line {i:03}\n"))
        );
        assert_eq!(
            tail_of(&bounded),
            numbered_lines(995..1000, |i| format!("line {i:03}\n"))
        );
        assert!(
            bounded.contains(
                "[... lines 6-995 of 1000 omitted (990 lines, 8910 of 9000 characters); \
                 the head ends at line 5 and the tail starts at line 996. \
                 To see them, re-run the command piped through `sed -n '6,995p'`"
            ),
            "{bounded}"
        );
    }

    #[test]
    fn marker_line_numbers_match_the_output_without_a_trailing_newline() {
        let mut text = numbered_lines(1..101, |i| format!("row {i:03}\n"));
        text.push_str("last");
        let captured = capture(text.as_bytes(), text.len());
        let bounded = captured.bounded_text(40);
        let tail = tail_of(&bounded);
        // The tail holds rows 99 and 100 and "last", which is line 101.
        assert_eq!(tail, "row 099\nrow 100\nlast");
        assert!(
            bounded.contains("[... lines 3-98 of 101 omitted (96 lines,"),
            "{bounded}"
        );
        assert!(
            bounded.contains("the head ends at line 2 and the tail starts at line 99."),
            "{bounded}"
        );
    }

    #[test]
    fn a_line_longer_than_the_cap_is_cut_mid_line_and_the_marker_says_so() {
        let text = format!("{}\n", "x".repeat(10_000));
        let captured = capture(text.as_bytes(), 1024);
        let bounded = captured.bounded_text(100);
        assert_eq!(head_of(&bounded), format!("{}\n", "x".repeat(50)));
        assert_eq!(tail_of(&bounded), format!("{}\n", "x".repeat(49)));
        assert!(
            bounded.contains(
                "[... 9901 of 10001 characters omitted from line 1 of 1; \
                 the head ends inside line 1 and the tail starts inside line 1"
            ),
            "{bounded}"
        );
    }

    #[test]
    fn a_long_line_at_the_cut_does_not_empty_either_side() {
        // Short lines, then one line longer than the cap straddling each cut.
        let long = "y".repeat(5_000);
        let text = format!("a\nb\n{long}\n{long}\nc\nd\n");
        let captured = capture(text.as_bytes(), text.len());
        let bounded = captured.bounded_text(100);
        let head = head_of(&bounded);
        let tail = tail_of(&bounded);
        assert!(head.starts_with("a\nb\nyyy"), "{head:?}");
        assert_eq!(head.trim_end_matches('\n').chars().count(), 50);
        assert!(tail.ends_with("yyy\nc\nd\n"), "{tail:?}");
        assert!(
            bounded.contains("the head ends inside line 3 and the tail starts inside line 4"),
            "{bounded}"
        );
    }

    #[test]
    fn capture_keeps_head_and_tail_of_a_stream_larger_than_both() {
        let text = numbered_lines(0..20_000, |i| format!("row {i}\n"));
        let captured = capture(text.as_bytes(), 400);
        assert_eq!(captured.total_bytes, text.len() as u64);
        assert_eq!(captured.head.len(), 400);
        assert_eq!(captured.tail.len(), 400);
        let bounded = captured.bounded_text(100);
        assert!(bounded.starts_with("row 0\n"), "{bounded}");
        assert!(bounded.ends_with("row 19999\n"), "{bounded}");
        assert!(bounded.contains("of 20000 omitted"), "{bounded}");
    }

    #[test]
    fn capture_fills_the_tail_when_the_stream_barely_exceeds_the_head() {
        // Regression: the tail used to receive only bytes past the head, so a
        // stream just over the cap showed a short tail.
        let text = numbered_lines(0..3000, |i| format!("{i:05}\n"));
        let captured = capture(text.as_bytes(), 16_000);
        assert_eq!(captured.tail.len(), 16_000);
        let bounded = captured.bounded_text(4_000);
        let tail = tail_of(&bounded);
        assert_eq!(tail.chars().count(), 1_998, "tail keeps whole lines");
        assert!(tail.ends_with("02999\n"));
    }

    #[tokio::test]
    async fn stream_reader_leaves_tail_empty_when_the_stream_fits() {
        let captured = read_stream_head_tail(&b"small"[..], 16).await.unwrap();
        assert!(captured.tail.is_empty());
        assert_eq!(captured.bounded_text(100), "small");
    }

    #[test]
    fn head_tail_never_splits_multibyte_characters() {
        let text = "🎉".repeat(500);
        for max_chars in [2, 3, 10, 99] {
            let captured = capture(text.as_bytes(), text.len());
            let bounded = captured.bounded_text(max_chars);
            assert!(!bounded.contains('\u{FFFD}'), "{bounded}");
        }
        // A tail captured mid-character drops the partial prefix.
        let captured = capture(text.as_bytes(), 9);
        assert!(!captured.lossy());
        assert!(!captured.bounded_text(4).contains('\u{FFFD}'));
    }

    #[test]
    fn valid_utf8_cut_mid_character_at_the_head_is_not_lossy() {
        // Regression: the head buffer is cut at a byte count, which can land
        // inside a three-byte box-drawing character. Valid output was then
        // flagged as invalid UTF-8.
        let text = "\u{251c}\u{2500}\u{2500} dep v1.0.0\n".repeat(20_000);
        let side_bytes = capture_bytes_for_chars(40_000);
        assert!(text.len() > side_bytes);
        let captured = capture(text.as_bytes(), side_bytes);
        assert!(
            std::str::from_utf8(&captured.head).is_err(),
            "fixture must split a character at the head cut"
        );
        assert!(!captured.lossy(), "valid UTF-8 must not be flagged lossy");
        let bounded = captured.bounded_text(40_000);
        assert!(!bounded.contains('\u{FFFD}'));
    }

    #[test]
    fn genuinely_invalid_utf8_is_still_lossy() {
        let mut bytes = b"ok ".to_vec();
        bytes.push(0xFF);
        bytes.extend_from_slice(b" done\n");
        assert!(capture(&bytes, 1024).lossy());
        // A truncated character at the true end of a stream that fit is
        // invalid output, not a capture cut.
        let mut truncated = "box \u{251c}".as_bytes().to_vec();
        truncated.pop();
        assert!(capture(&truncated, 1024).lossy());
    }

    #[test]
    fn trim_partial_utf8_suffix_drops_only_an_incomplete_last_character() {
        let text = "a\u{251c}";
        let bytes = text.as_bytes();
        assert_eq!(trim_partial_utf8_suffix(bytes), bytes);
        assert_eq!(trim_partial_utf8_suffix(&bytes[..bytes.len() - 1]), b"a");
        assert_eq!(trim_partial_utf8_suffix(&bytes[..2]), b"a");
        assert_eq!(trim_partial_utf8_suffix(b"plain"), b"plain");
        assert_eq!(trim_partial_utf8_suffix(&[0xFF_u8]), &[0xFF_u8]);
        assert_eq!(trim_partial_utf8_suffix(&[]), &[] as &[u8]);
    }

    #[test]
    fn output_caps_give_stderr_half_and_never_zero() {
        assert_eq!(
            OutputCaps::from_max_output_chars(40_000),
            OutputCaps {
                stdout_chars: 40_000,
                stderr_chars: 20_000,
            }
        );
        let tiny = OutputCaps::from_max_output_chars(0);
        assert!(tiny.stdout_chars >= 2 && tiny.stderr_chars >= 2);
    }

    #[test]
    fn push_streams_renders_compactly() {
        let mut text = String::from("status");
        push_streams(&mut text, "out\n", "err\n");
        assert_eq!(text, "status\nout\n[stderr]\nerr");
        let mut empty = String::from("status");
        push_streams(&mut empty, "", "");
        assert_eq!(empty, "status\n(no output)");
    }

    // ==================== Values kept out of output ====================

    fn kept_out(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    /// The two shown ends of a shortened stream.
    fn shown_ends(bounded: &str) -> (&str, &str) {
        let (head, rest) = bounded.split_once("\n[... ").expect("shortened");
        let (_marker, tail) = rest.split_once(" ...]\n").expect("marker");
        (head, tail)
    }

    #[test]
    fn a_value_is_replaced_wherever_it_occurs_and_a_run_of_occurrences_once() {
        let values = kept_out(&["s3cr3t", "abcab"]);
        assert_eq!(
            redact_values("a s3cr3t b s3cr3t", &values, false, false),
            "a [REDACTED] b [REDACTED]"
        );
        // Occurrences that overlap, and occurrences that touch, are one run
        // and get one replacement.
        assert_eq!(
            redact_values("xabcabcabx", &values, false, false),
            "x[REDACTED]x"
        );
        assert_eq!(
            redact_values("s3cr3ts3cr3t", &values, false, false),
            "[REDACTED]"
        );
        // Nothing to keep out: the text as it is, cut or not.
        assert_eq!(redact_values("plain s3cr", &[], true, true), "plain s3cr");
        assert_eq!(
            redact_values("plain", &kept_out(&[""]), true, true),
            "plain"
        );
    }

    #[test]
    fn a_part_of_a_value_is_replaced_at_an_end_that_was_cut_and_only_there() {
        let values = kept_out(&["s3cr3t-value"]);
        // The end of the text is where a longer stream was cut: the value's
        // first characters there are replaced.
        assert_eq!(
            redact_values("head s3cr", &values, false, true),
            "head [REDACTED]"
        );
        // The start of the text is where it was cut: the value's last
        // characters there are replaced.
        assert_eq!(
            redact_values("-value tail", &values, true, false),
            "[REDACTED] tail"
        );
        // An end that was not cut is the stream's own end: the same
        // characters there are not a split value and stay.
        assert_eq!(
            redact_values("head s3cr", &values, true, false),
            "head s3cr"
        );
        assert_eq!(
            redact_values("-value tail", &values, false, true),
            "-value tail"
        );
        // The price of the rule, pinned: it cannot tell a split value from
        // text that only happens to end with the value's first character
        // (or to start with its last). At a cut end that one character is
        // replaced; at an end that was not cut it stays.
        assert_eq!(
            redact_values("class", &values, false, true),
            "clas[REDACTED]"
        );
        assert_eq!(redact_values("east", &values, true, false), "[REDACTED]ast");
        assert_eq!(redact_values("class", &values, true, false), "class");
        assert_eq!(redact_values("east", &values, false, true), "east");
        // A part is whole characters of the value.
        let values = kept_out(&["p\u{e4}ssw\u{f6}rd"]);
        assert_eq!(
            redact_values("x p\u{e4}", &values, false, true),
            "x [REDACTED]"
        );
        assert_eq!(
            redact_values("\u{f6}rd y", &values, true, false),
            "[REDACTED] y"
        );
    }

    #[test]
    fn a_line_of_a_value_that_holds_line_ends_is_replaced_where_the_split_left_it() {
        let values = kept_out(&["Mx4Kq9\nVb8Nw3\nRc5Fy0", "s3cr3t"]);
        // The value's first line at a line's end, a line between as a whole
        // line, its last line at a line's start.
        assert_eq!(redact_line("head:Mx4Kq9", &values), "head:[REDACTED]");
        assert_eq!(redact_line("Vb8Nw3", &values), "[REDACTED]");
        assert_eq!(redact_line("Rc5Fy0:tail", &values), "[REDACTED]:tail");
        // Anywhere else the same text is not a line of the value and stays.
        assert_eq!(redact_line("Mx4Kq9 later", &values), "Mx4Kq9 later");
        assert_eq!(redact_line("a Vb8Nw3 b", &values), "a Vb8Nw3 b");
        assert_eq!(redact_line("early Rc5Fy0", &values), "early Rc5Fy0");
        // A value of one line is replaced wherever it stands, as in any text.
        assert_eq!(
            redact_line("a s3cr3t b Mx4Kq9", &values),
            "a [REDACTED] b [REDACTED]"
        );
        // Nothing to keep out: the line as it is.
        assert_eq!(redact_line("head:Mx4Kq9", &[]), "head:Mx4Kq9");
        assert_eq!(redact_line("plain", &kept_out(&[""])), "plain");
    }

    #[test]
    fn a_line_is_read_without_its_carriage_return_and_an_empty_line_of_a_value_holds_nothing() {
        // The reader drops the carriage return before a line end, so a line
        // of the value is compared without it.
        let values = kept_out(&["Mx4Kq9\r\nVb8Nw3\r\nRc5Fy0\r"]);
        assert_eq!(redact_line("head:Mx4Kq9", &values), "head:[REDACTED]");
        assert_eq!(redact_line("Vb8Nw3", &values), "[REDACTED]");
        assert_eq!(redact_line("Rc5Fy0\rmore", &values), "[REDACTED]more");
        assert_eq!(redact_line("Rc5Fy0", &values), "[REDACTED]");
        // A value that ends with a line end: its one line at a line's end.
        // The empty line after it holds no character of the value.
        let values = kept_out(&["Mx4Kq9\n"]);
        assert_eq!(redact_line("x Mx4Kq9", &values), "x [REDACTED]");
        assert_eq!(redact_line("", &values), "");
        assert_eq!(redact_line("plain", &values), "plain");
        // A value that starts with a line end: its one line at a line's
        // start.
        let values = kept_out(&["\nRc5Fy0"]);
        assert_eq!(redact_line("Rc5Fy0 x", &values), "[REDACTED] x");
        assert_eq!(redact_line("x Rc5Fy0", &values), "x Rc5Fy0");
        // A line of the value is whole characters.
        let values = kept_out(&["p\u{e4}ss\nw\u{f6}rd"]);
        assert_eq!(redact_line("x p\u{e4}ss", &values), "x [REDACTED]");
        assert_eq!(redact_line("w\u{f6}rd y", &values), "[REDACTED] y");
    }

    #[test]
    fn bounded_text_replaces_a_value_before_it_cuts_the_text() {
        let value = "Qz7Jx4Vw9Kp2Mb6Td8Rg1Y";
        let values = kept_out(&[value]);
        // One line of 112 characters under a cap of 40: the shown head would
        // end inside the first copy of the value and the shown tail would
        // start inside the second.
        let text = format!("aaaa{value}{}{value}bbbb", "f".repeat(60));
        let captured = capture(text.as_bytes(), capture_bytes_for_chars(40));
        let bounded = captured.bounded_text_redacted(40, &values, false);
        assert_eq!(
            shown_ends(&bounded),
            ("aaaa[REDACTED]ffffff", "ffffff[REDACTED]bbbb"),
            "each end is cut out of the replaced text, within its half of the cap"
        );

        // Without values the result is `bounded_text`'s, byte for byte.
        assert_eq!(
            captured.bounded_text_redacted(40, &[], false),
            captured.bounded_text(40)
        );
        assert_eq!(
            shown_ends(&captured.bounded_text(40)),
            ("aaaaQz7Jx4Vw9Kp2Mb6T", "Vw9Kp2Mb6Td8Rg1Ybbbb")
        );

        // Output within the cap: a value is replaced and the rest is whole.
        let whole = capture(
            format!("a {value} b\n").as_bytes(),
            capture_bytes_for_chars(40),
        );
        assert_eq!(
            whole.bounded_text_redacted(40, &values, false),
            "a [REDACTED] b\n"
        );
        assert_eq!(
            whole.bounded_text_redacted(40, &[], false),
            whole.bounded_text(40)
        );
    }

    #[test]
    fn a_value_that_ends_with_line_ends_has_a_form_without_them() {
        assert_eq!(without_trailing_line_ends("Qz7Jx4\n"), Some("Qz7Jx4"));
        assert_eq!(without_trailing_line_ends("Qz7Jx4\r\n\n"), Some("Qz7Jx4"));
        // A line end inside the value stays.
        assert_eq!(without_trailing_line_ends("Qz7\nJx4\n"), Some("Qz7\nJx4"));
        // A value that ends with no line end, and one that is line ends
        // only, have no second form.
        assert_eq!(without_trailing_line_ends("Qz7Jx4"), None);
        assert_eq!(without_trailing_line_ends("\r\n"), None);

        // Both forms kept out: the value where a command wrote it whole, and
        // what a command substitution leaves of it.
        let values = kept_out(&["Qz7Jx4\n", "Qz7Jx4"]);
        assert_eq!(
            redact_values("sub:Qz7Jx4:end\nraw:Qz7Jx4\n:end\n", &values, false, false),
            "sub:[REDACTED]:end\nraw:[REDACTED]:end\n"
        );
    }

    #[test]
    fn a_launch_made_end_inside_a_character_of_a_value_shows_no_first_part_of_it() {
        // The value holds a two-byte character; each stream stops after that
        // character's first byte.
        let value = "Qz7\u{e4}Jx4Vw9Kp2";
        let values = kept_out(&[value]);
        let mut bytes = b"err:Qz7".to_vec();
        bytes.push(0xC3);

        // The kept tail of a stream read with a limit.
        assert_eq!(
            redacted_tail(&bytes, false, true, 64, &values),
            "err:[REDACTED]"
        );
        // Output within the cap.
        let whole = capture(&bytes, capture_bytes_for_chars(40));
        assert_eq!(
            whole.bounded_text_redacted(40, &values, true),
            "err:[REDACTED]"
        );
        // Output past the capture: the kept tail ends with the partial
        // character.
        let mut long = format!("aaaa{}bbbbQz7", "f".repeat(100)).into_bytes();
        long.push(0xC3);
        let captured = capture(&long, 30);
        assert_eq!(
            shown_ends(&captured.bounded_text_redacted(40, &values, true)).1,
            "ffffffbbbb[REDACTED]"
        );

        // The command's own end is decoded as the bytes are.
        assert_eq!(
            redacted_tail(&bytes, false, false, 64, &values),
            "err:Qz7\u{fffd}"
        );
        assert_eq!(
            whole.bounded_text_redacted(40, &values, false),
            "err:Qz7\u{fffd}"
        );
    }

    #[test]
    fn a_launch_that_keeps_no_value_out_reads_every_end_as_its_bytes_are() {
        // The same bytes as the row before: an end inside a character. With
        // nothing to keep out, an end the launch made is decoded as any end.
        let mut bytes = b"err:Qz7".to_vec();
        bytes.push(0xC3);
        let whole = capture(&bytes, capture_bytes_for_chars(40));
        for values in [kept_out(&[]), kept_out(&[""])] {
            assert_eq!(
                redacted_tail(&bytes, false, true, 64, &values),
                "err:Qz7\u{fffd}"
            );
            assert_eq!(
                whole.bounded_text_redacted(40, &values, true),
                "err:Qz7\u{fffd}"
            );
        }
        // Output past the capture: the kept tail ends with the partial
        // character, and the result is `bounded_text`'s, byte for byte.
        let mut long = format!("aaaa{}bbbbQz7", "f".repeat(100)).into_bytes();
        long.push(0xC3);
        let captured = capture(&long, 30);
        assert_eq!(
            captured.bounded_text_redacted(40, &[], true),
            captured.bounded_text(40)
        );
    }

    #[test]
    fn a_stream_the_launch_ended_shows_no_first_part_of_a_value_at_its_end() {
        let value = "Qz7Jx4Vw9Kp2Mb6Td8Rg1Y";
        let values = kept_out(&[value]);

        // Output within the cap that stops inside the value.
        let whole = capture(b"out:Qz7Jx4Vw9Kp2", capture_bytes_for_chars(40));
        assert_eq!(
            whole.bounded_text_redacted(40, &values, true),
            "out:[REDACTED]"
        );
        // The command's own end is not a cut: what it wrote last is kept.
        assert_eq!(
            whole.bounded_text_redacted(40, &values, false),
            "out:Qz7Jx4Vw9Kp2"
        );
        // An end that holds no first part of a value is kept either way.
        let plain = capture(b"out:done\n", capture_bytes_for_chars(40));
        assert_eq!(plain.bounded_text_redacted(40, &values, true), "out:done\n");

        // Output past the capture (thirty bytes kept from each end of 114):
        // the kept tail is the stream's end.
        let text = format!("aaaa{}bbbbQz7Jx4", "f".repeat(100));
        let captured = capture(text.as_bytes(), 30);
        assert_eq!(
            shown_ends(&captured.bounded_text_redacted(40, &values, true)).1,
            "ffffffbbbb[REDACTED]"
        );
        assert_eq!(
            shown_ends(&captured.bounded_text_redacted(40, &values, false)).1,
            "ffffffffffbbbbQz7Jx4"
        );

        // Output within the capture and past the cap: the shown tail is cut
        // out of the text whose end is already replaced.
        let text = format!("aaaa{}bbbbQz7Jx4", "f".repeat(60));
        let captured = capture(text.as_bytes(), 200);
        assert_eq!(
            shown_ends(&captured.bounded_text_redacted(40, &values, true)).1,
            "ffffffbbbb[REDACTED]"
        );

        // The kept tail of a stream read with a limit.
        assert_eq!(
            redacted_tail(b"err:Qz7Jx4Vw9Kp2", false, true, 64, &values),
            "err:[REDACTED]"
        );
        assert_eq!(
            redacted_tail(b"err:Qz7Jx4Vw9Kp2", false, false, 64, &values),
            "err:Qz7Jx4Vw9Kp2"
        );
    }

    #[test]
    fn a_value_split_across_the_capture_gap_is_replaced_on_both_sides() {
        let value = "Qz7Jx4Vw9Kp2Mb6Td8Rg1Y";
        // The capture keeps ten bytes from each end of 34: the head ends
        // four bytes into the value and the tail starts four bytes before
        // its end; the bytes between were never kept.
        let text = format!("aaaaaa{value}bbbbbb");
        let captured = capture(text.as_bytes(), 10);
        assert_eq!(
            shown_ends(&captured.bounded_text(100)),
            ("aaaaaaQz7J", "Rg1Ybbbbbb"),
            "the row's capture splits the value"
        );
        assert_eq!(
            shown_ends(&captured.bounded_text_redacted(100, &kept_out(&[value]), false)),
            ("aaaaaa[REDACTED]", "[REDACTED]bbbbbb")
        );
    }

    #[test]
    fn a_kept_tail_is_replaced_before_it_is_cut_to_its_limit() {
        let value = "Qz7Jx4Vw9Kp2Mb6Td8Rg1Y";
        let values = kept_out(&[value]);
        let pad = "e".repeat(54);

        // The kept bytes lost their start inside the value: its remainder is
        // replaced, and the result is within the limit.
        let kept = format!("Mb6Td8Rg1Y{pad}");
        assert_eq!(
            redacted_tail(kept.as_bytes(), true, false, 64, &values),
            format!("[REDACTED]{pad}")
        );
        // The kept bytes hold the whole value and more than the limit: the
        // value is replaced first, then the text is cut to the limit, so
        // the cut never falls inside a value.
        let kept = format!("dddddddddddddd{value}{pad}");
        let tail = redacted_tail(kept.as_bytes(), false, false, 64, &values);
        assert_eq!(tail, format!("[REDACTED]{pad}"));
        assert!(tail.len() <= 64);
        // A cut inside the replacement shows a part of the marker, never of
        // the value.
        assert_eq!(
            redacted_tail(kept.as_bytes(), false, false, 60, &values),
            format!("ACTED]{pad}")
        );
        // The whole stream, never cut: its start is not replaced.
        assert_eq!(
            redacted_tail(b"Mb6Td8Rg1Y end", false, false, 64, &values),
            "Mb6Td8Rg1Y end"
        );
        // Without values: the last bytes of the text, as before.
        assert_eq!(redacted_tail(b"0123456789", false, false, 4, &[]), "6789");
        // The cut keeps whole characters.
        assert_eq!(
            redacted_tail("a\u{e4}b".as_bytes(), false, false, 2, &[]),
            "b"
        );
    }
}
