use super::*;

#[derive(Debug, PartialEq)]
struct OperatorCatalogSnapshot {
    definition: String,
    plane: meerkat_core::ToolPlaneClass,
    callability: meerkat_core::ToolCallability,
    eligibility: meerkat_core::ToolCatalogDeferredEligibility,
    execution: meerkat_core::ToolExecutionContract,
    binding: meerkat_core::EphemeralToolBindingFingerprint,
}

fn operator_catalog_snapshot(dispatcher: &dyn AgentToolDispatcher) -> Vec<OperatorCatalogSnapshot> {
    let tools = dispatcher.tools();
    let catalog = dispatcher.tool_catalog();
    assert_eq!(tools.len(), catalog.len());
    let mut names = std::collections::BTreeSet::new();
    tools
        .iter()
        .zip(catalog.iter())
        .map(|(tool, entry)| {
            assert!(names.insert(tool.name.as_str()), "one owner per name");
            let definition = serde_json::to_string(entry.tool.as_ref()).unwrap();
            assert_eq!(
                definition,
                serde_json::to_string(tool.as_ref()).unwrap(),
                "tools and catalog retain the same ordered definitions"
            );
            assert_eq!(entry.plane, meerkat_core::ToolPlaneClass::Session);
            assert_eq!(entry.callability, meerkat_core::ToolCallability::Callable);
            assert_eq!(
                entry.deferred_eligibility,
                meerkat_core::ToolCatalogDeferredEligibility::InlineOnly
            );
            assert_eq!(
                entry.execution,
                meerkat_core::ToolExecutionContract::default()
            );
            OperatorCatalogSnapshot {
                definition,
                plane: entry.plane,
                callability: entry.callability,
                eligibility: entry.deferred_eligibility.clone(),
                execution: entry.execution.clone(),
                binding: dispatcher
                    .execution_binding_fingerprint(tool.name.as_str())
                    .unwrap(),
            }
        })
        .collect()
}

fn operator_discovery_modes() -> [(meerkat_core::ToolDiscovery, bool); 4] {
    use meerkat_core::{ToolDiscovery, ToolDiscoveryMode};
    let mut pins_only = ToolDiscovery::default();
    pins_only.inline.insert("list_members");
    [
        (ToolDiscovery::default(), false),
        (
            ToolDiscovery::with_mode(Some(ToolDiscoveryMode::Inline)),
            false,
        ),
        (
            ToolDiscovery::with_mode(Some(ToolDiscoveryMode::Deferred)),
            true,
        ),
        (pins_only, false),
    ]
}

