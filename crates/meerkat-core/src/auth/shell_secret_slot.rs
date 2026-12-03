//! The named secret slots of shell commands.
//!
//! A host may grant a session named secret slots: environment variables its
//! shell commands are launched with, whose values are secrets. Only the names
//! are configuration, and only names are sent, recorded or shown.
//!
//! Meerkat keeps no slot value and adds no store for one. A value lives in a
//! secret store the host already has, and the host's custody
//! ([`ShellSecretSlotCustody`]) answers it by slot name each time a command
//! is launched. Which sessions receive which slots, and from which custody,
//! is the host's grant ([`ShellSecretSlotPolicy`]); a host that installs no
//! policy grants no slot, and no request for a session can name one.
//!
//! Every launch asks the custody again and never takes a value from the
//! caller or from the host's environment; a granted slot the custody has no
//! value for refuses the launch before a process exists
//! ([`ShellSecretSlotRefusal`]).
//!
//! A stored job or monitor names its session's slots by name only. The
//! output of a launch is redacted by exact text.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::connection::RealmId;

/// The environment variable every shell launch sets itself. No slot may take
/// its name.
const RESERVED_SLOT: &str = "PWD";

/// The name of a secret slot: the environment variable its value is launched
/// in. It is configuration and may be stored, sent and shown.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize)]
#[serde(transparent)]
pub struct ShellSecretSlotName(String);

/// A text that does not name a secret slot. It does not repeat the text: a
/// caller may have passed a value where a name belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "a secret slot is named by an environment variable name (letters, digits and \
     underscores, not starting with a digit) other than PWD"
)]
#[non_exhaustive]
pub struct ShellSecretSlotNameError;

impl ShellSecretSlotName {
    /// The slot `name` names: an environment variable name other than the
    /// one every launch sets itself.
    pub fn parse(name: &str) -> Result<Self, ShellSecretSlotNameError> {
        if crate::mcp_config::is_env_var_name(name) && name != RESERVED_SLOT {
            Ok(Self(name.to_owned()))
        } else {
            Err(ShellSecretSlotNameError)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ShellSecretSlotName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for ShellSecretSlotName {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let name = <String as serde::Deserialize<'de>>::deserialize(deserializer)?;
        Self::parse(&name).map_err(serde::de::Error::custom)
    }
}

/// The slot values resolved for one launch, by slot. `Debug` shows only the
/// names; there is no serialization.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ShellSecretSlotValues(BTreeMap<String, String>);

impl std::fmt::Debug for ShellSecretSlotValues {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map()
            .entries(self.0.keys().map(|name| (name, crate::redact::REDACTED)))
            .finish()
    }
}

impl ShellSecretSlotValues {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the value `slot` is launched with.
    pub fn insert(&mut self, slot: &ShellSecretSlotName, value: impl Into<String>) {
        self.0.insert(slot.as_str().to_owned(), value.into());
    }

    /// The slot names, in order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The `(slot, value)` pairs, for the launch that injects them and the
    /// redaction of its output.
    pub fn expose(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }
}

/// Why a session's granted secret slots were not resolved for a launch, or
/// why a host's policy did not answer for a session. Each is local and
/// typed, names no value, and comes before the command's process exists; no
/// value is ever taken from the caller or the host environment instead.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ShellSecretSlotRefusal {
    /// The session holds slots and nothing serves their custody.
    #[error("no secret-slot custody serves this session")]
    NoCustody,
    /// The custody holds no value for the slot.
    #[error("no secret is stored for slot '{slot}'")]
    NotStored { slot: ShellSecretSlotName },
    /// The custody, or the host's policy, could not answer. It says so by
    /// kind alone: the variant holds no text, so nothing a custody or a
    /// policy writes can reach a tool result, a build error or a record. A
    /// host that wants the cause logs it itself.
    #[error("the secret-slot custody is unavailable")]
    Unavailable,
}

