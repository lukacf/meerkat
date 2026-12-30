//! Reach the four session LLM changes through their generated Deep dispatches.
use super::*;

const CHANGES: [(u8, &str); 4] = [
    (4, "ReconfigureSessionLlmIdentityIdle"),
    (5, "ReconfigureSessionLlmIdentityAttached"),
    (7, "ReconfigureSessionLlmIdentityRunning"),
    (7, "CommitStickyModelFallbackRunning"),
];

// Restrict each setup and change argument to a member of its generated domain.
// Leave the delta binder intact so the automatic-domain control exercises
// exactly the same prefix, guards and calls as the corrected profile.
fn directed(next: &str, action: &str) -> String {
    let wrapper = format!("Checked_{action}");
    let call = format!("{wrapper}(");
    let mut matches = next
        .lines()
        .filter(|line| line.contains(&call) || line.ends_with(&wrapper));
    let branch = matches.next().expect("generated checked dispatch");
    assert!(matches.next().is_none(), "duplicate dispatch for {action}");
    let mut parts = branch
        .strip_prefix("    \\/ ")
        .expect("branch")
        .split(r"\E ");
    let mut selected = parts.next().expect("guard").to_owned();
    for part in parts {
        let (binding, rest) = part.split_once(r" \in ").expect("binder");
        let (domain, tail) = rest.split_once(" : ").expect("domain");
        let sample = match domain {
            "SessionToolVisibilityDeltaValues" => {
                selected.push_str(&format!(r"\E {part}"));
                continue;
            }
            "SessionIdValues" => r#""sessionid_2""#,
            "RunIdValues" => r#""runid_1""#,
            "AgentRuntimeIdValues" => r#""agentruntimeid_1""#,
            "OptionRuntimeEpochIdValues" => r#"Some("runtimeepochid_1")"#,
            "OptionGenerationValues" => "Some(1)",
            "SessionResidencyOwnerValues" => r#""Session""#,
            "TurnPrimitiveKindValues" => r#""ConversationTurn""#,
            "ContentShapeValues" => r#""conversation""#,
            "LlmRetryFailureKindValues" => r#""RateLimited""#,
            "SetOfToolNameValues" | "SetOfRunStartHoldReasonValues" => "{}",
            "MapToolNameToolVisibilityWitnessValues" => r"[x \in {} |-> None]",
            "StringValues" => r#""alpha""#,
            "ToolFilterValues" => "LlmAll",
            "SessionLlmIdentityValues" if binding == "target_identity" => "LlmTarget",
            "SessionLlmIdentityValues" => "LlmSource",
            "SessionToolVisibilityStateValues" => "LlmVisibility",
            "SessionLlmCapabilitySurfaceValues" => "LlmSurface",
            "SessionLlmCapabilitySurfaceStatusValues" => r#""Unresolved""#,
            "OptionProviderValues"
            | "OptionStringValues"
            | "OptionSessionLlmCapabilitySurfaceValues" => "None",
            "BOOLEAN" if binding == "target_realtime_capable" => "FALSE",
            "BOOLEAN" => "TRUE",
            "0..2" if binding == "selected_delay_ms" => "0",
            "0..2" if matches!(binding, "max_retries" | "arg_max_extraction_retries") => "2",
            "FenceTokenValues" | "0..2" => "1",
            _ => panic!("unexpected {action} argument {binding} in {domain}"),
        };
        selected.push_str(&format!(
            r"\E {binding} \in ({{{sample}}} \cap {domain}) : {tail}"
        ));
    }
    selected
}

