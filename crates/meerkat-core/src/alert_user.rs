//! The `alert_user` tool: an agent tells a person something they must see.
//!
//! The agent names the alert's words and how long the alert waits to be
//! acknowledged. It names no reader: who may see and acknowledge an alert is
//! the host's own decision about its people, never a name an agent supplies.
//! The tool holds nothing itself: the host's [`AlertUserHost`] holds the
//! pending alert, keyed by the call's run and id so a replayed call answers
//! the alert it raised, and the call returns at once with the pending alert
//! ([`AlertUserOutcome::Raised`]). The alert's end reaches the session
//! later, once, as an input labelled [`ALERT_USER_RESULT_INPUT`], carrying
//! the same typed [`AlertUserResult`]: that a person acknowledged it and
//! when, or that it ended unacknowledged. It never says who.
//!
//! A host with no surface that shows alerts to a person answers
//! [`AlertUserOutcome::NoHumanSurface`] at once, as a success: nothing is
//! held and no end arrives ([`NoAlertUserSurface`]).
//!
//! The tool stands beside [`ask_user`](crate::ask_user): `ask_user` is for a
//! choice the agent needs from a person to go on, `alert_user` for a fact a
//! person must see whether or not the agent goes on. An alert asks nothing
//! and carries no answer.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::agent::{AgentToolDispatcher, ToolDispatchContext};
use crate::ask_user::{
    ASK_USER_TIMEOUT_DEFAULT_SECONDS, ASK_USER_TIMEOUT_MAX_SECONDS, ASK_USER_TIMEOUT_MIN_SECONDS,
};
use crate::error::ToolError;
use crate::ops::ToolDispatchOutcome;
use crate::tool_grant::format_unix_ms;
use crate::types::{ToolCallView, ToolDef, ToolProvenance, ToolResult, ToolSourceKind};
use crate::{RunId, ToolCatalogCapabilities};

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests;

/// The name of the tool an agent alerts a person with.
pub const ALERT_USER_TOOL: &str = "alert_user";

/// The label of the input that carries an alert's [`AlertUserResult`] to
/// the raising session once the alert ended.
pub const ALERT_USER_RESULT_INPUT: &str = "alert_user_result";

/// Largest text of an alert, in bytes.
pub const ALERT_USER_TEXT_MAX_BYTES: usize = 1024;
/// Shortest time an alert waits to be acknowledged, in seconds: the time an
/// `ask_user` request waits at least.
pub const ALERT_USER_TIMEOUT_MIN_SECONDS: u64 = ASK_USER_TIMEOUT_MIN_SECONDS;
/// Longest time an alert waits to be acknowledged, in seconds (7 days): the
/// time an `ask_user` request waits at most.
pub const ALERT_USER_TIMEOUT_MAX_SECONDS: u64 = ASK_USER_TIMEOUT_MAX_SECONDS;
/// The time an alert waits to be acknowledged when the call names none, in
/// seconds (1 hour): an `ask_user` request's default.
pub const ALERT_USER_TIMEOUT_DEFAULT_SECONDS: u64 = ASK_USER_TIMEOUT_DEFAULT_SECONDS;

/// The source id the tool's provenance names.
const ALERT_USER_SOURCE_ID: &str = "alert_user";

/// An alert's text or timeout breaks one of the tool's rules. Each variant
/// is one rule, and names what broke it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AlertUserInvalid {
    /// The text is empty, or holds white space only.
    #[error("the alert's `text` is empty: say what the person must see")]
    EmptyText,
    /// The text is longer than its bound.
    #[error(
        "the alert's `text` is {bytes} bytes, which must be at most {max}",
        max = ALERT_USER_TEXT_MAX_BYTES
    )]
    TextTooLong { bytes: usize },
    /// The timeout is outside its range.
    #[error(
        "`timeout_seconds` is {seconds}, which must be at least {min} and at most {max}",
        min = ALERT_USER_TIMEOUT_MIN_SECONDS,
        max = ALERT_USER_TIMEOUT_MAX_SECONDS
    )]
    TimeoutOutOfRange { seconds: u64 },
}

