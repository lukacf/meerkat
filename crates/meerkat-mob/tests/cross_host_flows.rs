//! Multi-host mobs phase 6 — remote flow dispatch end-to-end (§18.11:1043):
//! the T-F1..T-F11 rows of design-flow-spine §5.1.
//!
//! Deterministic two-hosts-in-one-process battery (loopback TCP acceptor,
//! scripted member LLM clients, no live providers) — ungated, riding the
//! `cargo int` GitHub-CI ratchet. A flow step targeting a PLACED member rides
//! the ONE delivery command (`DeliverMemberInput` + `BridgeTurnDirective`),
//! is admitted member-side as a tracked turn, journals its terminal in the
//! host's `MobHostBindingAuthority`, and completes controlling-side via the
//! poll pump's `turn_outcomes` sidecar feeding the
//! `RemoteFlowTicketRegistry` — never via a console subscription (A17).
//!
//! Machine catalog + V4 wire are FROZEN: these tests consume phase-1 types
//! and pin phase-6 runtime realization only.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod governed_peer_support;
mod support;

use std::time::Duration;

use meerkat_mob::runtime::bridge_protocol::{
    BridgeCommand, BridgeDeliveryOutcome, BridgeDeliveryRejectionCause, BridgeEventCursor,
    BridgeReply, BridgeTurnCorrelation, BridgeTurnDirective, BridgeTurnOutcomeAck,
    MaterializeLaunchMode,
};
use meerkat_mob::{
    AgentIdentity, FlowId, FlowStepDispatchRejectKind, MobError, MobRespawnError, MobRunStatus,
    StepId,
};
use support::{
    ControllingMob, FIXTURE_BRIDGE_TIMEOUT, HostFixtureOptions, REAL_COMMS_TEST_LOCK, StallGate,
    bind_then_materialize, collect_mob_stream_until, create_controlling_mob,
    create_controlling_mob_with_flows, member_descriptor_from_ack, member_incarnation_from_ack,
    raw_deliver_member_input_command, raw_poll_member_events_command_with_outcome_protocol,
    sample_materialize_payload, sample_portable_member_spec,
    scripted_member_client_calling_tool_then_completing, scripted_member_client_completing,
    scripted_member_client_completing_recorded, scripted_member_client_stalling, single_step_flow,
    single_step_flow_with_blocked_tools, single_step_flow_with_timeout, spawn_host_daemon_fixture,
    spawn_peer_comms_endpoint, spawn_scripted_host_peer, spawn_scripted_member_turn_responder,
    wait_for_flow_run_terminal, wait_until,
};

const RUN_WAIT: Duration = Duration::from_mins(1);

fn identity(name: &str) -> AgentIdentity {
    AgentIdentity::from(name)
}

/// Deadline-poll the phase-6 obligation projection until it is empty
/// (`pending_remote_turn_outcomes` — resolved obligations leave the set).
async fn wait_for_obligations_resolved(controlling: &ControllingMob) {
    wait_until("remote turn obligations resolved", || async {
        controlling
            .handle
            .remote_turn_obligations_observation()
            .is_empty()
    })
    .await;
}

// ==========================================================================
// T-F1 — remote TurnDriven flow step completes via journal + sidecar
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn remote_turn_driven_flow_step_completes_via_journal_and_sidecar() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let mut opts = HostFixtureOptions::named("xhf-t1-host-b").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_completing("done"));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob_with_flows(
        "xhf-t1",
        vec![(
            FlowId::from("remote-step"),
            single_step_flow("worker", "go"),
        )],
    )
    .await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();

    controlling
        .spawn_placed("worker", "b1", &report.host_id)
        .await
        .expect("b1 materializes on host B");

    // NO console subscription is created anywhere in this test: flow-step
    // completion must ride the obligation-driven pump (A17), not a watcher.
    let run_id = controlling
        .handle
        .run_flow(FlowId::from("remote-step"), serde_json::json!({}))
        .await
        .expect("run flow against the placed member");
    let run = wait_for_flow_run_terminal(&controlling.handle, &run_id, RUN_WAIT).await;

    assert_eq!(
        run.status,
        MobRunStatus::Completed,
        "remote step must complete via journal+sidecar; failures={:?}",
        run.failure_ledger
    );
    // The step output is the member's terminal RunCompleted result.
    let step_output = run
        .root_step_outputs
        .get(&StepId::from("step-1"))
        .expect("completed run records the step output");
    assert_eq!(
        step_output,
        &serde_json::json!({ "b1": "done" }),
        "step output is the remote terminal's result payload, keyed by member \
         (the local-parity collection shape)"
    );

    // Obligation window closed: recorded at dispatch, resolved at consume.
    wait_for_obligations_resolved(&controlling).await;

    // The next sequential pump poll acknowledges the exact consumed row and
    // the member host prunes it durably. Completion therefore cannot grow an
    // unbounded serve-all journal.
    wait_until("consumed turn outcome pruned", || async {
        fixture.turn_outcome_rows(&mob_id).await.is_empty()
    })
    .await;

    // The placed member never ran through a controlling-local session: the
    // ref-carried session id names the REMOTE resident session (ADJ-24),
    // and the CONTROLLING service holds no session under it (local
    // start_turn / inject paths untouched).
    let b1 = controlling
        .handle
        .get_member(&identity("b1"))
        .await
        .expect("get b1")
        .expect("b1 present");
    let remote_session = b1
        .bridge_session_id()
        .expect("placed member ref names its remote resident session")
        .clone();
    assert!(
        meerkat_core::service::SessionService::read(controlling.service.as_ref(), &remote_session)
            .await
            .is_err(),
        "the controlling service must hold no session for the placed member's remote session id"
    );

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn oversized_terminal_event_resolves_promptly_via_sidecar() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let mut output = "oversized-terminal-output".to_string();
    output.push_str(&"\u{0000}\"\\🦀".repeat(100_000));

    let mut opts = HostFixtureOptions::named("xhf-oversized-terminal-host").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_completing(&output));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob_with_flows(
        "xhf-oversized-terminal",
        vec![(
            FlowId::from("oversized-failure"),
            single_step_flow_with_timeout("worker", "fail largely", 45_000),
        )],
    )
    .await;
    let report = controlling.bind_fixture(&fixture).await;

    controlling
        .spawn_placed("worker", "oversized-worker", &report.host_id)
        .await
        .expect("member materializes on host B");
    let mut router = controlling
        .handle
        .subscribe_mob_events()
        .await
        .expect("merged stream subscribes before the oversized turn");
    let run_id = controlling
        .handle
        .run_flow(FlowId::from("oversized-failure"), serde_json::json!({}))
        .await
        .expect("run directed remote failure");
    let run = tokio::time::timeout(
        Duration::from_secs(30),
        wait_for_flow_run_terminal(&controlling.handle, &run_id, RUN_WAIT),
    )
    .await
    .expect("compacted sidecar resolves before the 45-second turn timeout");

    assert_eq!(run.status, MobRunStatus::Failed);
    let reason = run
        .failure_ledger
        .iter()
        .find(|entry| entry.step_id.as_str() == "step-1")
        .map(|entry| entry.reason.as_str())
        .expect("failed step is recorded");
    assert!(
        reason.contains("remote terminal event row at durable seq")
            && reason.contains("exceeded the bridge budget")
            && reason.contains("payload for")
            && reason.contains("unavailable"),
        "the sidecar terminal resolves honestly without fabricating its omitted payload: {reason}"
    );
    let truncations = collect_mob_stream_until(
        &mut router,
        |event| {
            event.source.identity.as_str() == "oversized-worker"
                && matches!(
                    event.envelope.payload,
                    meerkat_core::AgentEvent::StreamTruncated {
                        reason:
                            meerkat_core::event::StreamTruncationReason::OversizedRemoteEvent {
                                encoded_bytes,
                                max_bytes,
                                ..
                            }
                    } if encoded_bytes > max_bytes
                )
        },
        Duration::from_secs(5),
    )
    .await;
    assert!(
        truncations.iter().any(|event| matches!(
            event.envelope.payload,
            meerkat_core::AgentEvent::StreamTruncated {
                reason: meerkat_core::event::StreamTruncationReason::OversizedRemoteEvent { .. }
            }
        )),
        "the immutable terminal event row was omitted typed"
    );

    wait_for_obligations_resolved(&controlling).await;
    fixture.shutdown().await;
}

// ==========================================================================
// T-F2 — overlay enforced member-side: denied tool ⇒ access_denied INSIDE
// the remote turn; run still completes
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn remote_overlay_enforced_member_side_denied_tool_yields_access_denied() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let mut opts = HostFixtureOptions::named("xhf-t2-host-b").with_member_build();
    let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    // The member calls the (installed, comms-tools) `send_message` tool once,
    // then completes. The step overlay blocks it, so the call must be denied
    // INSIDE the remote turn by the member-side dispatcher gate.
    opts.member_llm_client = Some(scripted_member_client_calling_tool_then_completing(
        "send_message",
        serde_json::json!({"to": "nobody", "message": "hi"}),
        "overlay-done",
        requests.clone(),
    ));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob_with_flows(
        "xhf-t2",
        vec![(
            FlowId::from("overlay-step"),
            single_step_flow_with_blocked_tools("worker", "go", &["send_message"]),
        )],
    )
    .await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();

    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 materializes on host B");

    let run_id = controlling
        .handle
        .run_flow(FlowId::from("overlay-step"), serde_json::json!({}))
        .await
        .expect("run overlay flow");
    let run = wait_for_flow_run_terminal(&controlling.handle, &run_id, RUN_WAIT).await;
    // The member-side denial returns as a tool result to the same model,
    // which completes the flow step without failing its run.
    assert_eq!(
        run.status,
        MobRunStatus::Completed,
        "the member continues after local permission feedback; failures={:?}",
        run.failure_ledger
    );
    assert!(run.failure_ledger.is_empty(), "{:?}", run.failure_ledger);
    assert_eq!(
        run.root_step_outputs.get(&StepId::from("step-1")),
        Some(&serde_json::json!({"b2": "overlay-done"}))
    );
    {
        let requests = requests.lock().expect("member request log");
        assert_eq!(requests.len(), 2, "one denied call and one continuation");
        let messages = &requests[1];
        let calls: Vec<_> = messages
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::BlockAssistant(assistant) => Some(assistant),
                _ => None,
            })
            .flat_map(|assistant| assistant.tool_calls())
            .collect();
        assert_eq!(calls.len(), 1, "the model observes its exact denied call");
        assert_eq!(calls[0].name, "send_message");
        let results: Vec<_> = messages
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::ToolResults { results, .. } => Some(results),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(results.len(), 1, "exactly one operation-local refusal");
        assert_eq!(results[0].tool_use_id, calls[0].id);
        assert!(results[0].is_error);
        let feedback: serde_json::Value = serde_json::from_str(&results[0].text_content())
            .expect("typed permission feedback reaches the next model request");
        assert_eq!(feedback["error"], "access_denied", "{feedback}");
    }

    // Member-side session history records the denied call INSIDE the remote
    // turn (the call reached the member host; the denial happened THERE).
    let member_session_id = fixture
        .host_binding_record(&mob_id)
        .await
        .materialized
        .get("b2")
        .expect("b2 materialized row")
        .session_id
        .clone();
    let history = fixture
        .member_session_history(&member_session_id)
        .await
        .expect("member session history reads");
    let rendered = serde_json::to_string(&history.messages).expect("render member history");
    assert!(
        rendered.contains("send_message"),
        "member transcript records the denied tool call: {rendered}"
    );

    // The continued turn completes through the ordinary exact-ack prune path.
    wait_until("consumed continued turn outcome pruned", || async {
        fixture.turn_outcome_rows(&mob_id).await.is_empty()
    })
    .await;

    fixture.shutdown().await;
}

