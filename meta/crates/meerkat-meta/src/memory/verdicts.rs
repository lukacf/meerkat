//! The steward's usage-audit verdicts on a record, and what settles them.
//!
//! The usage audit of a steward dream judges revisions of records that were
//! put into turns, and queues a verdict for each one no reply depended on
//! ([`DEAD_WEIGHT_VERDICT`]). A verdict stays open until something settles
//! it:
//!
//! - the revision it judges is superseded or tombstoned, by whichever
//!   caller: the store settles the verdict in the transaction that changes
//!   the record;
//! - the record's keeper (the member whose record it is, or its host for
//!   it) answers that the record is kept, with a reason.
//!
//! What settled a verdict, and who, is kept in the verdict's `resolution`
//! as one serialized [`VerdictResolution`]. A resolution text that is no
//! such value is read back as it is ([`ReadResolution::Untyped`]) and is
//! never taken for an outcome.

use serde::{Deserialize, Serialize};

use super::capabilities::DreamAuditVerdict;
use super::records::{MemoryAuthor, MemoryId, MemoryRecord};

/// The verdict the usage audit queues for a record that was put into turns
/// and that no reply depended on.
pub const DEAD_WEIGHT_VERDICT: &str = "dead_weight";

/// The longest reason a keep carries, in bytes.
pub const MAX_KEEP_REASON_BYTES: usize = 400;

/// The most records one page of open verdicts holds.
pub const MAX_OPEN_VERDICTS_PAGE: usize = 32;

/// The version of the serialized form [`VerdictResolution::to_stored`]
/// writes. A text of another version is read back as untyped.
const STORED_FORM_VERSION: u32 = 1;

/// What settled a usage-audit verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum VerdictResolution {
    /// The record's keeper answered that the record is kept.
    Kept {
        /// Why, in the keeper's words. Empty once the content of the record
        /// was purged: a reason can quote its record.
        reason: String,
        /// Who answered.
        resolved_by: MemoryAuthor,
    },
    /// The revision the verdict judged was replaced by a later one.
    Superseded {
        /// The revision that replaced it, where the store recorded one.
        successor: Option<MemoryId>,
        /// Who replaced it. `None` for a verdict that was settled from its
        /// record's status afterwards: nobody was recorded for it.
        resolved_by: Option<MemoryAuthor>,
    },
    /// The revision the verdict judged was forgotten.
    Tombstoned {
        /// Who forgot it. `None` as for [`Self::Superseded`].
        resolved_by: Option<MemoryAuthor>,
    },
}

/// The outcome word of the serialized form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StoredOutcome {
    Kept,
    Superseded,
    Tombstoned,
}

/// The serialized form of a [`VerdictResolution`]: one JSON object. A stored
/// contract: a later form carries another `v`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredResolution {
    v: u32,
    outcome: StoredOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    successor: Option<MemoryId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resolved_by: Option<MemoryAuthor>,
}

impl VerdictResolution {
    /// The text a store keeps in the verdict's `resolution`.
    pub fn to_stored(&self) -> Result<String, serde_json::Error> {
        let stored = match self {
            Self::Kept {
                reason,
                resolved_by,
            } => StoredResolution {
                v: STORED_FORM_VERSION,
                outcome: StoredOutcome::Kept,
                reason: Some(reason.clone()),
                successor: None,
                resolved_by: Some(resolved_by.clone()),
            },
            Self::Superseded {
                successor,
                resolved_by,
            } => StoredResolution {
                v: STORED_FORM_VERSION,
                outcome: StoredOutcome::Superseded,
                reason: None,
                successor: successor.clone(),
                resolved_by: resolved_by.clone(),
            },
            Self::Tombstoned { resolved_by } => StoredResolution {
                v: STORED_FORM_VERSION,
                outcome: StoredOutcome::Tombstoned,
                reason: None,
                successor: None,
                resolved_by: resolved_by.clone(),
            },
        };
        serde_json::to_string(&stored)
    }

