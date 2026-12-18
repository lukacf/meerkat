//! Read the canonical public recipe inventory before any service preparation.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use meerkat_core::{
    AgentToolDispatcher, ToolCallView, ToolCatalogCapabilities, ToolDef, ToolError,
    ToolMutationClass, ToolProvenance, ToolResult, ToolSourceKind, ops::ToolDispatchOutcome,
};
use toolkit_package::{
    LIST_RECIPES, READ_RECIPE, RecipeInventory, bundled_recipe_catalog, recipe_tool_definitions,
};

/// Exact read-only tool names exposed by [`RecipeTools`].
pub const RECIPE_TOOLS: &[&str] = &[LIST_RECIPES, READ_RECIPE];

/// Native dispatcher for a bundled public recipe inventory.
///
/// Records retain their service, frontend and hybrid roles and evidence. They
/// establish no installation, account authorization or runtime readiness. This
/// dispatcher performs no host, resource, credential or network operation.
///
/// The embedding host owns native admission and execution policy. For example,
/// a MobKit host can attach an `Arc<RecipeTools>` through its existing
/// `AgentBuildDraft::local_external_tools` customizer. Calling this dispatcher
/// directly does not itself enforce a caller policy. The default inventory is
/// loaded on the first dispatched read. No session or runtime is created.
pub struct RecipeTools {
    inventory: Arc<OnceLock<Result<RecipeInventory, ()>>>,
    #[cfg(any(feature = "setup", feature = "mcp-host"))]
    pub(crate) choices: Option<crate::hosted_read::MemberChoices>,
    definitions: Arc<[Arc<ToolDef>]>,
}

impl RecipeTools {
    /// Use the same two discovery tools for retained, account-bound read-only
    /// HTTP recipes. Exact reads include the selected bundle and its evidence.
    /// Construction validates this inventory before any tool is exposed.
    #[cfg(any(feature = "setup", feature = "mcp-host"))]
    pub fn hosted_reads() -> Result<Self, crate::hosted_read::HostedReadError> {
        Ok(Self::hosted_inventory(crate::hosted_read::inventory()?.0))
    }

    #[cfg(any(feature = "setup", feature = "mcp-host"))]
    pub(crate) fn hosted_inventory(inventory: RecipeInventory) -> Self {
        Self {
            // Pre-populate the immutable cell so dispatch cannot initialize
            // the default discovery catalog for this instance.
            inventory: Arc::new(OnceLock::from(Ok(inventory))),
            ..Self::new()
        }
    }

    #[cfg(any(feature = "setup", feature = "mcp-host"))]
    pub(crate) fn with_choices(&self, choices: crate::hosted_read::MemberChoices) -> Self {
        Self {
            inventory: self.inventory.clone(),
            definitions: self.definitions.clone(),
            choices: Some(choices),
        }
    }

    /// Construct the bundled reader without loading resources or pairing a host.
    pub fn new() -> Self {
        Self {
            inventory: Arc::default(),
            #[cfg(any(feature = "setup", feature = "mcp-host"))]
            choices: None,
            definitions: recipe_tool_definitions()
                .into_iter()
                .map(|definition| {
                    Arc::new(
                        ToolDef::new(
                            definition.name,
                            definition.description,
                            definition.input_schema,
                        )
                        .with_provenance(ToolProvenance::new(
                            ToolSourceKind::Callback,
                            "meerkat-connect:recipe-inventory",
                        )),
                    )
                })
                .collect::<Vec<_>>()
                .into(),
        }
    }
}

impl Default for RecipeTools {
    fn default() -> Self {
        Self::new()
    }
}