// ==========================================================================
// T-F3 — remote AutonomousHost step WITHOUT overlay completes
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn remote_autonomous_step_without_overlay_completes() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let mut opts = HostFixtureOptions::named("xhf-t3-host-b").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_completing("auto-done"));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob_with_flows(
        "xhf-t3",
        vec![(FlowId::from("auto-step"), single_step_flow("worker", "go"))],
    )
    .await;
    let report = controlling.bind_fixture(&fixture).await;

    let mut spec = support::placed_spawn_spec("worker", "b3", &report.host_id);
    spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::AutonomousHost);
    controlling
        .handle
        .spawn_spec(spec)
        .await
        .expect("autonomous b3 materializes on host B");

    let run_id = controlling
        .handle
        .run_flow(FlowId::from("auto-step"), serde_json::json!({}))
        .await
        .expect("run autonomous flow");
    let run = wait_for_flow_run_terminal(&controlling.handle, &run_id, RUN_WAIT).await;
    assert_eq!(
        run.status,
        MobRunStatus::Completed,
        "overlay-free autonomous remote step completes via journal+sidecar; failures={:?}",
        run.failure_ledger
    );

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_autonomous_kickoff_barrier_resolves_started_with_objective() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let mut opts = HostFixtureOptions::named("xhf-kickoff-host-b").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_completing("kickoff-done"));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob("xhf-kickoff").await;
    let report = controlling.bind_fixture(&fixture).await;
    let member = identity("kickoff-worker");
    let objective_id = meerkat_core::interaction::ObjectiveId::new();

    let mut spec = support::placed_spawn_spec("worker", member.as_str(), &report.host_id);
    spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::AutonomousHost);
    spec.objective_id = Some(objective_id);
    controlling
        .handle
        .spawn_spec(spec)
        .await
        .expect("placed autonomous member materializes");

    let snapshots = controlling
        .handle
        .wait_for_members_kickoff_complete(std::slice::from_ref(&member), Some(RUN_WAIT))
        .await
        .expect("placed kickoff barrier resolves from the pumped exact terminal");
    let kickoff = snapshots[0]
        .1
        .kickoff
        .as_ref()
        .expect("autonomous member exposes kickoff state");
    assert_eq!(kickoff.phase, meerkat_mob::MobMemberKickoffPhase::Started);
    assert_eq!(kickoff.objective_id, Some(objective_id));

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_placed_autonomous_kickoff_resolves_cancelled_without_timeout() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let gate = StallGate::new();
    let mut opts = HostFixtureOptions::named("xhf-kickoff-stop-host-b").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_stalling(gate.clone()));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob("xhf-kickoff-stop").await;
    let report = controlling.bind_fixture(&fixture).await;
    let member = identity("kickoff-stalled-worker");

    let mut spec = support::placed_spawn_spec("worker", member.as_str(), &report.host_id);
    spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::AutonomousHost);
    controlling
        .handle
        .spawn_spec(spec)
        .await
        .expect("placed autonomous member materializes");
    let ready = controlling
        .handle
        .wait_for_members_ready(std::slice::from_ref(&member), Some(Duration::from_secs(2)))
        .await
        .expect("placed readiness comes from committed remote placement, not a local session");
    assert_eq!(ready[0].1.status, meerkat_mob::MobMemberStatus::Active);
    let before_stop = controlling
        .handle
        .member_status(&member)
        .await
        .expect("read starting kickoff");
    assert_eq!(
        before_stop
            .kickoff
            .as_ref()
            .expect("autonomous member exposes kickoff state")
            .phase,
        meerkat_mob::MobMemberKickoffPhase::Starting
    );

    controlling
        .handle
        .stop()
        .await
        .expect("stop controlling mob");
    let snapshots = controlling
        .handle
        .wait_for_members_kickoff_complete(
            std::slice::from_ref(&member),
            Some(Duration::from_secs(2)),
        )
        .await
        .expect("stop resolves the placed kickoff barrier immediately");
    assert_eq!(
        snapshots[0]
            .1
            .kickoff
            .as_ref()
            .expect("stopped member retains terminal kickoff snapshot")
            .phase,
        meerkat_mob::MobMemberKickoffPhase::Cancelled
    );

    gate.release();
    fixture.shutdown().await;
}

// ==========================================================================
// T-F4 — overlay+autonomous rejected AT DISPATCH, same cause local and
// remote; zero deliveries, zero injector calls
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn overlay_autonomous_rejected_at_dispatch_same_cause_local_and_remote() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let mut opts = HostFixtureOptions::named("xhf-t4-host-b").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_completing("never"));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob_with_flows(
        "xhf-t4",
        vec![
            (
                FlowId::from("overlay-local"),
                single_step_flow_with_blocked_tools("quiet-worker", "go", &["send_message"]),
            ),
            (
                FlowId::from("overlay-remote"),
                single_step_flow_with_blocked_tools("worker", "go", &["send_message"]),
            ),
        ],
    )
    .await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();

    // Local autonomous member (session backend, distinct role so each
    // overlay flow targets exactly one member).
    let mut local_spec = meerkat_mob::SpawnMemberSpec::new("quiet-worker", "l-auto")
        .with_backend(meerkat_mob::MobBackendKind::Session);
    local_spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::AutonomousHost);
    controlling
        .handle
        .spawn_spec(local_spec)
        .await
        .expect("spawn local autonomous member");

    // Placed autonomous member.
    let mut placed_spec = support::placed_spawn_spec("worker", "b-auto", &report.host_id);
    placed_spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::AutonomousHost);
    controlling
        .handle
        .spawn_spec(placed_spec)
        .await
        .expect("spawn placed autonomous member");
    // The placed member's kickoff is the ONE legitimate directed turn on the
    // member host: it runs there, journals a turn-outcome row, and that row is
    // pruned only after the controlling pump consumes and exact-ACKs it.
    // Settle that lifecycle before the overlay flows run so the journal
    // assertion below measures the flow steps alone instead of racing the
    // kickoff row (issue #1094).
    controlling
        .handle
        .wait_for_members_kickoff_complete(&[identity("b-auto")], Some(RUN_WAIT))
        .await
        .expect("placed autonomous kickoff barrier resolves");
    wait_until("placed kickoff turn outcome pruned", || async {
        fixture.turn_outcome_rows(&mob_id).await.is_empty()
    })
    .await;

    for flow in ["overlay-local", "overlay-remote"] {
        let run_id = controlling
            .handle
            .run_flow(FlowId::from(flow), serde_json::json!({}))
            .await
            .expect("overlay flow starts (rejection is per-step, at dispatch)");
        let run = wait_for_flow_run_terminal(&controlling.handle, &run_id, RUN_WAIT).await;
        assert_eq!(
            run.status,
            MobRunStatus::Failed,
            "{flow}: overlay+autonomous step fails typed at dispatch"
        );
        // ONE machine arm, ONE error variant — identical cause both sides
        // (§18.11:1043 "same cause local and remote").
        let expected = MobError::FlowStepDispatchRejected {
            target: identity("ignored"),
            kind: FlowStepDispatchRejectKind::OverlayAutonomous,
        };
        let expected_marker = match expected {
            MobError::FlowStepDispatchRejected { kind, .. } => kind.to_string(),
            _ => unreachable!(),
        };
        assert!(
            run.failure_ledger
                .iter()
                .any(|entry| entry.reason.contains(&expected_marker)),
            "{flow}: failure ledger names the typed dispatch-reject cause \
             ({expected_marker}), got {:?}",
            run.failure_ledger
        );
    }

    // Rejected BEFORE delivery: neither overlay step reached the member host -
    // no journal row, and the placed member ran no flow turn.
    let rows = fixture.turn_outcome_rows(&mob_id).await;
    assert!(
        rows.is_empty(),
        "no directed flow turn may reach the member host, got journal rows {rows:?}"
    );

    fixture.shutdown().await;
}

