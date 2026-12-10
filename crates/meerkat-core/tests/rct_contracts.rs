#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use meerkat_core::{
    CommsRuntimeConfig, CommsRuntimeMode, Config, ConfigDelta, ConfigScope, ConfigStore,
    SecurityMode, SystemPromptConfig, ToolCallView, ToolResult,
};
use serde_json::json;

#[test]
fn test_tool_call_view_parse_args_contract() -> Result<(), Box<dyn std::error::Error>> {
    #[derive(serde::Deserialize)]
    struct Args {
        #[allow(dead_code)]
        a: i32,
    }

    let args = json!({ "a": "not-an-int" });
    let raw = serde_json::value::RawValue::from_string(args.to_string())?;
    let call = meerkat_core::types::ToolCallView {
        id: "test-1",
        name: "tool",
        args: &raw,
    };

    let parsed: Result<Args, _> = call.parse_args();
    assert!(parsed.is_err(), "type mismatch should fail to parse");
    Ok(())
}

#[test]
fn test_agent_factory_config_contract() {
    let config = Config::default();
    // Core embeds no provider data: per-provider defaults are empty and
    // resolve through the injected catalog (meerkat-models) at build time.
    assert!(config.models.anthropic.is_empty());
    assert!(config.models.openai.is_empty());
    assert!(config.models.gemini.is_empty());
    assert!(config.resolved_max_tokens() > 0);
    assert!(!config.shell.program.is_empty());
    assert!(!config.tools.builtins_enabled);
    assert!(!config.tools.shell_enabled);
    assert_eq!(config.comms.mode, CommsRuntimeMode::Inproc);
    assert!(config.agent.tool_instructions.is_none());
}

#[test]
fn test_shell_allowlist_backward_compat() -> Result<(), Box<dyn std::error::Error>> {
    let toml_str = r#"
[shell]
allowlist = ["git *", "ls -la"]
"#;
    let config: Config = toml::from_str(toml_str)?;
    assert_eq!(config.shell.security_mode, SecurityMode::AllowList);
    assert_eq!(
        config.shell.security_patterns,
        vec!["git *".to_string(), "ls -la".to_string()]
    );
    Ok(())
}

#[test]
fn test_shell_max_output_chars_parses_and_defaults() -> Result<(), Box<dyn std::error::Error>> {
    let config: Config = toml::from_str("[shell]\nmax_output_chars = 1234\n")?;
    assert_eq!(config.shell.max_output_chars, 1234);
    // A config written before the key existed keeps the default.
    let config: Config = toml::from_str("[shell]\ntimeout_secs = 5\n")?;
    assert_eq!(config.shell.timeout_secs, 5);
    assert_eq!(
        config.shell.max_output_chars,
        meerkat_core::config::DEFAULT_SHELL_MAX_OUTPUT_CHARS
    );
    assert_eq!(Config::default().shell.max_output_chars, 40_000);
    Ok(())
}

#[test]
fn test_config_env_contract() -> Result<(), Box<dyn std::error::Error>> {
    let env = std::collections::HashMap::from([
        ("RKAT_MODEL".to_string(), "env-model".to_string()),
        (
            "RKAT_ANTHROPIC_API_KEY".to_string(),
            "rkat-secret".to_string(),
        ),
        (
            "ANTHROPIC_API_KEY".to_string(),
            "anthropic-secret".to_string(),
        ),
    ]);

    let mut config = Config::default();
    config.apply_env_overrides_from(|key| env.get(key).cloned())?;
    assert_eq!(config.agent.model, Config::default().agent.model);
    // Plan §6.9 deleted the `config.provider = ProviderConfig::X { api_key }`
    // mutable sink. apply_env_overrides_from is a no-op; this test now
    // just verifies the call doesn't panic and the model default is
    // preserved. RKAT_* env precedence for credentials is verified
    // end-to-end by the resolver registry integration tests.
    Ok(())
}

