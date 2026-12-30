//! What a host's configuration documents state about the WorkGraph
//! attention weighing ledger and claim policies.
//!
//! A host uses the `[tools]` table of a configuration document to state
//! whether it opted in to the ledger
//! (`workgraph_attention_ledger_enabled`) and where it keeps the ledger's
//! continuity witness (`workgraph_attention_continuity_witness_dir`). It
//! can also specify the default duration of a new claim and how long a
//! claim can go without progress before an operational read flags it
//! (`workgraph_default_claim_lease_seconds`, `workgraph_stale_after_seconds`).
//! [`WorkGraphAttentionHostKeys`] reads these settings from the document
//! itself. The typed [`crate::Config`] ignores them on load and omits
//! them when serialized.
//!
//! Where they are kept and read:
//!
//! - A realm's documents answer them through
//!   [`crate::EffectiveConfigReader::workgraph_attention_host_keys`], which
//!   layers the raw documents of the realm's chain, the head last.
//! - A [`crate::FileConfigStore`] keeps them across a full replace of its
//!   document, and a patch edits the document itself, so it keeps them too
//!   and can set or remove them.
//! - A store that holds no document (a [`crate::MemoryConfigStore`]) has
//!   nowhere to keep them, and a realm source that gives no raw documents
//!   answers none.
//!
//! The WorkGraph service applies the validated settings at host start.

use std::path::PathBuf;

use crate::config::ConfigError;

/// A host's document-only WorkGraph settings. The default leaves the
/// attention ledger off and both claim policy intervals unset.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkGraphAttentionHostKeys {
    /// Whether the host opted in to the ledger: `true` only when the
    /// document sets the key to `true`.
    pub ledger_enabled: bool,
    /// The directory of the ledger's continuity witness, as written: an
    /// absolute path of a directory that exists and lies outside the
    /// host's state root. There is no default, and this crate does not
    /// resolve or check it.
    pub continuity_witness_dir: Option<PathBuf>,
    default_claim_lease_seconds: Option<u64>,
    stale_after_seconds: Option<u64>,
}

impl WorkGraphAttentionHostKeys {
    /// The table of a configuration document that holds the host keys.
    pub const TABLE: &'static str = "tools";
    /// The key of the opt-in: a boolean.
    pub const LEDGER_ENABLED: &'static str = "workgraph_attention_ledger_enabled";
    /// The key of the continuity witness directory: a path.
    pub const CONTINUITY_WITNESS_DIR: &'static str = "workgraph_attention_continuity_witness_dir";

    /// A default lease for new ordinary claims that specify no duration or expiry.
    pub const DEFAULT_CLAIM_LEASE_SECONDS: &'static str = "workgraph_default_claim_lease_seconds";
    /// The evidence inactivity interval for a stale reading.
    pub const STALE_AFTER_SECONDS: &'static str = "workgraph_stale_after_seconds";
    /// The maximum relative WorkGraph claim lease and inactivity interval.
    pub const MAX_INTERVAL_SECONDS: u64 = 365 * 24 * 60 * 60;
    pub(crate) const NAMES: [&'static str; 4] = [
        Self::LEDGER_ENABLED,
        Self::CONTINUITY_WITNESS_DIR,
        Self::DEFAULT_CLAIM_LEASE_SECONDS,
        Self::STALE_AFTER_SECONDS,
    ];

    /// A validated duration, if explicitly configured.
    pub fn default_claim_lease_seconds(&self) -> Option<u64> {
        self.default_claim_lease_seconds
    }

    /// A validated evidence inactivity interval, if explicitly configured.
    pub fn stale_after_seconds(&self) -> Option<u64> {
        self.stale_after_seconds
    }

    /// Read the host keys from one parsed document. A key the document does
    /// not state keeps its default. Require a boolean for the opt-in, a
    /// string for the directory and bounded positive integers for intervals.
    /// Invalid values produce an error naming the key.
    pub fn from_document(document: &toml::Value) -> Result<Self, ConfigError> {
        let mut keys = Self::default();
        keys.layer_document(document)?;
        Ok(keys)
    }

    /// [`Self::from_document`] for a document's text.
    pub fn from_toml_str(content: &str) -> Result<Self, ConfigError> {
        let document: toml::Table = toml::from_str(content).map_err(ConfigError::from)?;
        Self::from_document(&toml::Value::Table(document))
    }