// ==========================================================================
// T-F5a — Deduplicated redelivery converges on one outcome (member-side
// idempotency + journal convergence, raw probe against the real member)
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn deduplicated_redelivery_converges_on_one_outcome() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let mut opts = HostFixtureOptions::named("xhf-t5-host-b").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_completing("dedup-done"));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");

    let probe = spawn_peer_comms_endpoint("xhf-t5-supervisor", true, None).await;
    probe.trust(fixture.host_peer_descriptor()).await;
    let mob_id = format!("xhf-t5-{}", uuid::Uuid::new_v4().simple());
    let ack = bind_then_materialize(&probe, &fixture, &mob_id, "dedup-member").await;
    let member = member_descriptor_from_ack("dedup-member", &ack);
    let expected_member =
        member_incarnation_from_ack(&fixture, &mob_id, "dedup-member", &ack, 1, 1, 1);
    probe.trust(member.clone()).await;

    let input_id = uuid::Uuid::new_v4().to_string();
    let directive = BridgeTurnDirective {
        correlation: BridgeTurnCorrelation {
            run_id: "run-dedup".to_string(),
            step_id: "step-1".to_string(),
        },
        tool_overlay: None,
    };
    let command = raw_deliver_member_input_command(
        &probe,
        &mob_id,
        &input_id,
        "please complete",
        expected_member.clone(),
        Some(directive),
    );

    // First delivery: accepted; the tracked turn runs.
    let first = probe
        .send_bridge_command_raw(&member, &command, FIXTURE_BRIDGE_TIMEOUT)
        .await
        .expect("first directive delivery reply");
    match first {
        BridgeReply::Delivery(response) => {
            assert!(
                matches!(response.outcome, BridgeDeliveryOutcome::Accepted),
                "first delivery is accepted: {response:?}"
            );
            assert_eq!(
                response.canonical_input_id.as_deref(),
                Some(input_id.as_str()),
                "accepted runtime InputId is the controller payload/journal UUID"
            );
        }
        other => panic!("expected delivery reply, got {other:?}"),
    }

    // The journal converges on ONE row before and regardless of redelivery.
    wait_until("turn outcome journal row", || async {
        fixture.turn_outcome_rows(&mob_id).await.len() == 1
    })
    .await;

    // Byte-identical redelivery at the SAME input_id: member dedup replies
    // Deduplicated; NO second turn, NO second journal row.
    let second = probe
        .send_bridge_command_raw(&member, &command, FIXTURE_BRIDGE_TIMEOUT)
        .await
        .expect("redelivery reply");
    match second {
        BridgeReply::Delivery(response) => match response.outcome {
            BridgeDeliveryOutcome::Deduplicated { existing_input_id } => {
                assert_eq!(existing_input_id, input_id);
                assert_eq!(
                    response.canonical_input_id.as_deref(),
                    Some(input_id.as_str())
                );
            }
            other => panic!("redelivery at the same input_id must deduplicate: {other:?}"),
        },
        other => panic!("expected delivery reply, got {other:?}"),
    }

    let rows = fixture.turn_outcome_rows(&mob_id).await;
    assert_eq!(
        rows.len(),
        1,
        "journal holds exactly one row after redelivery: {rows:?}"
    );
    assert_eq!(rows[0].input_id, input_id);

    // Exactly one turn ran on the member session.
    let history = fixture
        .member_session_history(&ack.session_id)
        .await
        .expect("member history reads");
    let user_turns = history
        .messages
        .iter()
        .filter(|message| {
            serde_json::to_string(message)
                .unwrap_or_default()
                .contains("please complete")
        })
        .count();
    assert_eq!(
        user_turns, 1,
        "the directed input materialized exactly once"
    );

    let page_command = raw_poll_member_events_command_with_outcome_protocol(
        &probe,
        &mob_id,
        1,
        expected_member.clone(),
        BridgeEventCursor::Tail,
        Some(1),
        Some(0),
        Vec::new(),
        Some(1),
    );
    let page = probe
        .send_bridge_command_raw(&member, &page_command, FIXTURE_BRIDGE_TIMEOUT)
        .await
        .expect("exact terminal sidecar page");
    let BridgeReply::MemberEventsPage(page) = page else {
        panic!("expected member events page, got {page:?}")
    };
    assert_eq!(page.turn_outcomes.len(), 1);
    assert_eq!(page.turn_outcomes[0].input_id, input_id);
    let ack = BridgeTurnOutcomeAck {
        generation: page.turn_outcomes[0].generation,
        fence_token: page.turn_outcomes[0].fence_token,
        input_id: input_id.clone(),
    };
    let ack_command = raw_poll_member_events_command_with_outcome_protocol(
        &probe,
        &mob_id,
        1,
        expected_member,
        BridgeEventCursor::Tail,
        Some(1),
        Some(0),
        vec![ack],
        Some(1),
    );
    let _ = probe
        .send_bridge_command_raw(&member, &ack_command, FIXTURE_BRIDGE_TIMEOUT)
        .await
        .expect("exact terminal ACK applies");
    assert!(
        fixture.turn_outcome_rows(&mob_id).await.is_empty(),
        "the one exact input/journal key closes only after its exact terminal ACK"
    );

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_plain_and_directed_deliveries_cannot_cross_rematerialization() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let mut opts = HostFixtureOptions::named("xhf-stale-delivery-host").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_completing("must-not-run"));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let probe = spawn_peer_comms_endpoint("xhf-stale-delivery-supervisor", true, None).await;
    probe.trust(fixture.host_peer_descriptor()).await;
    let mob_id = format!("xhf-stale-delivery-{}", uuid::Uuid::new_v4().simple());
    let old_ack = bind_then_materialize(&probe, &fixture, &mob_id, "stale-member").await;
    let old_expected =
        member_incarnation_from_ack(&fixture, &mob_id, "stale-member", &old_ack, 1, 1, 1);
    let held_plain = raw_deliver_member_input_command(
        &probe,
        &mob_id,
        &uuid::Uuid::new_v4().to_string(),
        "stale plain work",
        old_expected.clone(),
        None,
    );
    let held_directed = raw_deliver_member_input_command(
        &probe,
        &mob_id,
        &uuid::Uuid::new_v4().to_string(),
        "stale directed work",
        old_expected,
        Some(BridgeTurnDirective {
            correlation: BridgeTurnCorrelation {
                run_id: "stale-run".to_string(),
                step_id: "stale-step".to_string(),
            },
            tool_overlay: None,
        }),
    );

    let replacement_payload = sample_materialize_payload(
        &probe,
        1,
        sample_portable_member_spec(&mob_id, "stale-member", "worker"),
        2,
        2,
        MaterializeLaunchMode::Fresh {},
    );
    let replacement_reply = probe
        .send_bridge_command_raw(
            &fixture.host_peer_descriptor(),
            &BridgeCommand::MaterializeMember(replacement_payload),
            FIXTURE_BRIDGE_TIMEOUT,
        )
        .await
        .expect("superseding materialize reply");
    let BridgeReply::MemberMaterialized(new_ack) = replacement_reply else {
        panic!("expected superseding materialize ack, got {replacement_reply:?}")
    };
    let new_member = member_descriptor_from_ack("stale-member", &new_ack);
    probe.trust(new_member.clone()).await;
    let new_expected =
        member_incarnation_from_ack(&fixture, &mob_id, "stale-member", &new_ack, 1, 2, 2);
    let initial_history_len = fixture
        .member_session_history(&new_ack.session_id)
        .await
        .expect("new member history reads")
        .messages
        .len();

    for held in [held_plain, held_directed] {
        let reply = probe
            .send_bridge_command_raw(&new_member, &held, FIXTURE_BRIDGE_TIMEOUT)
            .await
            .expect("stale held delivery returns typed rejection");
        let BridgeReply::Delivery(response) = reply else {
            panic!("expected delivery response, got {reply:?}")
        };
        match response.outcome {
            BridgeDeliveryOutcome::Rejected {
                cause: BridgeDeliveryRejectionCause::StaleMemberIncarnation { current },
                ..
            } => assert_eq!(current, new_expected),
            other => panic!("stale delivery must reject before admission, got {other:?}"),
        }
    }

    let final_history_len = fixture
        .member_session_history(&new_ack.session_id)
        .await
        .expect("new member history reads after stale delivery")
        .messages
        .len();
    assert_eq!(
        final_history_len, initial_history_len,
        "neither stale ordinary nor stale directed delivery appends new-incarnation input"
    );
    assert!(
        fixture.turn_outcome_rows(&mob_id).await.is_empty(),
        "stale directed delivery never opens Pending/outcome journal custody"
    );

    fixture.shutdown().await;
}

// ==========================================================================
// Outcome protocol — bounded pages, exact durable prune, and no tombstone
// when an acknowledgement races ahead of a delayed journal commit.
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn outcome_pages_are_bounded_ack_pruned_and_delay_safe() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let mut opts = HostFixtureOptions::named("xhf-outcome-pages-host").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_completing("done"));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let probe = spawn_peer_comms_endpoint("xhf-outcome-pages-supervisor", true, None).await;
    probe.trust(fixture.host_peer_descriptor()).await;
    let mob_id = format!("xhf-outcome-pages-{}", uuid::Uuid::new_v4().simple());
    let materialized = bind_then_materialize(&probe, &fixture, &mob_id, "paged-member").await;
    let member = member_descriptor_from_ack("paged-member", &materialized);
    let expected_member =
        member_incarnation_from_ack(&fixture, &mob_id, "paged-member", &materialized, 1, 1, 1);
    probe.trust(member.clone()).await;

    for ordinal in 0..3 {
        let input_id = uuid::Uuid::new_v4().to_string();
        let command = raw_deliver_member_input_command(
            &probe,
            &mob_id,
            &input_id,
            "complete",
            expected_member.clone(),
            Some(BridgeTurnDirective {
                correlation: BridgeTurnCorrelation {
                    run_id: format!("paged-run-{ordinal}"),
                    step_id: "step-1".to_string(),
                },
                tool_overlay: None,
            }),
        );
        let reply = probe
            .send_bridge_command_raw(&member, &command, FIXTURE_BRIDGE_TIMEOUT)
            .await
            .expect("directed delivery reply");
        assert!(matches!(
            reply,
            BridgeReply::Delivery(response)
                if matches!(response.outcome, BridgeDeliveryOutcome::Accepted)
        ));
    }
    wait_until("three durable turn outcomes", || async {
        fixture.turn_outcome_rows(&mob_id).await.len() == 3
    })
    .await;

    let poll = |acks: Vec<BridgeTurnOutcomeAck>| {
        raw_poll_member_events_command_with_outcome_protocol(
            &probe,
            &mob_id,
            1,
            expected_member.clone(),
            BridgeEventCursor::Tail,
            Some(1),
            Some(0),
            acks,
            Some(2),
        )
    };
    let first = probe
        .send_bridge_command_raw(&member, &poll(Vec::new()), FIXTURE_BRIDGE_TIMEOUT)
        .await
        .expect("first bounded outcome page");
    let BridgeReply::MemberEventsPage(first) = first else {
        panic!("expected first member events page")
    };
    assert_eq!(first.turn_outcomes.len(), 2);
    assert!(!first.outcomes_complete);
    let first_acks: Vec<_> = first
        .turn_outcomes
        .iter()
        .map(|row| BridgeTurnOutcomeAck {
            generation: row.generation,
            fence_token: row.fence_token,
            input_id: row.input_id.clone(),
        })
        .collect();

    let second = probe
        .send_bridge_command_raw(&member, &poll(first_acks), FIXTURE_BRIDGE_TIMEOUT)
        .await
        .expect("second bounded outcome page");
    let BridgeReply::MemberEventsPage(second) = second else {
        panic!("expected second member events page")
    };
    assert_eq!(second.turn_outcomes.len(), 1);
    assert!(second.outcomes_complete);
    assert_eq!(
        fixture.turn_outcome_rows(&mob_id).await.len(),
        1,
        "first page acknowledgements prune their durable rows"
    );

    let delayed_input = uuid::Uuid::new_v4().to_string();
    let final_acks = vec![
        BridgeTurnOutcomeAck {
            generation: second.turn_outcomes[0].generation,
            fence_token: second.turn_outcomes[0].fence_token,
            input_id: second.turn_outcomes[0].input_id.clone(),
        },
        // This row does not exist yet. The host must not tombstone it.
        BridgeTurnOutcomeAck {
            generation: expected_member.generation,
            fence_token: expected_member.fence_token,
            input_id: delayed_input.clone(),
        },
    ];
    let final_page = probe
        .send_bridge_command_raw(&member, &poll(final_acks), FIXTURE_BRIDGE_TIMEOUT)
        .await
        .expect("final acknowledgement page");
    assert!(matches!(
        final_page,
        BridgeReply::MemberEventsPage(page)
            if page.turn_outcomes.is_empty() && page.outcomes_complete
    ));
    assert!(fixture.turn_outcome_rows(&mob_id).await.is_empty());

    let delayed = raw_deliver_member_input_command(
        &probe,
        &mob_id,
        &delayed_input,
        "complete after early ack",
        expected_member.clone(),
        Some(BridgeTurnDirective {
            correlation: BridgeTurnCorrelation {
                run_id: "paged-delayed-run".to_string(),
                step_id: "step-1".to_string(),
            },
            tool_overlay: None,
        }),
    );
    let _ = probe
        .send_bridge_command_raw(&member, &delayed, FIXTURE_BRIDGE_TIMEOUT)
        .await
        .expect("delayed directed delivery reply");
    wait_until("delayed outcome survives early ack", || async {
        fixture
            .turn_outcome_rows(&mob_id)
            .await
            .iter()
            .any(|row| row.input_id == delayed_input)
    })
    .await;
    let delayed_page = probe
        .send_bridge_command_raw(&member, &poll(Vec::new()), FIXTURE_BRIDGE_TIMEOUT)
        .await
        .expect("delayed outcome page");
    assert!(matches!(
        delayed_page,
        BridgeReply::MemberEventsPage(page)
            if page.turn_outcomes.iter().any(|row| row.input_id == delayed_input)
    ));

    fixture.shutdown().await;
}

