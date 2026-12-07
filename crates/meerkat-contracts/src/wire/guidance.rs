//! Wire types for `session/guidance_status`: where a session stands with
//! each guidance the product gives it.

use serde::{Deserialize, Serialize};

use meerkat_core::{
    GuidanceDeferReason, GuidanceRoad, GuidanceUnavailableReason, SessionGuidance,
    SessionGuidanceStatus,
};

/// Request payload for `session/guidance_status`.
// Built outside this crate by `SessionGuidanceStatusParams::new` or read
// from the wire, never by a struct literal: the type may gain members. That
// is said here and not in the type's documentation, because the
// documentation becomes the schema's description and the SDKs' type comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SessionGuidanceStatusParams {
    pub session_id: String,
}

impl SessionGuidanceStatusParams {
    /// The read of the session `session_id`.
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
        }
    }
}

/// Where a session stands with one guidance.
// The three vocabularies below may grow: a match outside this crate carries
// a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WireGuidanceStatus {
    // The session was given the text at the recorded version; `road` says how.
    Given,
    // The text at the recorded version is due and will be given at the
    // session's next fresh run; `reason` says why it has not been yet.
    Deferred,
    // The text at the recorded version is due and cannot be given to this
    // session; `reason` says why.
    Unavailable,
    // The session's latest build composed no tool the guidance is for, and
    // the session was never given it.
    NotApplicable,
}

/// How a session was given a guidance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WireGuidanceRoad {
    // In the session's first prompt.
    Birth,
    // As one skill-context block at the head of the input of a fresh run.
    RunStart,
}

/// Why a guidance that is due has not been given (`deferred`) or cannot be
/// given (`unavailable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WireGuidanceReason {
    // Deferred: the session existed before the text was due; its next fresh
    // run gives it, where the road is open.
    AwaitingRunStart,
    // Deferred: a compaction folded away the block that carried it; the
    // session's next fresh run gives it again, where the road is open.
    Folded,
    // Unavailable: the session existed before the text was due and its
    // runtime is governed, which adds nothing to a turn that nobody
    // authorized.
    GovernedHost,
    // Unavailable: the session's build has no skill engine.
    SkillsUnavailable,
    // Unavailable: the skill engine did not resolve the text at the run
    // start.
    Unresolved,
    // Deferred: the session was created without the text in its first
    // prompt; its first fresh run, which is its birth, gives it, on a
    // governed runtime too.
    AwaitingFirstRun,
}

/// One guidance of a session: the version and digest its status speaks of,
/// and the status.
// Built outside this crate from a session's record
// (`WireSessionGuidance::try_from`) or read from the wire, never by a struct
// literal: the type may gain members.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WireSessionGuidance {
    /// The guidance: the name of its builtin skill.
    pub guidance: String,
    /// The version of the text the status speaks of: the version given, or
    /// the version that is due.
    pub version: u64,
    /// The digest of that text (`sha256:` and 64 lowercase hex digits).
    pub content_sha256: String,
    pub status: WireGuidanceStatus,
    /// How the text was given. Present exactly for `given`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub road: Option<WireGuidanceRoad>,
    /// Why the text has not been or cannot be given. Present exactly for
    /// `deferred` and `unavailable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<WireGuidanceReason>,
}

/// A record of a session's guidance state whose status, road or reason this
/// mirror does not name: it has no wire form. A surface refuses the whole
/// read with it; the record is never answered as another status and never
/// left out of the answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the session's record of the guidance `{guidance}` holds a status that has no wire form")]
#[non_exhaustive]
pub struct GuidanceStatusNotOnWire {
    /// The guidance whose record has no wire form.
    pub guidance: String,
}

impl GuidanceStatusNotOnWire {
    /// The refusal for the record of `guidance`.
    pub fn of(guidance: impl Into<String>) -> Self {
        Self {
            guidance: guidance.into(),
        }
    }
}

impl TryFrom<&SessionGuidance> for WireSessionGuidance {
    type Error = GuidanceStatusNotOnWire;

