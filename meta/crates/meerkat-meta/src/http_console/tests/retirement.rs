use super::*;
use crate::console_aggregator::retirement::{RETIRE_ERROR, RetireOutcome};
use meerkat_mob::MobError;

#[tokio::test]
async fn console_retire_keeps_typed_live_errors_through_every_console_route()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    const NAME: &str = "scout";
    const STAGE: &str = "opaque-private-stage";
    const PENDING: &str = "mob_retirement_admission_pending";
    const PROGRESS: &str = "mob_retirement_in_progress";
    const STUCK: &str = "mob_retirement_stuck";

    let runtime =
        Arc::new(crate::console_aggregator::tests::build_empty_runtime("console-retire").await);
    runtime
        .mob_handle()
        .spawn_spec(SpawnMemberSpec::from_wire(
            "worker".into(),
            NAME.into(),
            None,
            None,
            None,
        ))
        .await?;
    let aggregator = MetaConsoleAggregator::in_memory();
    aggregator.register_runtime(crate::console_aggregator::ConsoleRuntimeRegistration {
        runtime_key: "repo".into(),
        identity_namespace: "repo".into(),
        runtime: runtime.clone(),
        visibility_policy: Arc::new(AllowAllConsoleVisibilityPolicy),
    });

    // Only the Core invocation is replaced. A shared failure has to keep
    // its classification across the aggregator's boxed error boundary.
    type Case = (fn() -> MobError, &'static str);
    let cases: [Case; 5] = [
        (
            || MobError::MemberRetirementAdmissionPending {
                member_id: NAME.into(),
                stage: STAGE.into(),
            },
            PENDING,
        ),
        (
            || MobError::RetirementInProgress {
                session_id: meerkat_core::SessionId::new(),
                stage: STAGE.into(),
            },
            PROGRESS,
        ),
        (
            || {
                MobError::SharedRetirementFailure(Arc::new(MobError::MemberRetirementInProgress {
                    member_id: NAME.into(),
                    stage: STAGE.into(),
                }))
            },
            PROGRESS,
        ),
        (
            || MobError::MemberRetirementStuck {
                member_id: NAME.into(),
                stage: STAGE.into(),
                cause: Arc::new(MobError::Internal("private nested diagnostic".into())),
            },
            STUCK,
        ),
        // The same words and even the exact tag do not confer a type.
        (
            || MobError::Internal(format!("member retirement remains in progress: {PROGRESS}")),
            "internal_error",
        ),
    ];

    let request = |identity| rpc_request_with_params("meta/retire", json!({"identity": identity}));
    let direct = |aggregate: bool| {
        Box::pin(handle_console_runtime_rpc(
            runtime.mob_runtime(),
            None,
            None,
            None,
            None,
            aggregate.then(|| aggregator.clone()),
            None,
            None,
            None,
            request(if aggregate { "repo/scout" } else { NAME }),
            true,
        ))
    };

    for (answer, kind) in cases {
        let through_aggregator = Box::pin(handle_console_aggregator_rpc(
            Some(aggregator.clone()),
            request("repo/scout"),
            true,
            false,
            None,
            None,
            None,
            &crate::console_aggregator::ConsoleSendScope::Anonymous,
            None,
        ));
        for reply in [
            RETIRE_ERROR.scope(answer, direct(false)).await,
            RETIRE_ERROR.scope(answer, direct(true)).await,
            RETIRE_ERROR.scope(answer, through_aggregator).await,
        ] {
            assert_eq!(reply["id"], 1, "{reply}");
            assert!(reply["result"].is_null(), "{reply}");
            assert_eq!(reply["error"]["code"], -32000, "{reply}");
            assert_eq!(reply["error"]["data"]["error"], kind, "{reply}");
            if kind != "internal_error" {
                assert_eq!(
                    reply["error"]["data"],
                    json!({
                        "error": kind, "kind": kind,
                        "retryable": kind != STUCK, "authority_retained": kind != PENDING,
                    })
                );
                assert!(!reply.to_string().contains("private"), "{reply}");
            }
        }
    }
    let _ = runtime.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn console_retire_release_refusal_and_cleanup_warning_are_distinct()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let busy = crate::identity_first::IdentityRuntimeError::IdentityWakeRetryable {
        identity: AgentIdentity::parse("local-name")?,
        session_id: Some(meerkat_core::SessionId::new()),
        detail: "private cause".to_string(),
    };
    let refused = super::super::aggregate_retire_response(
        json!(1),
        "repo/scout",
        "repo/scout",
        None,
        Err(busy.into()),
    )
    .await;
    assert!(refused["result"].is_null());
    assert_eq!(
        refused["error"]["data"],
        json!({"kind": "identity_wake_retryable", "retryable": true})
    );
    assert!(!refused.to_string().contains("private"));

    let warning = super::super::aggregate_retire_response(
        json!(2),
        "scout",
        "repo/scout",
        None,
        Ok(RetireOutcome::RetiredWithCleanupWarning),
    )
    .await;
    assert!(warning["error"].is_null());
    assert_eq!(warning["result"]["identity"], "repo/scout");
    assert_eq!(
        warning["result"]["cleanup_warning"]["kind"],
        "stale_member_cleanup_failed_after_identity_retire"
    );
    Ok(())
}

#[test]
fn console_retire_readback_requires_matching_settlement_and_admission() {
    use crate::console_aggregator::retirement::observed_retirement;
    use meerkat_mob::{Generation, MobMemberStatus, RetirementSettlement, RetirementStage};
    let current = Generation::new(5);
    let old = Generation::new(4);
    let read = |status, generation, settlement| {
        json!(observed_retirement(status, current, generation, settlement))
    };
    let stage = RetirementStage::ADMISSION;
    let progress = RetirementSettlement::InProgress { stage };
    let cause = Arc::new(MobError::Internal("private".to_string()));
    let stuck = RetirementSettlement::Stuck {
        stage,
        cause: cause.clone(),
    };
    let retiring = MobMemberStatus::Retiring;
    assert_eq!(read(retiring, current, &progress), "in_progress");
    assert_eq!(read(retiring, current, &stuck), "stuck");
    assert!(read(MobMemberStatus::Active, current, &progress).is_null());
    assert!(read(retiring, old, &stuck).is_null());
    assert!(read(retiring, current, &RetirementSettlement::Retired).is_null());
    assert!(
        read(
            retiring,
            current,
            &RetirementSettlement::NotStarted { cause }
        )
        .is_null()
    );
}