// ==========================================================================
// T-F5b — the executor's ADJ-4 single resend: byte-identical command at the
// SAME input_id, only on a dropped reply
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn directive_send_resends_once_at_same_input_id_on_dropped_reply() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted_host = spawn_scripted_host_peer("xhf-t5b-host").await;
    let member_endpoint =
        std::sync::Arc::new(spawn_peer_comms_endpoint("xhf-t5b-member", true, None).await);
    let responder = spawn_scripted_member_turn_responder(std::sync::Arc::clone(&member_endpoint));
    scripted_host.script_member_identity("b5", support::member_identity_of(&member_endpoint));
    scripted_host.bind_member_endpoint("b5", std::sync::Arc::clone(&member_endpoint));

    let controlling = create_controlling_mob_with_flows(
        "xhf-t5b",
        vec![(
            FlowId::from("resend-step"),
            single_step_flow_with_timeout("worker", "go", 3_000),
        )],
    )
    .await;
    controlling.bind_scripted(&scripted_host).await;
    let host_id = scripted_host
        .endpoint
        .runtime
        .public_key()
        .to_peer_id()
        .to_string();
    controlling
        .spawn_placed("worker", "b5", &host_id)
        .await
        .expect("b5 materializes on the scripted host");

    // First reply dropped: the delivery is served + recorded, the reply is
    // lost — the ADJ-4 transient class.
    responder.drop_next_deliver_replies(1);

    let run_id = controlling
        .handle
        .run_flow(FlowId::from("resend-step"), serde_json::json!({}))
        .await
        .expect("run resend flow");
    let run = wait_for_flow_run_terminal(&controlling.handle, &run_id, RUN_WAIT).await;

    // No real turn runs behind the scripted member, so the step resolves
    // through the timeout ladder — typed, never a phantom completion.
    assert_eq!(
        run.status,
        MobRunStatus::Failed,
        "scripted member serves no terminal; the step times out typed"
    );

    // Exactly TWO delivery attempts, byte-identical, same input_id.
    let received = responder.received_deliveries();
    assert_eq!(
        received.len(),
        2,
        "exactly one resend after the dropped reply: {} deliveries; failure ledger: {:?}",
        received.len(),
        run.failure_ledger,
    );
    assert_eq!(
        received[0], received[1],
        "the resend is byte-identical (same input_id, same directive)"
    );
    assert!(
        received[0].turn.is_some(),
        "the delivery carries the turn directive"
    );

    let obligations = controlling.handle.remote_turn_obligations_observation();
    assert_eq!(
        obligations.len(),
        1,
        "a timeout without terminal or certified no-effect keeps durable custody"
    );
    assert_eq!(
        obligations[0].1, received[0].input_id,
        "custody remains keyed to the exact byte-identical resend UUID"
    );

    responder.shutdown();
    scripted_host.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_submit_work_ingress_admission_carries_exact_incarnation() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted_host = spawn_scripted_host_peer("xhf-submit-admission-host").await;
    let member_endpoint = std::sync::Arc::new(
        spawn_peer_comms_endpoint("xhf-submit-admission-member", true, None).await,
    );
    let responder = spawn_scripted_member_turn_responder(std::sync::Arc::clone(&member_endpoint));
    scripted_host.script_member_identity(
        "admitted-worker",
        support::member_identity_of(&member_endpoint),
    );
    scripted_host.bind_member_endpoint("admitted-worker", std::sync::Arc::clone(&member_endpoint));

    let controlling = create_controlling_mob("xhf-submit-admission").await;
    controlling.bind_scripted(&scripted_host).await;
    let host_id = scripted_host
        .endpoint
        .runtime
        .public_key()
        .to_peer_id()
        .to_string();
    controlling
        .spawn_placed("worker", "admitted-worker", &host_id)
        .await
        .expect("placed worker materializes on scripted host");
    let roster_entry = controlling
        .handle
        .get_member(&identity("admitted-worker"))
        .await
        .expect("get placed member")
        .expect("placed member exists");
    let session_id = roster_entry
        .bridge_session_id()
        .expect("placed member carries remote session")
        .to_string();

    controlling
        .handle
        .member(&identity("admitted-worker"))
        .await
        .expect("placed member handle")
        .send(
            "admit with exact incarnation",
            meerkat_core::HandlingMode::Queue,
        )
        .await
        .expect("placed ingress admission succeeds");

    let deliveries = responder.received_deliveries();
    assert_eq!(deliveries.len(), 1, "one admission delivery");
    uuid::Uuid::parse_str(&deliveries[0].input_id)
        .expect("placed admission transport id is a canonical UUID");
    assert!(
        deliveries[0].transcript_interaction_id.is_none(),
        "absent caller transcript identity stays absent and independent from transport dedup"
    );
    let expected = deliveries[0]
        .expected_member
        .as_ref()
        .expect("placed ingress admission carries exact incarnation");
    assert_eq!(expected.mob_id, controlling.mob_id.to_string());
    assert_eq!(expected.agent_identity, "admitted-worker");
    assert_eq!(expected.host_id, host_id);
    assert_eq!(expected.member_session_id, session_id);
    assert_eq!(
        expected.generation,
        roster_entry.agent_runtime_id.generation.get()
    );
    assert_eq!(expected.fence_token, roster_entry.fence_token.get());

    responder.shutdown();
    scripted_host.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn placed_submit_work_completion_survives_two_lost_replies_after_acceptance() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted_host = spawn_scripted_host_peer("xhf-submit-completion-host").await;
    let member_endpoint = std::sync::Arc::new(
        spawn_peer_comms_endpoint("xhf-submit-completion-member", true, None).await,
    );
    let responder = spawn_scripted_member_turn_responder(std::sync::Arc::clone(&member_endpoint));
    responder.complete_plain_deliveries_via_event_pump();
    scripted_host.script_member_identity(
        "completed-worker",
        support::member_identity_of(&member_endpoint),
    );
    scripted_host.bind_member_endpoint("completed-worker", std::sync::Arc::clone(&member_endpoint));

    let controlling = create_controlling_mob("xhf-submit-completion").await;
    controlling.bind_scripted(&scripted_host).await;
    let host_id = scripted_host
        .endpoint
        .runtime
        .public_key()
        .to_peer_id()
        .to_string();
    controlling
        .spawn_placed("worker", "completed-worker", &host_id)
        .await
        .expect("placed worker materializes on scripted host");
    let roster_entry = controlling
        .handle
        .get_member(&identity("completed-worker"))
        .await
        .expect("get placed member")
        .expect("placed member exists");
    let session_id = roster_entry
        .bridge_session_id()
        .expect("placed member carries remote session")
        .to_string();
    responder.set_expected_incarnation(
        roster_entry.agent_runtime_id.generation.get(),
        roster_entry.fence_token.get(),
    );

    // Both the Accepted response and the one byte-identical resend's
    // Deduplicated response are lost. The transport error is not no-effect
    // evidence: the already-registered exact waiter must still converge from
    // the durable interaction sidecar produced by the first acceptance.
    responder.drop_next_deliver_replies(2);
    let receipt = tokio::time::timeout(
        Duration::from_secs(20),
        controlling
            .handle
            .member(&identity("completed-worker"))
            .await
            .expect("member handle")
            .internal_turn("complete through the remote pump"),
    )
    .await
    .expect("placed completion stays bounded")
    .expect("two lost replies still converge from terminal completion");
    assert_eq!(receipt.identity.as_str(), "completed-worker");

    let deliveries = responder.received_deliveries();
    assert_eq!(
        deliveries.len(),
        2,
        "two lost replies still cause only the one bounded resend"
    );
    assert_eq!(deliveries[0], deliveries[1], "resend is byte-identical");
    assert!(
        deliveries[0].turn.is_none(),
        "SubmitWork is an ordinary delivery"
    );
    uuid::Uuid::parse_str(&deliveries[0].input_id)
        .expect("production SubmitWork payload correlation is a UUID");
    assert_eq!(
        deliveries[0].transcript_interaction_id.as_deref(),
        Some(deliveries[0].input_id.as_str()),
        "tracked completion transcript identity must equal its sidecar/waiter key"
    );
    let expected = deliveries[0]
        .expected_member
        .as_ref()
        .expect("placed ordinary delivery carries exact incarnation");
    assert_eq!(expected.mob_id, controlling.mob_id.to_string());
    assert_eq!(expected.agent_identity, "completed-worker");
    assert_eq!(expected.host_id, host_id);
    assert_eq!(expected.member_session_id, session_id);
    assert_eq!(
        expected.generation,
        roster_entry.agent_runtime_id.generation.get()
    );
    assert_eq!(expected.fence_token, roster_entry.fence_token.get());

    responder.shutdown();
    scripted_host.shutdown();
}

// ==========================================================================
// T-F6 — generation bump mid-step fails the step typed (before the step
// timeout elapses)
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn generation_bump_mid_step_fails_step_typed() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let gate = StallGate::new();
    let mut opts = HostFixtureOptions::named("xhf-t6-host-b").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_stalling(gate.clone()));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob_with_flows(
        "xhf-t6",
        vec![(
            FlowId::from("gen-bump-step"),
            // Step timeout FAR above the wait bound: the typed generation
            // failure must beat it (fail-fast, not timeout-laundered).
            single_step_flow_with_timeout("worker", "go", 120_000),
        )],
    )
    .await;
    let report = controlling.bind_fixture(&fixture).await;

    controlling
        .spawn_placed("worker", "b6", &report.host_id)
        .await
        .expect("b6 materializes on host B");

    let run_id = controlling
        .handle
        .run_flow(FlowId::from("gen-bump-step"), serde_json::json!({}))
        .await
        .expect("run gen-bump flow");

    // Wait until the directed turn is in flight (obligation recorded), then
    // respawn the placed member (ADJ-24 re-materialization, generation bump).
    wait_until("remote turn obligation recorded", || async {
        !controlling
            .handle
            .remote_turn_obligations_observation()
            .is_empty()
    })
    .await;
    tokio::time::timeout(Duration::from_secs(95), async {
        loop {
            match controlling.handle.respawn(identity("b6"), None).await {
                Ok(receipt) => break Ok(receipt),
                Err(MobRespawnError::Mob(MobError::MemberRetirementInProgress { .. })) => {
                    // The owning host retained the exact old-generation
                    // teardown after its bounded observation expired. Respawn
                    // is level-triggered at that same identity/incarnation;
                    // retry joins/reobserves the durable Retiring saga and
                    // cannot target the replacement before it commits.
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(error) => break Err(error),
            }
        }
    })
    .await
    .expect("respawn converges within the fixture's one outer bound")
    .expect("respawn bumps the placed member's generation");

    let run = wait_for_flow_run_terminal(&controlling.handle, &run_id, RUN_WAIT).await;
    assert_eq!(
        run.status,
        MobRunStatus::Failed,
        "generation bump mid-step fails the run typed"
    );
    assert!(
        run.failure_ledger
            .iter()
            .any(|entry| entry.reason.contains("generation")),
        "failure names the generation change: {:?}",
        run.failure_ledger
    );

    // Obligation resolved on the typed-failure path; no cross-generation
    // attribution ever happened (the step failed, it did not complete).
    wait_for_obligations_resolved(&controlling).await;
    gate.release();
    fixture.shutdown().await;
}