#[test]
fn test_resume_metadata_contract() -> Result<(), Box<dyn std::error::Error>> {
    let metadata = meerkat_core::SessionMetadata {
        model_fallback: None,
        schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
        model: "claude-test".to_string(),
        max_tokens: 1234,
        structured_output_retries: 2,
        provider: meerkat_core::Provider::Anthropic,
        self_hosted_server_id: None,
        provider_params: None,
        tooling: meerkat_core::SessionTooling {
            builtins: meerkat_core::ToolCategoryOverride::Enable,
            shell: meerkat_core::ToolCategoryOverride::Enable,
            comms: meerkat_core::ToolCategoryOverride::Disable,
            mob: meerkat_core::ToolCategoryOverride::Disable,
            memory: meerkat_core::ToolCategoryOverride::Disable,
            schedule: meerkat_core::ToolCategoryOverride::Inherit,
            workgraph: meerkat_core::ToolCategoryOverride::Inherit,
            image_generation: meerkat_core::ToolCategoryOverride::Disable,
            web_search: meerkat_core::ToolCategoryOverride::Disable,
            tool_access_policy: None,
            spawn_tool_access_policy: None,
            application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
            active_skills: None,
            grant_gated: Default::default(),
        },
        keep_alive: true,
        comms_name: Some("agent-a".to_string()),
        peer_meta: None,
        realm_id: None,
        instance_id: None,
        backend: None,
        config_generation: None,
        auth_binding: None,
        mob_member_binding: Some(meerkat_core::MobMemberBinding {
            mob_id: "team".to_string(),
            role: "reviewer".to_string(),
            member: "alice".to_string(),
        }),
    };

    let json = serde_json::to_value(&metadata)?;
    let parsed: meerkat_core::SessionMetadata = serde_json::from_value(json)?;
    assert_eq!(parsed.model, "claude-test");
    assert_eq!(parsed.max_tokens, 1234);
    assert_eq!(parsed.provider, meerkat_core::Provider::Anthropic);
    assert_eq!(
        parsed.tooling.shell,
        meerkat_core::ToolCategoryOverride::Enable
    );
    assert_eq!(parsed.comms_name.as_deref(), Some("agent-a"));
    assert_eq!(parsed.mob_member_binding, metadata.mob_member_binding);

    // Back-read safety: a row written before `mob_member_binding` existed (the
    // field absent from JSON) must deserialize as `None`.
    let mut legacy = serde_json::to_value(&metadata)?;
    legacy
        .as_object_mut()
        .expect("metadata is a JSON object")
        .remove("mob_member_binding");
    let legacy_parsed: meerkat_core::SessionMetadata = serde_json::from_value(legacy)?;
    assert_eq!(legacy_parsed.mob_member_binding, None);
    Ok(())
}

#[test]
fn test_comms_runtime_contract() -> Result<(), Box<dyn std::error::Error>> {
    let config = CommsRuntimeConfig::default();
    assert_eq!(config.mode, CommsRuntimeMode::Inproc);
    assert!(config.address.is_none());

    let encoded = serde_json::to_value(&config)?;
    let decoded: CommsRuntimeConfig = serde_json::from_value(encoded)?;
    assert_eq!(decoded, config);
    Ok(())
}

#[test]
fn test_error_mapping_contract() {
    let err = meerkat_core::ToolError::not_found("tool-missing");
    let message = format!("{err}");
    assert!(message.contains("tool-missing"));
}

#[test]
fn test_config_scope_contract() -> Result<(), Box<dyn std::error::Error>> {
    let scope = ConfigScope::Global;
    let encoded = serde_json::to_value(scope)?;
    assert_eq!(encoded, json!("global"));
    let decoded: ConfigScope = serde_json::from_value(encoded)?;
    assert_eq!(decoded, ConfigScope::Global);
    Ok(())
}