fn witness(companion: &str) -> String {
    let (head, next) = companion
        .split_once("\nExclusivityNext ==\n")
        .expect("next");
    let (next, tail) = next.split_once("\n\n").expect("next end");
    assert_eq!(
        next.matches(r"\in SessionToolVisibilityDeltaValues : ")
            .count(),
        CHANGES.len(),
        "cover every delta consumer"
    );
    let mut result = format!(
        r#"{head}
LlmAll == CHOOSE f \in ToolFilterValues : f.tag = "All"
LlmVisibility == CHOOSE v \in SessionToolVisibilityStateValues : v.capability_base_filter = LlmAll
LlmSource == CHOOSE i \in SessionLlmIdentityValues : i.model = "beta"
LlmTarget == CHOOSE i \in SessionLlmIdentityValues : i.model = "alpha"
LlmSurface == CHOOSE c \in SessionLlmCapabilitySurfaceValues : c.image_tool_results
LlmReady == /\ current_session_llm_identity = Some(LlmSource)
            /\ current_session_capability_surface = None
            /\ current_session_capability_surface_status = "Unresolved"
            /\ active_visibility_revision = 1 /\ staged_visibility_revision = 1
            /\ (phase # "Running" \/ (turn_phase = "ErrorRecovery" /\ llm_retry_attempt = 1))
LlmChanged == /\ LlmReady /\ phase' = phase /\ model_step_count' = model_step_count + 1
              /\ current_session_llm_identity' = Some(LlmTarget)
              /\ active_visibility_revision' = 1 /\ staged_visibility_revision' = 1
LlmFallback == /\ LlmChanged /\ model_routing_baseline_model' = Some("alpha")
               /\ current_session_capability_surface' = None
               /\ current_session_capability_surface_status' = "Unresolved"
               /\ model_routing_baseline_realtime' = Some(FALSE)
               /\ model_routing_topology_epoch' = model_routing_topology_epoch + 1
LlmReconfigured == /\ LlmChanged /\ current_session_capability_surface' = Some(LlmSurface)
                   /\ current_session_capability_surface_status' = "Resolved"
                   /\ session_llm_reconfigure_current_capability_surface' = Some(LlmSurface)
                   /\ session_llm_reconfigure_capability_changed'
                   /\ ~session_llm_reconfigure_committed_visible_set_changed'
                   /\ ~session_llm_reconfigure_revision_bumped'
                   /\ session_llm_reconfigure_active_visibility_revision' = 1

ExclusivityNext ==
    \/ current_session_llm_identity = Some(LlmTarget) /\ UNCHANGED exclusivity_vars
    \/ <<phase, model_step_count>> \in {{<<"Idle", 4>>, <<"Attached", 5>>, <<"Running", 7>>}} /\ Assert(LlmReady, "LlmPredecessor") /\ UNCHANGED exclusivity_vars
"#
    );
    for (step, action) in [
        (0, "Initialize"),
        (0, "StartConversationRunInitializing"),
        (1, "RegisterSessionIdle"),
        (1, "RegisterSessionRunning"),
        (2, "HydrateSessionLlmStateIdle"),
        (2, "PrepareBindingsRunning"),
        (3, "PublishCommittedVisibleSetIdle"),
        (3, "HydrateSessionLlmStateRunning"),
        (4, "PrepareBindingsIdle"),
        (4, "PublishCommittedVisibleSetRunning"),
        (5, "PrimitiveAppliedConversation"),
        (6, "RecoverableFailure"),
    ] {
        result.push_str(&format!(
            "    \\/ model_step_count = {step} /\\ {}\n",
            directed(next, action)
        ));
    }
    for (step, action) in CHANGES {
        let post = if action == "CommitStickyModelFallbackRunning" {
            "LlmFallback"
        } else {
            "LlmReconfigured"
        };
        result.push_str(&format!("    \\/ model_step_count = {step} /\\ {} /\\ Assert({post}, \"{action} postcondition\")\n", directed(next, action)));
    }
    format!("{result}\n{tail}")
}

#[test]
fn deep_session_llm_profiles_retain_the_same_checked_calls_and_delta_binders() {
    let mut components = schema();
    let explicit = rendered(&components).verification;
    components
        .tlc_model
        .as_mut()
        .expect("profile")
        .deep
        .named_values
        .retain(|ty, _| ty.as_str() != "SessionToolVisibilityDelta");
    let automatic = rendered(&components).verification;
    for (model, count) in [(&explicit.model, 3), (&automatic.model, 2)] {
        let domain = model
            .lines()
            .find(|line| line.starts_with("SessionToolVisibilityDeltaValuesDeep == "))
            .expect("Deep delta domain");
        assert_eq!(domain.matches("revision_bumped |->").count(), count);
    }

    let cfg = explicit.exclusivity_deep_cfg;
    assert_eq!(cfg, automatic.exclusivity_deep_cfg);
    assert!(cfg.contains("SPECIFICATION ExclusivitySpec\n"));
    assert!(cfg.contains("  NoAmbiguousTransition\n"));
    assert!(cfg.contains("  DeepStateConstraint\n"));
    assert!(
        cfg.contains("SessionToolVisibilityDeltaValues <- SessionToolVisibilityDeltaValuesDeep")
    );

    let checked = witness(&explicit.exclusivity_model);
    // Compare the entire companion without printing both models on failure.
    assert!(
        checked
            .bytes()
            .eq(witness(&automatic.exclusivity_model).bytes()),
        "explicit and automatic profiles must use the same checked dispatch"
    );
    let (_, next) = checked.split_once("\nExclusivityNext ==\n").expect("next");
    let binder = r"\E tool_visibility_delta \in SessionToolVisibilityDeltaValues : ";
    assert_eq!(next.matches(binder).count(), CHANGES.len());
    for (step, action) in CHANGES {
        let call = format!("Checked_{action}(");
        let (prefix, args) = next
            .lines()
            .find_map(|line| line.split_once(&call))
            .unwrap_or_else(|| panic!("missing {action}"));
        assert!(prefix.contains(&format!("model_step_count = {step} ")));
        assert!(prefix.contains(binder), "{action}");
        assert!(args.contains("tool_visibility_delta"), "{action}");
        assert!(args.contains(&format!("{action} postcondition")));
    }
}

#[test]
fn deep_session_llm_tlc_controls() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    // Keep both renders on the same checked dispatch and require real generated
    // successors. A syntactically valid branch or a zero-hit prestate cannot pass.
    let mut components = schema();
    for (name, enabled) in [("llm-explicit", true), ("llm-automatic", false)] {
        if !enabled {
            components
                .tlc_model
                .as_mut()
                .expect("profile")
                .deep
                .named_values
                .retain(|ty, _| ty.as_str() != "SessionToolVisibilityDelta");
        }
        let artifacts = rendered(&components).verification;
        let cfg = artifacts.exclusivity_deep_cfg;
        assert!(cfg.contains("  DeepStateConstraint\n"));
        assert!(
            cfg.contains(
                "SessionToolVisibilityDeltaValues <- SessionToolVisibilityDeltaValuesDeep"
            )
        );
        let checked = execute(
            name,
            &artifacts.model,
            &witness(&artifacts.exclusivity_model),
            &cfg,
        )
        .result
        .expect("Deep invariants and LLM outcomes")
        .expect("coverage");
        // TLC reports distinct and generated successors. Require a distinct
        // in-bounds state for each enabled call, plus zero generated successors
        // for each missing action in the automatic-domain control.
        let check = |action: &str, expected: u64| {
            let counts = checked
                .counts_by_operator
                .get(&format!("Checked_{action}"))
                .unwrap_or_else(|| panic!("{name}: missing counter for {action}"));
            assert_eq!(
                (counts.truth_hits, counts.evaluations),
                (expected, expected),
                "{name}: {action}"
            );
        };
        for predecessor in [
            "PublishCommittedVisibleSetIdle",
            "PrepareBindingsIdle",
            "RecoverableFailure",
        ] {
            check(predecessor, 1);
        }
        for (_, action) in CHANGES {
            check(action, u64::from(enabled));
        }
    }
}
