//! The provider-neutral `reasoning_effort` option: its vocabulary and its
//! resolver.
//!
//! A request names one level in the [`EffortLevel`] vocabulary; whether a
//! provider request can carry it depends on the model and on the route that
//! serves the request: the backend (a provider-matrix backend kind) and the
//! provider API the request is sent on. This module names the route, what a
//! client observes about it, the typed refusal of a level, and the reports
//! of the level a request was sent with. Its resolver
//! ([`resolve_reasoning_effort`]) decides, for a requested level, a model
//! and a route observation, what to write on a provider request or the
//! typed refusal; [`supported_reasoning_levels`] is its facts step alone.

mod resolve;

#[cfg(test)]
#[allow(clippy::expect_used)]
mod refusal_projection_tests;

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Provider;
use crate::model_profile::capabilities::EffortLevel;
use crate::provider_matrix::{
    AnthropicBackendKind, GoogleBackendKind, OpenAiBackendKind, SelfHostedBackendKind,
};

pub(crate) use resolve::explicit_provider_effort;
pub use resolve::{
    ReasoningLevelFacts, ReasoningResolveInput, ReasoningResolveMode, direct_route_observation,
    resolve_reasoning_effort, supported_reasoning_levels,
};

/// The cause a provider reports when a device sign-in lease requires a new
/// sign-in. An operator-token lease with the same admission verdict does not
/// establish this cause. The built-in Copilot backend reports it.
pub const REASONING_CAUSE_NEW_SIGN_IN_REQUIRED: &str = "new_sign_in_required";

/// The cause a provider reports when a held, typed token-exchange outage
/// leaves no usable account token.
pub const REASONING_CAUSE_TOKEN_EXCHANGE_UNAVAILABLE: &str = "token_exchange_unavailable";

/// The cause a provider reports when its token exchange was refused and the
/// answer named neither a rate limit nor an action on the account, so no
/// usable account token is left and nothing says whether a later attempt
/// passes. The built-in Copilot backend reports it.
pub const REASONING_CAUSE_TOKEN_EXCHANGE_REFUSED: &str = "token_exchange_refused";

/// Why a route's reasoning levels cannot be read now, as the client that
/// serves the session reports it ([`ReasoningEffortUnavailable::cause`],
/// [`ReasoningEffortRefusal::cause`]).
///
/// Closed: every decision that depends on the cause matches it without a
/// wildcard ([`Self::passes_by_itself`], [`Self::requires_new_sign_in`]), so
/// a cause added here does not compile until it is decided at each of them.
/// On the wire the cause is its name, an open string
/// ([`REASONING_CAUSE_NEW_SIGN_IN_REQUIRED`],
/// [`REASONING_CAUSE_TOKEN_EXCHANGE_UNAVAILABLE`],
/// [`REASONING_CAUSE_TOKEN_EXCHANGE_REFUSED`]): a name this build does
/// not know reads as [`Self::Other`], which keeps the name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum ReasoningEffortCause {
    /// A device sign-in lease requires a new sign-in. An operator-token
    /// lease with the same admission verdict does not establish this cause.
    NewSignInRequired,
    /// A held, typed token-exchange outage leaves no usable account token.
    TokenExchangeUnavailable,
    /// The token exchange was refused, and the answer named neither a rate
    /// limit nor an action on the account. Nothing says whether a later
    /// attempt passes: it may, and when it keeps being refused a person
    /// signs in again or checks the account's access.
    TokenExchangeRefused,
    /// A cause this build does not know, by its wire name. It is never a
    /// required sign-in, and the refusal that carries it keeps the answer
    /// of its reason.
    Other(UnknownReasoningEffortCause),
}

/// The wire name of a cause this build does not know. Built only by reading
/// a name ([`ReasoningEffortCause::from_name`]), which answers the known
/// variant for a known name: a value of this type never holds one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnknownReasoningEffortCause(String);

impl UnknownReasoningEffortCause {
    /// The name as it was read.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl ReasoningEffortCause {
    /// The cause a wire name states: the known variant for a known name,
    /// [`Self::Other`] with the name for any other.
    pub fn from_name(name: impl Into<String>) -> Self {
        let name = name.into();
        match name.as_str() {
            REASONING_CAUSE_NEW_SIGN_IN_REQUIRED => Self::NewSignInRequired,
            REASONING_CAUSE_TOKEN_EXCHANGE_UNAVAILABLE => Self::TokenExchangeUnavailable,
            REASONING_CAUSE_TOKEN_EXCHANGE_REFUSED => Self::TokenExchangeRefused,
            _ => Self::Other(UnknownReasoningEffortCause(name)),
        }
    }

    /// The cause's wire name.
    pub fn as_str(&self) -> &str {
        match self {
            Self::NewSignInRequired => REASONING_CAUSE_NEW_SIGN_IN_REQUIRED,
            Self::TokenExchangeUnavailable => REASONING_CAUSE_TOKEN_EXCHANGE_UNAVAILABLE,
            Self::TokenExchangeRefused => REASONING_CAUSE_TOKEN_EXCHANGE_REFUSED,
            Self::Other(name) => name.as_str(),
        }
    }

    /// Whether levels that cannot be read for this cause can become
    /// readable with no act of a person, so that an identical later request
    /// may succeed.
    pub const fn passes_by_itself(&self) -> bool {
        match self {
            // A person has to sign in.
            Self::NewSignInRequired => false,
            // The outage is held as transient.
            Self::TokenExchangeUnavailable => true,
            // Not known either way: the provider gave no reason. Only a
            // cause known to need a person makes a refusal not retryable,
            // so this one keeps the answer of its reason; the refusal's
            // words say what to do when it keeps being refused.
            Self::TokenExchangeRefused => true,
            // Decided, not defaulted: a cause this build does not know
            // changes nothing, so the refusal keeps the released answer of
            // its reason, as a refusal with no cause does.
            Self::Other(_) => true,
        }
    }

    /// Whether the caller is told to sign in again.
    pub const fn requires_new_sign_in(&self) -> bool {
        match self {
            Self::NewSignInRequired => true,
            Self::TokenExchangeUnavailable => false,
            // It may pass with no sign-in; the words name the sign-in as
            // what to do if it does not.
            Self::TokenExchangeRefused => false,
            // A cause this build does not know is never taken for it.
            Self::Other(_) => false,
        }
    }

    /// What the refusal of a level whose source cannot be read tells the
    /// caller to do, after "the account's model list is not loaded".
    const fn what_to_do(cause: Option<&Self>) -> &'static str {
        match cause {
            // An identical request cannot succeed before the sign-in, so
            // the words do not say to try again.
            Some(Self::NewSignInRequired) => ". Sign in again before making a new request.",
            // Both directions, because the provider stated neither.
            Some(Self::TokenExchangeRefused) => {
                ". The provider refused the account's token exchange and named neither a rate \
                 limit nor an action on the account: try again, and if it is refused again, \
                 sign in again or check the account's access."
            }
            None | Some(Self::TokenExchangeUnavailable | Self::Other(_)) => {
                "; try again once it is"
            }
        }
    }
}

impl From<String> for ReasoningEffortCause {
    fn from(name: String) -> Self {
        Self::from_name(name)
    }
}

impl From<ReasoningEffortCause> for String {
    fn from(cause: ReasoningEffortCause) -> Self {
        match cause {
            ReasoningEffortCause::Other(name) => name.0,
            known => known.as_str().to_owned(),
        }
    }
}

impl std::fmt::Display for ReasoningEffortCause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The provider API a request is sent on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ModelApi {
    /// The OpenAI Responses API.
    Responses,
    /// The OpenAI Chat Completions API and endpoints compatible with it.
    ChatCompletions,
    /// The Anthropic Messages API.
    Messages,
    /// The Gemini `generateContent` API.
    GenerateContent,
    /// The OpenAI realtime API.
    Realtime,
}