    /// The resolution a stored text is, when it is exactly one this build
    /// writes: its version, and for each outcome the members that outcome
    /// has and no other.
    fn from_stored(text: &str) -> Option<Self> {
        let stored: StoredResolution = serde_json::from_str(text).ok()?;
        if stored.v != STORED_FORM_VERSION {
            return None;
        }
        match stored {
            StoredResolution {
                outcome: StoredOutcome::Kept,
                reason: Some(reason),
                successor: None,
                resolved_by: Some(resolved_by),
                ..
            } => Some(Self::Kept {
                reason,
                resolved_by,
            }),
            StoredResolution {
                outcome: StoredOutcome::Superseded,
                reason: None,
                successor,
                resolved_by,
                ..
            } => Some(Self::Superseded {
                successor,
                resolved_by,
            }),
            StoredResolution {
                outcome: StoredOutcome::Tombstoned,
                reason: None,
                successor: None,
                resolved_by,
                ..
            } => Some(Self::Tombstoned { resolved_by }),
            _ => None,
        }
    }
}

/// A verdict's `resolution` text, as it is read back.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReadResolution {
    /// The text is a resolution this build reads.
    Typed(VerdictResolution),
    /// The text is no such value: a free text another writer stored, or a
    /// form this build does not read. It is kept as it is, and it is never
    /// taken for an outcome.
    Untyped(String),
}

impl ReadResolution {
    /// What the `resolution` text `text` is.
    pub fn of(text: &str) -> Self {
        match VerdictResolution::from_stored(text) {
            Some(resolution) => Self::Typed(resolution),
            None => Self::Untyped(text.to_string()),
        }
    }

    /// The resolution of `verdict`; `None` while it is open.
    pub fn of_verdict(verdict: &DreamAuditVerdict) -> Option<Self> {
        verdict.resolution.as_deref().map(Self::of)
    }
}

/// One record that an open dead-weight verdict stands against, as its
/// keeper is shown it: the record whole, how it was used, and the verdicts.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RecordUnderVerdict {
    /// The record's id: the id of its first revision, which stays the same
    /// across its edits.
    pub record_id: MemoryId,
    /// When the record was first written.
    pub first_written_at_ms: u64,
    /// The record's active revision, which the open verdicts judge. Its
    /// usage counters count this revision alone.
    pub record: MemoryRecord,
    /// How many times the injection ledger says this revision was put into
    /// a turn.
    pub turn_injections: u64,
    /// The open dead-weight verdicts on this revision, oldest first.
    pub verdicts: Vec<DreamAuditVerdict>,
}

impl RecordUnderVerdict {
    /// Both readers show the independent turn ledger even if the
    /// lifetime counters on the revision could not be read.
    pub(crate) fn usage_report(&self) -> serde_json::Value {
        match &self.record.usage {
            super::records::RecordUsage::Counts(usage) => serde_json::json!({
                "turn_injections": self.turn_injections,
                "injected_count": usage.injected_count,
                "last_injected_at_ms": usage.last_injected_at_ms,
                "explicit_recall_count": usage.explicit_recall_count,
                "last_recalled_at_ms": usage.last_recalled_at_ms,
                "judged_useful_count": usage.judged_useful_count,
                "last_useful_at_ms": usage.last_useful_at_ms,
            }),
            super::records::RecordUsage::Unavailable { status } => serde_json::json!({
                "turn_injections": self.turn_injections,
                "status": status,
            }),
        }
    }
}

/// Where a page of open verdicts ended. A caller passes it back as it was
/// given; it places a read inside the scope the read names and decides
/// nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenVerdictCursor {
    first_judged_at_ms: u64,
    revision: MemoryId,
}

impl OpenVerdictCursor {
    /// The cursor that ends a page at the record whose first open verdict
    /// was queued at `first_judged_at_ms` on `revision`.
    pub(crate) fn ending_at(first_judged_at_ms: u64, revision: MemoryId) -> Self {
        Self {
            first_judged_at_ms,
            revision,
        }
    }

    /// The time and the revision the cursor names.
    pub(crate) fn position(&self) -> (u64, &str) {
        (self.first_judged_at_ms, &self.revision)
    }

    /// The text form a caller is given and passes back.
    pub fn encode(&self) -> String {
        format!("{}:{}", self.first_judged_at_ms, self.revision)
    }

    /// The cursor a text form names; `None` for a text that is none.
    pub fn decode(text: &str) -> Option<Self> {
        let (at, revision) = text.split_once(':')?;
        let first_judged_at_ms = at.parse().ok()?;
        (!revision.is_empty()).then(|| Self {
            first_judged_at_ms,
            revision: revision.to_string(),
        })
    }
}