// ==========================================================================
// T-F7 — pre-V4 decode reject is a typed step failure (no member turn ran)
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn pre_v4_decode_reject_is_typed_step_failure() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted_host = spawn_scripted_host_peer("xhf-t7-host").await;
    let member_endpoint =
        std::sync::Arc::new(spawn_peer_comms_endpoint("xhf-t7-member", true, None).await);
    let responder = spawn_scripted_member_turn_responder(std::sync::Arc::clone(&member_endpoint));
    scripted_host.script_member_identity("b7", support::member_identity_of(&member_endpoint));
    scripted_host.bind_member_endpoint("b7", std::sync::Arc::clone(&member_endpoint));

    let controlling = create_controlling_mob_with_flows(
        "xhf-t7",
        vec![(
            FlowId::from("decode-step"),
            single_step_flow("worker", "go"),
        )],
    )
    .await;
    controlling.bind_scripted(&scripted_host).await;
    let host_id = scripted_host
        .endpoint
        .runtime
        .public_key()
        .to_peer_id()
        .to_string();
    controlling
        .spawn_placed("worker", "b7", &host_id)
        .await
        .expect("b7 materializes on the scripted host");

    // The pre-V4 receiver shape: a directive-bearing payload fails the
    // member's deny_unknown_fields decode → typed rejection reply (never an
    // undirected turn).
    responder.reject_next_deliver_decode();

    let run_id = controlling
        .handle
        .run_flow(FlowId::from("decode-step"), serde_json::json!({}))
        .await
        .expect("run decode flow");
    let run = wait_for_flow_run_terminal(&controlling.handle, &run_id, RUN_WAIT).await;
    assert_eq!(
        run.status,
        MobRunStatus::Failed,
        "decode reject fails the step typed at dispatch"
    );
    assert!(
        run.failure_ledger
            .iter()
            .any(|entry| entry.reason.contains("turn_directive_unsupported")),
        "run ledger preserves the pre-V4 semantic unsupported cause: {:?}",
        run.failure_ledger
    );

    // The decode reject fired at admission: no turn ran (the responder
    // records rejected deliveries separately from admitted ones).
    assert_eq!(
        responder.admitted_delivery_count(),
        0,
        "no member turn was admitted"
    );
    assert_eq!(
        responder.received_deliveries().len(),
        1,
        "a terminal command-level decode rejection is not resent"
    );

    wait_for_obligations_resolved(&controlling).await;
    responder.shutdown();
    scripted_host.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn recovered_pre_v4_decode_reject_closes_same_id_pending_without_a_turn() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted_host = spawn_scripted_host_peer("xhf-t7-recovered-host").await;
    let member_endpoint =
        std::sync::Arc::new(spawn_peer_comms_endpoint("xhf-t7-recovered-member", true, None).await);
    let responder = spawn_scripted_member_turn_responder(std::sync::Arc::clone(&member_endpoint));
    scripted_host.script_member_identity(
        "b7-recovered",
        support::member_identity_of(&member_endpoint),
    );
    scripted_host.bind_member_endpoint("b7-recovered", std::sync::Arc::clone(&member_endpoint));

    let controlling = create_controlling_mob_with_flows(
        "xhf-t7-recovered",
        vec![(
            FlowId::from("decode-recovery-step"),
            single_step_flow_with_timeout("worker", "go", 120_000),
        )],
    )
    .await;
    controlling.bind_scripted(&scripted_host).await;
    let host_id = scripted_host
        .endpoint
        .runtime
        .public_key()
        .to_peer_id()
        .to_string();
    controlling
        .spawn_placed("worker", "b7-recovered", &host_id)
        .await
        .expect("recovery worker materializes on the scripted host");

    // Original send + ADJ-4 resend both time out before admission. The
    // controller therefore retains Pending custody, while this fixture can
    // prove that neither attempt ran a member turn.
    responder.silence_next_deliveries_before_admission(2);
    let run_id = controlling
        .handle
        .run_flow(FlowId::from("decode-recovery-step"), serde_json::json!({}))
        .await
        .expect("start flow whose remote input remains ambiguous");
    wait_until("both no-admission delivery attempts", || async {
        responder.received_deliveries().len() >= 2
    })
    .await;
    let before_restart = responder.received_deliveries();
    assert_eq!(
        before_restart.len(),
        2,
        "one original plus one exact resend"
    );
    assert_eq!(before_restart[0], before_restart[1]);
    assert_eq!(responder.admitted_delivery_count(), 0);
    assert_eq!(
        controlling
            .handle
            .remote_turn_obligations_observation()
            .len(),
        1,
        "ambiguous no-admission timeouts retain exact Pending custody"
    );
    let durable_input_id = before_restart[0].input_id.clone();
    let durable_intents = controlling
        .storage_runs
        .list_remote_turn_intents(&run_id)
        .await
        .expect("read replay-complete remote-turn intent before restart");
    assert_eq!(
        durable_intents.len(),
        1,
        "ambiguous Pending custody must retain one private replay intent"
    );
    assert_eq!(
        durable_intents[0].obligation.input_id, durable_input_id,
        "private replay intent and public delivery must share one idempotency key"
    );

    // The recovered reconciler replays the durable command at the SAME id.
    // A pre-V4 receiver rejects the directive at command decode, which is an
    // authenticated no-effect result and must close the recovered ticket.
    responder.reject_next_deliver_decode();
    let controlling = controlling.crash_restart().await;
    wait_until("recovered same-id decode rejection", || async {
        responder.received_deliveries().len() >= 3
    })
    .await;
    wait_for_obligations_resolved(&controlling).await;
    let recovered_run = wait_for_flow_run_terminal(&controlling.handle, &run_id, RUN_WAIT).await;
    assert_eq!(recovered_run.status, MobRunStatus::Failed);
    assert!(
        recovered_run
            .failure_ledger
            .iter()
            .any(|entry| entry.reason.contains("turn_directive_unsupported")),
        "recovered terminal preserves the same semantic unsupported cause: {:?}",
        recovered_run.failure_ledger
    );

    let deliveries = responder.received_deliveries();
    assert_eq!(deliveries.len(), 3, "the terminal replay is not resent");
    assert!(
        deliveries
            .iter()
            .all(|delivery| delivery.input_id == durable_input_id),
        "recovery reuses the exact durable idempotency key: {deliveries:?}"
    );
    assert_eq!(
        responder.admitted_delivery_count(),
        0,
        "neither the ambiguous setup nor recovered decode rejection ran a turn"
    );

    responder.shutdown();
    scripted_host.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn command_unavailable_resends_once_then_retains_ambiguous_obligation_without_a_turn() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted_host = spawn_scripted_host_peer("xhf-t7-unavailable-host").await;
    let member_endpoint = std::sync::Arc::new(
        spawn_peer_comms_endpoint("xhf-t7-unavailable-member", true, None).await,
    );
    let responder = spawn_scripted_member_turn_responder(std::sync::Arc::clone(&member_endpoint));
    scripted_host.script_member_identity(
        "b7-unavailable",
        support::member_identity_of(&member_endpoint),
    );
    scripted_host.bind_member_endpoint("b7-unavailable", std::sync::Arc::clone(&member_endpoint));

    let controlling = create_controlling_mob_with_flows(
        "xhf-t7-unavailable",
        vec![(
            FlowId::from("unavailable-step"),
            single_step_flow_with_timeout("worker", "go", 30_000),
        )],
    )
    .await;
    controlling.bind_scripted(&scripted_host).await;
    let host_id = scripted_host
        .endpoint
        .runtime
        .public_key()
        .to_peer_id()
        .to_string();
    controlling
        .spawn_placed("worker", "b7-unavailable", &host_id)
        .await
        .expect("unavailable worker materializes on the scripted host");

    responder.reject_next_deliver_unavailable(2);
    let run_id = controlling
        .handle
        .run_flow(FlowId::from("unavailable-step"), serde_json::json!({}))
        .await
        .expect("start unavailable flow");
    let run = wait_for_flow_run_terminal(&controlling.handle, &run_id, RUN_WAIT).await;
    assert_eq!(run.status, MobRunStatus::Failed);
    let deliveries = responder.received_deliveries();
    assert_eq!(deliveries.len(), 2, "Unavailable gets exactly one resend");
    assert_eq!(deliveries[0], deliveries[1], "resend is byte-identical");
    assert_eq!(
        responder.admitted_delivery_count(),
        0,
        "both Unavailable replies reject before member input admission"
    );
    assert_eq!(
        controlling
            .handle
            .remote_turn_obligations_observation()
            .len(),
        1,
        "command-level Unavailable is retryable but is not certified no-effect; exact custody must remain discoverable for reconciliation"
    );

    responder.shutdown();
    scripted_host.shutdown();
}

// ==========================================================================
// T-F8 — unreachable host: typed failure after exactly one resend
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn directive_to_unreachable_host_fails_typed_after_single_resend() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let scripted_host = spawn_scripted_host_peer("xhf-t8-host").await;
    let member_endpoint =
        std::sync::Arc::new(spawn_peer_comms_endpoint("xhf-t8-member", true, None).await);
    let responder = spawn_scripted_member_turn_responder(std::sync::Arc::clone(&member_endpoint));
    scripted_host.script_member_identity("b8", support::member_identity_of(&member_endpoint));
    scripted_host.bind_member_endpoint("b8", std::sync::Arc::clone(&member_endpoint));

    let controlling = create_controlling_mob_with_flows(
        "xhf-t8",
        vec![(
            FlowId::from("unreachable-step"),
            single_step_flow_with_timeout("worker", "go", 3_000),
        )],
    )
    .await;
    controlling.bind_scripted(&scripted_host).await;
    let host_id = scripted_host
        .endpoint
        .runtime
        .public_key()
        .to_peer_id()
        .to_string();
    controlling
        .spawn_placed("worker", "b8", &host_id)
        .await
        .expect("b8 materializes on the scripted host");

    // Drop BOTH replies: attempt + single resend both time out — the wire
    // twin of an unreachable/partitioned member host.
    responder.drop_next_deliver_replies(2);

    let run_id = controlling
        .handle
        .run_flow(FlowId::from("unreachable-step"), serde_json::json!({}))
        .await
        .expect("run unreachable flow");
    let run = wait_for_flow_run_terminal(&controlling.handle, &run_id, RUN_WAIT).await;
    assert_eq!(
        run.status,
        MobRunStatus::Failed,
        "unreachable member host fails the step typed"
    );

    // Exactly two attempts: the original send + the single ADJ-4 resend.
    let received = responder.received_deliveries();
    assert_eq!(
        received.len(),
        2,
        "exactly one resend, then terminal typed failure"
    );
    assert_eq!(
        received[0], received[1],
        "partition retry is byte-identical"
    );

    let obligations = controlling.handle.remote_turn_obligations_observation();
    assert_eq!(
        obligations.len(),
        1,
        "two lost replies prove neither no-effect nor terminal; custody must survive"
    );
    assert_eq!(obligations[0].1, received[0].input_id);
    responder.shutdown();
    scripted_host.shutdown();
}

// ==========================================================================
// T-F9 — TurnDirectiveUnsupported at admission (fail-closed backstop on a
// runtime that cannot host tracked turns)
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn turn_directive_unsupported_rejected_at_admission() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    // Ephemeral host: no durable journal, so no tracked-turn registration —
    // the machine classifies such placements RejectedHostIncapable and never
    // dispatches; this row drives the RAW backstop directly.
    let fixture = spawn_host_daemon_fixture(HostFixtureOptions::named("xhf-t9-host-b").ephemeral())
        .await
        .expect("spawn ephemeral host fixture");

    let probe = spawn_peer_comms_endpoint("xhf-t9-supervisor", true, None).await;
    probe.trust(fixture.host_peer_descriptor()).await;
    let mob_id = format!("xhf-t9-{}", uuid::Uuid::new_v4().simple());
    let ack = bind_then_materialize(&probe, &fixture, &mob_id, "eph-member").await;
    let member = member_descriptor_from_ack("eph-member", &ack);
    probe.trust(member.clone()).await;

    let directive = BridgeTurnDirective {
        correlation: BridgeTurnCorrelation {
            run_id: "run-t9".to_string(),
            step_id: "step-1".to_string(),
        },
        tool_overlay: None,
    };
    let command = raw_deliver_member_input_command(
        &probe,
        &mob_id,
        &uuid::Uuid::new_v4().to_string(),
        "directed",
        member_incarnation_from_ack(&fixture, &mob_id, "eph-member", &ack, 1, 1, 1),
        Some(directive),
    );
    let reply = probe
        .send_bridge_command_raw(&member, &command, FIXTURE_BRIDGE_TIMEOUT)
        .await
        .expect("directive-bearing delivery reply");
    match reply {
        BridgeReply::Delivery(response) => match response.outcome {
            BridgeDeliveryOutcome::Rejected { cause, .. } => {
                assert!(
                    matches!(
                        cause,
                        BridgeDeliveryRejectionCause::TurnDirectiveUnsupported { .. }
                    ),
                    "admission reject cause is TurnDirectiveUnsupported: {cause:?}"
                );
            }
            other => panic!("directive-bearing delivery must be rejected, got {other:?}"),
        },
        other => panic!("expected delivery reply, got {other:?}"),
    }

    // No turn ran, no journal row.
    assert!(
        fixture.turn_outcome_rows(&mob_id).await.is_empty(),
        "no journal row for the rejected directive"
    );

    fixture.shutdown().await;
}

