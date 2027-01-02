//! Wire types for `config/*` write results.
//!
//! `config/set` and `config/patch` return the committed config envelope plus
//! a typed live-channel propagation report (K17): per-channel propagation
//! faults are carried in the wire result, never laundered into logs while
//! the surface reports an unqualified success.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Schema-only projection for config write payloads.
///
/// The runtime [`meerkat_core::Config`] type owns defaults, loading, and
/// platform-dependent behavior. Public config-set contracts need only the
/// stable section layout, so schema emission points here while serde continues
/// to deserialize into the real runtime type.
#[cfg(feature = "schema")]
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
#[allow(dead_code)]
pub struct ConfigContractSchema {
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub agent: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub storage: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub budget: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub retry: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub tools: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub models: Value,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    #[schemars(range(min = 1))]
    pub max_tokens: u32,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub shell: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub store: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub comms: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub compaction: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub limits: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub rest: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub hooks: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub skills: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub self_hosted: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub provider_tools: Value,
    #[serde(default)]
    pub model_fallback: meerkat_core::config::ModelFallbackConfig,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub presentation: Value,
    /// Readable through the ordinary config surfaces; an ordinary write
    /// cannot change it (governance is administered by the realm's trusted
    /// host).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub governance: Option<meerkat_core::GovernanceConfig>,
    /// Readable through the ordinary config surfaces; an ordinary write
    /// cannot add, change or remove it (the host administers OS process
    /// confinement in the document itself).
    #[serde(
        default,
        skip_serializing_if = "meerkat_core::ConfinementConfig::is_empty"
    )]
    pub confinement: meerkat_core::ConfinementConfig,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub realm: std::collections::BTreeMap<String, Value>,
}

#[cfg(feature = "schema")]
fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

/// Reason a live channel was skipped during config propagation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WireLiveHotSwapSkipReason {
    NoOpOrOverride,
    IdentityLookupFailed { error: String },
}

/// A live channel that was skipped during config propagation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireLiveHotSwapSkip {
    pub session_id: String,
    pub reason: WireLiveHotSwapSkipReason,
}

/// A live channel whose hot-swap failed during config propagation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireLiveSwapFailure {
    pub session_id: String,
    pub error: String,
}

/// Why a live channel refresh failed during config propagation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WireLiveChannelRefreshFailure {
    OpenConfigBuildFailed { error: String },
    SnapshotVersionFailed { error: String },
    EnqueueFailed { error: String },
    QueueAcceptanceRejected { error: String },
}

/// A live channel whose refresh failed during config propagation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireLiveRefreshFailure {
    pub session_id: String,
    pub failure: WireLiveChannelRefreshFailure,
}

/// Why a live channel close failed during config propagation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WireLiveChannelCloseFailure {
    SignalFailed { error: String },
    CloseAuthorityRejected { error: String },
    CommitHandoffMissing,
    HostCommitFailed { error: String },
}

/// A live channel whose close failed during config propagation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireLiveCloseFailure {
    pub session_id: String,
    pub failure: WireLiveChannelCloseFailure,
}

/// Typed wire projection of the live-config propagation report.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireLiveConfigPropagationReport {
    /// `true` when every targeted channel swapped/refreshed/closed cleanly.
    pub clean: bool,
    pub swapped: Vec<String>,
    pub skipped: Vec<WireLiveHotSwapSkip>,
    pub swap_failed: Vec<WireLiveSwapFailure>,
    pub refreshed: Vec<String>,
    pub closed: Vec<String>,
    pub refresh_failed: Vec<WireLiveRefreshFailure>,
    pub close_failed: Vec<WireLiveCloseFailure>,
}

/// Result of a `config/set` or `config/patch` write.
///
/// `cfg`-gated off wasm32 alongside `meerkat_core::config_runtime`, which
/// owns the embedded envelope (the browser runtime serves no config writes).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConfigWriteResult {
    /// The committed config envelope (flattened — the write result is a
    /// strict superset of the read envelope shape).
    #[serde(flatten)]
    pub envelope: meerkat_core::ConfigEnvelope,
    /// Live-channel propagation outcome, present when the write fanned out
    /// to live channels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_propagation: Option<WireLiveConfigPropagationReport>,
}

/// Typed `data` of a refused config write. RPC and the MCP server attach it
/// to their invalid-params refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum WireConfigWriteRefusal {
    /// The write would change, remove or restate the realm's governance
    /// section, which only the realm's trusted host administers.
    GovernanceAdministrationRequired,
    /// The write would add, change or remove the document's `[confinement]`
    /// section, which only the host administers.
    ConfinementAdministrationRequired,
}

