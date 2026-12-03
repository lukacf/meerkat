//! What a schedule's wake reads for the turn it wakes: the typed references
//! a schedule holds with its definition, and the seam a host answers them
//! through.

use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use meerkat_core::SessionId;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

const WORK_ITEM_KIND: &str = "work_item";
const FILE_KIND: &str = "file";
const WORK_ITEM_ID_MEMBER: &str = "id";
const FILE_PATH_MEMBER: &str = "path";

/// The label that opens the line of one reference a wake read, in a turn's
/// request context.
const TURN_CONTEXT_LABEL: &str = "Read at wake: ";

/// The most bytes of one item's text a wake carries. A longer text is cut
/// at a character boundary and its header says so.
pub const SCHEDULE_WAKE_READ_TEXT_MAX_BYTES: usize = 16 * 1024;

/// The most references one schedule holds.
pub const SCHEDULE_READ_AT_WAKE_MAX_REFERENCES: usize = 8;

/// The most bytes of a work item's id in a reference.
pub const SCHEDULE_WAKE_WORK_ITEM_ID_MAX_BYTES: usize = 256;

/// The most bytes of a file's path in a reference.
pub const SCHEDULE_WAKE_FILE_PATH_MAX_BYTES: usize = 1024;

/// One thing a schedule's wake names for the turn it wakes
/// ([`crate::Schedule::read_at_wake`]).
///
/// A schedule holds a list of these with its definition. They are not part
/// of the prompt: the prompt stays as it was written, and the host that
/// delivers a wake answers each reference of the schedule as it is at that
/// moment, in the turn's request-only context. Nothing is read when an
/// occurrence is planned and nothing read is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScheduleWakeReference {
    /// A work item, by its id. The host reads it at the wake, as the woken
    /// target would read it ([`ScheduleWakeReader`]).
    WorkItem { id: String },
    /// A file, by the path as it was given. The reference names the file;
    /// it does not carry it.
    File { path: String },
    /// A reference of a kind this build does not know, as a later release
    /// stored it. It is kept as it was and never written by this build's
    /// own entries.
    Unknown(UnknownScheduleWakeReference),
}

/// A stored reference of a kind this build does not know
/// ([`ScheduleWakeReference::Unknown`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownScheduleWakeReference {
    kind: String,
    members: BTreeMap<String, serde_json::Value>,
}

impl UnknownScheduleWakeReference {
    /// The kind as it was stored.
    #[must_use]
    pub fn kind(&self) -> &str {
        &self.kind
    }
}

impl ScheduleWakeReference {
    /// A reference to the work item `id`.
    #[must_use]
    pub fn work_item(id: impl Into<String>) -> Self {
        Self::WorkItem { id: id.into() }
    }

    /// A reference that names the file at `path`.
    #[must_use]
    pub fn file(path: impl Into<String>) -> Self {
        Self::File { path: path.into() }
    }

    /// The kind of the reference in the form the schedule tools take and
    /// print it.
    #[must_use]
    pub fn kind(&self) -> &str {
        match self {
            Self::WorkItem { .. } => WORK_ITEM_KIND,
            Self::File { .. } => FILE_KIND,
            Self::Unknown(unknown) => unknown.kind(),
        }
    }

    /// What this reference answers for a wake delivered to the session
    /// `target`.
    ///
    /// A work item is read by the host's `reader`, as `target`; a host
    /// that attached no reader cannot tell, so the item answers as
    /// unavailable. A file is named and never read: the path goes to the
    /// turn as it was given, whether or not a file is there, and the woken
    /// agent opens it with its own tools. A reference of a kind this build
    /// does not know answers as unavailable: it is never taken for one of
    /// the kinds this build answers.
    pub async fn answer_for_wake(
        &self,
        reader: Option<&dyn ScheduleWakeReader>,
        target: &SessionId,
    ) -> ScheduleWakeAnswer {
        match (self, reader) {
            (Self::WorkItem { id }, Some(reader)) => {
                ScheduleWakeAnswer::Read(reader.read_work_item(target, id).await)
            }
            _ => self.answer_without_a_reader(),
        }
    }