impl ModelApi {
    /// The serialized name of this API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::ChatCompletions => "chat_completions",
            Self::Messages => "messages",
            Self::GenerateContent => "generate_content",
            Self::Realtime => "realtime",
        }
    }
}

impl fmt::Display for ModelApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The backend that serves a request: a provider-matrix backend kind of one
/// of the four provider families.
///
/// Typed and never serialized. The reported form is [`ReasoningRoute`], which
/// carries the kind's provider-matrix string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReasoningBackend {
    OpenAi(OpenAiBackendKind),
    Anthropic(AnthropicBackendKind),
    Google(GoogleBackendKind),
    SelfHosted(SelfHostedBackendKind),
}

impl ReasoningBackend {
    /// The provider-matrix string of the backend kind (`openai_api`,
    /// `copilot`, `bedrock`, ...): the kind's own `as_str()`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi(kind) => kind.as_str(),
            Self::Anthropic(kind) => kind.as_str(),
            Self::Google(kind) => kind.as_str(),
            Self::SelfHosted(kind) => kind.as_str(),
        }
    }

    /// Whether this is the Copilot backend kind of its family.
    pub fn is_copilot(self) -> bool {
        match self {
            Self::OpenAi(kind) => kind == OpenAiBackendKind::Copilot,
            Self::Anthropic(kind) => kind == AnthropicBackendKind::Copilot,
            Self::Google(kind) => kind == GoogleBackendKind::Copilot,
            Self::SelfHosted(_) => false,
        }
    }

    /// Whether `backend` is the provider-matrix string of a backend kind of
    /// one of the four families: a string [`ReasoningBackend::as_str`] can
    /// return.
    fn names_a_backend_kind(backend: &str) -> bool {
        OpenAiBackendKind::ALL
            .iter()
            .any(|kind| kind.as_str() == backend)
            || AnthropicBackendKind::ALL
                .iter()
                .any(|kind| kind.as_str() == backend)
            || GoogleBackendKind::ALL
                .iter()
                .any(|kind| kind.as_str() == backend)
            || SelfHostedBackendKind::ALL
                .iter()
                .any(|kind| kind.as_str() == backend)
    }

    /// The source that states the effort levels this backend's routes
    /// accept: the kind's own `reasoning_levels_source()`, the facts policy
    /// of the provider matrix, decided per kind.
    pub fn levels_source(self) -> ReasoningFactsSource {
        match self {
            Self::OpenAi(kind) => kind.reasoning_levels_source(),
            Self::Anthropic(kind) => kind.reasoning_levels_source(),
            Self::Google(kind) => kind.reasoning_levels_source(),
            Self::SelfHosted(kind) => kind.reasoning_levels_source(),
        }
    }
}

/// The route a request is served on, in its reported form:
/// `{"backend": "<provider-matrix string>", "api": "<snake_case API>"}`.
///
/// Built by [`ReasoningRoute::new`] from a typed backend, or read from that
/// form, which refuses a backend that is not a provider-matrix backend
/// string. Either way `backend` is always one. Displays as `backend/api`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReasoningRoute {
    /// The provider-matrix backend string (`openai_api`, `copilot`,
    /// `bedrock`, ...).
    pub backend: String,
    /// The provider API of the route.
    pub api: ModelApi,
}

impl ReasoningRoute {
    /// The reported form of a typed backend and an API.
    pub fn new(backend: ReasoningBackend, api: ModelApi) -> Self {
        Self {
            backend: backend.as_str().to_owned(),
            api,
        }
    }
}

impl fmt::Display for ReasoningRoute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.backend, self.api)
    }
}

/// Reads the reported form and holds it to what [`ReasoningRoute::new`]
/// guarantees: a backend that names no provider-matrix backend kind is an
/// error, never a route.
impl<'de> Deserialize<'de> for ReasoningRoute {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        /// The two fields as written, before the backend is checked.
        #[derive(Deserialize)]
        #[serde(rename = "ReasoningRoute")]
        struct Reported {
            backend: String,
            api: ModelApi,
        }

        let Reported { backend, api } = Reported::deserialize(deserializer)?;
        if !ReasoningBackend::names_a_backend_kind(&backend) {
            return Err(serde::de::Error::invalid_value(
                serde::de::Unexpected::Str(&backend),
                &"a provider-matrix backend string",
            ));
        }
        Ok(Self { backend, api })
    }
}

/// What the account behind a route states about the effort levels of the
/// selected model.
///
/// Typed and never serialized: it is what a client observes, not a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountLevelStatement {
    /// The route has no account list.
    NotApplicable,
    /// The route has an account list and it is not loaded.
    ListUnavailable,
    /// The account's list is loaded and the model's entry states no levels.
    /// Also what an entry gets whose statement holds only words this binary
    /// does not know as levels: such a statement cannot be read.
    NotStated,
    /// The levels the model's entry states.
    Stated(Vec<EffortLevel>),
}

/// What a client observes, without I/O, about the route it serves requests
/// on: the backend, the API, the account's statement about the selected
/// model's effort levels, and the levels the operator declared for the model.
///
/// Typed and never serialized. [`ReasoningRouteObservation::route`] gives the
/// reported form of the route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReasoningRouteObservation {
    /// The backend that serves the client's requests.
    pub backend: ReasoningBackend,
    /// The provider API the client sends its requests on.
    pub api: ModelApi,
    /// What the account's model list states for the selected model.
    pub account: AccountLevelStatement,
    /// The effort levels the operator declared for the selected model, when
    /// the operator's configuration declares any.
    pub operator_levels: Option<Vec<EffortLevel>>,
}

impl ReasoningRouteObservation {
    /// The reported form of the observed route.
    pub fn route(&self) -> ReasoningRoute {
        ReasoningRoute::new(self.backend, self.api)
    }
}

/// Why a requested `reasoning_effort` level is refused.
///
/// A closed set: every reader matches it exhaustively, so adding a variant
/// is a breaking change. The variants serialize as the snake_case strings
/// below and keep this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffortRefusalReason {
    /// A source states the levels the route accepts for the model and the
    /// requested level is not among them (an empty set: the route or the
    /// model takes no effort).
    UnsupportedLevel,
    /// No source states the levels the route accepts for the model.
    SupportedLevelsUnknown,
    /// The source of the levels exists and cannot be read now (an account's
    /// model list that is not loaded). The one reason an identical later
    /// request can succeed without a configuration change.
    SupportedLevelsUnavailable,
    /// The request also sets a provider-specific effort that differs from
    /// the level.
    ConflictingProviderEffort,
    /// The request also sets a thinking budget: a budget and a level are two
    /// controls.
    ConflictingThinkingBudget,
    /// The request also sets a thinking type the model does not accept
    /// together with the level on the route.
    ConflictingThinkingType,
    /// The request also carries a raw provider reasoning body, which may
    /// carry an effort of its own.
    ConflictingReasoningBody,
    /// The request also turns reasoning off.
    ConflictingReasoningMode,
}

impl ReasoningEffortRefusalReason {
    /// Whether the reason alone is transient in meaning: an identical later
    /// request can succeed with no configuration change. True only for
    /// [`Self::SupportedLevelsUnavailable`] (the account's model list is not
    /// loaded). [`Self::SupportedLevelsUnknown`] is not transient: it holds
    /// until a configuration changes, like every other reason.
    ///
    /// A known cause can narrow an individual refusal's retryability; use
    /// [`ReasoningEffortRefusal::is_retryable`] for that decision. Meerkat
    /// itself never retries a refused level; the caller decides when to ask again.
    pub const fn is_transient(self) -> bool {
        matches!(self, Self::SupportedLevelsUnavailable)
    }
}

/// The source of the effort levels a route accepts for a model. Each
/// backend kind names its own (`reasoning_levels_source()` on the
/// provider-matrix kinds, [`ReasoningBackend::levels_source`]); a refusal
/// and a resolution report it as `facts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReasoningFactsSource {
    /// The model's catalog row: the backend forwards the provider's own API
    /// to the provider's own validation.
    Catalog,
    /// The account's model list entry for the model: the backend answers
    /// for itself, and the catalog row is never a source of its levels.
    Account,
    /// The levels the operator declared in the model's configuration.
    Operator,
}