/// Typed `data` of a config write refused for a declaration it states. RPC
/// and the MCP server attach it to their invalid-params refusal, and REST
/// carries it as the `details` of its `400`, so a caller reads which key
/// was refused and why without reading the refusal's text. More kinds can
/// be added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WireConfigDeclarationRefusal {
    /// A declaration of `skills.resources` is wrong without a look at the
    /// file system. Nothing was written.
    SkillResourceDeclarationRefused {
        /// The configuration key of the refused declaration, for example
        /// `skills.resources.shared_documents[1]`: the second shared
        /// document of the list as the write states it, counted from zero.
        key: String,
        /// Why it is refused, as a stable code.
        reason: meerkat_core::skills_config::SkillResourceRefusalReason,
    },
}

/// Parameters for the RPC `config/set` method — replace the config (bare
/// config or wrapped with an optimistic-concurrency generation).
// The doc comment above is the type's description in the schema artifacts.
// How the parameters are read by their form is on `ConfigSetBody`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum ConfigSetParams {
    Wrapped {
        #[cfg_attr(feature = "schema", schemars(with = "ConfigContractSchema"))]
        config: meerkat_core::Config,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_generation: Option<u64>,
    },
    Direct(
        #[cfg_attr(feature = "schema", schemars(with = "ConfigContractSchema"))]
        meerkat_core::Config,
    ),
}

/// Reads the params by their form: params with a top-level `config` member
/// are the wrapped form and nothing else, and an object that names a member
/// twice is refused.
///
/// The params are read from a JSON deserializer: one that hands out a raw
/// JSON value, as `serde_json` does over a text and over a value, and as a
/// wrapper that passes the request on to it does. A deserializer of any
/// other format is answered a type error.
impl<'de> Deserialize<'de> for ConfigSetParams {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Ok(match ConfigSetBody::read(deserializer)? {
            ConfigSetBody::Wrapped {
                config,
                expected_generation,
            } => Self::Wrapped {
                config,
                expected_generation,
            },
            ConfigSetBody::Direct(config) => Self::Direct(config),
        })
    }
}

/// A config set body read by its form: what [`ConfigSetParams`] and
/// [`crate::wire::RestSetConfigRequest`] deserialize from.
///
/// The typed config has no top-level member named `config`, so a JSON
/// object that holds one can only be the wrapped form
/// (`{config, expected_generation}`). It is read as that form alone, and
/// its error names the member that does not type. It is never tried as a
/// direct config: the config type gives every member a default and skips
/// members it does not hold, so a wrapped body read as a direct config
/// would state every default, and the write would replace the stored
/// config with defaults and check no generation. Every other body is read
/// as a direct config.
pub(crate) enum ConfigSetBody {
    Wrapped {
        config: meerkat_core::Config,
        expected_generation: Option<u64>,
    },
    Direct(meerkat_core::Config),
}

impl ConfigSetBody {
    pub(crate) fn read<'de, D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error as _;

        let mut body = read_json_refusing_repeats(deserializer)?;
        let wrapped = body.as_object_mut().and_then(|members| {
            members
                .remove("config")
                .map(|config| (config, members.remove("expected_generation")))
        });
        match wrapped {
            Some((config, expected_generation)) => Ok(Self::Wrapped {
                config: read_config(&config, Some("config")).map_err(D::Error::custom)?,
                expected_generation: match expected_generation {
                    Some(generation) => {
                        Option::<u64>::deserialize(generation).map_err(|error| {
                            D::Error::custom(format!("expected_generation: {error}"))
                        })?
                    }
                    None => None,
                },
            }),
            None => read_config(&body, None)
                .map(Self::Direct)
                .map_err(D::Error::custom),
        }
    }
}

/// Read a typed config from `value`: a direct body, or the `config` member
/// of a wrapped one (`within`). The error names what does not read, under
/// `within` when the config is itself a member of the body.
///
/// A config is a JSON object ([`require_config_object`]), and a top-level
/// member that the typed config does not hold is refused
/// ([`check_config_member_names`]).
///
/// The member that does not type is found by reading each member of
/// `value` alone. Every member of the typed config has a default, so a
/// member read alone fails exactly when its own value does not type.
fn read_config(value: &Value, within: Option<&str>) -> Result<meerkat_core::Config, String> {
    let at = |member: Option<&str>| match (within, member) {
        (Some(within), Some(member)) => format!("{within}.{member}: "),
        (Some(within), None) => format!("{within}: "),
        (None, Some(member)) => format!("{member}: "),
        (None, None) => String::new(),
    };
    let members = require_config_object(value).map_err(|error| format!("{}{error}", at(None)))?;
    check_config_member_names(members.keys().map(String::as_str)).map_err(
        |error| match within {
            Some(within) => format!("{within}.{error}"),
            None => error,
        },
    )?;
    let error = match meerkat_core::Config::deserialize(value) {
        Ok(config) => return Ok(config),
        Err(error) => error,
    };
    let member = members.iter().find_map(|(name, member)| {
        let alone = Value::Object(std::iter::once((name.clone(), member.clone())).collect());
        meerkat_core::Config::deserialize(&alone)
            .is_err()
            .then_some(name.as_str())
    });
    Err(format!("{}{error}", at(member)))
}