#[tokio::test]
async fn test_config_store_contract() -> Result<(), Box<dyn std::error::Error>> {
    struct MemoryStore {
        config: tokio::sync::Mutex<Config>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::ConfigStore for MemoryStore {
        async fn get(&self) -> Result<Config, meerkat_core::config::ConfigError> {
            Ok(self.config.lock().await.clone())
        }

        async fn set(&self, config: Config) -> Result<(), meerkat_core::config::ConfigError> {
            *self.config.lock().await = config;
            Ok(())
        }

        async fn patch(
            &self,
            delta: ConfigDelta,
        ) -> Result<Config, meerkat_core::config::ConfigError> {
            let mut guard = self.config.lock().await;
            if let Some(max_tokens) = delta
                .0
                .get("max_tokens")
                .and_then(serde_json::Value::as_u64)
            {
                guard.max_tokens = Some(max_tokens as u32);
            }
            Ok(guard.clone())
        }

        // In memory: no document, so no admission fence.
        async fn set_held(
            &self,
            _admission: &meerkat_core::AdmissionGuard,
            config: Config,
        ) -> Result<(), meerkat_core::config::ConfigError> {
            self.set(config).await
        }

        async fn patch_held(
            &self,
            _admission: &meerkat_core::AdmissionGuard,
            delta: ConfigDelta,
        ) -> Result<Config, meerkat_core::config::ConfigError> {
            self.patch(delta).await
        }
    }

    let store = MemoryStore {
        config: tokio::sync::Mutex::new(Config::default()),
    };

    let mut config = store.get().await?;
    config.max_tokens = Some(777);
    store.set(config).await?;

    let updated = store.patch(ConfigDelta(json!({"max_tokens": 888}))).await?;
    assert_eq!(updated.max_tokens, Some(888));
    Ok(())
}

#[test]
fn test_secrets_env_contract() -> Result<(), Box<dyn std::error::Error>> {
    let env = std::collections::HashMap::from([(
        "OPENAI_API_KEY".to_string(),
        "secret-openai".to_string(),
    )]);

    let mut config = Config::default();
    config.apply_env_overrides_from(|key| env.get(key).cloned())?;
    // Plan §6.9: `config.provider` enum deleted; nothing to pattern-match.
    Ok(())
}

#[test]
fn test_config_patch_semantics() {
    fn merge_patch(base: &mut serde_json::Value, patch: serde_json::Value) {
        match (base, patch) {
            (serde_json::Value::Object(base_map), serde_json::Value::Object(patch_map)) => {
                for (k, v) in patch_map {
                    if v.is_null() {
                        base_map.remove(&k);
                    } else {
                        merge_patch(base_map.entry(k).or_insert(serde_json::Value::Null), v);
                    }
                }
            }
            (base_val, patch_val) => {
                *base_val = patch_val;
            }
        }
    }

    let mut base =
        json!({"shell": {"program": "nu", "timeout_secs": 30}, "limits": {"budget": 100}});
    let delta = ConfigDelta(json!({"shell": {"timeout_secs": 60}, "limits": {"budget": null}}));
    merge_patch(&mut base, delta.0);

    assert_eq!(base["shell"]["timeout_secs"], 60);
    assert!(base["limits"].get("budget").is_none());
}

#[test]
fn test_inv_001_default_model_from_config() {
    // The default config pins no model; both the global agent model and the
    // per-provider defaults defer to the injected catalog.
    let config = Config::default();
    assert!(config.agent.model.is_empty());
    assert_eq!(config.agent.model, config.models.openai);
}

#[test]
fn test_inv_002_default_max_tokens_from_config() {
    let config = Config::default();
    assert_eq!(config.max_tokens, config.agent.max_tokens_per_turn);
}

#[test]
fn test_inv_003_resume_preserves_metadata() -> Result<(), Box<dyn std::error::Error>> {
    let metadata = meerkat_core::SessionMetadata {
        model_fallback: None,
        schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
        model: "model-x".to_string(),
        max_tokens: 999,
        structured_output_retries: 2,
        provider: meerkat_core::Provider::OpenAI,
        self_hosted_server_id: None,
        provider_params: None,
        tooling: meerkat_core::SessionTooling::default(),
        keep_alive: false,
        comms_name: None,
        peer_meta: None,
        realm_id: None,
        instance_id: None,
        backend: None,
        config_generation: None,
        auth_binding: None,
        mob_member_binding: None,
    };

    let encoded = serde_json::to_value(&metadata)?;
    let decoded: meerkat_core::SessionMetadata = serde_json::from_value(encoded)?;
    assert_eq!(decoded.model, "model-x");
    assert_eq!(decoded.max_tokens, 999);
    assert_eq!(decoded.provider, meerkat_core::Provider::OpenAI);
    Ok(())
}

/// SessionTooling serde contract: tri-state string enum values only.
/// Pre-typed bool tooling fields must fail closed, missing fields default to
/// `Inherit`, and the typed form round-trips.
#[test]
fn test_tool_category_override_serde_contract() -> Result<(), Box<dyn std::error::Error>> {
    use meerkat_core::ToolCategoryOverride;

    // Pre-typed bool tooling fields are rejected, not folded.
    let old_json = serde_json::json!({
        "builtins": true,
        "shell": false,
        "comms": true,
        "mob": false,
        "memory": false
    });
    assert!(
        serde_json::from_value::<meerkat_core::SessionTooling>(old_json).is_err(),
        "bool tooling fields must fail closed"
    );

    // Missing fields default to Inherit.
    let missing_fields_json = serde_json::json!({
        "builtins": "enable",
        "shell": "enable",
        "comms": "disable"
    });
    let tooling: meerkat_core::SessionTooling = serde_json::from_value(missing_fields_json)?;
    assert_eq!(tooling.mob, ToolCategoryOverride::Inherit);
    assert_eq!(tooling.memory, ToolCategoryOverride::Inherit);

    // Typed string enum values deserialize exactly.
    let new_json = serde_json::json!({
        "builtins": "enable",
        "shell": "disable",
        "comms": "inherit",
        "mob": "enable",
        "memory": "disable"
    });
    let tooling: meerkat_core::SessionTooling = serde_json::from_value(new_json)?;
    assert_eq!(tooling.builtins, ToolCategoryOverride::Enable);
    assert_eq!(tooling.shell, ToolCategoryOverride::Disable);
    assert_eq!(tooling.comms, ToolCategoryOverride::Inherit);
    assert_eq!(tooling.mob, ToolCategoryOverride::Enable);
    assert_eq!(tooling.memory, ToolCategoryOverride::Disable);

    // Typed form round-trips correctly.
    let serialized = serde_json::to_value(&tooling)?;
    let round_tripped: meerkat_core::SessionTooling = serde_json::from_value(serialized)?;
    assert_eq!(round_tripped, tooling);
    Ok(())
}

/// Regression: ToolCategoryOverride.resolve() and .to_override() semantics.
#[test]
fn test_tool_category_override_resolution() {
    use meerkat_core::ToolCategoryOverride;

    // resolve() against runtime default
    assert!(ToolCategoryOverride::Enable.resolve(false));
    assert!(!ToolCategoryOverride::Disable.resolve(true));
    assert!(ToolCategoryOverride::Inherit.resolve(true));
    assert!(!ToolCategoryOverride::Inherit.resolve(false));

    // to_override() for AgentBuildConfig
    assert_eq!(ToolCategoryOverride::Enable.to_override(), Some(true));
    assert_eq!(ToolCategoryOverride::Disable.to_override(), Some(false));
    assert_eq!(ToolCategoryOverride::Inherit.to_override(), None);

    // from_effective() — collapses Inherit, only for fields without override
    assert_eq!(
        ToolCategoryOverride::from_effective(true),
        ToolCategoryOverride::Enable
    );
    assert_eq!(
        ToolCategoryOverride::from_effective(false),
        ToolCategoryOverride::Disable
    );

    // from_override() — preserves Inherit for metadata persistence
    assert_eq!(
        ToolCategoryOverride::from_override(Some(true)),
        ToolCategoryOverride::Enable
    );
    assert_eq!(
        ToolCategoryOverride::from_override(Some(false)),
        ToolCategoryOverride::Disable
    );
    assert_eq!(
        ToolCategoryOverride::from_override(None),
        ToolCategoryOverride::Inherit
    );

    // Round-trip: to_override -> from_override is identity
    for v in [
        ToolCategoryOverride::Inherit,
        ToolCategoryOverride::Enable,
        ToolCategoryOverride::Disable,
    ] {
        assert_eq!(ToolCategoryOverride::from_override(v.to_override()), v);
    }
}

#[tokio::test]
async fn test_inv_005_agents_md_injected() -> Result<(), Box<dyn std::error::Error>> {
    let prompt = SystemPromptConfig::new()
        .with_project_agents_md_content("custom instructions")
        .compose()
        .await;

    assert!(prompt.contains("custom instructions"));
    Ok(())
}

#[test]
fn test_inv_008_comms_runtime_defaults_consistent() {
    let config = CommsRuntimeConfig::default();
    assert_eq!(config.mode, CommsRuntimeMode::Inproc);
}

#[tokio::test]
async fn test_inv_009_local_replaces_global() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let project_dir = dir.path().join("project");
    let project_config_dir = project_dir.join(".rkat");
    std::fs::create_dir_all(&project_config_dir)?;

    let global_path = dir.path().join(".rkat/config.toml");
    std::fs::create_dir_all(global_path.parent().ok_or("no parent")?)?;
    std::fs::write(&global_path, "[budget]\nmax_tokens = 1234\n")?;
    std::fs::write(
        project_config_dir.join("config.toml"),
        "[agent]\nmodel = \"local\"\n",
    )?;

    let config = Config::load_from_with_env(&project_dir, Some(dir.path()), |_| None).await?;
    assert_eq!(config.agent.model, "local");
    assert_eq!(config.budget.max_tokens, None);
    Ok(())
}