// ==========================================================================
// T-F10 — flow completion requires NO console subscription (A17 pin, kept
// separate from T-F1 so regressions cannot mask it)
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn flow_completion_requires_no_console_subscription() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let mut opts = HostFixtureOptions::named("xhf-t10-host-b").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_completing("standalone-done"));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob_with_flows(
        "xhf-t10",
        vec![(
            FlowId::from("standalone-step"),
            single_step_flow("worker", "go"),
        )],
    )
    .await;
    let report = controlling.bind_fixture(&fixture).await;

    controlling
        .spawn_placed("worker", "b10", &report.host_id)
        .await
        .expect("b10 materializes on host B");

    // NO subscriber exists before or during the run.
    let run_id = controlling
        .handle
        .run_flow(FlowId::from("standalone-step"), serde_json::json!({}))
        .await
        .expect("run standalone flow");
    let run = wait_for_flow_run_terminal(&controlling.handle, &run_id, RUN_WAIT).await;
    assert_eq!(
        run.status,
        MobRunStatus::Completed,
        "flow completes with zero subscriptions attached; failures={:?}",
        run.failure_ledger
    );
    wait_for_obligations_resolved(&controlling).await;

    // Subscribing only AFTER the terminal still serves the historical rows
    // (the durable log is the read authority; observation was never load-
    // bearing for completion).
    let stream = controlling
        .handle
        .subscribe_agent_events(&identity("b10"))
        .await;
    assert!(
        stream.is_ok(),
        "post-terminal subscription to the placed member is servable: {:?}",
        stream.err()
    );

    fixture.shutdown().await;
}

// ==========================================================================
// T-F11 — hard cancel ends a stalled remote turn; Cancel scope gates it
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn hard_cancel_member_ends_stalled_remote_turn() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let gate = StallGate::new();
    let mut opts = HostFixtureOptions::named("xhf-t11-host-b").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_stalling(gate.clone()));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = support::create_controlling_mob("xhf-t11").await;
    let report = controlling.bind_fixture(&fixture).await;

    controlling
        .spawn_placed("worker", "b11", &report.host_id)
        .await
        .expect("b11 materializes on host B");

    // Merged-stream observation for the cancelled turn's terminal.
    let router = controlling
        .handle
        .subscribe_mob_events()
        .await
        .expect("mob-wide merged stream subscribes");

    // Start a stalled member turn through the ordinary member-send path
    // (delivery acks at admission; the turn itself parks on host B).
    let member = controlling
        .handle
        .member(&identity("b11"))
        .await
        .expect("member handle for b11");
    member
        .send("stall forever", meerkat_core::HandlingMode::Queue)
        .await
        .expect("stalled member turn is admitted");

    // Hard cancel is defined on the CURRENT run: converge on the stalled
    // run actually starting member-side before cancelling (the verb ack
    // otherwise races the run start and no-ops on an idle runtime). The
    // member runtime's control snapshot is the deterministic signal.
    let mob_id = controlling.mob_id.to_string();
    let member_session_text = fixture
        .host_binding_record(&mob_id)
        .await
        .materialized
        .get("b11")
        .expect("b11 materialized row")
        .session_id
        .clone();
    let member_session = meerkat_core::SessionId::parse(&member_session_text)
        .expect("materialized session id parses");
    let member_adapter = fixture
        .member_runtime_adapter
        .clone()
        .expect("member-build fixture exposes the runtime adapter");
    support::wait_until("stalled member run bound member-side", || async {
        member_adapter
            .meerkat_machine_archive_snapshot(&member_session)
            .await
            .is_some_and(|snapshot| snapshot.control.current_run_id.is_some())
    })
    .await;

    // A non-owner principal WITHOUT Cancel scope is denied typed at the gate.
    controlling
        .grant(
            "watcher-only",
            &[meerkat_mob::machines::mob_machine::ControlScope::List],
            None,
        )
        .await;
    let denied = controlling
        .handle_as("watcher-only")
        .hard_cancel_member(
            support::control_principal("watcher-only"),
            identity("b11"),
            "not allowed",
        )
        .await;
    match denied {
        Err(MobError::ScopeDenied(denial)) => {
            assert_eq!(
                denial.required,
                meerkat_mob::machines::mob_machine::ControlScope::Cancel,
                "hard cancel requires the Cancel scope"
            );
        }
        other => panic!("expected ScopeDenied for hard cancel, got {other:?}"),
    }

    // The owner hard-cancels the stalled remote turn: typed ack.
    controlling
        .handle
        .hard_cancel_member(
            meerkat_mob::MobControlPrincipal::Owner,
            identity("b11"),
            "test hard cancel",
        )
        .await
        .expect("owner hard cancel is acked by the member host");

    // ACK is terminal truth, not signal-delivery truth: the receiver
    // level-reasserts the exact run-scoped cancel and withholds this RPC reply
    // until that run is unbound/terminal. No caller retry loop is needed (and
    // a byte-identical transport retry after reply loss cannot target a newer
    // run because the request carries the original expected_run_id).
    let after_ack = member_adapter
        .meerkat_machine_archive_snapshot(&member_session)
        .await
        .expect("member runtime snapshot exists after hard-cancel ACK");
    assert_eq!(
        after_ack.control.current_run_id, None,
        "hard-cancel ACK must not precede exact-run terminal/unbound truth"
    );

    drop(router);
    gate.release();
    fixture.shutdown().await;
}

// ==========================================================================
// T-F11a - run-fenced Stop of a live LOCAL member run by its run_started id
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn stop_member_run_stops_live_local_run_by_its_run_started_id() {
    use futures::StreamExt as _;

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let gate = StallGate::new();
    let controlling = support::create_controlling_mob_with_local_llm_client(
        "xhf-t11a",
        scripted_member_client_stalling(gate.clone()),
    )
    .await;
    controlling
        .handle
        .spawn_spec(
            meerkat_mob::SpawnMemberSpec::new("worker", "a11a")
                .with_backend(meerkat_mob::MobBackendKind::Session),
        )
        .await
        .expect("spawn local worker a11a");

    let mut events = controlling
        .handle
        .subscribe_agent_events(&identity("a11a"))
        .await
        .expect("subscribe to the local member's events");
    controlling
        .handle
        .member(&identity("a11a"))
        .await
        .expect("member handle for a11a")
        .send("stall forever", meerkat_core::HandlingMode::Queue)
        .await
        .expect("stalled local turn is admitted");
    let started_run_id = tokio::time::timeout(RUN_WAIT, async {
        while let Some(envelope) = events.next().await {
            if let meerkat_core::AgentEvent::RunStarted { identity, .. } = envelope.payload
                && let Some(run_id) = identity.run_id
            {
                return run_id;
            }
        }
        panic!("local member event stream ended before run_started");
    })
    .await
    .expect("run_started with a run id arrives from the local member");
    gate.wait_until_entered().await;

    let stale = meerkat_core::lifecycle::RunId::new();
    let stale_receipt = controlling
        .handle
        .stop_member_run(
            meerkat_mob::MobControlPrincipal::Owner,
            identity("a11a"),
            stale.clone(),
            "stale selection",
        )
        .await
        .expect("stale local stop is a typed receipt");
    assert_eq!(
        stale_receipt,
        meerkat_contracts::WireRunStopReceipt::NotCurrent {
            run_id: stale.to_string(),
            current_run_id: Some(started_run_id.to_string()),
        },
        "a stale local stop is not_current and leaves the live run alone"
    );

    let receipt = controlling
        .handle
        .stop_member_run(
            meerkat_mob::MobControlPrincipal::Owner,
            identity("a11a"),
            started_run_id.clone(),
            "stop from the owner",
        )
        .await
        .expect("local stop is a typed receipt");
    let meerkat_contracts::WireRunStopReceipt::Stopped {
        run_id,
        contributors,
    } = receipt
    else {
        panic!("expected a stopped receipt for the live local run, got {receipt:?}");
    };
    assert_eq!(run_id, started_run_id.to_string());
    assert!(
        !contributors.is_empty(),
        "the stalled turn input contributed to the stopped run"
    );
    assert!(
        contributors.iter().all(|contributor| contributor.completion
            == meerkat_contracts::WireRunStopCompletion::Cancelled),
        "every contributor of the stopped run is cancelled: {contributors:?}"
    );

    let again = controlling
        .handle
        .stop_member_run(
            meerkat_mob::MobControlPrincipal::Owner,
            identity("a11a"),
            started_run_id.clone(),
            "stop again",
        )
        .await
        .expect("repeated local stop is a typed receipt");
    assert!(
        matches!(
            again,
            meerkat_contracts::WireRunStopReceipt::NotCurrent { ref run_id, .. }
                if run_id == &started_run_id.to_string()
        ),
        "{again:?}"
    );

    gate.release();
}

// ==========================================================================
// The fail-stop restart fixture refuses a cut with a turn in flight
// ==========================================================================

/// `restart_after_actor_fail_stop` stands in for a process exit, which
/// writes nothing. Its session service shutdown would end a turn in flight
/// with RunFailed, so a restart over that cut would read a shutdown's
/// outcome, not a crash's. The fixture refuses the cut by name instead.
#[tokio::test(flavor = "multi_thread")]
#[should_panic(expected = "have a turn in flight")]
async fn a_fail_stop_restart_refuses_a_cut_with_a_turn_in_flight() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let gate = StallGate::new();
    let controlling = support::create_controlling_mob_with_local_llm_client(
        "xhf-fail-stop-cut",
        scripted_member_client_stalling(gate.clone()),
    )
    .await;
    controlling
        .handle
        .spawn_spec(
            meerkat_mob::SpawnMemberSpec::new("worker", "a12c")
                .with_backend(meerkat_mob::MobBackendKind::Session),
        )
        .await
        .expect("spawn local worker a12c");
    controlling
        .handle
        .member(&identity("a12c"))
        .await
        .expect("member handle for a12c")
        .send("stall forever", meerkat_core::HandlingMode::Queue)
        .await
        .expect("stalled local turn is admitted");
    gate.wait_until_entered().await;
    let _restarted = controlling.restart_after_actor_fail_stop().await;
}

// ==========================================================================
// T-F11b - run-fenced Stop of a live placed-member run by its run_started id
// ==========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn stop_member_run_stops_live_placed_run_by_its_run_started_id() {
    use futures::StreamExt as _;

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let gate = StallGate::new();
    let mut opts = HostFixtureOptions::named("xhf-t11b-host-b").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_stalling(gate.clone()));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = support::create_controlling_mob("xhf-t11b").await;
    let report = controlling.bind_fixture(&fixture).await;

    controlling
        .spawn_placed("worker", "b11b", &report.host_id)
        .await
        .expect("b11b materializes on host B");

    // The client reads the run id exactly as a surface client does: from the
    // member's `run_started` event.
    let mut events = controlling
        .handle
        .subscribe_agent_events(&identity("b11b"))
        .await
        .expect("subscribe to the placed member's events");
    let member = controlling
        .handle
        .member(&identity("b11b"))
        .await
        .expect("member handle for b11b");
    member
        .send("stall forever", meerkat_core::HandlingMode::Queue)
        .await
        .expect("stalled member turn is admitted");
    let started_run_id = tokio::time::timeout(RUN_WAIT, async {
        while let Some(envelope) = events.next().await {
            if let meerkat_core::AgentEvent::RunStarted { identity, .. } = envelope.payload
                && let Some(run_id) = identity.run_id
            {
                return run_id;
            }
        }
        panic!("placed member event stream ended before run_started");
    })
    .await
    .expect("run_started with a run id arrives from the placed member");
    gate.wait_until_entered().await;

    // A stale run id is `not_current` and names the live run; nothing stops.
    let stale = meerkat_core::lifecycle::RunId::new();
    let stale_receipt = controlling
        .handle
        .stop_member_run(
            meerkat_mob::MobControlPrincipal::Owner,
            identity("b11b"),
            stale.clone(),
            "stale selection",
        )
        .await
        .expect("stale placed stop is a typed receipt");
    assert_eq!(
        stale_receipt,
        meerkat_contracts::WireRunStopReceipt::NotCurrent {
            run_id: stale.to_string(),
            current_run_id: Some(started_run_id.to_string()),
        },
        "a stale placed stop is not_current and leaves the live run alone"
    );

    // Stopping the run_started id stops exactly that run: its contributor is
    // cancelled and the receipt waits for the committed terminal.
    let receipt = controlling
        .handle
        .stop_member_run(
            meerkat_mob::MobControlPrincipal::Owner,
            identity("b11b"),
            started_run_id.clone(),
            "stop from the controller",
        )
        .await
        .expect("placed stop is a typed receipt");
    let meerkat_contracts::WireRunStopReceipt::Stopped {
        run_id,
        contributors,
    } = receipt
    else {
        panic!("expected a stopped receipt for the live placed run, got {receipt:?}");
    };
    assert_eq!(run_id, started_run_id.to_string());
    assert!(
        !contributors.is_empty(),
        "the stalled turn input contributed to the stopped run"
    );
    assert!(
        contributors.iter().all(|contributor| contributor.completion
            == meerkat_contracts::WireRunStopCompletion::Cancelled),
        "every contributor of the stopped run is cancelled: {contributors:?}"
    );

    // The stop is terminal truth on the member host.
    let mob_id = controlling.mob_id.to_string();
    let member_session_text = fixture
        .host_binding_record(&mob_id)
        .await
        .materialized
        .get("b11b")
        .expect("b11b materialized row")
        .session_id
        .clone();
    let member_session = meerkat_core::SessionId::parse(&member_session_text)
        .expect("materialized session id parses");
    let member_adapter = fixture
        .member_runtime_adapter
        .clone()
        .expect("member-build fixture exposes the runtime adapter");
    let after_stop = member_adapter
        .meerkat_machine_archive_snapshot(&member_session)
        .await
        .expect("member runtime snapshot exists after the stop receipt");
    assert_eq!(
        after_stop.control.current_run_id, None,
        "the stop receipt must not precede the run's terminal"
    );

    // Stopping the same run again is `not_current`: the run already ended.
    let again = controlling
        .handle
        .stop_member_run(
            meerkat_mob::MobControlPrincipal::Owner,
            identity("b11b"),
            started_run_id.clone(),
            "stop again",
        )
        .await
        .expect("repeated placed stop is a typed receipt");
    assert!(
        matches!(
            again,
            meerkat_contracts::WireRunStopReceipt::NotCurrent { ref run_id, .. }
                if run_id == &started_run_id.to_string()
        ),
        "{again:?}"
    );

    gate.release();
    fixture.shutdown().await;
}