/// An alert's words, as they are: not empty, and within their bound.
///
/// # Errors
/// [`AlertUserInvalid::EmptyText`] for a text that is empty or white space
/// only, [`AlertUserInvalid::TextTooLong`] beyond
/// [`ALERT_USER_TEXT_MAX_BYTES`].
pub fn alert_user_text(text: &str) -> Result<&str, AlertUserInvalid> {
    if text.trim().is_empty() {
        return Err(AlertUserInvalid::EmptyText);
    }
    if text.len() > ALERT_USER_TEXT_MAX_BYTES {
        return Err(AlertUserInvalid::TextTooLong { bytes: text.len() });
    }
    Ok(text)
}

/// The time an alert waits to be acknowledged: `timeout_seconds`, or the
/// default when the call names none.
///
/// # Errors
/// [`AlertUserInvalid::TimeoutOutOfRange`] outside 60 to 604800 seconds.
pub fn alert_user_timeout(timeout_seconds: Option<u64>) -> Result<Duration, AlertUserInvalid> {
    let seconds = timeout_seconds.unwrap_or(ALERT_USER_TIMEOUT_DEFAULT_SECONDS);
    if !(ALERT_USER_TIMEOUT_MIN_SECONDS..=ALERT_USER_TIMEOUT_MAX_SECONDS).contains(&seconds) {
        return Err(AlertUserInvalid::TimeoutOutOfRange { seconds });
    }
    Ok(Duration::from_secs(seconds))
}

/// Where an alert stands, as its result says. More outcomes may be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AlertUserOutcome {
    /// The alert is held for a person: its end arrives later.
    Raised,
    /// A person acknowledged the alert.
    Acknowledged,
    /// Nobody acknowledged the alert before its deadline.
    TimedOut,
    /// The alert was withdrawn before a person acknowledged it.
    Withdrawn,
    /// The host has no surface that shows alerts to a person: nothing was
    /// raised.
    NoHumanSurface,
}

impl AlertUserOutcome {
    /// The outcome's stable token (`raised`, `acknowledged`, ...).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Raised => "raised",
            Self::Acknowledged => "acknowledged",
            Self::TimedOut => "timed_out",
            Self::Withdrawn => "withdrawn",
            Self::NoHumanSurface => "no_human_surface",
        }
    }

    /// What the outcome means and what happens next, for the agent.
    fn note(self) -> &'static str {
        match self {
            Self::Raised => {
                "The alert is held for a person. This call does not wait for them: you are told \
                 once how the alert ended, as an `alert_user_result` input with this `alert_id`, \
                 by `acknowledge_by` at the latest. Do not raise it again meanwhile."
            }
            Self::Acknowledged => {
                "A person acknowledged the alert at `acknowledged_at`: they saw it. An \
                 acknowledgement is not an answer, an approval or an instruction."
            }
            Self::TimedOut => {
                "Nobody acknowledged the alert before its deadline. Nothing more will arrive for \
                 it; raise it again if a person must still see it."
            }
            Self::Withdrawn => {
                "The alert was withdrawn before a person acknowledged it. Nothing more will \
                 arrive for it."
            }
            Self::NoHumanSurface => {
                "No person can be alerted here: this host has no surface that shows alerts to a \
                 person. Nothing was raised and nothing will arrive, so go on without a person \
                 having seen it."
            }
        }
    }
}

/// What an agent reads of one alert: as the tool call's result while the
/// alert is pending or cannot be raised, and as the
/// [`ALERT_USER_RESULT_INPUT`] input once it ended.
///
/// Its members are private so that every value has one of the forms the
/// constructors make: every alert that was raised carries its id and its
/// deadline, pending or ended; an acknowledged one carries the time of the
/// acknowledgement beside them; and a call that raised nothing carries none
/// of the three. It decodes only into one of those forms.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "UncheckedResult")]
#[non_exhaustive]
pub struct AlertUserResult {
    /// Where the alert stands.
    outcome: AlertUserOutcome,
    /// The alert's id: the same in the call's result and in the input that
    /// carries its end. None when nothing was raised.
    #[serde(skip_serializing_if = "Option::is_none")]
    alert_id: Option<String>,
    /// The alert's deadline, in RFC 3339 UTC: when it ends unacknowledged
    /// while it is pending, and when it would have ended once it has.
    #[serde(skip_serializing_if = "Option::is_none")]
    acknowledge_by: Option<String>,
    /// When a person acknowledged the alert, in RFC 3339 UTC.
    #[serde(skip_serializing_if = "Option::is_none")]
    acknowledged_at: Option<String>,
    /// What the outcome means and what happens next.
    note: String,
}