    /// Layer `document` over these by presence: a key the document states
    /// wins whatever its value (an explicit `false` turns an inherited
    /// opt-in off), and a key it does not state is left as it was.
    pub fn layer_document(&mut self, document: &toml::Value) -> Result<(), ConfigError> {
        let Some(tools) = document.get(Self::TABLE).and_then(toml::Value::as_table) else {
            return Ok(());
        };
        if let Some(value) = tools.get(Self::LEDGER_ENABLED) {
            self.ledger_enabled = value
                .clone()
                .try_into::<bool>()
                .map_err(|error| key_error(Self::LEDGER_ENABLED, error.message()))?;
        }
        if let Some(value) = tools.get(Self::CONTINUITY_WITNESS_DIR) {
            self.continuity_witness_dir = Some(
                value
                    .clone()
                    .try_into::<PathBuf>()
                    .map_err(|error| key_error(Self::CONTINUITY_WITNESS_DIR, error.message()))?,
            );
        }
        for (name, interval) in [
            (
                Self::DEFAULT_CLAIM_LEASE_SECONDS,
                &mut self.default_claim_lease_seconds,
            ),
            (Self::STALE_AFTER_SECONDS, &mut self.stale_after_seconds),
        ] {
            if let Some(value) = tools.get(name) {
                let seconds = value
                    .as_integer()
                    .and_then(|seconds| u64::try_from(seconds).ok())
                    .filter(|seconds| (1..=Self::MAX_INTERVAL_SECONDS).contains(seconds))
                    .ok_or_else(|| {
                        key_error(
                            name,
                            &format!(
                                "expected an integer between 1 and {}",
                                Self::MAX_INTERVAL_SECONDS
                            ),
                        )
                    })?;
                *interval = Some(seconds);
            }
        }
        Ok(())
    }

    /// The first of the host keys that a configuration sent as JSON names in
    /// its `tools` object, whatever value it gives the key (`false` and
    /// `null` included): naming it is stating it.
    ///
    /// The typed configuration has no such members and drops them without a
    /// word, so a writer that cannot carry the keys reads this from what
    /// was sent, before it is typed, and refuses
    /// ([`Self::full_replace_refusal`], [`Self::no_document_refusal`]).
    pub fn named_in_json(config: &serde_json::Value) -> Option<&'static str> {
        let tools = config.get(Self::TABLE)?.as_object()?;
        Self::NAMES.into_iter().find(|key| tools.contains_key(*key))
    }

    /// [`Self::named_in_json`] for a configuration sent as a document.
    pub fn named_in_document(document: &toml::Value) -> Option<&'static str> {
        let tools = document.get(Self::TABLE)?.as_table()?;
        Self::NAMES.into_iter().find(|key| tools.contains_key(*key))
    }

    /// What a full replace of the configuration answers for a payload that
    /// names `key`, on or off: a full replace writes the typed
    /// configuration, which cannot state the key, and keeps what the
    /// document states. The key is set, changed and removed by patch.
    pub fn full_replace_refusal(key: &str) -> String {
        format!(
            "{table}.{key} cannot be stated by a full replace of the configuration: a full \
             replace keeps what the document states for it, and the key is set, changed and \
             removed by patch. Remove {table}.{key} from the payload",
            table = Self::TABLE
        )
    }

    /// What a store that holds no document answers for a patch that names
    /// `key`: it has nowhere to keep it.
    pub fn no_document_refusal(key: &str) -> String {
        format!(
            "{table}.{key} cannot be kept by this configuration store: it holds no document, \
             and the key lives only in a configuration document",
            table = Self::TABLE
        )
    }

    /// What a writer says where a patch changed `key`, set or removed: a
    /// host reads these keys when it starts, so one that is running goes
    /// on as it started. The answer of a configuration write does not show
    /// the keys; this is the one line that says when the write is obeyed.
    pub fn next_start_note(key: &str) -> String {
        format!(
            "{table}.{key} was changed in the configuration document by a patch. A host reads \
             it when it starts: a host that is running obeys this change at its next start",
            table = Self::TABLE
        )
    }
}