/// The members of a config stated as JSON, which is a JSON object.
///
/// Any other value is refused with a type error
/// (`invalid type: sequence, expected a config object`). A door that types a
/// caller's JSON as a [`meerkat_core::Config`] asks this first: the config
/// type would read a JSON array by position, an empty one as a config of
/// defaults and the first element of any other as the first section, and
/// the door would then write that config over the stored one. `PUT /config`,
/// `config/set`, the MCP config tool's set and `rkat config set` ask it.
pub fn require_config_object(
    value: &Value,
) -> Result<&serde_json::Map<String, Value>, serde_json::Error> {
    use serde::de::{Error as _, Unexpected};

    let unexpected = match value {
        Value::Object(members) => return Ok(members),
        Value::Null => Unexpected::Unit,
        Value::Bool(value) => Unexpected::Bool(*value),
        Value::Number(number) => match (number.as_u64(), number.as_i64(), number.as_f64()) {
            (Some(value), _, _) => Unexpected::Unsigned(value),
            (None, Some(value), _) => Unexpected::Signed(value),
            (None, None, Some(value)) => Unexpected::Float(value),
            (None, None, None) => Unexpected::Other("number"),
        },
        Value::String(value) => Unexpected::Str(value),
        Value::Array(_) => Unexpected::Seq,
    };
    Err(serde_json::Error::invalid_type(
        unexpected,
        &"a config object",
    ))
}

/// Refuse a top-level member name of a stated config that the typed
/// [`meerkat_core::Config`] does not hold, with an error that names it
/// (`agnt: unknown member: the config holds no top-level member of this
/// name`).
///
/// `names` are the top-level member names of a config a caller states as a
/// full replace, in JSON or in TOML. The config type would skip a member it
/// does not hold (a misspelled section name, for one), and the section the
/// caller meant would be written as its default. The names accepted are the
/// ones the config's own `Deserialize` states, so no second list of them is
/// kept; if it states none, no config is accepted. Only the top level is
/// checked: a member inside a section that the section does not hold is
/// still skipped.
pub fn check_config_member_names<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> Result<(), String> {
    let Some(held) = config_members() else {
        return Err(
            "no config is accepted: the member names of the config could not be read".to_string(),
        );
    };
    match names.into_iter().find(|name| !held.contains(name)) {
        Some(unknown) => Err(format!(
            "{unknown}: unknown member: the config holds no top-level member of this name"
        )),
        None => Ok(()),
    }
}

/// Refuse a merge patch that is no patch of a config document, with an
/// error that says what does not read.
///
/// A config document is a JSON object, and so is a patch of one: a patch
/// that is anything else would replace the whole document
/// ([`require_config_object`]). A top-level member that the typed
/// [`meerkat_core::Config`] does not hold is refused by name
/// ([`check_config_member_names`]), unless its value is `null`: applied, it
/// would be written into a stored document as a key the typed config does
/// not read, while a `null` removes a key and is the only way a caller can
/// take a stale key out of a stored document. `PATCH /config` and
/// `config/patch` (in the read of the body by its form), the MCP config
/// tool's patch and `rkat config patch` ask it.
pub fn check_config_patch(patch: &Value) -> Result<(), String> {
    let members = require_config_object(patch).map_err(|error| error.to_string())?;
    check_config_member_names(patched_member_names(members))
}

/// The member names a patch writes: every member but the ones it removes
/// with `null`.
fn patched_member_names(members: &serde_json::Map<String, Value>) -> impl Iterator<Item = &str> {
    members
        .iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(name, _)| name.as_str())
}

/// Read a config patch body by its form, into the patch and the generation
/// it expects.
///
/// The body is a merge patch of the config document (the direct form) or
/// `{patch, expected_generation}` (the wrapped form). The typed config has
/// no top-level member named `patch`, so a JSON object that holds one can
/// only be the wrapped form. It is read as that form alone, and its error
/// names the member that does not read. It is never taken whole as a direct
/// patch, which would apply the members `patch` and `expected_generation`
/// to the document and check no generation. The patch of either form is
/// checked as [`check_config_patch`] checks it.
///
/// The body is read from `body` itself, a JSON deserializer over the
/// request's text (the JSON reader over a text or a value: one that hands
/// out a raw JSON value), and an object that names a member twice is refused
/// (`duplicate field ...`): a JSON value read first keeps the last of the
/// two, which lets a second `expected_generation` take the generation check
/// away. `config/patch` reads its params with it, and `PATCH /config`
/// ([`crate::wire::RestPatchConfigRequest`]) reads its body the same way.
pub fn read_config_patch_body<'de, D>(body: D) -> Result<(Value, Option<u64>), D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error as _;

    let body = read_json_refusing_repeats(body)?;
    Ok(
        match ConfigPatchBody::read(body).map_err(D::Error::custom)? {
            ConfigPatchBody::Wrapped {
                patch,
                expected_generation,
            } => (patch, expected_generation),
            ConfigPatchBody::Direct(patch) => (patch, None),
        },
    )
}