// ==========================================================================
// A placed member resumed on its member host delivers its first turn only
// while the adopted session owes it (the host reads the session and reports
// it on the materialize ack).
// ==========================================================================

/// A placed spawn of `member` that resumes `session_id` on `host_id`.
fn placed_resume_of(
    member: &AgentIdentity,
    host_id: &str,
    session_id: &str,
    runtime_mode: meerkat_mob::MobRuntimeMode,
    initial_message: Option<&str>,
) -> meerkat_mob::SpawnMemberSpec {
    let mut spec = support::placed_spawn_spec("worker", member.as_str(), host_id);
    spec.runtime_mode = Some(runtime_mode);
    spec.launch_mode = meerkat_mob::launch::MemberLaunchMode::Resume {
        bridge_session_id: meerkat_core::SessionId::parse(session_id).expect("member session id"),
        resume_from_role: None,
    };
    match initial_message {
        Some(message) => spec.with_initial_message(message.to_string()),
        None => spec,
    }
}

async fn member_row(
    fixture: &support::HostDaemonFixture,
    mob_id: &str,
    member: &AgentIdentity,
) -> meerkat_mob::runtime::host_actor::MaterializedMemberRow {
    fixture
        .host_binding_record(mob_id)
        .await
        .materialized
        .get(member.as_str())
        .cloned()
        .expect("materialized member row")
}

fn request_count(requests: &std::sync::Mutex<Vec<Vec<meerkat_core::Message>>>) -> usize {
    requests.lock().expect("member request log").len()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_placed_autonomous_member_resumed_on_its_host_runs_no_second_kickoff() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut opts = HostFixtureOptions::named("xhf-resume-started-host").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_completing_recorded(
        "resume-done",
        std::sync::Arc::clone(&requests),
    ));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob("xhf-resume-started").await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();
    let member = identity("resumed-worker");

    let mut spec = support::placed_spawn_spec("worker", member.as_str(), &report.host_id)
        .with_initial_message("PLACED_KICKOFF token-kappa".to_string());
    spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::AutonomousHost);
    controlling
        .handle
        .spawn_spec(spec)
        .await
        .expect("placed autonomous member materializes");
    controlling
        .handle
        .wait_for_members_kickoff_complete(std::slice::from_ref(&member), Some(RUN_WAIT))
        .await
        .expect("the fresh kickoff completes");
    assert_eq!(
        request_count(&requests),
        1,
        "the fresh spawn ran its kickoff"
    );
    let session_id = member_row(&fixture, &mob_id, &member).await.session_id;

    controlling
        .handle
        .retire(member.clone())
        .await
        .expect("retire the placed member");
    controlling
        .handle
        .spawn_spec(placed_resume_of(
            &member,
            &report.host_id,
            &session_id,
            meerkat_mob::MobRuntimeMode::AutonomousHost,
            Some("PLACED_KICKOFF token-kappa"),
        ))
        .await
        .expect("the placed member resumes on its host");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        request_count(&requests),
        1,
        "the resume of a started session runs no second kickoff"
    );
    let row = member_row(&fixture, &mob_id, &member).await;
    assert_eq!(row.session_id, session_id);
    assert_eq!(
        row.adopted_first_turn,
        Some(meerkat_mob::runtime::bridge_protocol::BridgeAdoptedFirstTurn::Started)
    );

    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_placed_turn_driven_member_resumed_on_its_host_delivers_its_first_turn_once() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut opts = HostFixtureOptions::named("xhf-resume-owed-host").with_member_build();
    opts.member_llm_client = Some(scripted_member_client_completing_recorded(
        "resume-owed-done",
        std::sync::Arc::clone(&requests),
    ));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob("xhf-resume-owed").await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();
    let member = identity("owed-worker");

    // A turn-driven member spawned without a message never starts a turn.
    controlling
        .handle
        .spawn_spec(support::placed_spawn_spec(
            "worker",
            member.as_str(),
            &report.host_id,
        ))
        .await
        .expect("placed turn-driven member materializes");
    let session_id = member_row(&fixture, &mob_id, &member).await.session_id;
    controlling
        .handle
        .retire(member.clone())
        .await
        .expect("retire the placed member");

    // Its session still owes the first turn: the resume delivers it once.
    controlling
        .handle
        .spawn_spec(placed_resume_of(
            &member,
            &report.host_id,
            &session_id,
            meerkat_mob::MobRuntimeMode::TurnDriven,
            Some("PLACED_FIRST_TURN token-lambda"),
        ))
        .await
        .expect("the owed resume commits");
    wait_until("the owed first turn runs", || {
        let requests = std::sync::Arc::clone(&requests);
        async move { request_count(&requests) == 1 }
    })
    .await;
    controlling
        .handle
        .retire(member.clone())
        .await
        .expect("retire the placed member again");

    // Now it has started: a later resume delivers nothing.
    controlling
        .handle
        .spawn_spec(placed_resume_of(
            &member,
            &report.host_id,
            &session_id,
            meerkat_mob::MobRuntimeMode::TurnDriven,
            Some("PLACED_FIRST_TURN token-lambda"),
        ))
        .await
        .expect("the second resume commits");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        request_count(&requests),
        1,
        "the first turn ran exactly once over both resumes"
    );
    assert_eq!(
        member_row(&fixture, &mob_id, &member)
            .await
            .adopted_first_turn,
        Some(meerkat_mob::runtime::bridge_protocol::BridgeAdoptedFirstTurn::Started)
    );

    fixture.shutdown().await;
}

// ==========================================================================
// A governed placed member: the supervisor's deliveries bind through the
// member host's peer ingress binder, end to end through the controlling mob
// ==========================================================================

/// A placed member on a governed host takes the controlling mob's deliveries
/// through the host's peer ingress binder, end to end:
/// - an untracked delivery passes the supervisor's own response check: the
///   member admits it under its payload input id, and the tracked read of
///   that id finds the governed row;
/// - a tracked delivery sent while the member's previous turn still holds its
///   turn boundary is bound once that turn ends, and its completion reaches
///   the supervisor;
/// - the tracked cancel a stop sends ends a held tracked turn on the member
///   (a `Cancelled` host receipt, never `NoEffect`).
#[tokio::test(flavor = "multi_thread")]
async fn a_governed_placed_member_takes_supervisor_deliveries_end_to_end() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let governed = governed_peer_support::GovernedMember::new();
    let client = governed.client();
    let mut opts = HostFixtureOptions::named("xhf-governed-host-b").with_member_build();
    opts.member_llm_client = Some(client.clone());
    opts.governed_member = Some(governed.clone());
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn the governed member host");
    let controlling = create_controlling_mob("xhf-governed").await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();
    let worker = identity("governed-b1");
    controlling
        .spawn_placed("worker", worker.as_str(), &report.host_id)
        .await
        .expect("the governed member materializes on host B");
    let session_id = controlling
        .handle
        .get_member(&worker)
        .await
        .expect("roster read")
        .expect("placed member")
        .bridge_session_id()
        .expect("placed member names its remote session")
        .clone();
    let machine = fixture
        .member_session_service()
        .acquire_runtime_adapter(None)
        .expect("member runtime")
        .expect("member runtime adapter");
    let member = controlling
        .handle
        .member(&worker)
        .await
        .expect("member handle");

    // Untracked: the supervisor checks the member's answer against the payload
    // input id it sent, and the governed row is admitted under that id. Its
    // turn is held in its controller call, so the tracked delivery below
    // arrives while the member's turn boundary is held.
    client.hold();
    let entered = client.governed_entered();
    member
        .send(
            "an untracked governed delivery",
            meerkat_core::types::HandlingMode::Queue,
        )
        .await
        .expect("the supervisor reads the governed member's answer under its payload input id");
    wait_until("the untracked turn reaches its controller", || {
        let client = client.clone();
        async move { client.governed_entered() > entered }
    })
    .await;
    let offered = governed.supervisor_calls();
    let [untracked] = offered.as_slice() else {
        panic!("one supervisor delivery offered: {offered:?}");
    };
    assert_eq!(untracked.supervisor_tracked, Some(false));
    assert_eq!(
        untracked.input_id, untracked.event_key,
        "a supervisor delivery keeps its payload input id"
    );
    let stored = machine
        .tracked_delivery_input_state(&session_id, &untracked.event_key)
        .await
        .expect("tracked read")
        .expect("the payload input id reads the governed row");
    assert_eq!(stored.state.input_id.to_string(), untracked.event_key);
    assert!(
        stored
            .state
            .idempotency_key
            .as_ref()
            .is_some_and(|admitted| admitted.0 != untracked.event_key),
        "a governed row is admitted under its key's qualification"
    );
    assert!(stored.admitted_under_idempotency_key(&untracked.event_key));
    assert!(!stored.admitted_under_idempotency_key(&uuid::Uuid::new_v4().to_string()));

    // Tracked, sent while the untracked turn still holds the member's turn
    // boundary: the binding waits for that turn to end, then the member host
    // journals the governed turn's terminal and the completion reaches the
    // supervisor.
    let tracked_turn = {
        let handle = controlling.handle.clone();
        let worker = worker.clone();
        tokio::spawn(async move {
            handle
                .member(&worker)
                .await?
                .internal_turn("a tracked governed delivery")
                .await
        })
    };
    wait_until(
        "the tracked delivery is offered while the member is busy",
        || {
            let governed = std::sync::Arc::clone(&governed);
            async move { governed.supervisor_calls().len() == 2 }
        },
    )
    .await;
    client.release();
    tokio::time::timeout(RUN_WAIT, tracked_turn)
        .await
        .expect("the tracked completion is bounded")
        .expect("the tracked turn's task")
        .expect("the tracked governed turn's completion reaches the supervisor");
    let tracked = governed
        .supervisor_calls()
        .last()
        .cloned()
        .expect("the tracked delivery was offered");
    assert_eq!(tracked.supervisor_tracked, Some(true));
    assert_eq!(tracked.input_id, tracked.event_key);

    // A tracked turn held in its controller call: the tracked cancel the stop
    // sends reaches it on the member host.
    client.hold();
    let entered = client.governed_entered();
    let held_turn = {
        let handle = controlling.handle.clone();
        let worker = worker.clone();
        tokio::spawn(async move {
            handle
                .member(&worker)
                .await?
                .internal_turn("a held tracked governed delivery")
                .await
        })
    };
    wait_until("the held tracked turn reaches its controller", || {
        let client = client.clone();
        async move { client.governed_entered() > entered }
    })
    .await;
    let held = governed
        .supervisor_calls()
        .last()
        .cloned()
        .expect("the held delivery was offered");
    assert_eq!(held.supervisor_tracked, Some(true));
    assert_ne!(held.event_key, tracked.event_key);
    controlling
        .handle
        .stop()
        .await
        .expect("stop the controlling mob");
    wait_until("the tracked cancel ends the held turn", || {
        let machine = machine.clone();
        let session_id = session_id.clone();
        let key = held.event_key.clone();
        async move {
            machine
                .tracked_delivery_input_state(&session_id, &key)
                .await
                .ok()
                .flatten()
                .is_some_and(|stored| stored.seed.terminal_outcome.is_some())
        }
    })
    .await;
    let record = fixture.host_binding_record(&mob_id).await;
    let receipts = record
        .tracked_input_cancellations
        .get(worker.as_str())
        .cloned()
        .unwrap_or_default();
    assert!(
        receipts
            .iter()
            .any(|receipt| receipt.input_id == held.event_key
                && receipt.outcome
                    == meerkat_mob::runtime::host_actor::RecordedTrackedInputCancelKind::Cancelled),
        "the member host cancelled the held governed turn: {receipts:?}"
    );

    client.release();
    let _ = tokio::time::timeout(RUN_WAIT, held_turn).await;
    assert_eq!(
        client.ungoverned(),
        0,
        "every member turn ran as governed work"
    );
    fixture.shutdown().await;
}

