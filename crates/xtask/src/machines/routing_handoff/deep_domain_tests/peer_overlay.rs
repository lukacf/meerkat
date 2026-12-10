//! Correlated endpoint/set domains must reach both overlay command kinds.
use super::*;

const LIVE: [&str; 3] = ["Idle", "Attached", "Running"];
const FAMILIES: [&str; 2] = [
    "AuthorizeSupervisorMobPeerOverlay",
    "RepairSupervisorMobPeerOverlay",
];

fn overlay_profile(
    schema: &MachineSchema,
    kind: Option<&str>,
    wrong_command: bool,
) -> (String, String, String) {
    let model = render_machine_semantic_model(schema).expect("actual model");
    let companion = render_machine_exclusivity_model(schema).expect("actual companion");
    let cfg = render_machine_exclusivity_cfg(schema, true).expect("actual Deep cfg");
    let start = companion.find("\nExclusivityNext ==").expect("next");
    let end = start + 1 + companion[start + 1..].find("\n\n").expect("next end");
    let mut next = String::from(
        r#"
OverlayText == CHOOSE value \in StringValues : TRUE
OverlaySession == CHOOSE value \in SessionIdValues : TRUE
OverlayRuntime == CHOOSE value \in AgentRuntimeIdValues : TRUE
OverlayRun == CHOOSE value \in RunIdValues : TRUE
OverlayOne == CHOOSE value \in NatValues : value = 1

ExclusivityNext ==
    \/ Checked_Initialize
    \/ Checked_RegisterSessionIdle(OverlaySession, None, {})
    \/ Checked_PrepareBindingsIdle(OverlayRuntime, OverlayOne, Some(OverlayOne), None, OverlaySession, "Session")
    \/ Checked_PrepareAttached(OverlaySession, OverlayRun)
"#,
    );
    for phase in LIVE {
        next.push_str(&format!(
            "    \\/ Checked_RecoverSupervisorBinding{phase}(OverlayText, OverlayText, OverlayText, OverlayText, OverlayOne)\n    \\/ \\E endpoint \\in PeerEndpointValues : Checked_PublishLocalEndpoint{phase}(endpoint)\n"
        ));
        for family in FAMILIES {
            let postcondition = if family.starts_with("Authorize") {
                "mob_overlay_peer_endpoints' = endpoints /\\ mob_overlay_epoch' = overlay_epoch /\\ peer_projection_epoch' = peer_projection_epoch + 1"
            } else {
                "mob_overlay_peer_endpoints' = mob_overlay_peer_endpoints /\\ mob_overlay_epoch' = mob_overlay_epoch /\\ peer_projection_epoch' = peer_projection_epoch"
            };
            let kind_guard = kind.map_or_else(
                || "TRUE".to_owned(),
                |kind| format!("command_kind = \"{kind}\""),
            );
            let command_guard = if wrong_command {
                "command_peer_id # command_endpoint.peer_id"
            } else {
                "TRUE"
            };
            next.push_str(&format!(
                "    \\/ \\E recipient_peer_id, command_peer_id \\in StringValues, overlay_epoch, endpoint_count \\in NatValues, endpoints \\in SetOfPeerEndpointValues, command_endpoint \\in PeerEndpointValues, command_kind \\in MobPeerOverlayCommandKindValues : ({kind_guard}) /\\ ({command_guard}) /\\ Checked_{family}{phase}(OverlayText, OverlayOne, recipient_peer_id, overlay_epoch, endpoints, endpoint_count, command_peer_id, command_endpoint, command_kind) /\\ Assert(phase' = phase /\\ model_step_count' = model_step_count + 1 /\\ {postcondition}, \"PeerOverlayPostcondition_{family}{phase}\")\n"
            ));
        }
    }
    (
        model,
        format!("{}{}{}", &companion[..start], next, &companion[end..]),
        cfg,
    )
}

fn run(
    name: &str,
    schema: &MachineSchema,
    kind: Option<&str>,
    wrong_command: bool,
) -> TlcCoverageSummary {
    let (model, witness, cfg) = overlay_profile(schema, kind, wrong_command);
    execute(name, &model, &witness, &cfg)
        .result
        .expect("original invariants and overlay postconditions")
        .expect("actual coverage")
}

fn missing(coverage: &TlcCoverageSummary) -> Vec<String> {
    LIVE.into_iter()
        .flat_map(|phase| {
            FAMILIES
                .into_iter()
                .map(move |family| format!("Checked_{family}{phase}"))
        })
        .filter(|action| {
            coverage
                .counts_by_operator
                .get(action)
                .is_none_or(|count| count.evaluations == 0)
        })
        .collect()
}

#[test]
fn deep_peer_overlay_profiles_retain_the_actual_endpoint_and_set_domains() {
    let schema = schema();
    for kind in ["Wire", "Unwire"] {
        let (_, witness, cfg) = overlay_profile(&schema, Some(kind), false);
        assert_eq!(
            cfg,
            render_machine_exclusivity_cfg(&schema, true).expect("unchanged actual Deep cfg")
        );
        assert!(cfg.contains("PeerEndpointValues <- PeerEndpointValuesDeep"));
        assert!(cfg.contains("SetOfPeerEndpointValues <- SetOfPeerEndpointValuesDeep"));
        assert_eq!(witness.matches("PeerOverlayPostcondition_").count(), 6);
        assert!(witness.contains("endpoints \\in SetOfPeerEndpointValues"));
    }
}

#[test]
fn deep_peer_overlay_tlc_controls() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    let original = schema();
    for kind in ["Wire", "Unwire"] {
        assert!(
            missing(&run(
                &format!("overlay-all-six-{kind}"),
                &original,
                Some(kind),
                false
            ))
            .is_empty()
        );
    }
    let mut automatic = original.clone();
    automatic
        .tlc_model
        .as_mut()
        .expect("model")
        .deep
        .named_values
        .retain(|name, _| !matches!(name.as_str(), "PeerEndpoint" | "SetOfPeerEndpoint"));
    assert_eq!(
        missing(&run(
            "overlay-original-disjoint-peer-ids",
            &automatic,
            None,
            false
        ))
        .len(),
        6
    );
    let mut no_set = original.clone();
    no_set
        .tlc_model
        .as_mut()
        .expect("model")
        .deep
        .named_values
        .retain(|name, _| name.as_str() != "SetOfPeerEndpoint");
    assert_eq!(
        missing(&run(
            "overlay-no-correlated-wire-set",
            &no_set,
            Some("Wire"),
            false
        ))
        .len(),
        6
    );
    assert_eq!(
        missing(&run(
            "overlay-wrong-command-peer",
            &original,
            Some("Wire"),
            true
        ))
        .len(),
        6
    );
}