/// Read a body's JSON value, refusing an object that names a member twice,
/// at any depth, with the error a typed reader gives for one
/// (``duplicate field `name` ``).
///
/// JSON gives a repeated member name no meaning, and `serde_json::Value`
/// keeps the last of the two. Read that way, the second `config` of a set
/// body would replace the first, and a second `expected_generation` would
/// take the generation check away.
///
/// The body's text is taken once, as a raw JSON value, and read twice. A
/// walk reads the member names of every object and discards every value: it
/// refuses a repeat and builds nothing (`refuse_repeated_members`). The
/// JSON reader then reads its own value from the same text, so a number is
/// read by the reader's own number handling, whatever number features it is
/// built with. The deserializer has to be one that hands out a raw JSON
/// value: the JSON reader over a text or over a value, or a wrapper that
/// passes the request on to one. Any other answers a type error.
pub(crate) fn read_json_refusing_repeats<'de, D>(deserializer: D) -> Result<Value, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error as _;

    let text = Box::<serde_json::value::RawValue>::deserialize(deserializer)?;
    parse_json_refusing_repeats(text.get()).map_err(D::Error::custom)
}

/// Parse one JSON value, rejecting repeated object member names at any depth.
/// Compare decoded names before converting to a value that keeps only the last
/// occurrence. Number handling remains that of the configured JSON reader.
pub fn parse_json_refusing_repeats(text: &str) -> Result<Value, serde_json::Error> {
    refuse_repeated_members(text)?;
    serde_json::from_str(text)
}

/// Refuse a JSON text in which an object names a member twice, at any depth.
///
/// A walk over the text: it reads every object's member names, compares
/// them as decoded, and discards every value. It builds no value, so what
/// the JSON reader makes of a number is no matter to it: a reader that hands
/// a number over as an object of its own is seen as an object with one name.
fn refuse_repeated_members(text: &str) -> Result<(), serde_json::Error> {
    struct Names;

    impl<'de> serde::de::DeserializeSeed<'de> for Names {
        type Value = ();

        fn deserialize<D>(self, deserializer: D) -> Result<(), D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            deserializer.deserialize_any(self)
        }
    }

    impl<'de> serde::de::Visitor<'de> for Names {
        type Value = ();

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a JSON value")
        }

        fn visit_bool<E>(self, _: bool) -> Result<(), E> {
            Ok(())
        }

        fn visit_i64<E>(self, _: i64) -> Result<(), E> {
            Ok(())
        }

        fn visit_u64<E>(self, _: u64) -> Result<(), E> {
            Ok(())
        }

        fn visit_f64<E>(self, _: f64) -> Result<(), E> {
            Ok(())
        }

        fn visit_str<E>(self, _: &str) -> Result<(), E> {
            Ok(())
        }

        fn visit_unit<E>(self) -> Result<(), E> {
            Ok(())
        }

        fn visit_none<E>(self) -> Result<(), E> {
            Ok(())
        }

        fn visit_some<D>(self, deserializer: D) -> Result<(), D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            deserializer.deserialize_any(self)
        }

        fn visit_seq<A>(self, mut items: A) -> Result<(), A::Error>
        where
            A: serde::de::SeqAccess<'de>,
        {
            while items.next_element_seed(Names)?.is_some() {}
            Ok(())
        }

        fn visit_map<A>(self, mut members: A) -> Result<(), A::Error>
        where
            A: serde::de::MapAccess<'de>,
        {
            use serde::de::Error as _;

            let mut names = std::collections::BTreeSet::new();
            while let Some(name) = members.next_key::<String>()? {
                if let Some(name) = names.replace(name) {
                    return Err(A::Error::custom(format!("duplicate field `{name}`")));
                }
                members.next_value_seed(Names)?;
            }
            Ok(())
        }
    }

    let mut text = serde_json::Deserializer::from_str(text);
    serde::de::DeserializeSeed::deserialize(Names, &mut text)
}

/// A config patch body read by its form ([`read_config_patch_body`]).
pub(crate) enum ConfigPatchBody {
    Wrapped {
        patch: Value,
        expected_generation: Option<u64>,
    },
    Direct(Value),
}