/// Held diagnostics for an unavailable reasoning-level source.
///
/// Returned by [`crate::AgentLlmClient::on_reasoning_effort_unavailable`].
/// Empty by default; missing facts are never inferred from a missing list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReasoningEffortUnavailable {
    /// An optional cause observed from typed account state, with the same
    /// meaning as [`ReasoningEffortRefusal::cause`].
    pub cause: Option<ReasoningEffortCause>,
    /// An optional absolute eligibility time already held by the account.
    /// It is not a recovery promise or a newly calculated retry interval.
    pub not_before: Option<chrono::DateTime<chrono::Utc>>,
}

/// A refused `reasoning_effort` level: what was requested, for which model
/// and route, and why. Raised before any inference request is sent. (Before a
/// run is refused for a level source that cannot be read, the session's
/// client may bring that source up to date, which can ask the account's own
/// endpoints: [`crate::AgentLlmClient::refresh_reasoning_effort_source`].)
///
/// `route`, `supported` and `facts` are always serialized, as `null` when
/// absent (`facts` is absent exactly when `supported` is). The two
/// `conflicting_*` fields and the optional `cause` and `not_before` diagnostics
/// are serialized only when present. The `Display` text is for people and is
/// not a contract; read the fields.
///
/// Non-exhaustive: a later release can add a field, so code outside this
/// crate reads the fields and does not build the value with a struct
/// literal (a value is read from its wire form).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReasoningEffortRefusal {
    /// The level the request named.
    pub requested: EffortLevel,
    /// The provider family of the model.
    pub provider: Provider,
    /// The model the request would use.
    pub model: String,
    /// The route the request would be served on. `None` when the client
    /// that serves the request reports no route: a route nobody observed
    /// is never guessed.
    #[cfg_attr(
        feature = "schema",
        schemars(required, schema_with = "nullable_route_schema")
    )]
    pub route: Option<ReasoningRoute>,
    /// Why the level is refused.
    pub reason: ReasoningEffortRefusalReason,
    /// The levels the route accepts for the model: `None` when unknown or
    /// unavailable, empty when the route or the model takes no effort.
    #[cfg_attr(
        feature = "schema",
        schemars(required, schema_with = "nullable_levels_schema")
    )]
    pub supported: Option<Vec<EffortLevel>>,
    /// The source of `supported`.
    #[cfg_attr(
        feature = "schema",
        schemars(required, schema_with = "nullable_facts_schema")
    )]
    pub facts: Option<ReasoningFactsSource>,
    /// For a conflict: the path of the conflicting setting, for example
    /// `provider_params.provider_tag.effort`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflicting_param: Option<String>,
    /// For a conflict whose conflicting setting is itself a level: that
    /// level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflicting_level: Option<EffortLevel>,
    /// An optional typed account-state cause for unavailable levels.
    /// `token_exchange_unavailable` describes a held transient exchange outage;
    /// `token_exchange_refused` a token exchange that was refused while naming
    /// neither a rate limit nor an action on the account, so nothing says
    /// whether a retry passes;
    /// `new_sign_in_required` means a device sign-in lease requires a new sign-in,
    /// without claiming that a token was refused. Absent cause means cause unknown;
    /// unknown strings are retained. The built-in Copilot backend reports all
    /// three for a device sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Option<String>"))]
    pub cause: Option<ReasoningEffortCause>,
    /// Absolute RFC3339 eligibility time from a stored account deadline,
    /// written in UTC. This is neither a countdown nor a promise that
    /// retrying then will recover the model list. Presence is tolerant:
    /// absent when no time was reported, and absence does not say that no
    /// deadline applies. The form is closed: a value that is not an RFC3339
    /// timestamp is outside the documented shape, and neither this type nor
    /// an SDK parser reads a refusal that carries one.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_rfc3339_timestamp"
    )]
    #[cfg_attr(
        feature = "schema",
        schemars(schema_with = "nullable_timestamp_schema")
    )]
    pub not_before: Option<chrono::DateTime<chrono::Utc>>,
}

/// Read a refusal's `not_before`: absent or `null` is no time, and a present
/// value is an RFC 3339 date-time and nothing else.
fn deserialize_rfc3339_timestamp<'de, D>(
    deserializer: D,
) -> Result<Option<chrono::DateTime<chrono::Utc>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let Some(value) = Option::<String>::deserialize(deserializer)? else {
        return Ok(None);
    };
    parse_rfc3339_timestamp(&value)
        .map(Some)
        .ok_or_else(|| serde::de::Error::custom("not_before is not an RFC 3339 date-time"))
}

/// An RFC 3339 date-time, by its form first: a four-digit year, a two-digit
/// month and day, `T` or `t`, a two-digit hour, minute and second, an
/// optional fraction, then `Z`, `z` or a signed offset of a two-digit hour
/// and minute with a colon. The time library's own reader also takes
/// spellings outside that form (a space as the separator, numbers without
/// padding, `UTC`, an offset without its colon), which the SDK parsers
/// refuse; checking the form here makes every reader take the same values.
/// The library then checks the calendar and the ranges.
fn parse_rfc3339_timestamp(value: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let [
        y1,
        y2,
        y3,
        y4,
        b'-',
        mo1,
        mo2,
        b'-',
        d1,
        d2,
        b'T' | b't',
        h1,
        h2,
        b':',
        mi1,
        mi2,
        b':',
        s1,
        s2,
        rest @ ..,
    ] = value.as_bytes()
    else {
        return None;
    };
    let all_digits = |bytes: &[&u8]| bytes.iter().all(|byte| byte.is_ascii_digit());
    if !all_digits(&[y1, y2, y3, y4, mo1, mo2, d1, d2, h1, h2, mi1, mi2, s1, s2]) {
        return None;
    }
    let zone = match rest {
        [b'.', fraction @ ..] => {
            let digits = fraction
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            if digits == 0 {
                return None;
            }
            fraction.get(digits..)?
        }
        zone => zone,
    };
    let zone_holds = match zone {
        [b'Z' | b'z'] => true,
        [b'+' | b'-', oh1, oh2, b':', om1, om2] => all_digits(&[oh1, oh2, om1, om2]),
        _ => false,
    };
    if !zone_holds {
        return None;
    }
    // The library is given the upper-case letters it writes itself.
    let canonical = value.replace('t', "T").replace('z', "Z");
    chrono::DateTime::parse_from_rfc3339(&canonical)
        .ok()
        .map(|time| time.with_timezone(&chrono::Utc))
}

impl ReasoningEffortRefusal {
    /// Whether an identical later request may succeed without a configuration
    /// change or a required new sign-in. Unknown or absent causes preserve the
    /// reason's historical class. This does not schedule an automatic retry.
    ///
    /// The cause is read by its type
    /// ([`ReasoningEffortCause::passes_by_itself`]), never by its name.
    pub fn is_retryable(&self) -> bool {
        self.reason.is_transient()
            && match &self.cause {
                // No cause was reported: cause unknown, the reason's answer.
                None => true,
                Some(cause) => cause.passes_by_itself(),
            }
    }
}

// A refusal's `route`, `supported` and `facts` are always serialized, as
// `null` when absent. Their schemas are the nullable ones of their types; a
// member marked required alone would lose the `null`.
#[cfg(feature = "schema")]
fn nullable_route_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    generator.subschema_for::<Option<ReasoningRoute>>()
}

#[cfg(feature = "schema")]
fn nullable_levels_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    generator.subschema_for::<Option<Vec<EffortLevel>>>()
}

#[cfg(feature = "schema")]
fn nullable_facts_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    generator.subschema_for::<Option<ReasoningFactsSource>>()
}

// A refusal's `not_before` is a timestamp for every reader: the schema states
// the format the typed reader requires.
#[cfg(feature = "schema")]
fn nullable_timestamp_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({ "type": ["string", "null"], "format": "date-time" })
}

