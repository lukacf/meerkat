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
    inventory: OnceLock<Result<RecipeInventory, ()>>,
    definitions: Arc<[Arc<ToolDef>]>,
}

impl RecipeTools {
    /// Use the same two discovery tools for retained, account-bound read-only
    /// HTTP recipes. Exact reads include the selected bundle and its evidence.
    /// Construction validates this inventory before any tool is exposed.
    #[cfg(any(feature = "setup", feature = "mcp-host"))]
    pub fn hosted_reads() -> Result<Self, crate::hosted_read::HostedReadError> {
        Ok(Self {
            // Pre-populate the immutable cell so dispatch cannot initialize
            // the default discovery catalog for this instance.
            inventory: OnceLock::from(Ok(crate::hosted_read::inventory()?)),
            ..Self::new()
        })
    }

    /// Construct the bundled reader without loading resources or pairing a host.
    pub fn new() -> Self {
        Self {
            inventory: OnceLock::new(),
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
            READ_RECIPE => serde_json::to_string(
                &inventory
                    .read(call.parse_args().map_err(|_| invalid(call.name))?)
                    .map_err(|_| invalid(call.name))?,
            ),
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