impl ConfigPatchBody {
    pub(crate) fn read(mut body: Value) -> Result<Self, String> {
        let wrapped = body.as_object_mut().and_then(|members| {
            members
                .remove("patch")
                .map(|patch| (patch, members.remove("expected_generation")))
        });
        let Some((patch, expected_generation)) = wrapped else {
            check_config_patch(&body)?;
            return Ok(Self::Direct(body));
        };
        let members = require_config_object(&patch).map_err(|error| format!("patch: {error}"))?;
        check_config_member_names(patched_member_names(members))
            .map_err(|error| format!("patch.{error}"))?;
        let expected_generation = match expected_generation {
            Some(generation) => Option::<u64>::deserialize(generation)
                .map_err(|error| format!("expected_generation: {error}"))?,
            None => None,
        };
        Ok(Self::Wrapped {
            patch,
            expected_generation,
        })
    }
}

/// The top-level member names the typed config reads: the list its own
/// `Deserialize` hands the deserializer it is read from. `None` when the
/// config is not read as a struct with a member list.
fn config_members() -> Option<&'static [&'static str]> {
    struct Members<'a>(&'a mut Option<&'static [&'static str]>);

    impl<'de> serde::Deserializer<'de> for Members<'_> {
        type Error = serde::de::value::Error;

        fn deserialize_any<V>(self, _visitor: V) -> Result<V::Value, Self::Error>
        where
            V: serde::de::Visitor<'de>,
        {
            Err(serde::de::Error::custom(
                "the config is not read as a struct",
            ))
        }

        fn deserialize_struct<V>(
            self,
            _name: &'static str,
            fields: &'static [&'static str],
            _visitor: V,
        ) -> Result<V::Value, Self::Error>
        where
            V: serde::de::Visitor<'de>,
        {
            *self.0 = Some(fields);
            Err(serde::de::Error::custom("member names read"))
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct newtype_struct seq tuple
            tuple_struct map enum identifier ignored_any
        }
    }

    let mut members = None;
    // The read stops at the member list: it hands back nothing but the list.
    if meerkat_core::Config::deserialize(Members(&mut members)).is_ok() {
        return None;
    }
    members
}

/// Parameters for the RPC `config/patch` method — RFC-7386 merge-patch
/// (bare patch or wrapped with an optimistic-concurrency generation).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConfigPatchParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_generation: Option<u64>,
}

#[cfg(all(test, feature = "schema"))]
mod tests {
    use super::*;

    #[test]
    fn config_contract_schema_matches_max_tokens_validation_floor()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = schemars::schema_for!(ConfigContractSchema);
        let schema_json = serde_json::to_value(schema)?;
        assert_eq!(
            schema_json
                .pointer("/properties/max_tokens/minimum")
                .and_then(serde_json::Value::as_u64),
            Some(1),
            "Config::validate rejects max_tokens == 0, so the public config-set schema must not advertise zero as valid"
        );
        Ok(())
    }

    #[test]
    fn config_write_refusal_keeps_its_wire_shape() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            serde_json::to_value(WireConfigWriteRefusal::GovernanceAdministrationRequired)?,
            serde_json::json!({ "type": "governance_administration_required" })
        );
        assert_eq!(
            serde_json::to_value(WireConfigWriteRefusal::ConfinementAdministrationRequired)?,
            serde_json::json!({ "type": "confinement_administration_required" })
        );
        Ok(())
    }

    /// The typed data of a refused declaration: its discriminator, the
    /// configuration key, and one code for each reason.
    #[test]
    fn config_declaration_refusal_keeps_its_wire_shape() -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::skills_config::SkillResourceRefusalReason as Reason;
        for (reason, code) in [
            (Reason::NoSkill, "no_skill"),
            (Reason::PluginRootNotAbsolute, "plugin_root_not_absolute"),
            (Reason::DocumentPathRefused, "document_path_refused"),
            (Reason::ListingNameTaken, "listing_name_taken"),
            (Reason::TooManySharedDocuments, "too_many_shared_documents"),
        ] {
            let refusal = WireConfigDeclarationRefusal::SkillResourceDeclarationRefused {
                key: "skills.resources.shared_documents[1]".to_string(),
                reason,
            };
            let wire = serde_json::json!({
                "type": "skill_resource_declaration_refused",
                "key": "skills.resources.shared_documents[1]",
                "reason": code,
            });
            assert_eq!(serde_json::to_value(&refusal)?, wire);
            assert_eq!(
                serde_json::from_value::<WireConfigDeclarationRefusal>(wire)?,
                refusal
            );
            assert_eq!(reason.as_str(), code);
        }
        Ok(())
    }

    /// The confinement section is described with its closed mode shapes, as
    /// it reads and as the host writes it.
    #[test]
    fn config_contract_schema_describes_the_confinement_section()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = serde_json::to_value(schemars::schema_for!(ConfigContractSchema))?;
        assert!(schema.pointer("/properties/confinement").is_some());
        let definitions = schema
            .get("$defs")
            .or_else(|| schema.get("definitions"))
            .ok_or("schema definitions")?;
        let modes = serde_json::to_string(
            definitions
                .get("LaunchConfinement")
                .ok_or("launch confinement definition")?,
        )?;
        for mode in ["trusted_host", "workspace", "custom"] {
            assert!(modes.contains(mode), "{mode} in {modes}");
        }
        let network = serde_json::to_string(
            definitions
                .get("WorkspaceNetwork")
                .ok_or("workspace network definition")?,
        )?;
        for access in ["denied", "unrestricted"] {
            assert!(network.contains(access), "{access} in {network}");
        }
        Ok(())
    }

    /// The governance section is described as it reads; its tier and
    /// assurance stay plain string enums for the generated SDK types.
    #[test]
    fn config_contract_schema_describes_the_governance_section()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = serde_json::to_value(schemars::schema_for!(ConfigContractSchema))?;
        assert!(schema.pointer("/properties/governance").is_some());
        let definitions = schema
            .get("$defs")
            .or_else(|| schema.get("definitions"))
            .ok_or("schema definitions")?;
        assert_eq!(
            definitions.pointer("/StockReviewTier/enum"),
            Some(&serde_json::json!(["r2", "r3"]))
        );
        assert_eq!(
            definitions.pointer("/StockConsentAssurance/enum"),
            Some(&serde_json::json!([
                "device_trusted",
                "person_authenticated"
            ]))
        );
        Ok(())
    }
}