fn invalid(name: &str) -> ToolError {
    ToolError::invalid_arguments(
        name,
        "Use the exact recipe identity, digest, library_digest when listed, and inventory cursor returned by these tools. List limit must be 1-20; restart listing if its snapshot changed.",
    )
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for RecipeTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.definitions.clone()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_mutation_class(&self, name: &str) -> ToolMutationClass {
        if RECIPE_TOOLS.contains(&name) {
            ToolMutationClass::ReadOnly
        } else {
            ToolMutationClass::Unknown
        }
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        if !RECIPE_TOOLS.contains(&call.name) {
            return Err(ToolError::not_found(call.name));
        }
        if call.id.is_empty() || call.id.len() > 512 || call.args.get().len() > 8192 {
            return Err(invalid(call.name));
        }
        // Immutable embedded data only. A native host applies its caller
        // admission before dispatch; direct callers own that boundary.
        // An invalid bundled inventory cannot fall back to a partial catalog.
        let inventory = self
            .inventory
            .get_or_init(|| {
                let catalog = bundled_recipe_catalog().map_err(|_| ())?;
                RecipeInventory::new(&catalog).map_err(|_| ())
            })
            .as_ref()
            .map_err(|_| ToolError::execution_failed("Bundled recipe metadata is unavailable"))?;
        let encoded = match call.name {
            LIST_RECIPES => serde_json::to_string(
                &inventory
                    .list(call.parse_args().map_err(|_| invalid(call.name))?)
                    .map_err(|_| invalid(call.name))?,
            ),
            READ_RECIPE => {
                let recipe = inventory
                    .read(call.parse_args().map_err(|_| invalid(call.name))?)
                    .map_err(|_| invalid(call.name))?;
                #[cfg(any(feature = "setup", feature = "mcp-host"))]
                if let Some(choices) = &self.choices {
                    choices.render(&recipe)
                } else {
                    serde_json::to_string(&recipe)
                }
                #[cfg(not(any(feature = "setup", feature = "mcp-host")))]
                serde_json::to_string(&recipe)
            }
            _ => unreachable!(),
        }
        .map_err(|_| invalid(call.name))?;
        Ok(ToolResult::new(call.id.into(), encoded, false).into())
    }
}

#[cfg(all(test, any(feature = "setup", feature = "mcp-host")))]
mod tests {
    use super::*;
    use crate::hosted_read::candidates;
    use serde_json::{Value, json};
    use toolkit_package::bundled_integration_library;

    async fn call(tools: &RecipeTools, name: &str, args: Value) -> Result<Value, ToolError> {
        let args = serde_json::value::to_raw_value(&args).unwrap();
        let outcome = tools
            .dispatch(ToolCallView {
                id: "discovery",
                name,
                args: &args,
            })
            .await?;
        assert!(!outcome.result.is_error);
        Ok(serde_json::from_str(&outcome.result.text_content()).unwrap())
    }

    #[tokio::test]
    async fn only_exact_member_recipe_reads_offer_current_scope_references() {
        use crate::{
            embedded::{Id, UnconfiguredRead},
            hosted_read::HostedSuggestions,
        };
        use std::collections::BTreeSet;

        let scope = |member, purpose| UnconfiguredRead {
            identity: Id::new(member).unwrap(),
            operation: Id::new("documents.read").unwrap(),
            resource: Id::new("minutes").unwrap(),
            purpose: Id::new(purpose).unwrap(),
        };
        let writer = scope("writer:main", "draft");
        let editor = scope("editor:main", "verify");
        let other = scope("other:main", "translate");
        let enabled = BTreeSet::from([writer.identity.clone(), editor.identity.clone()]);
        let missing = [writer.clone(), other.clone(), editor.clone()];
        let host = HostedSuggestions::new("desk", &missing, &enabled).unwrap();
        assert!(host.for_member(&other.identity).is_none());
        let tools = host.for_member(&writer.identity).unwrap();
        let page = call(&tools, LIST_RECIPES, json!({"limit":20}))
            .await
            .unwrap();
        assert!(!page.to_string().contains("writer:main"));
        let mut references = BTreeSet::new();
        for entry in page["entries"].as_array().unwrap() {
            let query = json!({
                "identity": entry["identity"],
                "digest": entry["digest"],
                "library_digest": entry["library_digest"],
            });
            let plain = call(
                &RecipeTools::hosted_reads().unwrap(),
                READ_RECIPE,
                query.clone(),
            )
            .await
            .unwrap();
            assert!(plain.get("review_options").is_none());
            for row in [&writer, &editor] {
                let member = host.for_member(&row.identity).unwrap();
                let mut inspected = call(&member, READ_RECIPE, query.clone()).await.unwrap();
                let options = inspected
                    .as_object_mut()
                    .unwrap()
                    .remove("review_options")
                    .unwrap();
                assert_eq!(inspected, plain);
                assert_eq!(options.as_array().unwrap().len(), 1);
                let option = &options[0];
                assert_eq!(option["member"], json!(row.identity));
                assert_eq!(option["purpose"], json!(row.purpose));
                let reference = option["reference"].as_str().unwrap();
                let selected = host.lookup(reference).unwrap();
                assert_eq!(selected.scope, row);
                assert_eq!(json!(selected.pin.identity), entry["identity"]);
                assert_eq!(json!(selected.pin.library_digest), entry["library_digest"]);
                assert_eq!(json!(selected.pin.strategy), option["strategy"]);
                assert!(references.insert(reference.to_owned()));
                let peer = if row == &writer { &editor } else { &writer };
                let altered = reference.replace(row.identity.as_str(), peer.identity.as_str());
                assert!(host.lookup(&altered).is_none());
            }
        }
        assert_eq!(references.len(), candidates().unwrap().len() * 2);
        let reordered =
            HostedSuggestions::new("desk", &[editor.clone(), writer.clone()], &enabled).unwrap();
        let different_project = HostedSuggestions::new("other", &missing, &enabled).unwrap();
        let changed =
            HostedSuggestions::new("desk", &[scope("writer:main", "rewrite")], &enabled).unwrap();
        let configured = HostedSuggestions::new("desk", &[], &enabled).unwrap();
        for reference in references {
            assert!(reordered.lookup(&reference).is_some());
            assert!(different_project.lookup(&reference).is_none());
            assert!(changed.lookup(&reference).is_none());
            assert!(configured.lookup(&reference).is_none());
            assert!(host.lookup(&format!("{reference}0")).is_none());
        }
        assert!(!configured.has_options(&writer.identity));
        assert!(configured.for_member(&writer.identity).is_some());
    }