/// A result as it is written, before its form is checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UncheckedResult {
    outcome: AlertUserOutcome,
    #[serde(default)]
    alert_id: Option<String>,
    #[serde(default)]
    acknowledge_by: Option<String>,
    #[serde(default)]
    acknowledged_at: Option<String>,
    note: String,
}

impl TryFrom<UncheckedResult> for AlertUserResult {
    type Error = String;

    fn try_from(unchecked: UncheckedResult) -> Result<Self, Self::Error> {
        let UncheckedResult {
            outcome,
            alert_id,
            acknowledge_by,
            acknowledged_at,
            note,
        } = unchecked;
        let has = (
            alert_id.is_some(),
            acknowledge_by.is_some(),
            acknowledged_at.is_some(),
        );
        let wants = match outcome {
            AlertUserOutcome::Raised | AlertUserOutcome::TimedOut | AlertUserOutcome::Withdrawn => {
                (true, true, false)
            }
            AlertUserOutcome::Acknowledged => (true, true, true),
            AlertUserOutcome::NoHumanSurface => (false, false, false),
        };
        if has != wants {
            return Err(format!(
                "an alert result with the outcome `{}` carries exactly: alert_id {}, \
                 acknowledge_by {}, acknowledged_at {}",
                outcome.as_str(),
                wants.0,
                wants.1,
                wants.2
            ));
        }
        Ok(Self {
            outcome,
            alert_id,
            acknowledge_by,
            acknowledged_at,
            note,
        })
    }
}

impl AlertUserResult {
    /// The result of a call whose alert `alert_id` is pending until
    /// `acknowledge_by_ms` (UNIX milliseconds).
    #[must_use]
    pub fn raised(alert_id: impl Into<String>, acknowledge_by_ms: u64) -> Self {
        Self {
            outcome: AlertUserOutcome::Raised,
            alert_id: Some(alert_id.into()),
            acknowledge_by: Some(format_unix_ms(acknowledge_by_ms)),
            acknowledged_at: None,
            note: AlertUserOutcome::Raised.note().to_owned(),
        }
    }

    /// The result of a call on a host that cannot alert a person.
    #[must_use]
    pub fn no_human_surface() -> Self {
        Self {
            outcome: AlertUserOutcome::NoHumanSurface,
            alert_id: None,
            acknowledge_by: None,
            acknowledged_at: None,
            note: AlertUserOutcome::NoHumanSurface.note().to_owned(),
        }
    }

    /// The end of the alert `alert_id`, whose deadline was
    /// `acknowledge_by_ms`, that a person acknowledged at
    /// `acknowledged_at_ms` (both UNIX milliseconds).
    #[must_use]
    pub fn acknowledged(
        alert_id: impl Into<String>,
        acknowledge_by_ms: u64,
        acknowledged_at_ms: u64,
    ) -> Self {
        Self {
            outcome: AlertUserOutcome::Acknowledged,
            alert_id: Some(alert_id.into()),
            acknowledge_by: Some(format_unix_ms(acknowledge_by_ms)),
            acknowledged_at: Some(format_unix_ms(acknowledged_at_ms)),
            note: AlertUserOutcome::Acknowledged.note().to_owned(),
        }
    }

    /// The end of the alert `alert_id` that nobody acknowledged before its
    /// deadline `acknowledge_by_ms` (UNIX milliseconds).
    #[must_use]
    pub fn timed_out(alert_id: impl Into<String>, acknowledge_by_ms: u64) -> Self {
        Self::unacknowledged(
            AlertUserOutcome::TimedOut,
            alert_id.into(),
            acknowledge_by_ms,
        )
    }

    /// The end of the alert `alert_id`, whose deadline was
    /// `acknowledge_by_ms` (UNIX milliseconds), that was withdrawn before a
    /// person acknowledged it.
    #[must_use]
    pub fn withdrawn(alert_id: impl Into<String>, acknowledge_by_ms: u64) -> Self {
        Self::unacknowledged(
            AlertUserOutcome::Withdrawn,
            alert_id.into(),
            acknowledge_by_ms,
        )
    }