/// ` on <backend>/<api>` in a refusal's text, or nothing for a refusal that
/// names no route.
struct OnRoute<'a>(Option<&'a ReasoningRoute>);

impl fmt::Display for OnRoute<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(route) => write!(f, " on {route}"),
            None => Ok(()),
        }
    }
}

impl fmt::Display for ReasoningEffortRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use ReasoningEffortRefusalReason as Reason;

        let requested = self.requested.as_wire_str();
        let provider = self.provider.as_str();
        let model = self.model.as_str();
        let on_route = OnRoute(self.route.as_ref());
        let param = self
            .conflicting_param
            .as_deref()
            .unwrap_or("another reasoning setting");
        match self.reason {
            Reason::UnsupportedLevel => {
                write!(
                    f,
                    "reasoning effort '{requested}' is not supported by {provider} model \
                     '{model}'{on_route}"
                )?;
                match self.supported.as_deref() {
                    None => Ok(()),
                    Some([]) => f.write_str("; this route accepts no reasoning effort"),
                    Some(levels) => {
                        f.write_str("; supported: ")?;
                        for (index, level) in levels.iter().enumerate() {
                            if index > 0 {
                                f.write_str(", ")?;
                            }
                            f.write_str(level.as_wire_str())?;
                        }
                        Ok(())
                    }
                }
            }
            Reason::SupportedLevelsUnknown => write!(
                f,
                "reasoning effort '{requested}' cannot be checked for {provider} model \
                 '{model}'{on_route}: no source states the levels this route accepts; \
                 provider_params can set a provider-specific effort"
            ),
            Reason::SupportedLevelsUnavailable => {
                write!(
                    f,
                    "reasoning effort '{requested}' cannot be checked for {provider} model \
                     '{model}'{on_route}: the account's model list is not loaded"
                )?;
                // The words follow the cause, decided for each one.
                f.write_str(ReasoningEffortCause::what_to_do(self.cause.as_ref()))
            }
            Reason::ConflictingProviderEffort => {
                write!(f, "reasoning effort '{requested}' conflicts with {param}")?;
                if let Some(level) = self.conflicting_level {
                    write!(f, " = '{}'", level.as_wire_str())?;
                }
                f.write_str("; set one of them")
            }
            Reason::ConflictingThinkingBudget => write!(
                f,
                "reasoning effort '{requested}' conflicts with {param}: a thinking budget and a \
                 level are two controls; remove one"
            ),
            Reason::ConflictingThinkingType => write!(
                f,
                "reasoning effort '{requested}' conflicts with {param}: {provider} model \
                 '{model}' does not accept that thinking type with this level{on_route}"
            ),
            Reason::ConflictingReasoningBody => write!(
                f,
                "reasoning effort '{requested}' conflicts with {param}: a raw reasoning body may \
                 carry its own effort; remove one"
            ),
            Reason::ConflictingReasoningMode => write!(
                f,
                "reasoning effort '{requested}' conflicts with {param} = 'off'"
            ),
        }
    }
}

/// Who decided the level a request was sent with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffortDecidedBy {
    /// The level the request named.
    Request,
    /// A reasoning preference replaced the level.
    Preference,
}

/// A resolved `reasoning_effort` level: what one provider request is sent
/// with, for which model and route.
///
/// Non-exhaustive: a later release can add a field, so code outside this
/// crate reads the fields and does not build the value with a struct
/// literal (a value is read from its wire form).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReasoningEffortResolution {
    /// The level the request named.
    pub requested: EffortLevel,
    /// The level sent.
    pub level: EffortLevel,
    /// The provider family of the model.
    pub provider: Provider,
    /// The model the request uses.
    pub model: String,
    /// The route the request is served on.
    pub route: ReasoningRoute,
    /// The wire paths the level is written to, for example
    /// `reasoning.effort`.
    pub fields: Vec<String>,
    /// The source of the levels the route accepts for the model.
    pub facts: ReasoningFactsSource,
    /// Who decided `level`.
    pub decided_by: ReasoningEffortDecidedBy,
}

/// One distinct resolution a run sent, with the number of provider requests
/// that carried it. It has no `requested` of its own: the report holds it.
///
/// Non-exhaustive: a later release can add a field, so code outside this
/// crate reads the fields and does not build the value with a struct
/// literal (a value is read from its wire form).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReasoningEffortSent {
    /// The level sent.
    pub level: EffortLevel,
    /// The provider family of the model.
    pub provider: Provider,
    /// The model the requests used.
    pub model: String,
    /// The route the requests were served on.
    pub route: ReasoningRoute,
    /// The wire paths the level was written to.
    pub fields: Vec<String>,
    /// The source of the levels the route accepts for the model.
    pub facts: ReasoningFactsSource,
    /// Who decided `level`.
    pub decided_by: ReasoningEffortDecidedBy,
    /// The number of provider requests sent with this resolution.
    pub requests: u32,
}

