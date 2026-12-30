use std::{path::PathBuf, sync::Arc};

use meerkat_core::{
    Config, EffectiveConfigReader, ResolvedStorage, StorageLayout, StorageLayoutInputs,
    runtime_bootstrap::{RealmConfig, RealmRootDefault, RealmSelection},
};
use meerkat_store::{FilesystemRealmConfigSource, RealmBackend};

use crate::ConnectError;

/// Explicit surface inputs to the native storage resolver.
#[derive(Clone, Debug)]
pub struct RealmOptions {
    pub context_root: PathBuf,
    pub state_root: Option<PathBuf>,
    pub user_config_root: Option<PathBuf>,
}

/// A stored realm and its exact root. Equal names at different roots stay distinct.
#[derive(Clone, Debug)]
pub struct RealmChoice {
    pub realm_id: String,
    pub state_root: PathBuf,
    pub backend: RealmBackend,
}

impl RealmOptions {
    fn inputs(&self) -> StorageLayoutInputs {
        StorageLayoutInputs {
            invocation_context: self.context_root.clone(),
            explicit_state_root: self.state_root.clone(),
            user_config_root: self.user_config_root.clone(),
            default_root: Some(RealmRootDefault::UserGlobal),
            probe_local_candidate: true,
        }
    }

    /// Resolve only. Creating/opening persistence is a separate explicit step.
    pub fn resolve(&self, realm_id: &str) -> Result<ResolvedStorage, ConnectError> {
        StorageLayout::resolve(
            self.inputs(),
            &RealmConfig {
                selection: RealmSelection::Explicit {
                    realm_id: realm_id.to_owned(),
                },
                ..RealmConfig::default()
            },
        )
        .map_err(|e| ConnectError::native("resolve selected realm", e))
    }

    pub fn select(&self, choice: &RealmChoice) -> Result<ResolvedStorage, ConnectError> {
        Self {
            state_root: Some(choice.state_root.clone()),
            ..self.clone()
        }
        .resolve(&choice.realm_id)
    }
}

/// Read native manifests without opening a runtime or creating a realm.
pub async fn discover_realms(options: &RealmOptions) -> Result<Vec<RealmChoice>, ConnectError> {
    let storage = StorageLayout::resolve(options.inputs(), &RealmConfig::default())
        .map_err(|e| ConnectError::native("resolve realm inventory roots", e))?;
    let mut choices = Vec::new();
    for root in storage.layout.realm_root_candidates() {
        for entry in meerkat_store::list_realm_manifests_in(root)
            .await
            .map_err(|e| ConnectError::native("read realm inventory", e))?
        {
            choices.push(RealmChoice {
                realm_id: entry.manifest.realm.as_str().to_owned(),
                state_root: root.clone(),
                backend: entry.manifest.backend,
            });
        }
    }
    choices.sort_by(|a, b| (&a.realm_id, &a.state_root).cmp(&(&b.realm_id, &b.state_root)));
    choices.dedup_by(|a, b| a.realm_id == b.realm_id && a.state_root == b.state_root);
    Ok(choices)
}

/// The native owner of the selected realm's own document and inherited view.
pub(crate) fn config_source(
    storage: &ResolvedStorage,
) -> Result<Arc<FilesystemRealmConfigSource>, ConnectError> {
    let global_config = storage
        .layout
        .user_rkat_root()
        .ok_or_else(|| {
            ConnectError::InvalidInput("No user configuration root is available".into())
        })?
        .join("config.toml");
    let source = FilesystemRealmConfigSource::new(
        &storage.locator.state_root,
        global_config,
        meerkat_models::canonical(),
    );
    Ok(Arc::new(source))
}

/// Compose inherited config through the native reader. Never write this merged view.
pub async fn read_config(storage: &ResolvedStorage) -> Result<Config, ConnectError> {
    let source = config_source(storage)?;
    let mut config = EffectiveConfigReader::new(source)
        .effective_config(&storage.locator.realm)
        .await
        .map_err(|e| ConnectError::native("read selected realm configuration", e))?;
    config
        .apply_env_overrides()
        .map_err(|e| ConnectError::native("apply native environment overrides", e))?;
    config
        .validate(meerkat_models::canonical())
        .map_err(|e| ConnectError::native("validate selected realm configuration", e))?;
    Ok(config)
}