fn key_error(key: &str, message: &str) -> ConfigError {
    ConfigError::from(<toml::de::Error as serde::de::Error>::custom(format!(
        "{}.{key}: {message}",
        WorkGraphAttentionHostKeys::TABLE
    )))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::Config;

    const ENABLED: &str = WorkGraphAttentionHostKeys::LEDGER_ENABLED;
    const WITNESS: &str = WorkGraphAttentionHostKeys::CONTINUITY_WITNESS_DIR;

    fn keys_of(content: &str) -> WorkGraphAttentionHostKeys {
        WorkGraphAttentionHostKeys::from_toml_str(content).unwrap()
    }

    #[test]
    fn host_workgraph_intervals_are_optional_layered_and_bounded() {
        type Keys = WorkGraphAttentionHostKeys;
        let lease = Keys::DEFAULT_CLAIM_LEASE_SECONDS;
        let stale = Keys::STALE_AFTER_SECONDS;
        let mut keys = keys_of("");
        assert_eq!(keys.default_claim_lease_seconds(), None);
        assert_eq!(keys.stale_after_seconds(), None);
        for name in [lease, stale] {
            for bad in ["0", "-1", "31536001", "1.0", "true", "'120'"] {
                let error = Keys::from_toml_str(&format!("[tools]\n{name} = {bad}"))
                    .expect_err("invalid interval");
                assert!(error.to_string().contains(name));
            }
            assert_eq!(
                Keys::named_in_json(&serde_json::json!({"tools":{name:null}})),
                Some(name)
            );
            let layer: toml::Value = toml::from_str(&format!("[tools]\n{name} = 1")).unwrap();
            assert_eq!(Keys::named_in_document(&layer), Some(name));
            keys.layer_document(&layer).unwrap();
        }
        let override_lease: toml::Value =
            toml::from_str(&format!("[tools]\n{lease} = 31536000")).unwrap();
        keys.layer_document(&override_lease).unwrap();
        assert_eq!(
            keys.default_claim_lease_seconds(),
            Some(Keys::MAX_INTERVAL_SECONDS)
        );
        assert_eq!(keys.stale_after_seconds(), Some(1));
        assert!(!keys.ledger_enabled);
    }

    /// The opt-in is off unless a `[tools]` table sets it to `true`, an
    /// explicit off reads as the absent key does, and it is a key of its
    /// own: it does not turn the WorkGraph tools on and names no directory.
    #[test]
    fn the_opt_in_is_read_from_the_document_and_is_off_unless_set() {
        assert_eq!(keys_of(""), WorkGraphAttentionHostKeys::default());
        assert!(!WorkGraphAttentionHostKeys::default().ledger_enabled);
        assert!(!keys_of("[tools]\n").ledger_enabled);
        assert!(!keys_of(&format!("[tools]\n{ENABLED} = false\n")).ledger_enabled);
        assert!(!keys_of("[tools]\nworkgraph_enabled = true\n").ledger_enabled);

        let on = keys_of(&format!("[tools]\n{ENABLED} = true\n"));
        assert!(on.ledger_enabled);
        assert_eq!(on.continuity_witness_dir, None);

        // Only a boolean is the key's value: no word is read as on or off.
        for not_a_boolean in ["\"on\"", "1", "\"true\""] {
            let error = WorkGraphAttentionHostKeys::from_toml_str(&format!(
                "[tools]\n{ENABLED} = {not_a_boolean}\n"
            ))
            .expect_err("refused");
            assert!(
                error.to_string().contains(ENABLED),
                "the refusal names the key: {error}"
            );
        }
    }

    /// The witness directory has no default and is carried as written: a
    /// path and nothing else, not resolved here. It is a key of its own:
    /// naming it does not opt in.
    #[test]
    fn the_witness_directory_is_read_from_the_document_as_written() {
        assert_eq!(keys_of("").continuity_witness_dir, None);
        let set = keys_of(&format!("[tools]\n{WITNESS} = \"/var/lib/witness\"\n"));
        assert_eq!(
            set.continuity_witness_dir,
            Some(PathBuf::from("/var/lib/witness"))
        );
        assert!(!set.ledger_enabled, "the directory does not opt in");
        let relative = keys_of(&format!("[tools]\n{WITNESS} = \"witness\"\n"));
        assert_eq!(
            relative.continuity_witness_dir,
            Some(PathBuf::from("witness")),
            "carried as written"
        );
        let error =
            WorkGraphAttentionHostKeys::from_toml_str(&format!("[tools]\n{WITNESS} = true\n"))
                .expect_err("a path is a string");
        assert!(error.to_string().contains(WITNESS), "{error}");
    }

    /// A later layer that does not name a key keeps it; one that names it
    /// wins, an explicit off included.
    #[test]
    fn a_later_document_wins_only_for_the_keys_it_states() {
        let layer = |keys: &mut WorkGraphAttentionHostKeys, content: &str| {
            let document: toml::Table = toml::from_str(content).unwrap();
            keys.layer_document(&toml::Value::Table(document)).unwrap();
        };
        let mut keys = WorkGraphAttentionHostKeys::default();
        layer(
            &mut keys,
            &format!("[tools]\n{ENABLED} = true\n{WITNESS} = \"/witness/a\"\n"),
        );
        layer(&mut keys, "[tools]\nworkgraph_enabled = true\n");
        layer(&mut keys, "[agent]\nmax_turns = 3\n");
        assert!(
            keys.ledger_enabled,
            "a layer that does not name it keeps it"
        );
        assert_eq!(
            keys.continuity_witness_dir,
            Some(PathBuf::from("/witness/a"))
        );

        layer(&mut keys, &format!("[tools]\n{WITNESS} = \"/witness/b\"\n"));
        assert!(keys.ledger_enabled);
        assert_eq!(
            keys.continuity_witness_dir,
            Some(PathBuf::from("/witness/b"))
        );

        layer(&mut keys, &format!("[tools]\n{ENABLED} = false\n"));
        assert!(!keys.ledger_enabled, "a layer that names it wins");
        assert_eq!(
            keys.continuity_witness_dir,
            Some(PathBuf::from("/witness/b")),
            "the opt-in's layer leaves the directory"
        );
    }

    /// A payload names a key by holding it in its `tools` table, whatever
    /// value it gives it; another table, another key of that table and a
    /// `tools` that is no table name nothing. Both refusals name the key.
    #[test]
    fn a_payload_names_a_key_by_holding_it_whatever_its_value() {
        use serde_json::json;
        type Keys = WorkGraphAttentionHostKeys;

        for (key, value) in [
            (ENABLED, json!(true)),
            (ENABLED, json!(false)),
            (ENABLED, json!(null)),
            (ENABLED, json!("on")),
            (WITNESS, json!("/var/lib/witness")),
            (WITNESS, json!(null)),
        ] {
            let payload = json!({
                "max_tokens": 1,
                "tools": {"workgraph_enabled": true, key: value},
            });
            assert_eq!(Keys::named_in_json(&payload), Some(key), "{payload}");
        }
        for payload in [
            json!({}),
            json!({"tools": {}}),
            json!({"tools": {"workgraph_enabled": true}}),
            json!({"tools": null}),
            json!({"tools": [ENABLED]}),
            json!({"agent": {ENABLED: true}}),
            json!({ENABLED: true}),
        ] {
            assert_eq!(Keys::named_in_json(&payload), None, "{payload}");
        }

        let document = |content: &str| toml::Value::Table(toml::from_str(content).unwrap());
        for (key, line) in [
            (ENABLED, format!("{ENABLED} = false")),
            (ENABLED, format!("{ENABLED} = true")),
            (WITNESS, format!("{WITNESS} = \"/var/lib/witness\"")),
        ] {
            assert_eq!(
                Keys::named_in_document(&document(&format!("[tools]\n{line}\n"))),
                Some(key),
                "{line}"
            );
            assert_eq!(
                Keys::named_in_document(&document(&format!("[agent]\n{line}\n"))),
                None,
                "{line}"
            );
        }
        assert_eq!(Keys::named_in_document(&document("")), None);

        for key in [ENABLED, WITNESS] {
            let replace = Keys::full_replace_refusal(key);
            assert!(
                replace.contains(&format!("tools.{key}")) && replace.contains("by patch"),
                "{replace}"
            );
            assert!(
                Keys::no_document_refusal(key).contains(&format!("tools.{key}")),
                "{key}"
            );
        }
    }

    /// The typed model does not carry the keys: a document that holds them
    /// loads as one that does not, and what the model writes never holds
    /// them.
    #[test]
    fn the_typed_model_neither_reads_nor_writes_the_keys() {
        let content = format!(
            "[tools]\nworkgraph_enabled = true\n{ENABLED} = true\n{WITNESS} = \"/witness\"\n"
        );
        let loaded: Config = toml::from_str(&content).unwrap();
        let without: Config = toml::from_str("[tools]\nworkgraph_enabled = true\n").unwrap();
        let written = toml::to_string_pretty(&loaded).unwrap();
        assert_eq!(written, toml::to_string_pretty(&without).unwrap());
        assert!(!written.contains(ENABLED) && !written.contains(WITNESS));
        assert_eq!(
            serde_json::to_value(&loaded).unwrap(),
            serde_json::to_value(&without).unwrap(),
            "what a configuration read sends holds neither key"
        );
        let mut layered = Config::default();
        layered.merge_toml_str(&content).unwrap();
        assert!(layered.tools.workgraph_enabled);
        assert!(!toml::to_string(&layered).unwrap().contains(ENABLED));
    }
}