/// How a config set body is read, by its form: the RPC `config/set`
/// parameters and the REST `PUT /config` body take the same two forms.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod set_body_tests {
    use super::ConfigSetParams;
    use crate::wire::rest::RestSetConfigRequest;
    use serde_json::{Value, json};

    /// A body as one door reads it: whether it read as the wrapped form, the
    /// config it would write and the generation it expects; or the reader's
    /// error text.
    type Read = Result<(bool, Value, Option<u64>), String>;

    /// The RPC parameters, read from a value as the handler reads them.
    fn rpc(body: &Value) -> Read {
        match serde_json::from_value::<ConfigSetParams>(body.clone()) {
            Ok(ConfigSetParams::Wrapped {
                config,
                expected_generation,
            }) => Ok((
                true,
                serde_json::to_value(config).unwrap(),
                expected_generation,
            )),
            Ok(ConfigSetParams::Direct(config)) => {
                Ok((false, serde_json::to_value(config).unwrap(), None))
            }
            Err(error) => Err(error.to_string()),
        }
    }

    /// The REST body, read from bytes as the JSON extractor reads them.
    fn rest(body: &Value) -> Read {
        match serde_json::from_slice::<RestSetConfigRequest>(body.to_string().as_bytes()) {
            Ok(RestSetConfigRequest::Wrapped {
                config,
                expected_generation,
            }) => Ok((
                true,
                serde_json::to_value(config).unwrap(),
                expected_generation,
            )),
            Ok(RestSetConfigRequest::Direct(config)) => {
                Ok((false, serde_json::to_value(config).unwrap(), None))
            }
            Err(error) => Err(error.to_string()),
        }
    }

    const DOORS: [(&str, fn(&Value) -> Read); 2] = [("config/set", rpc), ("PUT /config", rest)];

    /// A config that is not the default one.
    fn stated() -> Value {
        json!({"max_tokens": 4321})
    }

    /// The typed config a body that states [`stated`] writes.
    fn stated_config() -> Value {
        serde_json::to_value(
            serde_json::from_value::<meerkat_core::Config>(stated()).expect("the config types"),
        )
        .unwrap()
    }

    /// A body with a top-level `config` member is the wrapped form and
    /// nothing else. When that form does not type, the body is an error that
    /// names the member; it is never read as a direct config, which would
    /// ignore the `config` member and state every default.
    #[test]
    fn a_wrapped_body_that_does_not_type_is_an_error_and_never_a_direct_config() {
        let cases = [
            (
                json!({"config": {"max_tokens": "many"}}),
                "config.max_tokens",
            ),
            (
                json!({"config": {"rest": {"port": "eighty"}}}),
                "config.rest",
            ),
            (json!({"config": "not a config"}), "config"),
            (json!({"config": null}), "config"),
            (
                json!({"config": stated(), "expected_generation": "7"}),
                "expected_generation",
            ),
            (
                json!({"config": stated(), "expected_generation": -1}),
                "expected_generation",
            ),
            (
                json!({"expected_generation": 7.5, "config": stated()}),
                "expected_generation",
            ),
        ];
        for (door, read) in DOORS {
            for (body, member) in &cases {
                match read(body) {
                    Err(error) => assert!(
                        error.contains(member),
                        "{door}: {body}: the error names `{member}`: {error}"
                    ),
                    Ok((wrapped, config, expected_generation)) => panic!(
                        "{door}: {body}: read as a config to write (wrapped: {wrapped}, \
                         expected_generation: {expected_generation:?}, max_tokens: {})",
                        config["max_tokens"]
                    ),
                }
            }
        }
    }

    /// The released behavior of a body that types: a wrapped body states its
    /// config and the generation it expects, a direct body states the config
    /// and no generation.
    #[test]
    fn a_body_that_types_reads_as_its_form() {
        for (door, read) in DOORS {
            assert_eq!(
                read(&json!({"config": stated(), "expected_generation": 7})),
                Ok((true, stated_config(), Some(7))),
                "{door}: wrapped with a generation"
            );
            assert_eq!(
                read(&json!({"config": stated()})),
                Ok((true, stated_config(), None)),
                "{door}: wrapped without a generation"
            );
            assert_eq!(
                read(&json!({"config": stated(), "expected_generation": null})),
                Ok((true, stated_config(), None)),
                "{door}: wrapped with a null generation"
            );
            assert_eq!(
                read(&stated()),
                Ok((false, stated_config(), None)),
                "{door}: direct"
            );
        }
    }

    /// A direct body that does not type is an error, as it was, and the
    /// error names the member.
    #[test]
    fn a_direct_body_that_does_not_type_is_an_error_that_names_the_member() {
        for (door, read) in DOORS {
            for (body, member) in [
                (json!({"max_tokens": "many"}), "max_tokens"),
                (json!({"rest": {"port": "eighty"}}), "rest"),
                (json!("not a config"), "invalid type"),
                (json!(null), "invalid type"),
            ] {
                let error = read(&body).expect_err("a body that does not type");
                assert!(error.contains(member), "{door}: {body}: {error}");
            }
        }
    }

    /// A config is a JSON object. A body, or the `config` member of a
    /// wrapped body, that is a JSON array is an error: it is never read by
    /// position, which reads an empty array as a config of defaults and the
    /// first element of any other as the first section.
    #[test]
    fn a_body_or_a_config_member_that_is_an_array_is_an_error() {
        let cases = [
            (json!([]), "sequence"),
            (json!([{"model": "by position"}]), "sequence"),
            (json!({"config": []}), "config"),
            (json!({"config": [], "expected_generation": 7}), "config"),
            (json!({"config": [{"model": "by position"}]}), "config"),
        ];
        for (door, read) in DOORS {
            for (body, names) in &cases {
                match read(body) {
                    Err(error) => assert!(
                        error.contains(names),
                        "{door}: {body}: the error names `{names}`: {error}"
                    ),
                    Ok((wrapped, config, expected_generation)) => panic!(
                        "{door}: {body}: read as a config to write (wrapped: {wrapped}, \
                         expected_generation: {expected_generation:?}, agent.model: {})",
                        config["agent"]["model"]
                    ),
                }
            }
        }
    }

    /// A top-level member that the typed config does not hold is an error
    /// that names it, in a direct body and in the `config` member of a
    /// wrapped body: it is not skipped, which writes the default of the
    /// section the caller meant. An `expected_generation` beside a direct
    /// config is such a member: no form of the body gives it a check.
    #[test]
    fn a_top_level_member_the_config_does_not_hold_is_an_error_that_names_it() {
        let cases = [
            (json!({"agnt": {"model": "misspelled"}}), "agnt"),
            (json!({"max_tokens": 4321, "max_tokns": 1}), "max_tokns"),
            (
                json!({"max_tokens": 4321, "expected_generation": 7}),
                "expected_generation",
            ),
            (
                json!({"config": {"agnt": {"model": "misspelled"}}}),
                "config.agnt",
            ),
            (
                json!({"config": {"max_tokens": 4321, "generation": 7}, "expected_generation": 7}),
                "config.generation",
            ),
        ];
        for (door, read) in DOORS {
            for (body, member) in &cases {
                match read(body) {
                    Err(error) => assert!(
                        error.contains(member),
                        "{door}: {body}: the error names `{member}`: {error}"
                    ),
                    Ok((wrapped, config, expected_generation)) => panic!(
                        "{door}: {body}: read as a config to write (wrapped: {wrapped}, \
                         expected_generation: {expected_generation:?}, max_tokens: {})",
                        config["max_tokens"]
                    ),
                }
            }
        }
    }

    /// Two limits that stand. A wrapped body's other top-level members are
    /// ignored, so a read envelope sent back (its `generation` is not
    /// `expected_generation`) states its config and no generation to check.
    /// And only the top level of a config is checked for members it does
    /// not hold: a misspelled key inside a section is skipped.
    #[test]
    fn a_wrapped_bodys_other_members_and_a_misspelled_key_inside_a_section_are_skipped() {
        for (door, read) in DOORS {
            assert_eq!(
                read(&json!({
                    "config": stated(),
                    "generation": 7,
                    "realm_id": "team",
                    "instance_id": null,
                    "backend": "sqlite"
                })),
                Ok((true, stated_config(), None)),
                "{door}: a read envelope"
            );
            let mut misspelled = stated();
            misspelled["rest"] = json!({"prot": 9999});
            assert_eq!(
                read(&json!({"config": misspelled.clone()})),
                Ok((true, stated_config(), None)),
                "{door}: wrapped, a misspelled key inside a section"
            );
            assert_eq!(
                read(&misspelled),
                Ok((false, stated_config(), None)),
                "{door}: direct, a misspelled key inside a section"
            );
        }
    }

    /// The reader takes a top-level `config` member to mean the wrapped
    /// form, and refuses a top-level member the typed config does not hold.
    /// Both rest on the member names the config's own `Deserialize` states:
    /// the list is read, it holds the config's sections, and it holds no
    /// `config`. Every member a config writes is one it reads, so a config
    /// that was read from a server is accepted when it is sent back: the
    /// members of a written default config, and the four a default config
    /// leaves out when it writes.
    #[test]
    fn the_typed_config_has_no_top_level_config_member() {
        let members = super::config_members().expect("the config states its member names");
        for held in [
            "agent",
            "rest",
            "max_tokens",
            "governance",
            "confinement",
            "realm",
        ] {
            assert!(members.contains(&held), "{held} in {members:?}");
        }
        assert!(
            !members.contains(&"config"),
            "the typed config reads a top-level `config` member, so a body that holds one is \
             no longer the wrapped form alone: {members:?}"
        );
        let written = serde_json::to_value(meerkat_core::Config::default()).unwrap();
        for member in written.as_object().unwrap().keys() {
            assert!(
                members.contains(&member.as_str()),
                "the config writes `{member}` and does not read it: {members:?}"
            );
        }
    }

    /// A limit that stands, on every door: a section given as a JSON array
    /// inside a config is read by position by the config type itself, an
    /// empty one as the section's defaults.
    #[test]
    fn a_section_given_as_an_array_is_still_read_by_position() {
        for (door, read) in DOORS {
            let mut config = stated();
            config["retry"] = json!([]);
            assert_eq!(
                read(&config),
                Ok((false, stated_config(), None)),
                "{door}: direct"
            );
            assert_eq!(
                read(&json!({"config": config})),
                Ok((true, stated_config(), None)),
                "{door}: wrapped"
            );
        }
    }

    /// The two checks the doors share, in their own words: a config stated
    /// as JSON is a JSON object, and a top-level member name the config
    /// does not hold is refused by name.
    #[test]
    fn the_shared_checks_answer_in_one_wording() {
        assert_eq!(
            super::require_config_object(&json!([]))
                .unwrap_err()
                .to_string(),
            "invalid type: sequence, expected a config object"
        );
        assert_eq!(
            super::require_config_object(&json!(null))
                .unwrap_err()
                .to_string(),
            "invalid type: null, expected a config object"
        );
        assert_eq!(
            super::require_config_object(&stated())
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            ["max_tokens"]
        );
        assert_eq!(
            super::check_config_member_names(["agent", "agnt", "max_tokns"]),
            Err(
                "agnt: unknown member: the config holds no top-level member of this name"
                    .to_string()
            )
        );
        assert_eq!(
            super::check_config_member_names(["agent", "max_tokens", "realm"]),
            Ok(())
        );
        assert_eq!(super::check_config_member_names([]), Ok(()));
    }

    /// What the two types write is unchanged: the wrapped form as an object
    /// of its members, the direct form as the config itself.
    #[test]
    fn a_set_body_serializes_as_its_form() {
        let config: meerkat_core::Config = serde_json::from_value(stated()).unwrap();
        assert_eq!(
            serde_json::to_value(ConfigSetParams::Wrapped {
                config: config.clone(),
                expected_generation: Some(7),
            })
            .unwrap(),
            json!({"config": stated_config(), "expected_generation": 7})
        );
        assert_eq!(
            serde_json::to_value(RestSetConfigRequest::Wrapped {
                config: config.clone(),
                expected_generation: None,
            })
            .unwrap(),
            json!({"config": stated_config()})
        );
        assert_eq!(
            serde_json::to_value(ConfigSetParams::Direct(config.clone())).unwrap(),
            stated_config()
        );
        assert_eq!(
            serde_json::to_value(RestSetConfigRequest::Direct(config)).unwrap(),
            stated_config()
        );
    }
}