// ==========================================================================
// A failed member run whose outcome record was lost: the recovery path of the
// member host's tracked-turn watcher
// ==========================================================================
//
// A tracked flow step runs on a placed member whose session service refuses
// the step's turn with nothing applied (a refused reasoning effort level, as
// a session's build refuses one). The member's runtime ends the step's input
// as never executed, with the failed run's receipt, and publishes its
// interaction terminal. The member host's watcher binds that terminal and
// asks the host to record the turn's outcome, and that write is lost before
// it commits. From there the turn is Pending on the member host behind a
// terminal input, with no live completion waiter: the state a host that died
// between the run's commit and the record leaves too.
//
// What these rows do not show: a resumed run. No resumed run is dispatched on
// a real member host here; the reason of a failed resumed run
// (`resumed_run_failed`) is covered by the watcher's unit rows. And the
// controlling side still gets a kind and a text, never a typed reason.

const REFUSED_STEP_MEMBER: &str = "refused-b1";
const REFUSED_STEP_FLOW: &str = "refused-step";
/// Longer than the member host's Pending reconciler needs to come back (its
/// retry is bounded at five seconds), shorter than [`RUN_WAIT`]: a turn that
/// is never recorded ends the step at this timeout.
const REFUSED_STEP_TIMEOUT_MS: u64 = 40_000;

/// The step of [`a_refused_placed_step_with_its_outcome_record_lost`].
struct RefusedPlacedStep {
    fixture: support::HostDaemonFixture,
    controlling: ControllingMob,
    mob_id: String,
    run_id: meerkat_mob::RunId,
}

/// Run one tracked flow step against a placed member whose session service
/// refuses the step's turn, on a member host that loses outcome record
/// writes as `fault` says. Returns once the host lost the first one.
async fn a_refused_placed_step_with_its_outcome_record_lost(
    name: &str,
    fault: &std::sync::Arc<support::TurnOutcomeRecordWriteFault>,
) -> RefusedPlacedStep {
    let mut opts = HostFixtureOptions::named(&format!("{name}-host")).with_member_build();
    // Puts the fixture's wrapper around the member session service; the
    // wrapper answers the step's turn with the refusal.
    opts.record_member_creates = true;
    opts.turn_outcome_record_write_fault = Some(std::sync::Arc::clone(fault));
    let fixture = spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob_with_flows(
        name,
        vec![(
            FlowId::from(REFUSED_STEP_FLOW),
            single_step_flow_with_timeout("worker", "go", REFUSED_STEP_TIMEOUT_MS),
        )],
    )
    .await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();
    controlling
        .spawn_placed("worker", REFUSED_STEP_MEMBER, &report.host_id)
        .await
        .expect("the member materializes on the host");

    let member_service = fixture
        .failing_create
        .clone()
        .expect("the member session service sits behind the fixture's wrapper");
    member_service.refuse_next_runtime_turns(1);
    let run_id = controlling
        .handle
        .run_flow(FlowId::from(REFUSED_STEP_FLOW), serde_json::json!({}))
        .await
        .expect("run the flow against the placed member");
    wait_until(
        "the member host lost the first outcome record write",
        || {
            let fault = std::sync::Arc::clone(fault);
            async move { fault.lost_writes() >= 1 }
        },
    )
    .await;
    assert_eq!(
        member_service.runtime_turns_refused(),
        1,
        "the step's turn was refused once, and nothing else ran"
    );
    RefusedPlacedStep {
        fixture,
        controlling,
        mob_id,
        run_id,
    }
}

/// While every record write is lost: the member host holds exactly this turn
/// Pending and has recorded nothing. Returns the turn's input id.
async fn the_turn_is_pending_with_nothing_recorded(
    fixture: &support::HostDaemonFixture,
    mob_id: &str,
) -> String {
    let record = fixture.host_binding_record(mob_id).await;
    let pending = record
        .turn_outcome_pending
        .get(REFUSED_STEP_MEMBER)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        pending.len(),
        1,
        "the tracked turn is Pending on the member host: {pending:?}"
    );
    assert!(
        record
            .turn_outcomes
            .get(REFUSED_STEP_MEMBER)
            .is_none_or(Vec::is_empty),
        "no outcome is recorded: {:?}",
        record.turn_outcomes
    );
    assert!(
        record
            .turn_outcome_acknowledged
            .get(REFUSED_STEP_MEMBER)
            .is_none_or(Vec::is_empty),
        "no outcome was consumed: {:?}",
        record.turn_outcome_acknowledged
    );
    pending[0].input_id.clone()
}

/// The step reports the member's refused run as a failure, with the
/// refusal's own text and not its timeout, once: one ledger entry, and on
/// the member host one consumed outcome of that turn and nothing Pending.
/// `input_id` is the turn's input id where the row read it while Pending.
async fn assert_the_step_reports_the_refused_run_once(
    controlling: &ControllingMob,
    fixture: &support::HostDaemonFixture,
    mob_id: &str,
    run_id: &meerkat_mob::RunId,
    input_id: Option<&str>,
) {
    let run = wait_for_flow_run_terminal(&controlling.handle, run_id, RUN_WAIT).await;
    assert_eq!(
        run.status,
        MobRunStatus::Failed,
        "a refused member run never completes the step; failures={:?}",
        run.failure_ledger
    );
    let refusal = support::FailingOnceSessionService::refused_runtime_turn().to_string();
    let reasons = run
        .failure_ledger
        .iter()
        .map(|entry| entry.reason.clone())
        .collect::<Vec<_>>();
    assert!(
        !reasons.iter().any(|reason| reason.contains("timeout")),
        "the step ends with the member's failure, not at its timeout: {reasons:?}"
    );
    assert_eq!(
        reasons
            .iter()
            .filter(|reason| reason.contains(&refusal))
            .count(),
        1,
        "the step reports the member's refused run once, with the refusal's text: {reasons:?}"
    );

    wait_for_obligations_resolved(controlling).await;
    wait_until(
        "the one outcome of the turn is consumed and nothing is Pending",
        || async {
            let record = fixture.host_binding_record(mob_id).await;
            let consumed = record
                .turn_outcome_acknowledged
                .get(REFUSED_STEP_MEMBER)
                .cloned()
                .unwrap_or_default();
            record
                .turn_outcome_pending
                .get(REFUSED_STEP_MEMBER)
                .is_none_or(Vec::is_empty)
                && record
                    .turn_outcomes
                    .get(REFUSED_STEP_MEMBER)
                    .is_none_or(Vec::is_empty)
                && consumed.len() == 1
                && input_id.is_none_or(|input_id| consumed[0].input_id == input_id)
        },
    )
    .await;
}

/// The first outcome record write is lost and the member host keeps
/// running: its reconciler comes back to the Pending turn with no live
/// waiter, reads the input's receipt and records the failure. RED before the
/// recovery path read the receipt of an input that was not consumed: the
/// turn stayed Pending and the step ended at its timeout.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_placed_step_whose_first_outcome_record_was_lost_reports_the_refusal() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fault = support::TurnOutcomeRecordWriteFault::losing_first(1);
    let step = a_refused_placed_step_with_its_outcome_record_lost("xhf-lost-record", &fault).await;

    assert_the_step_reports_the_refused_run_once(
        &step.controlling,
        &step.fixture,
        &step.mob_id,
        &step.run_id,
        None,
    )
    .await;
    assert_eq!(
        fault.lost_writes(),
        1,
        "one record write was lost; the next one recorded the outcome"
    );

    step.fixture.shutdown().await;
}

/// Every outcome record write is lost, and the member host is stopped and
/// started again over what it left: the turn is still Pending, its input
/// ended before the stop. The restored host records the failure once and
/// the step reports it. RED before, as above.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_host_restarted_after_a_refused_run_records_its_lost_outcome_once() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fault = support::TurnOutcomeRecordWriteFault::losing_every_write();
    let step =
        a_refused_placed_step_with_its_outcome_record_lost("xhf-lost-record-host", &fault).await;
    let input_id = the_turn_is_pending_with_nothing_recorded(&step.fixture, &step.mob_id).await;

    // The restore composes the ordinary persistence: nothing is lost there.
    let fixture = step.fixture.restart().await;
    assert_the_step_reports_the_refused_run_once(
        &step.controlling,
        &fixture,
        &step.mob_id,
        &step.run_id,
        Some(&input_id),
    )
    .await;

    fixture.shutdown().await;
}

/// Every outcome record write is lost, and the controlling mob crashes and
/// starts again while the turn is Pending on the member host. Then the
/// writes go through: the member host records the failure, and the
/// recovered controller resolves its obligation once, from that row. RED
/// before, as above.
#[tokio::test(flavor = "multi_thread")]
#[cfg(feature = "test-support")]
async fn a_controller_restarted_while_a_refused_turn_is_pending_resolves_it_once() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fault = support::TurnOutcomeRecordWriteFault::losing_every_write();
    let step =
        a_refused_placed_step_with_its_outcome_record_lost("xhf-lost-record-ctl", &fault).await;
    let input_id = the_turn_is_pending_with_nothing_recorded(&step.fixture, &step.mob_id).await;
    assert_eq!(
        step.controlling
            .handle
            .remote_turn_obligations_observation()
            .len(),
        1,
        "the controlling mob holds the turn's obligation Pending"
    );

    let controlling = step.controlling.crash_restart().await;
    assert_eq!(
        the_turn_is_pending_with_nothing_recorded(&step.fixture, &step.mob_id).await,
        input_id,
        "the same turn is still Pending on the member host"
    );
    fault.heal();
    assert_the_step_reports_the_refused_run_once(
        &controlling,
        &step.fixture,
        &step.mob_id,
        &step.run_id,
        Some(&input_id),
    )
    .await;

    step.fixture.shutdown().await;
}