    /// The wire form of `record`. A status, a road or a reason a later
    /// release adds before this mirror names it has none.
    fn try_from(record: &SessionGuidance) -> Result<Self, Self::Error> {
        // Whatever a later release adds until this mirror names it.
        let not_on_wire = || GuidanceStatusNotOnWire::of(record.guidance.as_str());
        let (status, road, reason) = match record.status {
            SessionGuidanceStatus::Given { road } => (
                WireGuidanceStatus::Given,
                Some(match road {
                    GuidanceRoad::Birth => WireGuidanceRoad::Birth,
                    GuidanceRoad::RunStart => WireGuidanceRoad::RunStart,
                    _ => return Err(not_on_wire()),
                }),
                None,
            ),
            SessionGuidanceStatus::Deferred { reason } => (
                WireGuidanceStatus::Deferred,
                None,
                Some(match reason {
                    GuidanceDeferReason::AwaitingRunStart => WireGuidanceReason::AwaitingRunStart,
                    GuidanceDeferReason::Folded => WireGuidanceReason::Folded,
                    GuidanceDeferReason::AwaitingFirstRun => WireGuidanceReason::AwaitingFirstRun,
                    _ => return Err(not_on_wire()),
                }),
            ),
            SessionGuidanceStatus::Unavailable { reason } => (
                WireGuidanceStatus::Unavailable,
                None,
                Some(match reason {
                    GuidanceUnavailableReason::GovernedHost => WireGuidanceReason::GovernedHost,
                    GuidanceUnavailableReason::SkillsUnavailable => {
                        WireGuidanceReason::SkillsUnavailable
                    }
                    GuidanceUnavailableReason::Unresolved => WireGuidanceReason::Unresolved,
                    _ => return Err(not_on_wire()),
                }),
            ),
            SessionGuidanceStatus::NotApplicable => (WireGuidanceStatus::NotApplicable, None, None),
            _ => return Err(not_on_wire()),
        };
        Ok(Self {
            guidance: record.guidance.clone(),
            version: record.version,
            content_sha256: record.content_sha256.clone(),
            status,
            road,
            reason,
        })
    }
}

/// Response payload for `session/guidance_status`: the session's committed
/// guidance state, read without materializing it. One record per guidance a
/// build of the session observed, sorted by guidance name; empty for a
/// session no build matched a guidance to.
// Built outside this crate by `SessionGuidanceStatusResult::from_read` or
// read from the wire, never by a struct literal: the type may gain members.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionGuidanceStatusResult {
    pub session_id: String,
    pub guidance: Vec<WireSessionGuidance>,
}