impl ShellSecretSlotRefusal {
    /// The refusal's stable name, for a typed tool result.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::NoCustody => "no_custody",
            Self::NotStored { .. } => "not_stored",
            Self::Unavailable => "unavailable",
        }
    }

    /// The slot the refusal names, if it names one.
    pub fn slot(&self) -> Option<&ShellSecretSlotName> {
        match self {
            Self::NotStored { slot } => Some(slot),
            Self::NoCustody | Self::Unavailable => None,
        }
    }
}

/// The host's custody of slot values: what a shell launch asks for the
/// values of its session's granted slots.
///
/// The host implements it over a secret store it already has (its vault, its
/// own credential store, its process environment). A slot's name is all that
/// crosses: where the store keeps the value, and under which reference, is
/// the host's own knowledge. It is asked at every launch, with no caller in
/// hand, so a rotated value is the next launch's value. A custody that cannot
/// answer says so by kind alone ([`ShellSecretSlotRefusal::Unavailable`]).
///
/// On wasm32 the answer's future is not `Send`, like the futures of the
/// other store traits of this crate there.
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait ShellSecretSlotCustody: Send + Sync {
    /// The values `slots` launch with, read now. Every slot has a value or
    /// the launch is refused ([`ShellSecretSlotRefusal::NotStored`] names
    /// the slot); nothing is read for an empty set.
    async fn resolve(
        &self,
        slots: &BTreeSet<ShellSecretSlotName>,
    ) -> Result<ShellSecretSlotValues, ShellSecretSlotRefusal>;
}

/// Who a session is, as far as a host's slot policy judges it: only facts
/// the host itself stamped. No name that a session, its model, a caller of a
/// surface or a spawn request chose is in it, in a field or in its `Debug`
/// text, so no grant can rest on one.
///
/// A mob member's binding (its mob, its profile, its identity name) is not
/// here: the build does not hold a typed fact of how the mob came to be or
/// of who made the spawn, and without that fact those three are names a
/// spawn or a mob create supplied. Grants by mob wait for that fact to
/// reach the build; the type is non-exhaustive so it can be added.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct ShellSecretSlotSubject<'a> {
    /// The realm the session is built in, when it has one: the host's own
    /// realm for the build.
    pub realm: Option<&'a RealmId>,
    /// The session, by the id the host minted for it.
    pub session_id: &'a crate::types::SessionId,
}

impl<'a> ShellSecretSlotSubject<'a> {
    pub fn new(realm: Option<&'a RealmId>, session_id: &'a crate::types::SessionId) -> Self {
        Self { realm, session_id }
    }
}

/// What a host grants one session: the named slots its shell commands
/// receive and the custody that answers their values.
///
/// `Debug` shows the slot names only.
#[derive(Clone)]
#[non_exhaustive]
pub struct ShellSecretSlotGrant {
    /// The slots, by name. A grant of no slot is no grant.
    pub slots: BTreeSet<ShellSecretSlotName>,
    /// The custody every launch of the session asks for these slots' values.
    pub custody: Arc<dyn ShellSecretSlotCustody>,
}

impl ShellSecretSlotGrant {
    pub fn new(
        slots: BTreeSet<ShellSecretSlotName>,
        custody: Arc<dyn ShellSecretSlotCustody>,
    ) -> Self {
        Self { slots, custody }
    }
}

impl std::fmt::Debug for ShellSecretSlotGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellSecretSlotGrant")
            .field("slots", &self.slots)
            .finish_non_exhaustive()
    }
}

/// A host's decision of which named secret slots a session's shell commands
/// receive, and from which custody.
///
/// The host grants slots by who the session is; no build request names one.
/// It is asked at every build of a session (a create, a resume, a rebuild
/// after a restart, a fork child's build), so its answer is never stored
/// with the session: neither a stored name nor a restored session is a
/// grant. It hands over names and a custody only: the values stay in the
/// host's store and are read at each launch.
pub trait ShellSecretSlotPolicy: Send + Sync {
    /// The grant for `subject`, or `None`: a session that receives no slot
    /// and launches as every session did before slots. A refusal refuses the
    /// build of that session and nothing else.
    fn grant_for(
        &self,
        subject: &ShellSecretSlotSubject<'_>,
    ) -> Result<Option<ShellSecretSlotGrant>, ShellSecretSlotRefusal>;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// A synthetic value no row of this module may show.
    const CANARY: &str = "slot-custody-canary-7c2e";