/// One page of the records of a scope that an open dead-weight verdict
/// stands against: the record that has waited longest first.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct OpenVerdictsPage {
    pub records: Vec<RecordUnderVerdict>,
    /// Where to read on; `None` when no record follows.
    pub next: Option<OpenVerdictCursor>,
}

/// Why a keep was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeepNotApplied {
    /// What the keeper writes is held for review: its session read
    /// untrusted content, or the host holds every write a model makes. A
    /// keep is the keeper's own judgment of its record, so it follows the
    /// rule of the keeper's writes and settles nothing while they are held.
    WritesHeld {
        /// Why the keeper's writes are held, as the store's write gate
        /// says it.
        reason: String,
    },
}

/// What a keep did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VerdictKeepReceipt {
    /// The id of the record the keep names.
    pub record_id: MemoryId,
    /// The record's active revision, whose verdicts the keep settled, or
    /// would have settled had it been applied.
    pub revision_id: MemoryId,
    /// How many open verdicts the keep settled; 0 when none stood open, and
    /// for a keep that was not applied.
    pub settled: usize,
    /// Set for a keep that was not applied: no verdict was changed, and the
    /// usage audit judges the revision as before.
    pub not_applied: Option<KeepNotApplied>,
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod tests {
    use super::*;

    fn member() -> MemoryAuthor {
        MemoryAuthor::Agent {
            identity: "gardener".to_string(),
        }
    }

    /// Each resolution is written as one JSON object that names its version
    /// and reads back as itself.
    #[test]
    fn a_resolution_reads_back_as_it_was_written() -> Result<(), serde_json::Error> {
        let kept = VerdictResolution::Kept {
            reason: "still how the beds are watered".to_string(),
            resolved_by: member(),
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&kept.to_stored()?)?,
            serde_json::json!({
                "v": 1,
                "outcome": "kept",
                "reason": "still how the beds are watered",
                "resolved_by": {"author": "agent", "identity": "gardener"},
            })
        );
        for resolution in [
            kept,
            VerdictResolution::Superseded {
                successor: Some("mem-2".to_string()),
                resolved_by: Some(MemoryAuthor::Application),
            },
            VerdictResolution::Superseded {
                successor: None,
                resolved_by: None,
            },
            VerdictResolution::Tombstoned {
                resolved_by: Some(member()),
            },
            VerdictResolution::Tombstoned { resolved_by: None },
        ] {
            assert_eq!(
                ReadResolution::of(&resolution.to_stored()?),
                ReadResolution::Typed(resolution)
            );
        }
        Ok(())
    }

    /// A text that is not exactly a resolution this build writes is read
    /// back as the text it is: a free word, another version, an outcome
    /// with a member it does not have, an unknown member.
    #[test]
    fn a_text_that_is_no_resolution_is_read_back_untyped() {
        for text in [
            "retired",
            "",
            "{}",
            r#"{"v":2,"outcome":"kept","reason":"r","resolved_by":{"author":"application"}}"#,
            r#"{"v":1,"outcome":"kept"}"#,
            r#"{"v":1,"outcome":"kept","reason":"r"}"#,
            r#"{"v":1,"outcome":"tombstoned","reason":"r"}"#,
            r#"{"v":1,"outcome":"tombstoned","successor":"mem-2"}"#,
            r#"{"v":1,"outcome":"dismissed"}"#,
            r#"{"v":1,"outcome":"tombstoned","note":"n"}"#,
        ] {
            assert_eq!(
                ReadResolution::of(text),
                ReadResolution::Untyped(text.to_string()),
                "{text}"
            );
        }
    }

    /// A cursor's text names the cursor again, whatever the revision id
    /// holds; a text that is no cursor names none.
    #[test]
    fn a_cursor_is_named_again_by_its_text() {
        for revision in ["mem-17-a-0-00ff", "import:legacy:7"] {
            let cursor = OpenVerdictCursor::ending_at(1_700_000_000_123, revision.to_string());
            assert_eq!(OpenVerdictCursor::decode(&cursor.encode()), Some(cursor));
        }
        for text in ["", "mem-1", "x:mem-1", "17:", ":mem-1"] {
            assert_eq!(OpenVerdictCursor::decode(text), None, "{text}");
        }
    }
}