    /// What this reference answers where nothing can be read for it: on a
    /// host that attached no reader, and for a wake whose target session
    /// cannot be named. A work item answers as unavailable, a file is
    /// named as it was given, and a reference of a kind this build does
    /// not know answers as unavailable.
    pub fn answer_without_a_reader(&self) -> ScheduleWakeAnswer {
        match self {
            Self::File { .. } => ScheduleWakeAnswer::Named,
            Self::WorkItem { .. } | Self::Unknown(_) => {
                ScheduleWakeAnswer::Read(ScheduleWakeRead::Unavailable)
            }
        }
    }

    /// The section a host writes for this reference after the wake's own
    /// line in the woken turn's request context: one line, a short label
    /// and the typed facts of the answer as one JSON object (the reference,
    /// the outcome and, where something was read, the time of the read),
    /// and after it the item's text when a read answered it. The text is
    /// the reader's, bounded to [`SCHEDULE_WAKE_READ_TEXT_MAX_BYTES`]; the
    /// facts are for the model to read and nothing reads them back.
    pub fn turn_context_section(
        &self,
        answer: &ScheduleWakeAnswer,
        answered_at_utc: DateTime<Utc>,
    ) -> Result<String, serde_json::Error> {
        let (text, truncated) = match answer {
            ScheduleWakeAnswer::Read(ScheduleWakeRead::Current { text }) => bounded_text(text),
            ScheduleWakeAnswer::Read(_) | ScheduleWakeAnswer::Named => ("", false),
        };
        let facts = serde_json::to_string(&WakeReadFacts {
            kind: self.kind(),
            id: match self {
                Self::WorkItem { id } => Some(id.as_str()),
                Self::File { .. } | Self::Unknown(_) => None,
            },
            path: match self {
                Self::File { path } => Some(path.as_str()),
                Self::WorkItem { .. } | Self::Unknown(_) => None,
            },
            outcome: answer.outcome(),
            truncated,
            read_at_utc: matches!(answer, ScheduleWakeAnswer::Read(_)).then_some(answered_at_utc),
        })?;
        let mut section = format!("{TURN_CONTEXT_LABEL}{facts}");
        if !text.is_empty() {
            section.push('\n');
            section.push_str(text);
        }
        Ok(section)
    }

    /// Why a write cannot name `references`, or `None` when it can: a
    /// schedule holds at most [`SCHEDULE_READ_AT_WAKE_MAX_REFERENCES`], an
    /// id and a path are not empty and within their bounds, and only the
    /// kinds this build answers are written.
    pub(crate) fn refused_on_a_write(references: &[Self]) -> Option<String> {
        if references.len() > SCHEDULE_READ_AT_WAKE_MAX_REFERENCES {
            return Some(format!(
                "read_at_wake holds {} references; a schedule holds at most \
                 {SCHEDULE_READ_AT_WAKE_MAX_REFERENCES}",
                references.len()
            ));
        }
        references.iter().enumerate().find_map(|(index, reference)| {
            let (member, value, bound) = match reference {
                Self::WorkItem { id } => ("id", id, SCHEDULE_WAKE_WORK_ITEM_ID_MAX_BYTES),
                Self::File { path } => ("path", path, SCHEDULE_WAKE_FILE_PATH_MAX_BYTES),
                Self::Unknown(unknown) => {
                    return Some(format!(
                        "read_at_wake[{index}] is of the kind '{}', which this version does not \
                         write; the kinds are '{WORK_ITEM_KIND}' and '{FILE_KIND}'",
                        unknown.kind()
                    ));
                }
            };
            if value.is_empty() {
                return Some(format!(
                    "read_at_wake[{index}] ({}) has an empty {member}",
                    reference.kind()
                ));
            }
            (value.len() > bound).then(|| {
                format!(
                    "read_at_wake[{index}] ({}) has a {member} of {} bytes; the bound is {bound}",
                    reference.kind(),
                    value.len()
                )
            })
        })
    }

    /// The line a host writes in place of the sections when it could not
    /// read which references the schedule holds: the wake still fires and
    /// the turn is told that what it was to read is not known.
    pub fn unreadable_list_section(
        read_at_utc: DateTime<Utc>,
    ) -> Result<String, serde_json::Error> {
        let facts = serde_json::to_string(&UnreadableListFacts {
            references: ScheduleWakeRead::Unavailable.outcome(),
            read_at_utc,
        })?;
        Ok(format!("{TURN_CONTEXT_LABEL}{facts}"))
    }
}