/// Read the selected realm's own MCP list and native configuration generation.
/// This deliberately uses the same document projection as native realm tools,
/// never the inherited/environment-composed view returned by `read_config`.
pub(crate) async fn read_own_mcp_config(
    storage: &ResolvedStorage,
) -> Result<(Vec<meerkat_core::McpServerConfig>, u64), ConnectError> {
    let runtime = own_config_runtime(storage)?;
    meerkat_core::McpRealmPersistTarget::new(&runtime)
        .servers()
        .await
        .map_err(|error| {
            ConnectError::native("Read reviewed realm configuration generation", error)
        })
}

pub(crate) fn own_config_runtime(
    storage: &ResolvedStorage,
) -> Result<meerkat_core::ConfigRuntime, ConnectError> {
    let source = config_source(storage)?;
    let path = source.config_doc_path(&storage.locator.realm);
    Ok(meerkat_core::ConfigRuntime::new(
        Arc::new(meerkat_core::FileConfigStore::new(
            path.clone(),
            meerkat_models::canonical(),
        )),
        path.with_file_name("config_state.json"),
    ))
}

/// Resolve a session's model for the session stored at `locator`, whose
/// realm is the realm the session's build then runs in. Where the request
/// names no model and no auth binding, the route that realm's chain serves
/// the session on states the default
/// (`meerkat::resolve_create_session_model_in_realm`); a request that names
/// an auth binding is resolved by that binding alone. Every model resolution
/// of this crate goes through here and hands over the storage locator its
/// session is built from, so that none reads the routes of the reserved
/// `global` realm, or of any other realm, for that session.
pub(crate) fn resolve_session_model(
    config: &Config,
    locator: &meerkat_core::RealmLocator,
    request: meerkat::CreateSessionModelResolutionRequest,
) -> Result<meerkat::CreateSessionModelResolution, meerkat::CreateSessionModelResolutionError> {
    meerkat::resolve_create_session_model_in_realm(config, request, Some(&locator.realm))
}

#[cfg(test)]
mod session_model_tests {
    use super::*;
    use meerkat::CreateSessionModelResolutionRequest;
    use meerkat_core::provider_matrix::OpenAiBackendKind;
    use meerkat_core::{Provider, RealmId};

    /// A session stored in a realm whose only OpenAI binding is a GitHub
    /// Copilot route, while the reserved `global` realm holds no route,
    /// takes the Copilot route's default when it names no model: a session's
    /// model is resolved in the realm of its storage locator, the realm the
    /// session builds in. The resolution selects no auth binding.
    #[test]
    fn a_session_model_is_resolved_in_the_realm_the_session_builds_in() {
        let config = Config::from_persisted_toml(
            r#"
[realm.team.backend.copilot_openai]
provider = "openai"
backend_kind = "copilot"
[realm.team.auth.copilot_openai]
provider = "openai"
auth_method = "github_copilot_token"
source = { kind = "env", env = "COPILOT_GITHUB_TOKEN", fallback = ["GH_TOKEN", "GITHUB_TOKEN"] }
[realm.team.binding.copilot_openai]
backend_profile = "copilot_openai"
auth_profile = "copilot_openai"
credential_account = "github_copilot"
"#,
        )
        .unwrap()
        .0;
        let team = meerkat_core::RealmLocator {
            state_root: PathBuf::from("state"),
            realm: RealmId::parse("team").unwrap(),
        };
        let resolved = resolve_session_model(
            &config,
            &team,
            CreateSessionModelResolutionRequest::default(),
        )
        .unwrap();
        assert_eq!(
            resolved.model,
            meerkat_models::openai_route_default_model(OpenAiBackendKind::Copilot)
        );
        assert_eq!(resolved.provider, Provider::OpenAI);
        assert_eq!(resolved.auth_binding, None);
    }