#[tokio::test]
async fn operator_catalog_discovery_opt_in_preserves_live_session_authority() {
    let (handle, _service) = create_test_mob(sample_definition_with_mob_tools()).await;
    let authority = generated_mob_operator_authority_with_scope(
        handle.definition().id.as_str(),
        handle.live_incarnation(),
    );
    let legacy = super::super::tools::MobOperatorToolDispatcher::for_member_session(
        handle.clone(),
        true,
        authority.clone(),
    );
    let original = operator_catalog_snapshot(&legacy);
    assert!(!original.is_empty());
    assert_eq!(legacy.tool_catalog_capabilities(), Default::default());
    let args = RawValue::from_string("{}".to_string()).unwrap();
    let call = ToolCallView {
        id: "catalog-read",
        name: "list_members",
        args: &args,
    };
    for (discovery, expected_exact) in operator_discovery_modes() {
        let leaf = Arc::new(
            super::super::tools::MobOperatorToolDispatcher::for_member_session(
                handle.clone(),
                true,
                authority.clone(),
            )
            .with_tool_discovery(discovery),
        );
        let gateway = meerkat_core::ToolGatewayBuilder::new()
            .add_dispatcher(leaf.clone())
            .build()
            .expect("compose the actual operator source");
        let gateway_original = operator_catalog_snapshot(&gateway);
        assert_eq!(operator_catalog_snapshot(leaf.as_ref()), original);
        assert_eq!(
            leaf.tool_catalog_capabilities().exact_catalog,
            expected_exact
        );
        assert!(
            !leaf
                .tool_catalog_capabilities()
                .may_require_catalog_control_plane
        );
        assert_eq!(
            gateway.tool_catalog_capabilities().exact_catalog,
            expected_exact
        );
        assert!(!meerkat_core::agent::should_compose_tool_catalog_control_plane(&gateway));
        // An unbound source lists its composed tools and grants no authority.
        assert!(matches!(
            leaf.dispatch(call).await,
            Err(ToolError::AccessDenied { .. })
        ));

        let effective = Arc::new(std::sync::RwLock::new(authority.clone()));
        leaf.bind_session_mob_tool_authority(Some(effective.clone()));
        assert_eq!(operator_catalog_snapshot(leaf.as_ref()), original);
        assert_eq!(operator_catalog_snapshot(&gateway), gateway_original);
        assert!(
            !gateway
                .dispatch(call)
                .await
                .expect("bound read")
                .result
                .is_error
        );

        // Mutating an already bound handle changes call admission immediately,
        // while the listing retains the decision made when that handle was bound.
        *effective.write().unwrap() = generated_mob_operator_authority_with_scope(
            handle.definition().id.as_str(),
            crate::tests::fresh_live_incarnation(),
        );
        assert_eq!(operator_catalog_snapshot(leaf.as_ref()), original);
        assert_eq!(operator_catalog_snapshot(&gateway), gateway_original);
        assert!(matches!(
            gateway.dispatch(call).await,
            Err(ToolError::AccessDenied { .. })
        ));

        // Rebinding the wrong incarnation hides its names; removing it does too.
        leaf.bind_session_mob_tool_authority(Some(effective));
        assert!(operator_catalog_snapshot(leaf.as_ref()).is_empty());
        assert!(operator_catalog_snapshot(&gateway).is_empty());
        assert!(matches!(
            gateway.dispatch(call).await,
            Err(ToolError::NotFound { .. })
        ));
        assert!(matches!(
            leaf.dispatch(call).await,
            Err(ToolError::AccessDenied { .. })
        ));
        leaf.bind_session_mob_tool_authority(None);
        assert!(operator_catalog_snapshot(leaf.as_ref()).is_empty());
        assert!(operator_catalog_snapshot(&gateway).is_empty());
        assert!(matches!(
            gateway.dispatch(call).await,
            Err(ToolError::NotFound { .. })
        ));
        assert!(matches!(
            leaf.dispatch(call).await,
            Err(ToolError::AccessDenied { .. })
        ));

        leaf.bind_session_mob_tool_authority(Some(Arc::new(std::sync::RwLock::new(
            authority.clone(),
        ))));
        assert_eq!(operator_catalog_snapshot(leaf.as_ref()), original);
        assert_eq!(operator_catalog_snapshot(&gateway), gateway_original);
        assert!(
            !gateway
                .dispatch(call)
                .await
                .expect("restored read")
                .result
                .is_error
        );
        assert_eq!(
            leaf.tool_catalog_capabilities().exact_catalog,
            expected_exact
        );
        assert_eq!(
            gateway.tool_catalog_capabilities().exact_catalog,
            expected_exact
        );
    }
    handle.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn disabled_operator_catalog_discovery_opt_in_preserves_empty_listing() {
    let (handle, _service) = create_test_mob(sample_definition_with_mob_tools()).await;
    for (discovery, expected_exact) in operator_discovery_modes() {
        let leaf = super::super::tools::MobOperatorToolDispatcher::for_member_session(
            handle.clone(),
            false,
            generated_mob_operator_authority_with_scope(
                handle.definition().id.as_str(),
                handle.live_incarnation(),
            ),
        )
        .with_tool_discovery(discovery);
        assert!(operator_catalog_snapshot(&leaf).is_empty());
        assert_eq!(
            leaf.tool_catalog_capabilities().exact_catalog,
            expected_exact
        );
        assert!(
            !leaf
                .tool_catalog_capabilities()
                .may_require_catalog_control_plane
        );
    }
    handle.shutdown().await.expect("shutdown");
}