/// The typed facts of one reference a wake read, as the woken turn reads
/// them.
#[derive(Serialize)]
struct WakeReadFacts<'a> {
    kind: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<&'a str>,
    outcome: &'static str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    read_at_utc: Option<DateTime<Utc>>,
}

/// What a wake says when the schedule's references could not be read.
#[derive(Serialize)]
struct UnreadableListFacts {
    references: &'static str,
    read_at_utc: DateTime<Utc>,
}

/// `text` cut to the bound at a character boundary, and whether it was cut.
fn bounded_text(text: &str) -> (&str, bool) {
    if text.len() <= SCHEDULE_WAKE_READ_TEXT_MAX_BYTES {
        return (text, false);
    }
    let end = (0..=SCHEDULE_WAKE_READ_TEXT_MAX_BYTES)
        .rev()
        .find(|end| text.is_char_boundary(*end))
        .unwrap_or(0);
    (text.get(..end).unwrap_or_default(), true)
}

/// The stored and printed form of a reference: its kind and the members of
/// that kind, so a kind this build does not know is read and written back
/// whole.
#[derive(Serialize, Deserialize)]
struct ScheduleWakeReferenceWire {
    kind: String,
    #[serde(flatten)]
    members: BTreeMap<String, serde_json::Value>,
}

/// The one member a known kind holds, when the stored members are exactly
/// that member as a string.
fn single_string_member(
    members: &BTreeMap<String, serde_json::Value>,
    name: &str,
) -> Option<String> {
    if members.len() != 1 {
        return None;
    }
    members.get(name)?.as_str().map(str::to_string)
}

impl From<ScheduleWakeReferenceWire> for ScheduleWakeReference {
    fn from(wire: ScheduleWakeReferenceWire) -> Self {
        let known = match wire.kind.as_str() {
            WORK_ITEM_KIND => single_string_member(&wire.members, WORK_ITEM_ID_MEMBER)
                .map(|id| Self::WorkItem { id }),
            FILE_KIND => single_string_member(&wire.members, FILE_PATH_MEMBER)
                .map(|path| Self::File { path }),
            _ => None,
        };
        known.unwrap_or(Self::Unknown(UnknownScheduleWakeReference {
            kind: wire.kind,
            members: wire.members,
        }))
    }
}

impl From<&ScheduleWakeReference> for ScheduleWakeReferenceWire {
    fn from(reference: &ScheduleWakeReference) -> Self {
        let single = |name: &str, value: &str| {
            BTreeMap::from([(
                name.to_string(),
                serde_json::Value::String(value.to_string()),
            )])
        };
        match reference {
            ScheduleWakeReference::WorkItem { id } => Self {
                kind: WORK_ITEM_KIND.to_string(),
                members: single(WORK_ITEM_ID_MEMBER, id),
            },
            ScheduleWakeReference::File { path } => Self {
                kind: FILE_KIND.to_string(),
                members: single(FILE_PATH_MEMBER, path),
            },
            ScheduleWakeReference::Unknown(unknown) => Self {
                kind: unknown.kind.clone(),
                members: unknown.members.clone(),
            },
        }
    }
}

