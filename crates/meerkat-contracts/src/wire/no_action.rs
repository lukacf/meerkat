//! Wire types of the no-action record read.
//!
//! A run that ended by declaring no action completes like any other: its
//! result and its terminal events carry nothing of the declaration. The
//! session keeps one record of it, and `session/no_action_record` (REST:
//! `GET /sessions/{id}/no_action_record`) is the way to ask for it.

use serde::{Deserialize, Serialize};

/// Request payload for `session/no_action_record`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SessionNoActionRecordParams {
    pub session_id: String,
    /// The run the caller asks about. When given, the record is answered
    /// only if it is that run's: a record of another run, an earlier one
    /// included, is answered as `record: null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

impl SessionNoActionRecordParams {
    /// A request for the record of `session_id`; with `run_id`, only that
    /// run's record is asked for. The type may gain members: outside this
    /// crate it is built here, not by a literal.
    #[must_use]
    pub fn new(session_id: String, run_id: Option<String>) -> Self {
        Self { session_id, run_id }
    }
}

/// The record a session keeps of a run that ended by declaring no action:
/// which run, and the reason its agent declared. It is answered while that
/// run is the last thing the session holds.
///
/// A later server may add members; a reader ignores a member it does not
/// know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WireNoActionRecord {
    /// The run that ended by declaring no action. A record names one run:
    /// compare it with the run you ask about, or give that run in the
    /// request.
    pub run_id: String,
    /// The reason the agent declared. One of `nothing_to_do`,
    /// `already_done`, `not_addressed_to_me`, `waiting_on_another`,
    /// `superseded` today. The vocabulary may grow: a reader keeps a word
    /// it does not know.
    pub reason: String,
}

impl WireNoActionRecord {
    /// A record of the run `run_id` with the reason as the wire carries
    /// it, a word. The type may gain members: outside this crate it is
    /// built here, not by a literal.
    #[must_use]
    pub fn new(run_id: String, reason: String) -> Self {
        Self { run_id, reason }
    }

    /// The session's record, as the wire carries it.
    #[must_use]
    pub fn from_record(record: &meerkat_core::NoActionRecord) -> Self {
        Self {
            run_id: record.run_id.to_string(),
            reason: record.declaration.reason.as_str().to_string(),
        }
    }
}

/// Response payload for `session/no_action_record`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionNoActionRecordResult {
    /// The record, with the run it is about. Always present; `null` when
    /// nothing is on record: no run declared, something was stored after
    /// the declared run (a later run's first committed round included), a
    /// later run is running on the server that answers, the stored record
    /// is not consistent with the session, or the request named another
    /// run.
    ///
    /// A later run that has stored nothing and that the answering server
    /// does not host (its process ended, or another process hosts it) is
    /// not known to the read: the record of the earlier run is then still
    /// answered, under the earlier run's id.
    pub record: Option<WireNoActionRecord>,
}

impl SessionNoActionRecordResult {
    /// An answer that holds `record`, or nothing on record. The type may
    /// gain members: outside this crate it is built here, not by a
    /// literal.
    #[must_use]
    pub fn new(record: Option<WireNoActionRecord>) -> Self {
        Self { record }
    }

    /// The answer of the read, as the wire carries it.
    #[must_use]
    pub fn from_record(record: Option<&meerkat_core::NoActionRecord>) -> Self {
        Self {
            record: record.map(WireNoActionRecord::from_record),
        }
    }