    fn unacknowledged(outcome: AlertUserOutcome, alert_id: String, acknowledge_by_ms: u64) -> Self {
        Self {
            outcome,
            alert_id: Some(alert_id),
            acknowledge_by: Some(format_unix_ms(acknowledge_by_ms)),
            acknowledged_at: None,
            note: outcome.note().to_owned(),
        }
    }

    /// The same result with `note` in place of the stock note: the host's
    /// own words for what the outcome means on this host, where the stock
    /// words would not be true (a pending alert on a host whose human
    /// surface admits nobody as it is configured, for one). The outcome,
    /// the id and the times are unchanged. A note is words for the agent
    /// about the alert: it names no person.
    #[must_use]
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    /// Where the alert stands.
    #[must_use]
    pub fn outcome(&self) -> AlertUserOutcome {
        self.outcome
    }

    /// The alert's id. None when nothing was raised.
    #[must_use]
    pub fn alert_id(&self) -> Option<&str> {
        self.alert_id.as_deref()
    }

    /// The alert's deadline, in RFC 3339 UTC. None when nothing was raised.
    #[must_use]
    pub fn acknowledge_by(&self) -> Option<&str> {
        self.acknowledge_by.as_deref()
    }

    /// When a person acknowledged the alert, in RFC 3339 UTC.
    #[must_use]
    pub fn acknowledged_at(&self) -> Option<&str> {
        self.acknowledged_at.as_deref()
    }

    /// What the outcome means and what happens next.
    #[must_use]
    pub fn note(&self) -> &str {
        &self.note
    }
}

/// One alert an agent raises through [`ALERT_USER_TOOL`]: its words, how
/// long it waits to be acknowledged, and the run and tool call that raise
/// it (a replay of the call answers the same alert).
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct AlertUserRequest<'a> {
    /// The alert's words, within the tool's bound.
    pub text: &'a str,
    /// How long the alert waits to be acknowledged.
    pub timeout: Duration,
    /// The run the call belongs to.
    pub run_id: &'a RunId,
    /// The provider's call id.
    pub call_id: &'a str,
}

/// A host did not take an alert.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AlertUserRefusal {
    /// The alert is not one the host holds (the same call raised another
    /// alert before, for one): the call's arguments are at fault.
    #[error("{0}")]
    Invalid(String),
    /// The host could not hold the alert now.
    #[error("{0}")]
    Failed(String),
}

/// Where a host takes the alerts its agents raise.
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait AlertUserHost: Send + Sync {
    /// Hold `request` for a person and answer at once: the pending alert
    /// ([`AlertUserResult::raised`]; a replayed call answers the alert it
    /// raised, as it stands), or [`AlertUserResult::no_human_surface`] when
    /// no person can be alerted, which holds nothing. Never wait for the
    /// person.
    async fn raise(
        &self,
        request: AlertUserRequest<'_>,
    ) -> Result<AlertUserResult, AlertUserRefusal>;
}

/// A host with no surface that shows alerts to a person: every alert is
/// answered [`AlertUserOutcome::NoHumanSurface`] at once, and nothing is
/// held.
#[derive(Debug, Clone, Copy, Default)]
#[non_exhaustive]
pub struct NoAlertUserSurface;

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl AlertUserHost for NoAlertUserSurface {
    async fn raise(
        &self,
        _request: AlertUserRequest<'_>,
    ) -> Result<AlertUserResult, AlertUserRefusal> {
        Ok(AlertUserResult::no_human_surface())
    }
}

/// What the agent names: the alert's words and how long it waits.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AlertUserArgs {
    text: String,
    #[serde(default)]
    timeout_seconds: Option<u64>,
}

/// The `alert_user` tool over a host; see the module documentation.
#[non_exhaustive]
pub struct AlertUserDispatcher {
    host: Arc<dyn AlertUserHost>,
    tools: Arc<[Arc<ToolDef>]>,
}

impl AlertUserDispatcher {
    /// The `alert_user` tool whose alerts `host` takes.
    #[must_use]
    pub fn new(host: Arc<dyn AlertUserHost>) -> Self {
        Self {
            host,
            tools: Arc::from([Arc::new(alert_user_tool_def())]),
        }
    }