#[test]
fn test_inv_010_programmatic_overrides_ephemeral() {
    let mut config = Config::default();
    config.apply_cli_overrides(meerkat_core::config::CliOverrides {
        model: Some("override".to_string()),
        ..Default::default()
    });
    assert_eq!(config.agent.model, "override");

    let fresh = Config::default();
    assert_ne!(fresh.agent.model, "override");
}

// ============================================================================
// CallbackPending type-safety tests (replaces CALLBACK_TOOL_PREFIX magic string)
// ============================================================================

#[test]
fn test_tool_error_callback_pending_creation() -> Result<(), Box<dyn std::error::Error>> {
    let args = json!({"tool_use_id": "tc-123", "param": "value"});
    let err = meerkat_core::ToolError::callback_pending("user_input", args.clone());

    assert!(err.is_callback_pending());
    let (name, extracted_args) = err
        .as_callback_pending()
        .ok_or("should be callback pending")?;
    assert_eq!(name, "user_input");
    assert_eq!(extracted_args, &args);
    Ok(())
}

#[test]
fn test_tool_error_callback_pending_error_code() {
    let err = meerkat_core::ToolError::callback_pending("tool_a", json!({}));
    assert_eq!(err.error_code(), "callback_pending");
}

#[test]
fn test_tool_error_callback_pending_display() {
    let err = meerkat_core::ToolError::callback_pending("my_tool", json!({}));
    let msg = format!("{err}");
    assert!(msg.contains("my_tool"));
    assert!(msg.contains("Callback pending"));
}