/// The published shape of a reference: its kind and that kind's own
/// member. The type itself reads and writes through
/// [`ScheduleWakeReferenceWire`], which keeps the members of a kind this
/// build does not know.
#[cfg(feature = "schema")]
mod published {
    /// One thing a schedule's wakes name for the turn they wake: a work
    /// item (`{"kind":"work_item","id":...}`), read when the wake is
    /// delivered, or a file (`{"kind":"file","path":...}`), named and not
    /// carried. An answer may hold a kind a later release wrote, kept as it
    /// came; a write that names another kind is refused.
    #[derive(schemars::JsonSchema)]
    #[schemars(rename = "ScheduleWakeReference")]
    #[allow(dead_code)]
    pub(super) struct Reference {
        /// `work_item` or `file`.
        kind: String,
        /// The work item's id, for the kind `work_item`.
        id: Option<String>,
        /// The file's path, for the kind `file`.
        path: Option<String>,
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for ScheduleWakeReference {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ScheduleWakeReference".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        <published::Reference as schemars::JsonSchema>::json_schema(generator)
    }
}

impl Serialize for ScheduleWakeReference {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        ScheduleWakeReferenceWire::from(self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ScheduleWakeReference {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        ScheduleWakeReferenceWire::deserialize(deserializer).map(Self::from)
    }
}

/// What reading one reference for a wake answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScheduleWakeRead {
    /// The item as it is now, in the text the target's own read shows.
    Current { text: String },
    /// The target's own read finds no such item.
    Missing,
    /// The target may not read the item.
    Refused,
    /// Whether the item can be read cannot be told now. Never read as
    /// "it is missing" or as "it may be read".
    Unavailable,
}

impl ScheduleWakeRead {
    /// The outcome in the form a wake's section prints it.
    #[must_use]
    pub fn outcome(&self) -> &'static str {
        match self {
            Self::Current { .. } => "current",
            Self::Missing => "missing",
            Self::Refused => "refused",
            Self::Unavailable => "unavailable",
        }
    }
}

/// What one reference answers for a wake
/// ([`ScheduleWakeReference::answer_for_wake`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScheduleWakeAnswer {
    /// The reference was read, with this outcome.
    Read(ScheduleWakeRead),
    /// The reference names its target and nothing was read: the turn is
    /// handed the name as it was given.
    Named,
}

impl ScheduleWakeAnswer {
    /// The outcome in the form a wake's section prints it.
    #[must_use]
    pub fn outcome(&self) -> &'static str {
        match self {
            Self::Read(read) => read.outcome(),
            Self::Named => "named",
        }
    }
}

/// A host's read of what a schedule's wake refers to, for the turn the wake
/// starts.
///
/// A host that delivers schedule wakes attaches its reader to the adapter
/// it delivers through. The adapter asks it at each delivery, with the
/// session the host itself resolved as the wake's target, for every
/// reference of the schedule as it is then. A read runs as that target: it
/// answers what the target's own read of the item would show, never what
/// only the host could read, and it gives nobody a permission by the id it
/// is asked for.
#[async_trait]
pub trait ScheduleWakeReader: Send + Sync {
    /// Read the work item `id` as the session `target` would read it now.
    async fn read_work_item(&self, target: &SessionId, id: &str) -> ScheduleWakeRead;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// The stored form of each known kind is its kind and its one member,
    /// and it reads back as the same reference.
    #[test]
    fn a_known_reference_is_stored_as_its_kind_and_its_one_member() {
        let references = vec![
            ScheduleWakeReference::work_item("item-1"),
            ScheduleWakeReference::file("notes/today.md"),
        ];
        let stored = serde_json::to_value(&references).expect("the references serialize");
        assert_eq!(
            stored,
            serde_json::json!([
                {"kind": "work_item", "id": "item-1"},
                {"kind": "file", "path": "notes/today.md"},
            ])
        );
        let read: Vec<ScheduleWakeReference> =
            serde_json::from_value(stored).expect("the stored references read");
        assert_eq!(read, references);
    }

    /// A reference a later release stored (a kind this build does not know,
    /// or a known kind with more members than this build writes) loads, is
    /// told apart from the kinds this build reads, and is written back
    /// whole.
    #[test]
    fn a_reference_of_an_unknown_shape_loads_and_is_written_back_whole() {
        let stored = serde_json::json!([
            {"kind": "memory", "id": "mem-7", "scope": "own"},
            {"kind": "work_item", "id": "item-1", "namespace": "other"},
        ]);
        let read: Vec<ScheduleWakeReference> =
            serde_json::from_value(stored.clone()).expect("the stored references read");
        assert!(
            read.iter()
                .all(|reference| matches!(reference, ScheduleWakeReference::Unknown(_))),
            "neither is read as a kind this build answers: {read:?}"
        );
        assert_eq!(read[0].kind(), "memory");
        assert_eq!(read[1].kind(), "work_item");
        assert_eq!(
            serde_json::to_value(&read).expect("the references serialize"),
            stored
        );
    }