    /// No production source of this crate resolves a session model outside
    /// the realm the session builds in. None calls the facade's realm-less
    /// resolver, which reads the routes of the reserved `global` realm, and
    /// the realm-taking resolver is called in one place only,
    /// [`resolve_session_model`], which hands it the realm of the session's
    /// storage locator. Test files and test directories are not read.
    #[test]
    fn no_production_source_resolves_a_session_model_outside_its_realm() {
        fn visit(
            directory: &std::path::Path,
            needles: &[String; 2],
            found: &mut Vec<(String, usize, usize)>,
        ) {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
                    .to_owned();
                if path.is_dir() {
                    if name != "tests" && !name.ends_with("_tests") {
                        visit(&path, needles, found);
                    }
                    continue;
                }
                if !name.ends_with(".rs") || name == "tests.rs" || name.ends_with("_tests.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let realm_less = text.matches(needles[0].as_str()).count();
                let realm_taking = text.matches(needles[1].as_str()).count();
                if realm_less + realm_taking > 0 {
                    found.push((path.display().to_string(), realm_less, realm_taking));
                }
            }
        }
        // Each call is spelled in parts so that this file holds the
        // realm-taking call once, in `resolve_session_model`, and the
        // realm-less call nowhere.
        let needles = [
            ["resolve_create_session_model", "("].concat(),
            ["resolve_create_session_model", "_in_realm", "("].concat(),
        ];
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        visit(&source, &needles, &mut found);
        assert_eq!(
            found,
            vec![(source.join("realm.rs").display().to_string(), 0, 1)],
            "production sources that call a model resolver, as (file, realm-less calls, \
             realm-taking calls): only realm.rs may, once, with the realm of the session's \
             storage locator"
        );
    }
}

#[cfg(test)]
mod own_config_tests {
    use super::*;
    use meerkat_core::{ConfigRuntime, FileConfigStore, McpRealmPersistTarget, McpServerConfig};

    #[tokio::test]
    async fn own_generation_excludes_parent_servers_and_detects_a_later_write() {
        let directory = tempfile::tempdir().unwrap();
        let storage = RealmOptions {
            context_root: directory.path().to_owned(),
            state_root: Some(directory.path().join("state")),
            user_config_root: Some(directory.path().join("home")),
        }
        .resolve("work")
        .unwrap();
        let global = storage.layout.user_rkat_root().unwrap().join("config.toml");
        let source = FilesystemRealmConfigSource::new(
            &storage.locator.state_root,
            global.clone(),
            meerkat_models::canonical(),
        );
        let path = source.config_doc_path(&storage.locator.realm);
        let runtime = |path: PathBuf| {
            ConfigRuntime::new(
                Arc::new(FileConfigStore::new(
                    path.clone(),
                    meerkat_models::canonical(),
                )),
                path.with_file_name("config_state.json"),
            )
        };
        let server =
            |name: &str| McpServerConfig::stdio(name, "/bin/true", vec![], Default::default());
        let parent = runtime(global);
        McpRealmPersistTarget::new(&parent)
            .add(server("inherited"), Some(0))
            .await
            .unwrap();
        let own = runtime(path);
        McpRealmPersistTarget::new(&own)
            .add(server("existing"), Some(0))
            .await
            .unwrap();
        let (servers, reviewed_generation) = read_own_mcp_config(&storage).await.unwrap();
        assert_eq!(
            servers
                .iter()
                .map(|server| server.name.as_str())
                .collect::<Vec<_>>(),
            ["existing"]
        );
        assert_eq!(reviewed_generation, 1);
        McpRealmPersistTarget::new(&own)
            .add(server("concurrent"), Some(reviewed_generation))
            .await
            .unwrap();
        assert!(
            McpRealmPersistTarget::new(&own)
                .add(server("reviewed"), Some(reviewed_generation))
                .await
                .is_err()
        );
        let (after, generation) = read_own_mcp_config(&storage).await.unwrap();
        assert_eq!(generation, 2);
        assert!(!after.iter().any(|server| server.name == "reviewed"));
    }
}