    async fn raise(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        if call.name != ALERT_USER_TOOL {
            return Err(ToolError::not_found(call.name));
        }
        let invalid = |reason: String| ToolError::invalid_arguments(call.name, reason);
        let args: AlertUserArgs = call
            .parse_args()
            .map_err(|error| invalid(error.to_string()))?;
        let text = alert_user_text(&args.text).map_err(|error| invalid(error.to_string()))?;
        let timeout =
            alert_user_timeout(args.timeout_seconds).map_err(|error| invalid(error.to_string()))?;
        let Some(run_id) = context.run_id() else {
            return Err(ToolError::execution_failed(
                "a person is alerted from a run of the session",
            ));
        };
        let result = self
            .host
            .raise(AlertUserRequest {
                text,
                timeout,
                run_id,
                call_id: call.id,
            })
            .await
            .map_err(|refusal| match refusal {
                AlertUserRefusal::Invalid(reason) => invalid(reason),
                other => ToolError::execution_failed(other.to_string()),
            })?;
        let answer = serde_json::to_string(&result)
            .map_err(|error| ToolError::execution_failed(error.to_string()))?;
        Ok(ToolDispatchOutcome::from(ToolResult::new(
            call.id.to_owned(),
            answer,
            false,
        )))
    }
}

/// The tool's definition: what it does, when to use it, what comes back and
/// its limits.
fn alert_user_tool_def() -> ToolDef {
    let description = format!(
        "Alert a person through the host's human surface: tell them one thing they must see. \
         Use it for a fact a person has to know about whether or not you go on (something \
         failed, something is at risk, something needs their attention). It asks nothing: to \
         get a person's choice use `ask_user`. You do not choose who sees the alert; the host \
         shows it to the people who may see your work. Say the whole alert in `text`, in words \
         a person can act on without your context. The call returns at once and does not wait \
         for the person: its result says `raised`, with the `alert_id` and the time the alert \
         ends unacknowledged (`acknowledge_by`), and you are told once how it ended, as an \
         `{ALERT_USER_RESULT_INPUT}` input with the same `alert_id`. Outcomes: `raised` (the \
         alert is held for a person); `acknowledged` (a person saw it, at `acknowledged_at`; \
         you are not told who, and it is not an answer or an approval); `timed_out` (nobody \
         acknowledged it within `timeout_seconds`); `withdrawn` (the alert was withdrawn before \
         an acknowledgement); `no_human_surface` (this host cannot show alerts to a person: \
         nothing was raised and nothing will arrive). Limits: `text` is at most \
         {ALERT_USER_TEXT_MAX_BYTES} bytes and not empty; `timeout_seconds` is \
         {ALERT_USER_TIMEOUT_MIN_SECONDS} to {ALERT_USER_TIMEOUT_MAX_SECONDS} (default \
         {ALERT_USER_TIMEOUT_DEFAULT_SECONDS}). Raise one alert for one fact; do not repeat an \
         alert that is still pending."
    );
    ToolDef::new(
        ALERT_USER_TOOL,
        description,
        serde_json::json!({
            "type": "object",
            "properties": {
                "text": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": ALERT_USER_TEXT_MAX_BYTES,
                    "description": "What the person must see, in words they can act on \
                                    without your context."
                },
                "timeout_seconds": {
                    "type": "integer",
                    "minimum": ALERT_USER_TIMEOUT_MIN_SECONDS,
                    "maximum": ALERT_USER_TIMEOUT_MAX_SECONDS,
                    "description": "How long the alert waits to be acknowledged before it ends \
                                    `timed_out`, in seconds. Default 3600."
                }
            },
            "required": ["text"],
            "additionalProperties": false
        }),
    )
    .with_provenance(ToolProvenance {
        kind: ToolSourceKind::Builtin,
        source_id: ALERT_USER_SOURCE_ID.into(),
        artifact: None,
    })
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl AgentToolDispatcher for AlertUserDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.tools)
    }

    /// Its catalog is exactly its one tool, so a composite that holds it
    /// stays exact.
    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        self.raise(call, &ToolDispatchContext::default()).await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        self.raise(call, context).await
    }
}