#[test]
fn test_tool_error_is_callback_pending_false_for_others() {
    let not_found = meerkat_core::ToolError::not_found("tool");
    assert!(!not_found.is_callback_pending());
    assert!(not_found.as_callback_pending().is_none());

    let access_denied = meerkat_core::ToolError::access_denied("tool");
    assert!(!access_denied.is_callback_pending());

    let timeout = meerkat_core::ToolError::timeout("tool", 1000);
    assert!(!timeout.is_callback_pending());
}

#[test]
fn test_tool_error_payload_for_callback_pending() -> Result<(), Box<dyn std::error::Error>> {
    let err = meerkat_core::ToolError::callback_pending("external_tool", json!({"key": "val"}));
    let payload = err.to_error_payload();

    assert_eq!(payload["error"], "callback_pending");
    assert!(
        payload["message"]
            .as_str()
            .ok_or("no message")?
            .contains("external_tool")
    );
    Ok(())
}

// ============================================================================
// FilteredToolDispatcher regression tests
// ============================================================================

use async_trait::async_trait;
use meerkat_core::{AgentToolDispatcher, FilteredToolDispatcher, ToolDef};
use std::sync::Arc;

/// Mock dispatcher for testing FilteredToolDispatcher
struct MockDispatcher {
    tools: Arc<[Arc<ToolDef>]>,
}

impl MockDispatcher {
    fn new(tool_names: &[&str]) -> Self {
        let tools: Vec<Arc<ToolDef>> = tool_names
            .iter()
            .map(|name| {
                Arc::new(ToolDef {
                    audience: Default::default(),
                    name: (*name).into(),
                    description: format!("Mock tool {name}"),
                    input_schema: json!({"type": "object"}),
                    provenance: None,
                })
            })
            .collect();
        Self {
            tools: tools.into(),
        }
    }
}

#[async_trait]
impl AgentToolDispatcher for MockDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.tools)
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        let value = json!({"dispatched": call.name});
        Ok(ToolResult::new(call.id.to_string(), value.to_string(), false).into())
    }
}

/// Regression: FilteredToolDispatcher should filter once at construction
/// Previously: Used raw pointer caching which could fail under contention
#[test]
fn test_regression_filtered_dispatcher_filters_at_construction() {
    let inner = Arc::new(MockDispatcher::new(&["tool_a", "tool_b", "tool_c"]));
    let allowed = vec!["tool_a".to_string(), "tool_c".to_string()];

    let filtered = FilteredToolDispatcher::new(inner, allowed);
    let tools = filtered.tools();

    // Should only expose allowed tools
    assert_eq!(tools.len(), 2);
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert!(names.contains(&"tool_a"));
    assert!(names.contains(&"tool_c"));
    assert!(!names.contains(&"tool_b"));
}