    fn read_time() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-01T08:00:00Z")
            .expect("a valid time")
            .with_timezone(&Utc)
    }

    /// The facts of a section's first line, and the text after it.
    fn section_parts(section: &str) -> (serde_json::Value, &str) {
        let (header, text) = section.split_once('\n').unwrap_or((section, ""));
        let facts = header
            .strip_prefix(TURN_CONTEXT_LABEL)
            .expect("a section opens with its label");
        (
            serde_json::from_str(facts).expect("the header holds one JSON object"),
            text,
        )
    }

    /// A read that answered the item writes its typed facts on one line and
    /// the item's text after it; a read that answered none writes the facts
    /// alone, with the outcome it had.
    #[test]
    fn a_section_holds_the_typed_facts_and_the_text_only_of_a_current_item() {
        let reference = ScheduleWakeReference::work_item("item-1");
        let current = reference
            .turn_context_section(
                &ScheduleWakeAnswer::Read(ScheduleWakeRead::Current {
                    text: "first line\nsecond line".to_string(),
                }),
                read_time(),
            )
            .expect("the section is written");
        assert_eq!(
            section_parts(&current),
            (
                serde_json::json!({
                    "kind": "work_item",
                    "id": "item-1",
                    "outcome": "current",
                    "read_at_utc": "2026-12-01T08:00:00Z",
                }),
                "first line\nsecond line"
            )
        );
        for (read, outcome) in [
            (ScheduleWakeRead::Missing, "missing"),
            (ScheduleWakeRead::Refused, "refused"),
            (ScheduleWakeRead::Unavailable, "unavailable"),
        ] {
            let section = reference
                .turn_context_section(&ScheduleWakeAnswer::Read(read), read_time())
                .expect("the section is written");
            assert!(
                !section.contains('\n'),
                "a read that answered no item is one line: {section}"
            );
            assert_eq!(
                section_parts(&section).0,
                serde_json::json!({
                    "kind": "work_item",
                    "id": "item-1",
                    "outcome": outcome,
                    "read_at_utc": "2026-12-01T08:00:00Z",
                })
            );
        }
    }

    /// A text over the bound is cut at a character boundary at or below
    /// the bound and its header says it was cut; a text at the bound is
    /// whole and says nothing of it.
    #[test]
    fn a_text_over_the_bound_is_cut_at_a_character_boundary_and_says_so() {
        let reference = ScheduleWakeReference::work_item("item-1");
        // Two-byte characters with one leading byte, so the bound falls
        // inside a character.
        let long = format!("a{}", "é".repeat(SCHEDULE_WAKE_READ_TEXT_MAX_BYTES));
        let section = reference
            .turn_context_section(
                &ScheduleWakeAnswer::Read(ScheduleWakeRead::Current { text: long.clone() }),
                read_time(),
            )
            .expect("the section is written");
        let (facts, text) = section_parts(&section);
        assert_eq!(facts["truncated"], true, "{facts}");
        assert_eq!(text.len(), SCHEDULE_WAKE_READ_TEXT_MAX_BYTES - 1);
        assert!(
            long.starts_with(text),
            "the kept text is the start of the item's"
        );

        let at_the_bound = "b".repeat(SCHEDULE_WAKE_READ_TEXT_MAX_BYTES);
        let section = reference
            .turn_context_section(
                &ScheduleWakeAnswer::Read(ScheduleWakeRead::Current {
                    text: at_the_bound.clone(),
                }),
                read_time(),
            )
            .expect("the section is written");
        let (facts, text) = section_parts(&section);
        assert_eq!(facts.get("truncated"), None, "{facts}");
        assert_eq!(text, at_the_bound);
    }

    /// A reader that answers every work item the same and records what it
    /// was asked.
    struct FixedReader {
        answer: ScheduleWakeRead,
        asked: std::sync::Mutex<Vec<(SessionId, String)>>,
    }

    impl FixedReader {
        fn answering(answer: ScheduleWakeRead) -> Self {
            Self {
                answer,
                asked: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn asked(&self) -> Vec<(SessionId, String)> {
            self.asked.lock().expect("asked lock").clone()
        }
    }

    #[async_trait]
    impl ScheduleWakeReader for FixedReader {
        async fn read_work_item(&self, target: &SessionId, id: &str) -> ScheduleWakeRead {
            self.asked
                .lock()
                .expect("asked lock")
                .push((target.clone(), id.to_string()));
            self.answer.clone()
        }
    }

    /// A work item is answered by the host's reader, asked once and with
    /// the wake's target; a host without a reader cannot tell, so the item
    /// answers as unavailable, never as missing.
    #[tokio::test]
    async fn a_work_item_is_read_by_the_hosts_reader_as_the_target() {
        let target = SessionId::new();
        let reference = ScheduleWakeReference::work_item("item-1");
        let reader = FixedReader::answering(ScheduleWakeRead::Current {
            text: "the item".to_string(),
        });
        assert_eq!(
            reference.answer_for_wake(Some(&reader), &target).await,
            ScheduleWakeAnswer::Read(ScheduleWakeRead::Current {
                text: "the item".to_string()
            })
        );
        assert_eq!(reader.asked(), vec![(target.clone(), "item-1".to_string())]);
        assert_eq!(
            reference.answer_for_wake(None, &target).await,
            ScheduleWakeAnswer::Read(ScheduleWakeRead::Unavailable)
        );
    }

    /// A stored reference this build does not know answers as unavailable
    /// and is not handed to the reader, also when its kind is one this
    /// build reads in another shape; its section names its kind and none
    /// of its members.
    #[tokio::test]
    async fn a_reference_of_an_unknown_shape_answers_as_unavailable_and_is_not_read() {
        let target = SessionId::new();
        let reader = FixedReader::answering(ScheduleWakeRead::Current {
            text: "must not be read".to_string(),
        });
        let references: Vec<ScheduleWakeReference> = serde_json::from_value(serde_json::json!([
            {"kind": "memory", "id": "mem-7"},
            {"kind": "work_item", "id": "item-1", "namespace": "other"},
        ]))
        .expect("the stored references read");
        for reference in &references {
            let answer = reference.answer_for_wake(Some(&reader), &target).await;
            assert_eq!(
                answer,
                ScheduleWakeAnswer::Read(ScheduleWakeRead::Unavailable)
            );
            let section = reference
                .turn_context_section(&answer, read_time())
                .expect("the section is written");
            assert_eq!(
                section_parts(&section),
                (
                    serde_json::json!({
                        "kind": reference.kind(),
                        "outcome": "unavailable",
                        "read_at_utc": "2026-12-01T08:00:00Z",
                    }),
                    ""
                )
            );
        }
        assert!(reader.asked().is_empty(), "the reader was asked nothing");
    }

    /// A file is named, never read: its answer needs no reader and asks
    /// none, and its section is one line with the path as it was given and
    /// no time of a read.
    #[tokio::test]
    async fn a_file_is_named_and_no_reader_is_asked() {
        let target = SessionId::new();
        let reader = FixedReader::answering(ScheduleWakeRead::Current {
            text: "must not be read".to_string(),
        });
        let reference = ScheduleWakeReference::file("notes/today.md");
        for reader in [Some(&reader as &dyn ScheduleWakeReader), None] {
            let answer = reference.answer_for_wake(reader, &target).await;
            assert_eq!(answer, ScheduleWakeAnswer::Named);
            let section = reference
                .turn_context_section(&answer, read_time())
                .expect("the section is written");
            assert_eq!(
                section_parts(&section),
                (
                    serde_json::json!({
                        "kind": "file",
                        "path": "notes/today.md",
                        "outcome": "named",
                    }),
                    ""
                )
            );
        }
        assert!(reader.asked().is_empty(), "the reader was asked nothing");
    }

    /// When the schedule's references could not be read the wake says that
    /// on one line, and names no reference.
    #[test]
    fn an_unreadable_list_is_one_line_that_names_no_reference() {
        let section = ScheduleWakeReference::unreadable_list_section(read_time())
            .expect("the line is written");
        assert!(!section.contains('\n'), "{section}");
        assert_eq!(
            section_parts(&section).0,
            serde_json::json!({
                "references": "unavailable",
                "read_at_utc": "2026-12-01T08:00:00Z",
            })
        );
    }
}