impl SessionGuidanceStatusResult {
    /// A session's guidance read, as the wire carries it. One record
    /// without a wire form refuses the whole read: the answer never holds
    /// fewer records than the read.
    pub fn from_read(
        session_id: &meerkat_core::types::SessionId,
        read: &meerkat_core::service::SessionGuidanceRead,
    ) -> Result<Self, GuidanceStatusNotOnWire> {
        Ok(Self {
            session_id: session_id.to_string(),
            guidance: read
                .guidance
                .iter()
                .map(WireSessionGuidance::try_from)
                .collect::<Result<_, _>>()?,
        })
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(status: SessionGuidanceStatus) -> serde_json::Value {
        // The stored record is the core type's own serialization.
        let stored: SessionGuidance = serde_json::from_value({
            let mut value = serde_json::to_value(status).unwrap();
            let object = value.as_object_mut().unwrap();
            object.insert("guidance".into(), json!("work-orders"));
            object.insert("version".into(), json!(1));
            object.insert("content_sha256".into(), json!("sha256:abc"));
            value
        })
        .unwrap();
        // Every status this build names has a wire form.
        serde_json::to_value(WireSessionGuidance::try_from(&stored).unwrap()).unwrap()
    }

    fn wire(extra: serde_json::Value) -> serde_json::Value {
        let mut value = json!({
            "guidance": "work-orders",
            "version": 1,
            "content_sha256": "sha256:abc",
        });
        for (key, field) in extra.as_object().unwrap() {
            value
                .as_object_mut()
                .unwrap()
                .insert(key.clone(), field.clone());
        }
        value
    }

    /// Every status of the core state that this build names has one wire
    /// form: a status, and a road for `given` or a reason for `deferred` and
    /// `unavailable`.
    #[test]
    fn every_guidance_status_has_one_flat_wire_form() {
        let cases = [
            (
                SessionGuidanceStatus::Given {
                    road: GuidanceRoad::Birth,
                },
                json!({ "status": "given", "road": "birth" }),
            ),
            (
                SessionGuidanceStatus::Given {
                    road: GuidanceRoad::RunStart,
                },
                json!({ "status": "given", "road": "run_start" }),
            ),
            (
                SessionGuidanceStatus::Deferred {
                    reason: GuidanceDeferReason::AwaitingRunStart,
                },
                json!({ "status": "deferred", "reason": "awaiting_run_start" }),
            ),
            (
                SessionGuidanceStatus::Deferred {
                    reason: GuidanceDeferReason::Folded,
                },
                json!({ "status": "deferred", "reason": "folded" }),
            ),
            (
                SessionGuidanceStatus::Deferred {
                    reason: GuidanceDeferReason::AwaitingFirstRun,
                },
                json!({ "status": "deferred", "reason": "awaiting_first_run" }),
            ),
            (
                SessionGuidanceStatus::Unavailable {
                    reason: GuidanceUnavailableReason::GovernedHost,
                },
                json!({ "status": "unavailable", "reason": "governed_host" }),
            ),
            (
                SessionGuidanceStatus::Unavailable {
                    reason: GuidanceUnavailableReason::SkillsUnavailable,
                },
                json!({ "status": "unavailable", "reason": "skills_unavailable" }),
            ),
            (
                SessionGuidanceStatus::Unavailable {
                    reason: GuidanceUnavailableReason::Unresolved,
                },
                json!({ "status": "unavailable", "reason": "unresolved" }),
            ),
            (
                SessionGuidanceStatus::NotApplicable,
                json!({ "status": "not_applicable" }),
            ),
        ];
        for (status, expected) in cases {
            assert_eq!(record(status), wire(expected), "{status:?}");
        }
    }

    #[test]
    fn a_stored_run_start_rendering_is_not_part_of_the_wire_status() {
        use meerkat_core::InstructionContentDigest;

        let public = json!({
            "guidance": "work-orders",
            "version": 1,
            "content_sha256": InstructionContentDigest::for_body("source text"),
            "status": "given",
            "road": "run_start",
        });
        let mut durable = public.clone();
        durable["rendered_sha256"] =
            json!(InstructionContentDigest::for_body("wrapped source text"));
        let stored: SessionGuidance = serde_json::from_value(durable.clone()).unwrap();
        assert_eq!(serde_json::to_value(&stored).unwrap(), durable);
        let status = WireSessionGuidance::try_from(&stored).unwrap();
        assert_eq!(serde_json::to_value(status).unwrap(), public);
    }

    #[test]
    fn the_params_refuse_an_unknown_field() {
        assert!(
            serde_json::from_value::<SessionGuidanceStatusParams>(
                json!({ "session_id": "s", "guidance": "work-orders" })
            )
            .is_err()
        );
        let params: SessionGuidanceStatusParams =
            serde_json::from_value(json!({ "session_id": "s" })).unwrap();
        assert_eq!(params.session_id, "s");
        assert_eq!(params, SessionGuidanceStatusParams::new("s"));
    }

    /// A read whose records this build names answers every record, in the
    /// read's order, under the session's id.
    #[test]
    fn a_read_of_named_statuses_answers_every_record() {
        let records = json!([
            {
                "guidance": "first",
                "version": 2,
                "content_sha256": "sha256:first",
                "status": "given",
                "road": "run_start",
            },
            {
                "guidance": "second",
                "version": 1,
                "content_sha256": "sha256:second",
                "status": "not_applicable",
            },
        ]);
        let stored: Vec<SessionGuidance> = serde_json::from_value(records.clone()).unwrap();
        let session_id = meerkat_core::types::SessionId::new();
        let result = SessionGuidanceStatusResult::from_read(
            &session_id,
            &meerkat_core::service::SessionGuidanceRead::new(stored),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            json!({ "session_id": session_id.to_string(), "guidance": records })
        );
    }

    /// The refusal of a record this mirror does not name says which
    /// guidance it is and nothing of the status it could not name.
    #[test]
    fn the_refusal_of_an_unnamed_status_names_its_guidance() {
        let refusal = GuidanceStatusNotOnWire::of("work-orders");
        assert_eq!(refusal.guidance, "work-orders");
        assert_eq!(
            refusal.to_string(),
            "the session's record of the guidance `work-orders` holds a status that has no wire form"
        );
    }
}