    #[tokio::test]
    async fn hosted_reads_return_exact_retained_bundles_and_require_both_digests() {
        let tools = RecipeTools::hosted_reads().unwrap();
        assert_eq!(
            tools
                .tools()
                .iter()
                .map(|tool| tool.name.as_str())
                .collect::<Vec<_>>(),
            RECIPE_TOOLS
        );
        let source = bundled_integration_library().unwrap();
        let page = call(&tools, LIST_RECIPES, json!({"limit":20}))
            .await
            .unwrap();
        let entries = page["entries"].as_array().unwrap();
        let pins = candidates().unwrap();
        assert_eq!(entries.len(), pins.len());
        assert!(page["next_after"].is_null());
        for (summary, pin) in entries.iter().zip(pins) {
            assert_eq!(summary["identity"], json!(pin.identity));
            assert_eq!(summary["library_digest"], json!(pin.library_digest));
            let request = json!({
                "identity": summary["identity"],
                "digest": summary["digest"],
                "library_digest": summary["library_digest"],
            });
            let read = call(&tools, READ_RECIPE, request.clone()).await.unwrap();
            let entry = source.catalog().get(&pin.identity).unwrap();
            assert_eq!(read["origin"], json!(entry.origin));
            assert_eq!(
                read["library"],
                json!(source.get(&pin.identity, &pin.library_digest).unwrap())
            );
            assert_eq!(
                read["library"]["document"]["recipes"][0]["strategy"],
                json!(pin.strategy)
            );
            for field in ["digest", "library_digest"] {
                let mut stale = request.clone();
                stale[field] = json!("0".repeat(64));
                assert!(matches!(
                    call(&tools, READ_RECIPE, stale).await,
                    Err(ToolError::InvalidArguments { .. })
                ));
            }
        }
    }

    #[tokio::test]
    async fn hosted_inventory_never_falls_back_to_the_default_catalog() {
        let default = RecipeTools::default();
        let hosted = RecipeTools::hosted_reads().unwrap();
        let catalog = bundled_recipe_catalog().unwrap();
        let entry = catalog.entries().next().unwrap();
        let request = json!({"identity":entry.package.identity,"digest":entry.digest});
        assert!(matches!(
            call(&hosted, READ_RECIPE, request.clone()).await,
            Err(ToolError::InvalidArguments { .. })
        ));
        assert_eq!(
            call(&default, READ_RECIPE, request).await.unwrap(),
            json!(entry)
        );
        let inventory = RecipeInventory::new(&catalog).unwrap();
        let args = json!({"limit":20});
        let expected = inventory
            .list(serde_json::from_value(args.clone()).unwrap())
            .unwrap();
        assert_eq!(
            call(&default, LIST_RECIPES, args).await.unwrap(),
            json!(expected)
        );
    }
}