/// Regression: FilteredToolDispatcher::tools() should return consistent results
#[test]
fn test_regression_filtered_dispatcher_tools_consistent() {
    let inner = Arc::new(MockDispatcher::new(&["x", "y", "z"]));
    let filtered = FilteredToolDispatcher::new(inner, vec!["y".to_string()]);

    // Call tools() multiple times - should always return same result
    let tools1 = filtered.tools();
    let tools2 = filtered.tools();
    let tools3 = filtered.tools();

    assert_eq!(tools1.len(), 1);
    assert_eq!(tools2.len(), 1);
    assert_eq!(tools3.len(), 1);
    assert_eq!(tools1[0].name, "y");
    assert_eq!(tools2[0].name, "y");
    assert_eq!(tools3[0].name, "y");
}

/// Regression: FilteredToolDispatcher::dispatch() should deny non-allowed tools
#[tokio::test]
async fn test_regression_filtered_dispatcher_denies_non_allowed()
-> Result<(), Box<dyn std::error::Error>> {
    let inner = Arc::new(MockDispatcher::new(&["allowed", "denied"]));
    let filtered = FilteredToolDispatcher::new(inner, vec!["allowed".to_string()]);

    // Allowed tool should work
    let args_raw = serde_json::value::RawValue::from_string(json!({}).to_string())?;
    let allowed_call = ToolCallView {
        id: "test-allowed",
        name: "allowed",
        args: &args_raw,
    };
    let result = filtered.dispatch(allowed_call).await;
    assert!(result.is_ok());

    // Non-allowed tool should be denied
    let denied_call = ToolCallView {
        id: "test-denied",
        name: "denied",
        args: &args_raw,
    };
    let result = filtered.dispatch(denied_call).await;
    match result {
        Err(meerkat_core::ToolError::AccessDenied { name }) => {
            assert_eq!(name, "denied");
        }
        _ => return Err("expected AccessDenied error".into()),
    }
    Ok(())
}

// ============================================================================
// run_pending() regression tests
// ============================================================================

#[test]
fn test_regression_run_pending_requires_user_message() -> Result<(), Box<dyn std::error::Error>> {
    // A session without an authority-admitted tail should fail run_pending.
    use meerkat_core::Session;
    use meerkat_core::pending_continuation::{
        PendingContinuationDisposition, PendingContinuationPublicTerminal, observe_session_tail,
        resolve_pending_continuation,
    };

    let session = Session::new(); // Empty session

    let resolution = resolve_pending_continuation(observe_session_tail(session.messages()), 0)?;

    assert_eq!(
        resolution.disposition,
        PendingContinuationDisposition::NoPendingBoundary
    );
    assert_eq!(
        resolution.public_terminal,
        Some(PendingContinuationPublicTerminal::NoPendingBoundary)
    );
    Ok(())
}

#[test]
fn test_regression_session_with_user_message_is_valid_for_run_pending()
-> Result<(), Box<dyn std::error::Error>> {
    // A session with an authority-admitted tail should be valid for run_pending.
    use meerkat_core::Session;
    use meerkat_core::pending_continuation::{
        PendingContinuationDisposition, observe_session_tail, resolve_pending_continuation,
    };
    use meerkat_core::types::{Message, UserMessage};

    let mut session = Session::new();
    session.push(Message::User(UserMessage::text("Test prompt".to_string())));

    let resolution = resolve_pending_continuation(observe_session_tail(session.messages()), 0)?;

    assert_eq!(
        resolution.disposition,
        PendingContinuationDisposition::RunPending
    );

    // Verify the content is preserved when the admitted tail is materialized.
    let content = session.messages().last().and_then(|m| match m {
        Message::User(user) => Some(user.text_content()),
        _ => None,
    });
    assert_eq!(content.as_deref(), Some("Test prompt"));
    Ok(())
}

// ============================================================================
// Global config path resolution regression test
// ============================================================================