    fn slot(name: &str) -> ShellSecretSlotName {
        ShellSecretSlotName::parse(name).expect("slot name")
    }

    /// A host's store for the rows: values by slot name.
    struct HostStore(BTreeMap<String, String>);

    #[async_trait::async_trait]
    impl ShellSecretSlotCustody for HostStore {
        async fn resolve(
            &self,
            slots: &BTreeSet<ShellSecretSlotName>,
        ) -> Result<ShellSecretSlotValues, ShellSecretSlotRefusal> {
            let mut values = ShellSecretSlotValues::new();
            for slot in slots {
                match self.0.get(slot.as_str()) {
                    Some(value) => values.insert(slot, value.clone()),
                    None => return Err(ShellSecretSlotRefusal::NotStored { slot: slot.clone() }),
                }
            }
            Ok(values)
        }
    }

    #[test]
    fn a_slot_is_named_by_an_environment_variable_name_and_the_refusal_repeats_nothing() {
        assert_eq!(slot("ROW_SLOT").as_str(), "ROW_SLOT");
        for refused in [
            "",
            "1SLOT",
            "ROW-SLOT",
            "PWD",
            "ROW_SLOT=slot-custody-canary-7c2e",
        ] {
            let error = ShellSecretSlotName::parse(refused).expect_err("not a slot name");
            assert!(
                !error.to_string().contains(CANARY),
                "the refusal repeats the text it was given"
            );
        }
        assert!(
            serde_json::from_value::<ShellSecretSlotName>(serde_json::json!("ROW-SLOT")).is_err(),
            "a stored or sent name is checked when it is read"
        );
        assert_eq!(
            serde_json::to_value(slot("ROW_SLOT")).expect("serialize"),
            serde_json::json!("ROW_SLOT")
        );
    }

    #[tokio::test]
    async fn a_hosts_custody_answers_every_slot_or_refuses_by_name_and_no_text_shows_a_value() {
        let custody = HostStore(BTreeMap::from([(
            "ROW_SLOT_A".to_owned(),
            CANARY.to_owned(),
        )]));
        let granted = BTreeSet::from([slot("ROW_SLOT_B"), slot("ROW_SLOT_A")]);

        let refusal = custody
            .resolve(&granted)
            .await
            .expect_err("one slot has no value");
        assert_eq!(
            refusal,
            ShellSecretSlotRefusal::NotStored {
                slot: slot("ROW_SLOT_B")
            }
        );
        assert_eq!(refusal.kind(), "not_stored");
        assert_eq!(refusal.slot(), Some(&slot("ROW_SLOT_B")));
        assert!(!refusal.to_string().contains(CANARY));

        let custody = HostStore(BTreeMap::from([
            ("ROW_SLOT_A".to_owned(), CANARY.to_owned()),
            ("ROW_SLOT_B".to_owned(), format!("{CANARY}-second")),
        ]));
        let values = custody.resolve(&granted).await.expect("resolved");
        assert_eq!(
            values.names().collect::<Vec<_>>(),
            ["ROW_SLOT_A", "ROW_SLOT_B"]
        );
        assert_eq!(
            values.expose().collect::<Vec<_>>(),
            [
                ("ROW_SLOT_A", CANARY),
                ("ROW_SLOT_B", "slot-custody-canary-7c2e-second")
            ]
        );
        let grant = ShellSecretSlotGrant::new(granted, Arc::new(custody));
        let shown = format!("{values:?} {grant:?}");
        assert!(
            !shown.contains(CANARY),
            "the Debug text of the values or of the grant holds a value"
        );
        assert!(
            shown.contains("ROW_SLOT_A") && shown.contains("ROW_SLOT_B"),
            "the Debug texts name the slots: {shown}"
        );
    }
}