    /// The answer for a caller that asked about `run_id`, when it named
    /// one: the record only if it is that run's.
    #[must_use]
    pub fn from_record_for(
        record: Option<meerkat_core::NoActionRecord>,
        run_id: Option<&meerkat_core::lifecycle::RunId>,
    ) -> Self {
        let record = match run_id {
            Some(run_id) => record.and_then(|record| record.for_run(run_id)),
            None => record,
        };
        Self::from_record(record.as_ref())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn a_record_on_file_is_carried_with_its_run_and_reason() {
        let run_id = meerkat_core::lifecycle::RunId::new();
        let record = meerkat_core::NoActionRecord::new(
            run_id.clone(),
            meerkat_core::NoActionDeclaration::new(meerkat_core::KnownNoActionReason::AlreadyDone),
        );
        let result = SessionNoActionRecordResult::from_record(Some(&record));
        assert_eq!(
            result,
            SessionNoActionRecordResult {
                record: Some(WireNoActionRecord {
                    run_id: run_id.to_string(),
                    reason: "already_done".to_string(),
                }),
            }
        );

        let value = serde_json::to_value(&result).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "record": {
                    "run_id": run_id.to_string(),
                    "reason": "already_done",
                }
            })
        );
        let round_trip: SessionNoActionRecordResult = serde_json::from_value(value).unwrap();
        assert_eq!(round_trip, result);
    }

    #[test]
    fn nothing_on_record_is_written_as_null() {
        let result = SessionNoActionRecordResult::from_record(None);
        assert_eq!(result.record, None);
        let text = serde_json::to_string(&result).unwrap();
        assert_eq!(text, r#"{"record":null}"#);
        let round_trip: SessionNoActionRecordResult = serde_json::from_str(&text).unwrap();
        assert_eq!(round_trip, result);
    }

    /// A word a later server writes is kept as it was written, and a member
    /// a later server adds is ignored.
    #[test]
    fn a_reader_keeps_an_unknown_word_and_ignores_an_unknown_member() {
        let result: SessionNoActionRecordResult = serde_json::from_value(serde_json::json!({
            "record": {
                "run_id": "run-1",
                "reason": "deferred_to_owner",
                "declared_at": "later"
            }
        }))
        .unwrap();
        assert_eq!(
            result.record,
            Some(WireNoActionRecord {
                run_id: "run-1".to_string(),
                reason: "deferred_to_owner".to_string(),
            })
        );
    }

    #[test]
    fn params_round_trip_and_refuse_an_unknown_member() {
        let params: SessionNoActionRecordParams =
            serde_json::from_value(serde_json::json!({ "session_id": "session-1" })).unwrap();
        assert_eq!(params.session_id, "session-1");
        assert_eq!(params.run_id, None);
        assert_eq!(
            serde_json::to_value(&params).unwrap(),
            serde_json::json!({ "session_id": "session-1" })
        );
        let for_run: SessionNoActionRecordParams = serde_json::from_value(
            serde_json::json!({ "session_id": "session-1", "run_id": "run-1" }),
        )
        .unwrap();
        assert_eq!(for_run.run_id.as_deref(), Some("run-1"));

        let refused = serde_json::from_value::<SessionNoActionRecordParams>(serde_json::json!({
            "session_id": "session-1",
            "another": "member"
        }));
        assert!(refused.is_err(), "an unknown member is refused");
    }

    /// The constructors are how these types are built outside this crate:
    /// each builds exactly the members it is given.
    #[test]
    fn the_constructors_build_the_members_they_are_given() {
        let params =
            SessionNoActionRecordParams::new("session-1".to_string(), Some("run-1".to_string()));
        assert_eq!(
            params,
            SessionNoActionRecordParams {
                session_id: "session-1".to_string(),
                run_id: Some("run-1".to_string()),
            }
        );
        assert_eq!(
            SessionNoActionRecordParams::new("session-1".to_string(), None).run_id,
            None
        );

        let record = WireNoActionRecord::new("run-1".to_string(), "superseded".to_string());
        assert_eq!(
            record,
            WireNoActionRecord {
                run_id: "run-1".to_string(),
                reason: "superseded".to_string(),
            }
        );

        assert_eq!(
            SessionNoActionRecordResult::new(Some(record.clone())),
            SessionNoActionRecordResult {
                record: Some(record),
            }
        );
        assert_eq!(
            SessionNoActionRecordResult::new(None),
            SessionNoActionRecordResult::from_record(None)
        );
    }

    /// A caller that names a run is answered the record only if it is that
    /// run's; a record of another run is not an answer for it.
    #[test]
    fn a_caller_that_names_a_run_is_answered_only_that_runs_record() {
        let declared = meerkat_core::lifecycle::RunId::new();
        let later = meerkat_core::lifecycle::RunId::new();
        let record = || {
            Some(meerkat_core::NoActionRecord::new(
                declared.clone(),
                meerkat_core::NoActionDeclaration::new(
                    meerkat_core::KnownNoActionReason::NothingToDo,
                ),
            ))
        };
        assert_eq!(
            SessionNoActionRecordResult::from_record_for(record(), Some(&later)).record,
            None,
            "the earlier run's record is not an answer for the later run"
        );
        for asked in [Some(&declared), None] {
            assert_eq!(
                SessionNoActionRecordResult::from_record_for(record(), asked)
                    .record
                    .map(|record| record.run_id),
                Some(declared.to_string())
            );
        }
        assert_eq!(
            SessionNoActionRecordResult::from_record_for(None, Some(&declared)).record,
            None
        );
    }
}