#[test]
fn test_regression_global_config_path_should_not_be_cwd() {
    // The global config directory should be something like ~/.config/meerkat/
    // NOT the current working directory, otherwise comms paths resolve incorrectly.
    use std::path::PathBuf;

    // Simulate what resolve_config_store should do for global config:
    // It should return the parent of the config file path, not cwd.
    let mock_global_config_path = PathBuf::from("/home/user/.config/meerkat/config.toml");

    // The base_dir should be the parent directory
    let base_dir = match mock_global_config_path.parent() {
        Some(p) => p.to_path_buf(),
        None => PathBuf::from("/fallback"), // Should never happen for valid paths
    };

    // Verify it resolves to the config directory, not some random cwd
    assert_eq!(
        base_dir,
        PathBuf::from("/home/user/.config/meerkat"),
        "Global config base_dir should be config parent, not cwd"
    );

    // Comms paths should resolve under this directory
    let identity_path = base_dir.join(".rkat/identity");
    assert!(
        identity_path
            .to_string_lossy()
            .contains(".config/meerkat/.rkat/identity"),
        "Identity path should be under global config dir"
    );
}

/// The turn error and the apply failure's cause are exhaustive public
/// structs of the released API: a consumer may build either by a literal
/// that names every member, and match either by a pattern that names every
/// member. This row is such a consumer, with exactly the members the
/// released 0.9.19 types have. It stops compiling when either struct gains
/// or loses a member.
#[test]
fn the_turn_error_and_the_apply_failure_cause_keep_their_released_members() {
    use meerkat_core::lifecycle::{CoreApplyFailureCause, CoreApplyFailureCauseKind};
    use meerkat_core::{TurnErrorMetadata, TurnTerminalCauseKind, TurnTerminalOutcome};

    let error = TurnErrorMetadata {
        kind: TurnTerminalCauseKind::RuntimeApplyFailure,
        terminal: true,
        outcome: Some(TurnTerminalOutcome::Failed),
        detail: Some("the build failed".to_string()),
        provider: None,
        model: None,
        retryable: None,
        reason: None,
    };
    let TurnErrorMetadata {
        kind,
        terminal,
        outcome,
        detail,
        provider,
        model,
        retryable,
        reason,
    } = error.clone();
    assert_eq!(
        TurnErrorMetadata {
            kind,
            terminal,
            outcome,
            detail,
            provider,
            model,
            retryable,
            reason,
        },
        error
    );
    assert_eq!(
        error,
        TurnErrorMetadata::runtime_apply_failure("the build failed")
    );

    let cause = CoreApplyFailureCause {
        kind: CoreApplyFailureCauseKind::RuntimeTurn,
        message: "the build failed".to_string(),
        reason: None,
    };
    let CoreApplyFailureCause {
        kind,
        message,
        reason,
    } = cause.clone();
    assert_eq!(
        CoreApplyFailureCause {
            kind,
            message,
            reason,
        },
        cause
    );
    assert_eq!(
        cause,
        CoreApplyFailureCause::runtime_turn("the build failed")
    );
}

/// The auth error's source-unavailable variant and the provider-auth
/// failure of a session are exhaustive public items of the released API: a
/// consumer may build either by a literal that names every member, and
/// match either by a pattern that names every member. This row is such a
/// consumer, with exactly the members the released 0.9.19 types have. It
/// stops compiling when either gains or loses a member.
#[test]
fn the_source_unavailable_error_and_the_provider_auth_failure_keep_their_released_members() {
    use meerkat_core::service::SessionProviderAuthFailure;
    use meerkat_core::{AuthError, AuthErrorKind, BindingId, Provider, RealmId};

    let error = AuthError::SourceUnavailable {
        reason: "token endpoint answered 503".to_string(),
    };
    let AuthError::SourceUnavailable { reason } = error.clone() else {
        unreachable!("built as source unavailable");
    };
    assert_eq!(AuthError::SourceUnavailable { reason }, error);
    assert_eq!(error.kind(), AuthErrorKind::SourceUnavailable);

    let failure = SessionProviderAuthFailure {
        kind: AuthErrorKind::SourceUnavailable,
        provider: Provider::OpenAI,
        realm_id: RealmId::parse("global").ok(),
        binding_id: BindingId::parse("copilot_openai").ok(),
    };
    let SessionProviderAuthFailure {
        kind,
        provider,
        realm_id,
        binding_id,
    } = failure.clone();
    assert_eq!(
        SessionProviderAuthFailure {
            kind,
            provider,
            realm_id,
            binding_id,
        },
        failure
    );
}