/// The run result block: the level a run's requests named and the distinct
/// resolutions the run sent, in first-use order. A run that continues a
/// callback suspension keeps its report; a run resumed from its durable run
/// cursor after a restart reports the requests it sends from the resume on.
///
/// Non-exhaustive: a later release can add a field, so code outside this
/// crate reads the fields and does not build the value with a struct
/// literal (a value is read from its wire form).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReasoningEffortReport {
    /// The level the run's requests named.
    pub requested: EffortLevel,
    /// The distinct resolutions sent, in first-use order.
    pub sent: Vec<ReasoningEffortSent>,
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::provider_matrix::{
        AnthropicBackendKind, GoogleBackendKind, OpenAiBackendKind, SelfHostedBackendKind,
    };

    const ALL_APIS: [ModelApi; 5] = [
        ModelApi::Responses,
        ModelApi::ChatCompletions,
        ModelApi::Messages,
        ModelApi::GenerateContent,
        ModelApi::Realtime,
    ];

    /// The refusal reasons are a closed set: the wire strings and their order
    /// are the contract. A new variant fails the exhaustive match below until
    /// this row (and every reader of the closed set) is updated with it.
    #[test]
    fn refusal_reasons_are_the_closed_set_in_order() {
        use ReasoningEffortRefusalReason as Reason;

        fn position(reason: Reason) -> usize {
            match reason {
                Reason::UnsupportedLevel => 0,
                Reason::SupportedLevelsUnknown => 1,
                Reason::SupportedLevelsUnavailable => 2,
                Reason::ConflictingProviderEffort => 3,
                Reason::ConflictingThinkingBudget => 4,
                Reason::ConflictingThinkingType => 5,
                Reason::ConflictingReasoningBody => 6,
                Reason::ConflictingReasoningMode => 7,
            }
        }

        let expected = [
            (Reason::UnsupportedLevel, "unsupported_level"),
            (Reason::SupportedLevelsUnknown, "supported_levels_unknown"),
            (
                Reason::SupportedLevelsUnavailable,
                "supported_levels_unavailable",
            ),
            (
                Reason::ConflictingProviderEffort,
                "conflicting_provider_effort",
            ),
            (
                Reason::ConflictingThinkingBudget,
                "conflicting_thinking_budget",
            ),
            (Reason::ConflictingThinkingType, "conflicting_thinking_type"),
            (
                Reason::ConflictingReasoningBody,
                "conflicting_reasoning_body",
            ),
            (
                Reason::ConflictingReasoningMode,
                "conflicting_reasoning_mode",
            ),
        ];
        assert_eq!(expected.len(), 8);
        for (index, (reason, wire)) in expected.into_iter().enumerate() {
            assert_eq!(position(reason), index, "{wire} is listed out of order");
            assert_eq!(
                reason as usize, index,
                "{wire} is declared out of order in the enum"
            );
            assert_eq!(
                serde_json::to_value(reason).expect("a reason serializes"),
                serde_json::json!(wire)
            );
            assert_eq!(
                serde_json::from_value::<Reason>(serde_json::json!(wire))
                    .expect("a reason's wire string reads back"),
                reason
            );
        }
        assert!(
            serde_json::from_value::<Reason>(serde_json::json!("some_other_reason")).is_err(),
            "a string outside the closed set is refused"
        );
    }

    /// A reported route names its backend with the provider matrix's own
    /// string for the kind, in every family and for every API.
    #[test]
    fn route_backend_strings_are_the_provider_matrix_strings() {
        let mut backends: Vec<(ReasoningBackend, &'static str, bool)> = Vec::new();
        for kind in OpenAiBackendKind::ALL {
            backends.push((
                ReasoningBackend::OpenAi(*kind),
                kind.as_str(),
                *kind == OpenAiBackendKind::Copilot,
            ));
        }
        for kind in AnthropicBackendKind::ALL {
            backends.push((
                ReasoningBackend::Anthropic(*kind),
                kind.as_str(),
                *kind == AnthropicBackendKind::Copilot,
            ));
        }
        for kind in GoogleBackendKind::ALL {
            backends.push((
                ReasoningBackend::Google(*kind),
                kind.as_str(),
                *kind == GoogleBackendKind::Copilot,
            ));
        }
        for kind in SelfHostedBackendKind::ALL {
            backends.push((ReasoningBackend::SelfHosted(*kind), kind.as_str(), false));
        }
        assert_eq!(backends.len(), 15, "every kind of the four families");

        for (backend, matrix_string, copilot) in backends {
            assert_eq!(backend.as_str(), matrix_string);
            assert_eq!(backend.is_copilot(), copilot, "{matrix_string}");
            for api in ALL_APIS {
                let route = ReasoningRoute::new(backend, api);
                assert_eq!(route.backend, matrix_string);
                assert_eq!(route.api, api);

                let observation = ReasoningRouteObservation {
                    backend,
                    api,
                    account: AccountLevelStatement::NotApplicable,
                    operator_levels: None,
                };
                assert_eq!(observation.route(), route);
            }
        }
    }

    /// A route serializes as the provider-matrix backend string and the
    /// snake_case API name, and reads back.
    #[test]
    fn route_serializes_backend_and_api() {
        let expected = [
            (ModelApi::Responses, "responses"),
            (ModelApi::ChatCompletions, "chat_completions"),
            (ModelApi::Messages, "messages"),
            (ModelApi::GenerateContent, "generate_content"),
            (ModelApi::Realtime, "realtime"),
        ];
        for (api, wire) in expected {
            assert_eq!(api.as_str(), wire);
            let route =
                ReasoningRoute::new(ReasoningBackend::OpenAi(OpenAiBackendKind::Copilot), api);
            let value = serde_json::to_value(&route).expect("a route serializes");
            assert_eq!(
                value,
                serde_json::json!({"backend": "copilot", "api": wire})
            );
            assert_eq!(
                serde_json::from_value::<ReasoningRoute>(value).expect("a route reads back"),
                route
            );
        }
    }

    /// A route read from JSON holds what `ReasoningRoute::new` builds: its
    /// backend is a provider-matrix backend string. Every such string reads
    /// back with every API; any other backend is a deserialization error
    /// that names it, for a route alone and for a route inside a refusal, a
    /// resolution and a report.
    #[test]
    fn route_deserialization_refuses_a_backend_outside_the_provider_matrix() {
        let mut backends: Vec<ReasoningBackend> = Vec::new();
        backends.extend(
            OpenAiBackendKind::ALL
                .iter()
                .copied()
                .map(ReasoningBackend::OpenAi),
        );
        backends.extend(
            AnthropicBackendKind::ALL
                .iter()
                .copied()
                .map(ReasoningBackend::Anthropic),
        );
        backends.extend(
            GoogleBackendKind::ALL
                .iter()
                .copied()
                .map(ReasoningBackend::Google),
        );
        backends.extend(
            SelfHostedBackendKind::ALL
                .iter()
                .copied()
                .map(ReasoningBackend::SelfHosted),
        );
        assert_eq!(backends.len(), 15, "every kind of the four families");
        for backend in backends {
            for api in ALL_APIS {
                let route = ReasoningRoute::new(backend, api);
                let document =
                    serde_json::json!({"backend": backend.as_str(), "api": api.as_str()});
                assert_eq!(
                    serde_json::from_value::<ReasoningRoute>(document)
                        .expect("a provider-matrix backend reads back"),
                    route
                );
            }
        }

        for backend in [
            "typo",
            "",
            "OPENAI_API",
            "openai",
            "copilot ",
            "open_ai_api",
        ] {
            let error = serde_json::from_value::<ReasoningRoute>(
                serde_json::json!({"backend": backend, "api": "responses"}),
            )
            .expect_err("a backend outside the provider matrix is refused");
            assert!(
                error.to_string().contains(&format!("{backend:?}")),
                "the error names the backend {backend:?}: {error}"
            );
        }
        for document in [
            serde_json::json!({"api": "responses"}),
            serde_json::json!({"backend": 7, "api": "responses"}),
            serde_json::json!({"backend": null, "api": "responses"}),
            serde_json::json!({"backend": "openai_api"}),
            serde_json::json!({"backend": "openai_api", "api": "typo"}),
        ] {
            assert!(
                serde_json::from_value::<ReasoningRoute>(document.clone()).is_err(),
                "{document}"
            );
        }

        // The same refusal wherever a route is carried.
        let typo = serde_json::json!({"backend": "typo", "api": "responses"});
        let mut refusal =
            serde_json::to_value(unsupported_level_refusal()).expect("a refusal serializes");
        assert!(serde_json::from_value::<ReasoningEffortRefusal>(refusal.clone()).is_ok());
        refusal["route"] = typo.clone();
        assert!(
            serde_json::from_value::<ReasoningEffortRefusal>(refusal).is_err(),
            "a refusal with a route outside the provider matrix is refused"
        );

        let mut resolution = serde_json::json!({
            "requested": "high", "level": "high", "provider": "openai",
            "model": "test-openai-default",
            "route": {"backend": "openai_api", "api": "responses"},
            "fields": ["reasoning.effort"], "facts": "catalog", "decided_by": "request",
        });
        assert!(serde_json::from_value::<ReasoningEffortResolution>(resolution.clone()).is_ok());
        resolution["route"] = typo.clone();
        assert!(
            serde_json::from_value::<ReasoningEffortResolution>(resolution).is_err(),
            "a resolution with a route outside the provider matrix is refused"
        );

        let mut report = serde_json::json!({"requested": "high", "sent": [{
            "level": "high", "provider": "openai", "model": "test-openai-default",
            "route": {"backend": "openai_api", "api": "responses"},
            "fields": ["reasoning.effort"], "facts": "catalog", "decided_by": "request",
            "requests": 1,
        }]});
        assert!(serde_json::from_value::<ReasoningEffortReport>(report.clone()).is_ok());
        report["sent"][0]["route"] = typo;
        assert!(
            serde_json::from_value::<ReasoningEffortReport>(report).is_err(),
            "a report with a route outside the provider matrix is refused"
        );
    }

    /// A documented JSON example without the whitespace between its tokens:
    /// the bytes `serde_json::to_string` produces for the same document.
    fn compact(document: &str) -> String {
        let mut out = String::with_capacity(document.len());
        let mut in_string = false;
        let mut escaped = false;
        for ch in document.chars() {
            if in_string {
                out.push(ch);
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_string = false;
                }
            } else if ch == '"' {
                in_string = true;
                out.push(ch);
            } else if !ch.is_whitespace() {
                out.push(ch);
            }
        }
        out
    }

    fn anthropic_messages() -> ReasoningRoute {
        ReasoningRoute::new(
            ReasoningBackend::Anthropic(AnthropicBackendKind::AnthropicApi),
            ModelApi::Messages,
        )
    }

    fn copilot(api: ModelApi) -> ReasoningRoute {
        ReasoningRoute::new(ReasoningBackend::OpenAi(OpenAiBackendKind::Copilot), api)
    }

    fn unsupported_level_refusal() -> ReasoningEffortRefusal {
        ReasoningEffortRefusal {
            requested: EffortLevel::Max,
            provider: Provider::Anthropic,
            model: "test-anthropic-default".to_owned(),
            route: Some(anthropic_messages()),
            reason: ReasoningEffortRefusalReason::UnsupportedLevel,
            supported: Some(vec![
                EffortLevel::Low,
                EffortLevel::Medium,
                EffortLevel::High,
            ]),
            facts: Some(ReasoningFactsSource::Catalog),
            conflicting_param: None,
            conflicting_level: None,
            cause: None,
            not_before: None,
        }
    }

    fn openai_refusal(
        reason: ReasoningEffortRefusalReason,
        route: ReasoningRoute,
    ) -> ReasoningEffortRefusal {
        ReasoningEffortRefusal {
            requested: EffortLevel::High,
            provider: Provider::OpenAI,
            model: "test-openai-default".to_owned(),
            route: Some(route),
            reason,
            supported: None,
            facts: None,
            conflicting_param: None,
            conflicting_level: None,
            cause: None,
            not_before: None,
        }
    }

    /// The refusal serializes as the documented shape, byte for byte: the
    /// fields in the documented order, `route`, `supported` and `facts` as
    /// explicit `null` when absent, and the two conflict fields left out when
    /// absent.
    #[test]
    fn refusal_serializes_the_documented_shape() {
        // The two documented examples, as documented but for the first one's
        // model: a synthetic id stands in for the model name the document
        // gives, since core holds no provider model names (the second one's
        // model is the document's own placeholder).
        const UNSUPPORTED_LEVEL: &str = r#"{
      "requested": "max", "provider": "anthropic", "model": "test-anthropic-default",
      "route": {"backend": "anthropic_api", "api": "messages"},
      "reason": "unsupported_level", "supported": ["low", "medium", "high"], "facts": "catalog"
    }"#;
        const SUPPORTED_LEVELS_UNKNOWN: &str = r#"{
  "requested": "high", "provider": "openai", "model": "<model id>",
  "route": {"backend": "copilot", "api": "chat_completions"},
  "reason": "supported_levels_unknown", "supported": null, "facts": null }"#;

        let unsupported = unsupported_level_refusal();
        let unknown = ReasoningEffortRefusal {
            model: "<model id>".to_owned(),
            ..openai_refusal(
                ReasoningEffortRefusalReason::SupportedLevelsUnknown,
                copilot(ModelApi::ChatCompletions),
            )
        };
        for (document, refusal) in [
            (UNSUPPORTED_LEVEL, &unsupported),
            (SUPPORTED_LEVELS_UNKNOWN, &unknown),
        ] {
            assert_eq!(
                serde_json::to_string(refusal).expect("a refusal serializes"),
                compact(document)
            );
            assert_eq!(
                &serde_json::from_str::<ReasoningEffortRefusal>(document)
                    .expect("the documented example reads back"),
                refusal
            );
        }

        // A conflict names the conflicting param, and its level when the
        // conflicting setting is itself a level, after `facts`.
        let conflict = ReasoningEffortRefusal {
            reason: ReasoningEffortRefusalReason::ConflictingProviderEffort,
            supported: Some(vec![
                EffortLevel::Low,
                EffortLevel::Medium,
                EffortLevel::High,
            ]),
            facts: Some(ReasoningFactsSource::Account),
            conflicting_param: Some("provider_params.provider_tag.reasoning_effort".to_owned()),
            conflicting_level: Some(EffortLevel::Low),
            ..openai_refusal(
                ReasoningEffortRefusalReason::ConflictingProviderEffort,
                copilot(ModelApi::Responses),
            )
        };
        let serialized = serde_json::to_string(&conflict).expect("a refusal serializes");
        assert_eq!(
            serialized,
            compact(
                r#"{
  "requested": "high", "provider": "openai", "model": "test-openai-default",
  "route": {"backend": "copilot", "api": "responses"},
  "reason": "conflicting_provider_effort", "supported": ["low", "medium", "high"],
  "facts": "account",
  "conflicting_param": "provider_params.provider_tag.reasoning_effort",
  "conflicting_level": "low" }"#
            )
        );
        assert_eq!(
            serde_json::from_str::<ReasoningEffortRefusal>(&serialized)
                .expect("a conflict reads back"),
            conflict
        );

        // Optional diagnostics follow the conflict members, without moving
        // any of the original fields or changing their literal wire shape.
        let annotated = ReasoningEffortRefusal {
            cause: Some(crate::ReasoningEffortCause::from_name(
                "future_unavailability_cause",
            )),
            not_before: Some(
                "2020-01-02T03:04:05Z"
                    .parse()
                    .expect("an absolute UTC instant"),
            ),
            ..conflict
        };
        let serialized = serde_json::to_string(&annotated).expect("a refusal serializes");
        assert_eq!(
            serialized,
            compact(
                r#"{
  "requested": "high", "provider": "openai", "model": "test-openai-default",
  "route": {"backend": "copilot", "api": "responses"},
  "reason": "conflicting_provider_effort", "supported": ["low", "medium", "high"],
  "facts": "account",
  "conflicting_param": "provider_params.provider_tag.reasoning_effort",
  "conflicting_level": "low",
  "cause": "future_unavailability_cause", "not_before": "2020-01-02T03:04:05Z" }"#
            )
        );
        assert_eq!(
            serde_json::from_str::<ReasoningEffortRefusal>(&serialized)
                .expect("diagnostics read back in the typed refusal"),
            annotated
        );

        // A refusal that names no route (no client observation) writes
        // `route` as an explicit `null`, in its place, and reads back. A
        // document that leaves the key out reads as the same refusal.
        let unrouted = ReasoningEffortRefusal {
            provider: Provider::Other,
            model: "<model id>".to_owned(),
            route: None,
            ..openai_refusal(
                ReasoningEffortRefusalReason::SupportedLevelsUnknown,
                copilot(ModelApi::ChatCompletions),
            )
        };
        let serialized = serde_json::to_string(&unrouted).expect("a refusal serializes");
        assert_eq!(
            serialized,
            compact(
                r#"{
  "requested": "high", "provider": "other", "model": "<model id>",
  "route": null,
  "reason": "supported_levels_unknown", "supported": null, "facts": null }"#
            )
        );
        assert_eq!(
            serde_json::from_str::<ReasoningEffortRefusal>(&serialized)
                .expect("a refusal with no route reads back"),
            unrouted
        );
        assert_eq!(
            serde_json::from_str::<ReasoningEffortRefusal>(
                r#"{"requested": "high", "provider": "other", "model": "<model id>",
  "reason": "supported_levels_unknown", "supported": null, "facts": null }"#
            )
            .expect("a document without the route key reads back"),
            unrouted
        );

        for (source, wire) in [
            (ReasoningFactsSource::Catalog, "catalog"),
            (ReasoningFactsSource::Account, "account"),
            (ReasoningFactsSource::Operator, "operator"),
        ] {
            assert_eq!(
                serde_json::to_value(source).expect("a facts source serializes"),
                serde_json::json!(wire)
            );
        }
    }

    fn unavailable_refusal_wire() -> serde_json::Value {
        serde_json::to_value(openai_refusal(
            ReasoningEffortRefusalReason::SupportedLevelsUnavailable,
            copilot(ModelApi::Responses),
        ))
        .expect("the existing unavailable refusal serializes")
    }

    #[test]
    fn refusal_diagnostics_require_an_absolute_timestamp() {
        for invalid in ["7s", "2020-01-02T03:04:05"] {
            let mut wire = unavailable_refusal_wire();
            wire["not_before"] = serde_json::json!(invalid);
            assert!(
                serde_json::from_value::<ReasoningEffortRefusal>(wire).is_err(),
                "relative or offset-less time must not cross the typed boundary: {invalid}"
            );
        }

        // An explicit offset identifies an absolute instant; output is UTC.
        let mut wire = unavailable_refusal_wire();
        wire["not_before"] = serde_json::json!("2020-01-02T04:04:05+01:00");
        let refusal: ReasoningEffortRefusal =
            serde_json::from_value(wire).expect("an absolute timestamp with an offset reads");
        assert_eq!(
            serde_json::to_value(refusal).expect("serialize the UTC timestamp")["not_before"],
            serde_json::json!("2020-01-02T03:04:05Z")
        );
    }

    /// The cause is a type: each known cause reads from and writes its one
    /// wire name, a name this build does not know is kept as it was read
    /// and is never a known cause, and both decisions that follow the cause
    /// (whether a refusal can pass by itself, whether the caller is told to
    /// sign in) are stated for every variant.
    #[test]
    fn every_cause_is_decided_by_its_type() {
        for (name, cause, passes_by_itself, sign_in) in [
            (
                REASONING_CAUSE_NEW_SIGN_IN_REQUIRED,
                ReasoningEffortCause::NewSignInRequired,
                false,
                true,
            ),
            (
                REASONING_CAUSE_TOKEN_EXCHANGE_UNAVAILABLE,
                ReasoningEffortCause::TokenExchangeUnavailable,
                true,
                false,
            ),
            (
                REASONING_CAUSE_TOKEN_EXCHANGE_REFUSED,
                ReasoningEffortCause::TokenExchangeRefused,
                true,
                false,
            ),
        ] {
            assert_eq!(ReasoningEffortCause::from_name(name), cause);
            assert_eq!(cause.as_str(), name);
            assert_eq!(cause.to_string(), name);
            assert_eq!(
                serde_json::to_value(&cause).expect("a cause serializes"),
                serde_json::json!(name)
            );
            assert_eq!(
                serde_json::from_value::<ReasoningEffortCause>(serde_json::json!(name))
                    .expect("a cause reads"),
                cause
            );
            assert_eq!(cause.passes_by_itself(), passes_by_itself, "{name}");
            assert_eq!(cause.requires_new_sign_in(), sign_in, "{name}");
        }
        // Names this build does not know, a near miss of a known one
        // included: kept, never a known cause, never a sign-in, and the
        // refusal keeps its reason's answer.
        for name in [
            "future_unavailability_cause",
            "new_sign_in_require",
            "New_Sign_In_Required",
            " new_sign_in_required",
            "",
        ] {
            let cause = ReasoningEffortCause::from_name(name);
            assert!(
                matches!(&cause, ReasoningEffortCause::Other(unknown) if unknown.as_str() == name),
                "{name:?} is kept as a cause this build does not know: {cause:?}"
            );
            assert_eq!(cause.as_str(), name);
            assert_eq!(String::from(cause.clone()), name);
            assert!(cause.passes_by_itself(), "{name:?}");
            assert!(!cause.requires_new_sign_in(), "{name:?}");
        }
    }

    #[test]
    fn refusal_diagnostics_preserve_known_cause_and_absolute_time() {
        let mut wire = unavailable_refusal_wire();
        wire["cause"] = serde_json::json!("token_exchange_unavailable");
        wire["not_before"] = serde_json::json!("2020-01-02T03:04:05Z");

        let refusal: ReasoningEffortRefusal =
            serde_json::from_value(wire.clone()).expect("the open refusal accepts diagnostics");
        let returned = serde_json::to_value(refusal).expect("the typed refusal serializes");
        assert_eq!(
            returned, wire,
            "the typed refusal must preserve the cause and the absolute eligibility instant"
        );
    }

    #[test]
    fn refusal_diagnostics_preserve_unknown_future_cause() {
        let mut wire = unavailable_refusal_wire();
        wire["cause"] = serde_json::json!("future_unavailability_cause");

        let refusal: ReasoningEffortRefusal =
            serde_json::from_value(wire.clone()).expect("cause is an open vocabulary");
        assert_eq!(
            serde_json::to_value(refusal).expect("the typed refusal serializes"),
            wire,
            "an unknown cause must survive the typed boundary without changing the reason"
        );
    }

    #[test]
    fn refusal_diagnostics_keep_legacy_wire_without_fields() {
        let wire = unavailable_refusal_wire();
        assert!(wire.get("cause").is_none());
        assert!(wire.get("not_before").is_none());
        let refusal: ReasoningEffortRefusal =
            serde_json::from_value(wire.clone()).expect("a legacy refusal remains readable");
        assert_eq!(
            serde_json::to_value(refusal).expect("the legacy refusal serializes"),
            wire,
            "absent diagnostics must not add null members to an existing refusal"
        );
    }

    #[test]
    fn refusal_diagnostics_keep_closed_reason_set() {
        let mut wire = unavailable_refusal_wire();
        wire["reason"] = serde_json::json!("future_refusal_reason");
        wire["cause"] = serde_json::json!("future_unavailability_cause");
        assert!(
            serde_json::from_value::<ReasoningEffortRefusal>(wire).is_err(),
            "an open cause does not make the existing reason vocabulary open"
        );
    }

    /// One message per reason, as documented, and a second one for a level
    /// that cannot be checked while a new sign-in is required. The messages
    /// are for people; no surface parses them.
    #[test]
    fn refusal_messages_are_the_documented_texts() {
        use ReasoningEffortRefusalReason as Reason;

        assert_eq!(
            unsupported_level_refusal().to_string(),
            "reasoning effort 'max' is not supported by anthropic model 'test-anthropic-default' \
             on anthropic_api/messages; supported: low, medium, high"
        );

        let no_effort = ReasoningEffortRefusal {
            supported: Some(Vec::new()),
            facts: Some(ReasoningFactsSource::Catalog),
            ..openai_refusal(
                Reason::UnsupportedLevel,
                ReasoningRoute::new(
                    ReasoningBackend::OpenAi(OpenAiBackendKind::OpenAiApi),
                    ModelApi::Realtime,
                ),
            )
        };
        assert_eq!(
            no_effort.to_string(),
            "reasoning effort 'high' is not supported by openai model 'test-openai-default' on \
             openai_api/realtime; this route accepts no reasoning effort"
        );

        assert_eq!(
            openai_refusal(
                Reason::SupportedLevelsUnknown,
                copilot(ModelApi::ChatCompletions)
            )
            .to_string(),
            "reasoning effort 'high' cannot be checked for openai model 'test-openai-default' on \
             copilot/chat_completions: no source states the levels this route accepts; \
             provider_params can set a provider-specific effort"
        );

        assert_eq!(
            openai_refusal(
                Reason::SupportedLevelsUnavailable,
                copilot(ModelApi::Responses)
            )
            .to_string(),
            "reasoning effort 'high' cannot be checked for openai model 'test-openai-default' on \
             copilot/responses: the account's model list is not loaded; try again once it is"
        );

        // The words follow the cause: a required new sign-in, and a token
        // exchange refused without a stated reason. Any other cause, and a
        // time, keep the words above.
        let unavailable = |cause: Option<&str>| ReasoningEffortRefusal {
            cause: cause.map(crate::ReasoningEffortCause::from_name),
            ..openai_refusal(
                Reason::SupportedLevelsUnavailable,
                copilot(ModelApi::Responses),
            )
        };
        assert_eq!(
            unavailable(Some(REASONING_CAUSE_TOKEN_EXCHANGE_UNAVAILABLE)).to_string(),
            "reasoning effort 'high' cannot be checked for openai model 'test-openai-default' on \
             copilot/responses: the account's model list is not loaded; try again once it is"
        );
        assert_eq!(
            unavailable(Some("future_unavailability_cause")).to_string(),
            "reasoning effort 'high' cannot be checked for openai model 'test-openai-default' on \
             copilot/responses: the account's model list is not loaded; try again once it is"
        );
        let timed = ReasoningEffortRefusal {
            not_before: Some(
                "2020-01-02T03:04:05Z"
                    .parse()
                    .expect("an absolute UTC instant"),
            ),
            ..unavailable(None)
        };
        assert_eq!(
            timed.to_string(),
            "reasoning effort 'high' cannot be checked for openai model 'test-openai-default' on \
             copilot/responses: the account's model list is not loaded; try again once it is"
        );
        assert_eq!(
            unavailable(Some(REASONING_CAUSE_NEW_SIGN_IN_REQUIRED)).to_string(),
            "reasoning effort 'high' cannot be checked for openai model 'test-openai-default' on \
             copilot/responses: the account's model list is not loaded. Sign in again before \
             making a new request."
        );
        // Refused with no stated reason: both directions, and still
        // retryable, because nothing says it will not pass.
        let refused = unavailable(Some(REASONING_CAUSE_TOKEN_EXCHANGE_REFUSED));
        assert_eq!(
            refused.to_string(),
            "reasoning effort 'high' cannot be checked for openai model 'test-openai-default' on \
             copilot/responses: the account's model list is not loaded. The provider refused \
             the account's token exchange and named neither a rate limit nor an action on the \
             account: try again, and if it is refused again, sign in again or check the \
             account's access."
        );
        assert!(refused.is_retryable());

        let conflict =
            |reason: Reason, param: &str, level: Option<EffortLevel>| ReasoningEffortRefusal {
                conflicting_param: Some(param.to_owned()),
                conflicting_level: level,
                ..openai_refusal(reason, copilot(ModelApi::Responses))
            };
        assert_eq!(
            conflict(
                Reason::ConflictingProviderEffort,
                "provider_params.provider_tag.reasoning_effort",
                Some(EffortLevel::Low),
            )
            .to_string(),
            "reasoning effort 'high' conflicts with \
             provider_params.provider_tag.reasoning_effort = 'low'; set one of them"
        );
        assert_eq!(
            conflict(
                Reason::ConflictingThinkingBudget,
                "provider_params.thinking_budget_tokens",
                None,
            )
            .to_string(),
            "reasoning effort 'high' conflicts with provider_params.thinking_budget_tokens: a \
             thinking budget and a level are two controls; remove one"
        );
        let thinking_type = ReasoningEffortRefusal {
            reason: Reason::ConflictingThinkingType,
            conflicting_param: Some("provider_params.provider_tag.thinking".to_owned()),
            ..unsupported_level_refusal()
        };
        // The text states the conflict, not a ceiling: it holds on a route
        // that takes the thinking type up to some level and on a route that
        // takes it with no level at all.
        assert_eq!(
            thinking_type.to_string(),
            "reasoning effort 'max' conflicts with provider_params.provider_tag.thinking: \
             anthropic model 'test-anthropic-default' does not accept that thinking type with this \
             level on anthropic_api/messages"
        );
        let thinking_type_at_low = ReasoningEffortRefusal {
            requested: EffortLevel::Low,
            route: Some(ReasoningRoute::new(
                ReasoningBackend::Anthropic(AnthropicBackendKind::Copilot),
                ModelApi::Messages,
            )),
            ..thinking_type.clone()
        };
        assert_eq!(
            thinking_type_at_low.to_string(),
            "reasoning effort 'low' conflicts with provider_params.provider_tag.thinking: \
             anthropic model 'test-anthropic-default' does not accept that thinking type with this \
             level on copilot/messages"
        );
        assert_eq!(
            conflict(
                Reason::ConflictingReasoningBody,
                "provider_params.provider_tag.reasoning",
                None,
            )
            .to_string(),
            "reasoning effort 'high' conflicts with provider_params.provider_tag.reasoning: a \
             raw reasoning body may carry its own effort; remove one"
        );
        assert_eq!(
            conflict(
                Reason::ConflictingReasoningMode,
                "provider_params.reasoning",
                None,
            )
            .to_string(),
            "reasoning effort 'high' conflicts with provider_params.reasoning = 'off'"
        );

        // A refusal that names no route leaves the route out of its text.
        let unrouted = |refusal: ReasoningEffortRefusal| ReasoningEffortRefusal {
            route: None,
            ..refusal
        };
        assert_eq!(
            unrouted(unsupported_level_refusal()).to_string(),
            "reasoning effort 'max' is not supported by anthropic model 'test-anthropic-default'; \
             supported: low, medium, high"
        );
        assert_eq!(
            unrouted(openai_refusal(
                Reason::SupportedLevelsUnknown,
                copilot(ModelApi::ChatCompletions)
            ))
            .to_string(),
            "reasoning effort 'high' cannot be checked for openai model 'test-openai-default': no \
             source states the levels this route accepts; provider_params can set a \
             provider-specific effort"
        );
        assert_eq!(
            unrouted(openai_refusal(
                Reason::SupportedLevelsUnavailable,
                copilot(ModelApi::Responses)
            ))
            .to_string(),
            "reasoning effort 'high' cannot be checked for openai model 'test-openai-default': the \
             account's model list is not loaded; try again once it is"
        );
        assert_eq!(
            unrouted(unavailable(Some(REASONING_CAUSE_NEW_SIGN_IN_REQUIRED))).to_string(),
            "reasoning effort 'high' cannot be checked for openai model 'test-openai-default': the \
             account's model list is not loaded. Sign in again before making a new request."
        );
        assert_eq!(
            unrouted(thinking_type).to_string(),
            "reasoning effort 'max' conflicts with provider_params.provider_tag.thinking: \
             anthropic model 'test-anthropic-default' does not accept that thinking type with this \
             level"
        );
    }

    /// The run result block serializes as the documented shape, byte for
    /// byte, and a resolution carries the same fields plus its own
    /// `requested`.
    #[test]
    fn report_serializes_the_documented_shape() {
        // The documented example, with a synthetic id for its model name.
        const REPORT: &str = r#"{"requested": "high", "sent": [
  {"level": "high", "provider": "openai", "model": "test-openai-default",
   "route": {"backend": "openai_api", "api": "responses"},
   "fields": ["reasoning.effort"], "facts": "catalog", "decided_by": "request", "requests": 3}]}"#;

        let route = ReasoningRoute::new(
            ReasoningBackend::OpenAi(OpenAiBackendKind::OpenAiApi),
            ModelApi::Responses,
        );
        let report = ReasoningEffortReport {
            requested: EffortLevel::High,
            sent: vec![ReasoningEffortSent {
                level: EffortLevel::High,
                provider: Provider::OpenAI,
                model: "test-openai-default".to_owned(),
                route: route.clone(),
                fields: vec!["reasoning.effort".to_owned()],
                facts: ReasoningFactsSource::Catalog,
                decided_by: ReasoningEffortDecidedBy::Request,
                requests: 3,
            }],
        };
        assert_eq!(
            serde_json::to_string(&report).expect("a report serializes"),
            compact(REPORT)
        );
        assert_eq!(
            serde_json::from_str::<ReasoningEffortReport>(REPORT)
                .expect("the documented example reads back"),
            report
        );

        let resolution = ReasoningEffortResolution {
            requested: EffortLevel::High,
            level: EffortLevel::Low,
            provider: Provider::OpenAI,
            model: "test-openai-default".to_owned(),
            route,
            fields: vec!["reasoning_effort".to_owned(), "reasoning.effort".to_owned()],
            facts: ReasoningFactsSource::Operator,
            decided_by: ReasoningEffortDecidedBy::Preference,
        };
        let serialized = serde_json::to_string(&resolution).expect("a resolution serializes");
        assert_eq!(
            serialized,
            compact(
                r#"{"requested": "high", "level": "low", "provider": "openai",
  "model": "test-openai-default",
  "route": {"backend": "openai_api", "api": "responses"},
  "fields": ["reasoning_effort", "reasoning.effort"], "facts": "operator",
  "decided_by": "preference"}"#
            )
        );
        assert_eq!(
            serde_json::from_str::<ReasoningEffortResolution>(&serialized)
                .expect("a resolution reads back"),
            resolution
        );
    }
}
