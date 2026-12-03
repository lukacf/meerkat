//! Real class Add and native bound inputs. Only model transport is scripted.
//! Host-original outbound controls stay separate from the receiver-owned
//! Peer admission and reply controls in the sibling module.
use super::*;
use crate::private_originals::{
    NativeOriginalOperationsRequest, NativeOriginalTarget, NativeOriginalTargetRequest,
    NativePeerAction, NativeRecorderAction,
};
use meerkat_authorization_contracts::{
    audit::{AuditObservation, AuditTarget, StoredAuthorizationAuditObservation},
    work_association::GrantTarget,
};
use meerkat_core::authorization::OperationObservedOutcome;

pub(super) async fn native_input_states(
    fixture: &Fixture,
    session: &meerkat_core::SessionId,
) -> Vec<meerkat_runtime::input_state::StoredInputState> {
    // Read every committed native input, including terminal rows, from the
    // exact runtime store shared by this service and machine.
    let store = fixture.service.runtime_store();
    assert!(fixture.machine.shares_runtime_store_authority(&store));
    store
        .load_input_states_strict(&meerkat_runtime::LogicalRuntimeId::for_session(session))
        .await
        .unwrap()
}

async fn start() -> Fixture {
    start_with_policy_store(None).await
}

async fn start_with_policy_store(decorate: Option<installed::PrepareOriginalSource>) -> Fixture {
    Fixture::start_selected_source_with_recorder(native_class(), decorate, None, true).await
}

fn native_class() -> CompiledMemberClass {
    let mut selected = class();
    for name in ["memory", "peers", "send_message", "send_request"] {
        selected.grants.push(CompiledMemberToolGrant {
            tool_name: name.into(),
            action: CompiledMemberToolAction::Invoke,
            consequence: if name == "peers" {
                CompiledToolConsequence::R0
            } else {
                CompiledToolConsequence::R1
            },
        });
    }
    selected
        .grants
        .sort_by(|a, b| a.tool_name.cmp(&b.tool_name));
    selected
}

pub(super) async fn add(fixture: &Fixture, name: &str) -> meerkat_core::SessionId {
    let admitted = fixture.admit(name).await;
    let context = fixture.native.identity_first_context().unwrap();
    let desired = spec(name, &class().profile);
    let publish = desired.clone();
    let roster = fixture.roster.clone();
    let started = fixture
        .gateway
        .add_member_class(
            &context,
            admitted,
            desired,
            fixture.route(name),
            fixture.intent(name),
            tokio::time::Instant::now() + WAIT,
            move || async move {
                roster.upsert(publish);
                Ok(())
            },
        )
        .await
        .unwrap();
    let outcome = match started {
        MemberClassAddStart::Settled(outcome) => outcome,
        MemberClassAddStart::Unsettled(settlement) => settlement.settled().await.unwrap(),
    };
    assert!(
        outcome.authorization.is_ok() && outcome.cleanup.is_ok(),
        "{outcome:?}"
    );
    assert!(matches!(
        outcome
            .native
            .unwrap()
            .outcomes
            .get(&AgentIdentity::parse(name).unwrap()),
        Some(RestoreOutcome::Created { .. })
    ));
    fixture
        .native
        .identity_runtime()
        .unwrap()
        .status(&AgentIdentity::parse(name).unwrap())
        .await
        .unwrap()
        .session_id
        .unwrap()
}

pub(super) async fn ready(fixture: &Fixture, session: &meerkat_core::SessionId) {
    // A reopened host restores its members Dormant (Core's on-demand member
    // restore). This pin needs the live actor, so it first goes through
    // Core's session-owner wake for exactly this session, the supported path
    // of a session-keyed live operation. A live member is not woken.
    if fixture
        .service
        .live_session_actor_witness(session)
        .await
        .is_none()
    {
        let woke = meerkat_core::session_owner_wake::SessionOwnerWakeRegistry::global()
            .wake(session)
            .await;
        assert!(
            matches!(
                woke,
                Some(Ok(
                    meerkat_core::session_owner_wake::SessionOwnerWakeOutcome::Ready
                ))
            ),
            "the restored member wakes on its own session: {woke:?}"
        );
    }
    let lease = fixture
        .service
        .acquire_live_session_actor_turn_boundary_lease(session)
        .await
        .unwrap();
    let pin = fixture
        .service
        .pin_controller_client_for_actor(&lease)
        .await
        .unwrap();
    drop(lease);
    meerkat_core::publish_token_lifecycle_acquired_for_identity_within(
        &fixture.machine.generated_auth_lease_handle(),
        pin.selection().credential(),
        &meerkat_core::auth::PersistedTokens::api_key("synthetic-controller-only-fixture"),
        tokio::time::Instant::now() + WAIT,
    )
    .await
    .unwrap();
}

async fn original(fixture: &Fixture, label: &str) -> PrivateOriginalSubmit {
    let mut event = private_event(label);
    event.route = fixture.route(ADDED).id;
    event.content_sha256 = digest(PROMPT.as_bytes());
    let transport_authentication = event.original_authentication.clone();
    let original = fixture.source.retain_event(event).await.unwrap();
    PrivateOriginalSubmit {
        original,
        content: PROMPT.into(),
        transport_authentication,
    }
}

async fn selection(fixture: &Fixture, label: &str) -> NativeOriginalOperationsRequest {
    let now = u64::try_from(fixture.source.store.now_ms().await.unwrap()).unwrap();
    NativeOriginalOperationsRequest {
        not_before_ms: now,
        expires_at_ms: now + 120_000,
        targets: [
            (
                "peer",
                NativeOriginalTarget::Peer {
                    route: fixture.route("project-aborted").id,
                    actions: vec![NativePeerAction::Message, NativePeerAction::Request],
                },
            ),
            ("directory", NativeOriginalTarget::PeerDirectory),
            (
                "recorder",
                NativeOriginalTarget::RecorderIdentity {
                    actions: vec![
                        NativeRecorderAction::Read,
                        NativeRecorderAction::Write,
                        NativeRecorderAction::Delete,
                    ],
                },
            ),
        ]
        .into_iter()
        .map(|(kind, target)| NativeOriginalTargetRequest {
            issuance_id: EvidenceId::new(format!("{label}-{kind}")).unwrap(),
            target,
        })
        .collect(),
    }
}

async fn run(
    fixture: &Fixture,
    session: &meerkat_core::SessionId,
    submission: PrivateOriginalSubmit,
    tool: &'static str,
    args: serde_json::Value,
    success: Option<bool>,
) -> String {
    *fixture.factory.next_call.lock().unwrap() = Some(tool);
    *fixture.factory.next_args.lock().unwrap() = args;
    fixture.factory.callback_results.lock().unwrap().clear();
    let submitted = fixture
        .source
        .submit_authenticated_original(submission)
        .await
        .unwrap();
    let PrivateOriginalSubmission::Admitted {
        input_id,
        turn_ticket: Some(ticket),
        ..
    } = submitted
    else {
        panic!("selected ordinary input was not admitted");
    };
    let outcome = fixture
        .native
        .identity_runtime()
        .unwrap()
        .wait_for_turn(
            &AgentIdentity::parse(ADDED).unwrap(),
            TurnTicket::parse(&ticket).unwrap(),
            WAIT,
        )
        .await;
    assert!(
        matches!(outcome, TurnOutcome::Completed { output: TurnOutput::Text { text, .. } } if text == ANSWER)
    );
    let native_input = meerkat_core::InputId::from_uuid(uuid::Uuid::parse_str(&input_id).unwrap());
    // Read the same canonical store in both fixture modes. Durable terminal
    // inputs can already have left the machine's live driver ledger.
    let stored = fixture
        .runtime_store
        .load_input_states_strict(&meerkat_runtime::LogicalRuntimeId::for_session(session))
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.state.input_id == native_input)
        .expect("actual native input history");
    let audit: Vec<StoredAuthorizationAuditObservation> = serde_json::from_value(
        serde_json::to_value(stored).unwrap()["authorization_audit"].clone(),
    )
    .unwrap();
    let ids = audit.iter().filter_map(|row| match &row.observation.observation {
        AuditObservation::Prepared { target, .. } if matches!(target.as_ref(), AuditTarget::Tool { tool_name, .. } if tool_name == tool)
            => Some(row.observation.operation_id.clone()),
        _ => None,
    }).collect::<std::collections::HashSet<_>>();
    let returned = audit.iter().any(|row| {
        ids.contains(&row.observation.operation_id)
            && matches!(
                &row.observation.observation,
                AuditObservation::Outcome {
                    outcome: OperationObservedOutcome::ToolDispatchReturned {
                        result_is_error: false,
                        terminal_error: None,
                        ..
                    }
                }
            )
    });
    if let Some(success) = success {
        assert_eq!(
            returned, success,
            "the actual native operation must match its selected authority"
        );
    } else {
        assert_eq!(
            ids.len(),
            1,
            "one actual selected peer operation must be prepared"
        );
        assert!(
            audit
                .iter()
                .any(|row| ids.contains(&row.observation.operation_id)
                    && matches!(
                        &row.observation.observation,
                        AuditObservation::Entry {
                            boundary: Some(
                                meerkat_core::OperationEntryBoundary::ToolExecutionPolicy
                            ),
                        }
                    )),
            "actual sender policy must enter; projection alone is insufficient"
        );
        assert!(
            audit
                .iter()
                .any(|row| ids.contains(&row.observation.operation_id)
                    && matches!(
                        &row.observation.observation,
                        AuditObservation::Outcome { .. }
                    )),
            "the entered native tool must return its real disposition"
        );
        assert!(
            audit
                .iter()
                .all(|row| !ids.contains(&row.observation.operation_id)
                    || !matches!(
                        &row.observation.observation,
                        AuditObservation::Refused { .. }
                            | AuditObservation::AuthorizationUnavailable { .. }
                    )),
            "sender authorization must not refuse the selected target"
        );
    }
    if success == Some(false) {
        assert!(audit.iter().any(|row| matches!(&row.observation.observation,
            AuditObservation::Refused { target, reason: meerkat_core::authorization::OperationRefusalKind::Denied, .. }
                if matches!(target.as_ref(), AuditTarget::Tool { tool_name, .. } if tool_name == tool))),
            "missing dispatch is insufficient: require native denied evidence");
    }
    input_id
}

/// The tools of one source kind among `surface`, by name, sorted.
fn names_of_kind(
    surface: &[meerkat_core::ToolIdentity],
    kind: &meerkat_core::ToolSourceKind,
) -> Vec<String> {
    let mut names: Vec<String> = surface
        .iter()
        .filter(|tool| {
            tool.provenance
                .as_ref()
                .is_some_and(|provenance| &provenance.kind == kind)
        })
        .map(|tool| tool.name.to_string())
        .collect();
    names.sort_unstable();
    names
}

/// Admit a member on `fixture` and close that host. Returns the native
/// surface its admission recorded and the identities of the tools the
/// member shows.
async fn tools_of_a_member_admitted_on(
    fixture: Fixture,
) -> (
    Vec<meerkat_core::ToolIdentity>,
    Vec<meerkat_core::ToolIdentity>,
) {
    let admitted = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT * 6,
        Box::pin(async {
            let f = &fixture;
            let session = add(f, ADDED).await;
            ready(f, &session).await;
            let admission = f
                .policy
                .member_class_admission(&instance(ADDED).member.member)
                .unwrap()
                .unwrap();
            (admission, f.service.live_visible_tool_defs(&session).await)
        }),
    ))
    .catch_unwind()
    .await;
    fixture.close().await;
    match admitted {
        Ok(Ok((admission, visible))) => (
            admission
                .native_surface
                .expect("the admission recorded the surface it was built with"),
            visible
                .expect("the admitted member's session is live")
                .iter()
                .map(meerkat_core::ToolDef::identity)
                .collect(),
        ),
        Err(panic) => std::panic::resume_unwind(panic),
        Ok(Err(_)) => panic!("the admission did not settle"),
    }
}

/// Admit a member on `fixture`, close that host, and wake the member on the
/// host that opens the same store next. Returns the native surface the
/// admission recorded, the identities of the tools the woken member shows,
/// and whether the admission the later host reads is the one the first host
/// wrote.
async fn tools_of_a_member_woken_on_the_next_host(
    fixture: Fixture,
) -> (
    Vec<meerkat_core::ToolIdentity>,
    Vec<meerkat_core::ToolIdentity>,
    bool,
) {
    let admitted = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT * 6,
        Box::pin(async {
            let f = &fixture;
            let session = add(f, ADDED).await;
            ready(f, &session).await;
            let admission = f
                .policy
                .member_class_admission(&instance(ADDED).member.member)
                .unwrap()
                .unwrap();
            (session, admission)
        }),
    ))
    .catch_unwind()
    .await;
    let (session, admission) = match admitted {
        Ok(Ok(admitted)) => admitted,
        failed => {
            fixture.close().await;
            match failed {
                Err(panic) => std::panic::resume_unwind(panic),
                _ => panic!("the admission on the first host did not settle"),
            }
        }
    };
    let fixture = fixture.reopen_with_recorder().await;
    let woken = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT * 6,
        Box::pin(async {
            let f = &fixture;
            ready(f, &session).await;
            let visible = f.service.live_visible_tool_defs(&session).await;
            let after = f
                .policy
                .member_class_admission(&admission.instance.member.member)
                .unwrap();
            (visible, after)
        }),
    ))
    .catch_unwind()
    .await;
    fixture.close().await;
    let (visible, after) = match woken {
        Ok(Ok(woken)) => woken,
        Err(panic) => std::panic::resume_unwind(panic),
        Ok(Err(_)) => panic!("the member did not wake on the later host"),
    };
    let recorded = admission
        .native_surface
        .clone()
        .expect("the admission recorded the surface it was built with");
    let held = visible
        .expect("the woken member's session is live")
        .iter()
        .map(meerkat_core::ToolDef::identity)
        .collect();
    (recorded, held, after == Some(admission))
}

/// A member admitted by a host whose runtime did not mount one native tool
/// of `kind` is woken by a host whose runtime mounts it. The first host is a
/// stand-in: it builds the member with every native tool a host of this
/// runtime records for it but one (`preferred` where the member has it). The
/// admission recorded the surface the member was built with; the later host
/// builds it with exactly that surface, and the admission is unchanged.
async fn a_member_admitted_without_one_tool_of(
    kind: meerkat_core::ToolSourceKind,
    preferred: &str,
    mob_tools: bool,
) -> String {
    let open = |keeps: Option<meerkat_core::ToolNameSet>| async move {
        let start = CLASS_PROFILE_MOUNTS_MOB_TOOLS.scope(
            mob_tools,
            Box::pin(Fixture::start_durable_with_recorder(native_class())),
        );
        match keeps {
            Some(keeps) => OLDER_RUNTIME_KEEPS.scope(keeps, start).await,
            None => start.await,
        }
    };

    // What a host of this runtime records for the member, and what the
    // member shows there.
    let (every, shown) = tools_of_a_member_admitted_on(open(None).await).await;
    let family = names_of_kind(&every, &kind);
    let left_out = if family.iter().any(|name| name == preferred) {
        preferred.to_string()
    } else {
        family
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("this runtime mounts no {kind:?} tool here: {every:?}"))
    };
    let keeps: meerkat_core::ToolNameSet = every
        .iter()
        .map(|tool| tool.name.as_str())
        .filter(|name| *name != left_out)
        .collect();

    let (recorded, held, unchanged) =
        tools_of_a_member_woken_on_the_next_host(open(Some(keeps)).await).await;
    let without = |names: Vec<String>| -> Vec<String> {
        names.into_iter().filter(|name| *name != left_out).collect()
    };
    assert_eq!(
        names_of_kind(&recorded, &kind),
        without(family),
        "the first host recorded the member without {left_out}"
    );
    assert_eq!(
        names_of_kind(&held, &kind),
        without(names_of_kind(&shown, &kind)),
        "the later host built the member with exactly the recorded tools"
    );
    assert!(
        !held.iter().any(|tool| tool.name.as_str() == left_out),
        "{left_out} is not shown: {held:?}"
    );
    assert!(unchanged, "the later host reads the admission as written");
    left_out
}

/// A comms tool: the family every member of an installed host mounts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_admitted_without_one_comms_tool_wakes_without_it_on_a_runtime_that_mounts_it() {
    a_member_admitted_without_one_tool_of(meerkat_core::ToolSourceKind::Comms, "peers", false)
        .await;
}

/// A memory tool: a family no profile switch of an installed host's stock
/// profiles governs alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_admitted_without_one_memory_tool_wakes_without_it_on_a_runtime_that_mounts_it() {
    a_member_admitted_without_one_tool_of(
        meerkat_core::ToolSourceKind::Memory,
        "memory_search",
        false,
    )
    .await;
}

/// A mob tool, for a member whose profile mounts the mob tools.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_admitted_without_one_mob_tool_wakes_without_it_on_a_runtime_that_mounts_it() {
    a_member_admitted_without_one_tool_of(
        meerkat_core::ToolSourceKind::Mob,
        "mob_check_member",
        true,
    )
    .await;
}

/// The member inbox tool by its own name: a member whose record does not
/// name `mob_member_inbox` is built without it on a runtime that mounts it.
/// The shared body leaves out another tool of the family when the runtime
/// does not mount the preferred one, so this row also checks that the tool
/// left out was this one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_admitted_without_the_member_inbox_tool_wakes_without_it_on_a_runtime_that_mounts_it()
 {
    let left_out = a_member_admitted_without_one_tool_of(
        meerkat_core::ToolSourceKind::Mob,
        "mob_member_inbox",
        true,
    )
    .await;
    assert_eq!(
        left_out, "mob_member_inbox",
        "this runtime mounts the member inbox tool for a member whose profile mounts the mob tools"
    );
}

/// The member input cause tool by its own name: a member whose record does
/// not name `mob_member_input_cause` is built without it on a runtime that
/// mounts it. As for the member inbox tool, the row also checks that the
/// tool left out was this one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_admitted_without_the_member_input_cause_tool_wakes_without_it_on_a_runtime_that_mounts_it()
 {
    let left_out = a_member_admitted_without_one_tool_of(
        meerkat_core::ToolSourceKind::Mob,
        "mob_member_input_cause",
        true,
    )
    .await;
    assert_eq!(
        left_out, "mob_member_input_cause",
        "this runtime mounts the member input cause tool for a member whose profile mounts the mob tools"
    );
}

/// The member load tool by its own name: a member whose record does not
/// name `mob_member_load` is built without it on a runtime that mounts it.
/// As for the member inbox tool, the row also checks that the tool left out
/// was this one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_admitted_without_the_member_load_tool_wakes_without_it_on_a_runtime_that_mounts_it()
 {
    let left_out = a_member_admitted_without_one_tool_of(
        meerkat_core::ToolSourceKind::Mob,
        "mob_member_load",
        true,
    )
    .await;
    assert_eq!(
        left_out, "mob_member_load",
        "this runtime mounts the member load tool for a member whose profile mounts the mob tools"
    );
}

/// A comms tool this runtime gained after the 0.9.19 release, by its own
/// name: `send_status`. A member admitted by a host whose runtime mounted the
/// five comms tools of that release recorded those five. A host of this
/// runtime, which mounts `send_status` too, wakes the member with exactly the
/// recorded five: it is not refused, `send_status` is not shown, and the
/// admission is the one the first host wrote. The first host is a stand-in
/// for that release in its comms tools only: its record holds every other
/// native tool this runtime mounts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_admitted_with_the_five_released_comms_tools_wakes_without_send_status() {
    const RELEASED_COMMS_TOOLS: [&str; 5] = [
        "peers",
        "reply_to_peer",
        "send_message",
        "send_request",
        "send_response",
    ];
    const LATER_TOOL: &str = "send_status";
    let comms = meerkat_core::ToolSourceKind::Comms;

    // What a host of this runtime records for the member: among its comms
    // tools, the released five and the later one.
    let (every, _shown) = tools_of_a_member_admitted_on(
        Box::pin(Fixture::start_durable_with_recorder(native_class())).await,
    )
    .await;
    let this_runtime = names_of_kind(&every, &comms);
    for name in RELEASED_COMMS_TOOLS.into_iter().chain([LATER_TOOL]) {
        assert!(
            this_runtime.iter().any(|mounted| mounted == name),
            "this runtime mounts {name}: {this_runtime:?}"
        );
    }

    // The host of the earlier release: every native tool this runtime
    // records, without the comms tools that release did not have.
    let keeps: meerkat_core::ToolNameSet = every
        .iter()
        .filter(|tool| {
            let is_comms = tool
                .provenance
                .as_ref()
                .is_some_and(|provenance| provenance.kind == comms);
            !is_comms || RELEASED_COMMS_TOOLS.contains(&tool.name.as_str())
        })
        .map(|tool| tool.name.as_str())
        .collect();
    let earlier = OLDER_RUNTIME_KEEPS
        .scope(
            keeps,
            Box::pin(Fixture::start_durable_with_recorder(native_class())),
        )
        .await;
    let (recorded, held, unchanged) = tools_of_a_member_woken_on_the_next_host(earlier).await;
    assert_eq!(
        names_of_kind(&recorded, &comms),
        RELEASED_COMMS_TOOLS,
        "the earlier host recorded the five released comms tools"
    );
    assert_eq!(
        names_of_kind(&held, &comms),
        RELEASED_COMMS_TOOLS,
        "this runtime's host built the member with exactly the recorded comms tools"
    );
    assert!(
        !held.iter().any(|tool| tool.name.as_str() == LATER_TOOL),
        "{LATER_TOOL} is not shown: {held:?}"
    );
    assert!(unchanged, "the later host reads the admission as written");
}

/// A member admitted by a host of this runtime recorded every native tool
/// this runtime mounts for it, and shows every one of them again when a
/// later host wakes it: nothing is left out of a member whose own record
/// names it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_admitted_on_this_runtime_wakes_with_every_native_tool_it_recorded() {
    let fixture = Box::pin(Fixture::start_durable_with_recorder(native_class())).await;
    let (recorded, held, unchanged) = tools_of_a_member_woken_on_the_next_host(fixture).await;
    let comms = names_of_kind(&recorded, &meerkat_core::ToolSourceKind::Comms);
    assert!(
        comms.iter().any(|name| name == "peers"),
        "the member's record names the comms tools: {recorded:?}"
    );
    assert_eq!(
        names_of_kind(&held, &meerkat_core::ToolSourceKind::Comms),
        comms,
        "every recorded comms tool is shown again"
    );
    for shown in &held {
        assert!(
            recorded.contains(shown),
            "{shown:?} is shown and is in the member's record"
        );
    }
    assert!(unchanged, "the later host reads the admission as written");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_target_preparation_restores_exact_grants_before_first_input() {
    let fixture = Box::pin(Fixture::start_durable_with_recorder(native_class())).await;
    let prepared = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT * 6,
        Box::pin(async {
            let f = &fixture;
            let session = add(f, ADDED).await;
            let recipient_session = add(f, "project-aborted").await;
            ready(f, &session).await;
            let recipient = f
                .policy
                .member_class_admission(&instance("project-aborted").member.member)
                .unwrap()
                .unwrap();
            let caller = f
                .policy
                .member_class_admission(&instance(ADDED).member.member)
                .unwrap()
                .unwrap();
            for member in [&caller, &recipient] {
                let surface = member
                    .native_surface
                    .as_ref()
                    .expect("actual native Add surface");
                for name in [CALLBACK, OTHER_CALLBACK, "memory", "peers"] {
                    assert!(
                        surface.iter().any(|tool| tool.name.as_str() == name),
                        "the exact surface retained across Restore must include {name}"
                    );
                }
            }
            let mut saved = Vec::new();
            for label in ["cold-directory", "cold-recorder", "cold-retired-recipient"] {
                let submission = original(f, label).await;
                let request = selection(f, label).await;
                f.source
                    .prepare_original_native_operations(submission.clone(), request.clone())
                    .await
                    .unwrap();
                let key = f.source.key(&submission.original).unwrap();
                let row = f.source.store.get(&key).await.unwrap().unwrap();
                let record = f.source.decode_record(&row, &submission.original).unwrap();
                assert!(record.final_association.is_none());
                let basis = if label == "cold-retired-recipient" {
                    None
                } else {
                    Some(
                        f.source
                            .native_operations_basis(
                                &submission.original,
                                &record,
                                &session,
                                WorkAuthorityBasis::TargetedGrantLineages {
                                    base: None,
                                    targets: vec![],
                                },
                            )
                            .await
                            .unwrap(),
                    )
                };
                assert_eq!(f.source.store.get(&key).await.unwrap(), Some(row.clone()));
                saved.push((submission, request, key, row, basis));
            }
            for selected in [&session, &recipient_session] {
                assert!(
                    f.runtime_store
                        .load_input_states_strict(&meerkat_runtime::LogicalRuntimeId::for_session(
                            selected
                        ))
                        .await
                        .unwrap()
                        .is_empty(),
                    "preparation and issuance cannot submit input"
                );
            }
            assert_eq!(
                f.roster.snapshot().len(),
                3,
                "the actual Add finalizers published both desired members"
            );
            (saved, session, recipient_session, caller, recipient)
        }),
    ))
    .catch_unwind()
    .await;
    let (saved, session, recipient_session, caller, recipient) = match prepared {
        Ok(Ok(prepared)) => prepared,
        failed => {
            fixture.close().await;
            match failed {
                Err(panic) => std::panic::resume_unwind(panic),
                _ => panic!("cold native target preparation did not settle"),
            }
        }
    };
    let old_source = Arc::downgrade(&fixture.source);
    let old_lifetime = Arc::downgrade(&fixture.lifetime);
    let old_factory = Arc::downgrade(&fixture.factory);
    // Join old-owner close outside any observation timeout before reopening.
    let fixture = fixture.reopen_with_recorder().await;
    let result = std::panic::AssertUnwindSafe(tokio::time::timeout(WAIT * 6, Box::pin(async {
        let f = &fixture;
        assert!(old_source.upgrade().is_none() && old_lifetime.upgrade().is_none() && old_factory.upgrade().is_none(),
            "the old source, host and executable callback owners must be dropped");
        assert_eq!(f.policy.member_class_admission(&caller.instance.member.member).unwrap(), Some(caller));
        assert_eq!(f.policy.member_class_admission(&recipient.instance.member.member).unwrap(), Some(recipient.clone()));
        for (name, expected) in [(ADDED, &session), ("project-aborted", &recipient_session)] {
            let status = f.native.identity_runtime().unwrap().status(&AgentIdentity::parse(name).unwrap()).await.unwrap();
            assert_eq!(status.session_id.as_ref(), Some(expected));
            assert_eq!(status.state, meerkat_mobkit::identity_first::IdentityLifecycleState::Active);
            assert!(f.runtime_store.load_input_states_strict(&meerkat_runtime::LogicalRuntimeId::for_session(expected))
                .await.unwrap().is_empty(), "Restore must not submit an original");
        }
        ready(f, &session).await;
        let recipient_entry = f.native.mob_handle().get_member(
            &meerkat_mobkit::member_comms_id::mob_member_id("project-aborted")).await.unwrap().unwrap();
        let peer = recipient_entry.peer_id().expect("restored recipient has its actual native peer identity");
        // The restart restores the recipient Dormant: no process registration
        // and no live actor. Its saved selection is checked from its
        // canonical Active admission, and the check wakes nothing.
        assert!(f.service.live_session_actor_witness(&recipient_session).await.is_none(),
            "the restart left the recipient Dormant");
        for (submission, request, key, row, basis) in &saved {
            assert_eq!(f.source.store.get(key).await.unwrap().as_ref(), Some(row));
            f.source.prepare_original_native_operations(submission.clone(), request.clone()).await.unwrap();
            assert_eq!(f.source.store.get(key).await.unwrap().as_ref(), Some(row));
            if let Some(basis) = basis {
                assert!(basis.lineage_for(Some(&GrantTarget::Peer { peer })).is_some(),
                    "the retained peer target must match the actual restored recipient key");
                let record = f.source.decode_record(row, &submission.original).unwrap();
                let restored = f.source.native_operations_basis(&submission.original, &record, &session,
                    WorkAuthorityBasis::TargetedGrantLineages { base: None, targets: vec![] }).await.unwrap();
                assert_eq!(&restored, basis, "reopen must reuse the exact native root and child IDs");
            }
        }
        assert!(f.service.live_session_actor_witness(&recipient_session).await.is_none(),
            "checking the saved selections woke no recipient");
        let mut changed = saved[0].1.clone();
        let NativeOriginalTarget::Peer { route, .. } = &mut changed.targets[0].target else { unreachable!() };
        *route = f.route(ADDED).id;
        assert!(matches!(f.source.prepare_original_native_operations(saved[0].0.clone(), changed).await,
            Err(PrivateOriginalError::Conflict)), "a saved request cannot select a different recipient");
        assert_eq!(f.source.store.get(&saved[0].2).await.unwrap().as_ref(), Some(&saved[0].3));
        let mut admitted = Vec::new();
        for (index, tool, args) in [
            (0, "peers", serde_json::json!({})),
            (1, "memory", serde_json::json!({"action":"remember","title":"Cold selected original","body":"retained native recorder selection"})),
        ] {
            admitted.push(run(f, &session, saved[index].0.clone(), tool, args, Some(true)).await);
            let association = f.source.binding_evidence(&saved[index].0.original).await.unwrap().unwrap();
            let WorkAuthorityBasis::TargetedGrantLineages { base: None, targets } = saved[index].4.as_ref().unwrap()
                else { panic!("selected target-only native authority"); };
            for target in targets {
                assert_eq!(association.candidate().authority_basis.lineage_for(Some(&target.target)), Some(target.lineage.as_slice()));
            }
        }
        let memory = meerkat_mobkit::memory::SqliteAgentMemoryStore::open(f._directory.path().join("selected-recorder")).unwrap();
        use meerkat_mobkit::identity_first::agent_memory::{AgentMemoryProvider, AgentMemorySelection, AgentMemoryRecallRequest};
        let records = memory.recall(AgentMemoryRecallRequest {
            realm: f.lifetime.selected_policy().native_host.as_ref().unwrap().realm.to_string(),
            identity: AgentIdentity::parse(ADDED).unwrap(), query_text: None, query_terms: vec![],
            selection: AgentMemorySelection::Always, max_entries: 16,
        }).await.unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].body, "retained native recorder selection");
        f.policy.retire_member_class(&recipient.id, &recipient.instance.member.member).await.unwrap();
        let (pending, request, key, row, _) = &saved[2];
        assert!(matches!(f.source.prepare_original_native_operations(pending.clone(), request.clone()).await,
            Err(PrivateOriginalError::Denied)), "the old recipient admission is no longer current");
        assert_eq!(f.source.store.get(key).await.unwrap().as_ref(), Some(row));
        assert!(matches!(f.source.submit_authenticated_original(pending.clone()).await,
            Ok(PrivateOriginalSubmission::NativeOutcomeUnavailable)));
        assert!(f.source.binding_evidence(&pending.original).await.unwrap().is_none());
        for target in &request.targets {
            assert!(f.source.owner.grants().issued_reference(&target.issuance_id).unwrap().is_none());
        }
        let mut history = f.runtime_store.load_input_states_strict(&meerkat_runtime::LogicalRuntimeId::for_session(&session))
            .await.unwrap().into_iter().map(|row| row.state.input_id.to_string()).collect::<Vec<_>>();
        history.sort(); admitted.sort();
        assert_eq!(history, admitted, "only the two explicit post-Restore inputs may exist");
        assert!(f.runtime_store.load_input_states_strict(&meerkat_runtime::LogicalRuntimeId::for_session(&recipient_session))
            .await.unwrap().is_empty(), "this test makes no peer delivery or reply claim");
    }))).catch_unwind().await;
    fixture.close().await;
    match result {
        Ok(result) => result.expect("cold native target preparation did not settle"),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn added_original_selects_native_directory_and_own_recorder_with_exact_replay() {
    let fixture = Box::pin(start()).await;
    let result = std::panic::AssertUnwindSafe(tokio::time::timeout(WAIT * 8, Box::pin(async {
        let session = add(&fixture, ADDED).await;
        add(&fixture, "project-aborted").await;
        ready(&fixture, &session).await;
        *fixture.factory.next_call.lock().unwrap() = None;
        let first = original(&fixture, "native-directory").await;
        let request = selection(&fixture, "native-directory").await;
        fixture.source.prepare_original_native_operations(first.clone(), request.clone()).await.unwrap();
        let key = fixture.source.key(&first.original).unwrap();
        let prepared = fixture.source.store.get(&key).await.unwrap().unwrap();
        assert!(fixture.machine.session_input_states(&session).await.unwrap().report.is_empty());
        assert!(fixture.source.decode_record(&prepared, &first.original).unwrap().final_association.is_none());
        fixture.source.prepare_original_native_operations(first.clone(), request).await.unwrap();
        assert_eq!(fixture.source.store.get(&key).await.unwrap(), Some(prepared));
        let input_id = run(&fixture, &session, first.clone(), "peers", serde_json::json!({}), Some(true)).await;
        let before = fixture.source.binding_evidence(&first.original).await.unwrap().unwrap();
        let WorkAuthorityBasis::TargetedGrantLineages { base: None, targets } = &before.candidate().authority_basis
            else { panic!("native targets must not become a base grant"); };
        assert_eq!(targets.iter().filter(|row| matches!(row.target, GrantTarget::Peer { .. } | GrantTarget::PeerDirectory | GrantTarget::Memory { .. })).count(), 3);
        let replay = fixture.source.submit_authenticated_original(first).await.unwrap();
        assert!(matches!(replay, PrivateOriginalSubmission::Admitted { input_id: same, deduplicated: true, .. } if same == input_id));
        assert_eq!(fixture.machine.session_input_states(&session).await.unwrap().report.len(), 1);
        // Actual Meta Recorder, with its identity-pinned scope and real store.
        for (label,args) in [
            ("native-remember", serde_json::json!({"action":"remember","title":"Native selection","body":"selected native recorder body"})),
            ("native-recall", serde_json::json!({"action":"recall","query_text":"selected native recorder body"})),
        ] {
            let submission = original(&fixture, label).await;
            fixture.source.prepare_original_native_operations(submission.clone(), selection(&fixture, label).await).await.unwrap();
            run(&fixture, &session, submission, "memory", args, Some(true)).await;
        }
        let memory = meerkat_mobkit::memory::SqliteAgentMemoryStore::open(fixture._directory.path().join("selected-recorder")).unwrap();
        use meerkat_mobkit::identity_first::agent_memory::{AgentMemoryProvider, AgentMemorySelection, AgentMemoryRecallRequest};
        let read = AgentMemoryRecallRequest {
            realm: fixture.lifetime.selected_policy().native_host.as_ref().unwrap().realm.to_string(),
            identity: AgentIdentity::parse(ADDED).unwrap(), query_text: None, query_terms: vec![],
            selection: AgentMemorySelection::Always, max_entries: 16,
        };
        let records = memory.recall(read).await.unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].body, "selected native recorder body");
        let submission = original(&fixture, "native-forget").await;
        fixture.source.prepare_original_native_operations(submission.clone(), selection(&fixture, "native-forget").await).await.unwrap();
        run(&fixture, &session, submission, "memory", serde_json::json!({"action":"forget","memory_id":records[0].memory_id}), Some(true)).await;
        assert!(memory.recall(AgentMemoryRecallRequest {
            realm: fixture.lifetime.selected_policy().native_host.as_ref().unwrap().realm.to_string(),
            identity: AgentIdentity::parse(ADDED).unwrap(), query_text: None, query_terms: vec![],
            selection: AgentMemorySelection::Always, max_entries: 16,
        }).await.unwrap().is_empty(), "native forget must remove the active authored record");
        assert_eq!(fixture.machine.session_input_states(&session).await.unwrap().report.len(), 4);
        assert_eq!(fixture.provider.0.load(Ordering::SeqCst), 8);
        assert!(fixture.factory.calls.lock().unwrap().is_empty(), "native tools must not become application callbacks");
    }))).catch_unwind().await;
    fixture.close().await;
    match result {
        Ok(result) => result.expect("native selections did not settle"),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn selected_peer_message_and_request_reach_native_sender_policy() {
    let fixture = Box::pin(start()).await;
    let result = std::panic::AssertUnwindSafe(tokio::time::timeout(WAIT * 6, Box::pin(async {
        let session = add(&fixture, ADDED).await;
        add(&fixture, "project-aborted").await;
        ready(&fixture, &session).await;
        let entry = fixture.native.mob_handle().get_member(
            &meerkat_mobkit::member_comms_id::mob_member_id("project-aborted")).await.unwrap().unwrap();
        let peer = entry.peer_id().unwrap();
        // Real native target parsing and prepared/entered policy. The native
        // comms owner still decides trust and delivery; this is no receiver or
        // reply qualification. No fabricated callbacks stand in for comms.
        for (label,tool,args) in [
            ("native-message", "send_message", serde_json::json!({"peer_id":peer,"body":"selected native message","handling_mode":"queue"})),
            ("native-request", "send_request", serde_json::json!({"peer_id":peer,"intent":"checksum_token","params":{"subject":"selected native request"},"handling_mode":"queue"})),
        ] {
            let submission = original(&fixture, label).await;
            fixture.source.prepare_original_native_operations(submission.clone(), selection(&fixture, label).await).await.unwrap();
            run(&fixture, &session, submission, tool, args, None).await;
        }
        assert_eq!(fixture.machine.session_input_states(&session).await.unwrap().report.len(), 2);
        assert!(fixture.factory.calls.lock().unwrap().is_empty());
    }))).catch_unwind().await;
    fixture.close().await;
    match result {
        Ok(result) => result.expect("selected sender operations did not settle"),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn added_original_refuses_absent_and_foreign_native_targets() {
    let fixture = Box::pin(start()).await;
    let result = std::panic::AssertUnwindSafe(tokio::time::timeout(WAIT * 6, Box::pin(async {
        let session = add(&fixture, ADDED).await;
        add(&fixture, "project-aborted").await;
        add(&fixture, "project-refused").await;
        ready(&fixture, &session).await;
        let absent = original(&fixture, "native-no-selection").await;
        run(&fixture, &session, absent, "peers", serde_json::json!({}), Some(false)).await;
        let foreign = original(&fixture, "native-wrong-peer").await;
        fixture.source.prepare_original_native_operations(foreign.clone(), selection(&fixture, "native-wrong-peer").await).await.unwrap();
        let member = fixture.native.mob_handle().get_member(&meerkat_mobkit::member_comms_id::mob_member_id("project-refused")).await.unwrap().unwrap();
        run(&fixture, &session, foreign, "send_message", serde_json::json!({"peer_id":member.peer_id().unwrap(),"body":"must not deliver","handling_mode":"queue"}), Some(false)).await;
        let mob = original(&fixture, "native-mob-not-selected").await;
        fixture.source.prepare_original_native_operations(mob.clone(), selection(&fixture, "native-mob-not-selected").await).await.unwrap();
        run(&fixture, &session, mob, "memory", serde_json::json!({"action":"propose_to_mob","title":"Refused","body":"must not write"}), Some(false)).await;
        assert_eq!(fixture.machine.session_input_states(&session).await.unwrap().report.len(), 3);
        let other = fixture.native.identity_runtime().unwrap().status(&AgentIdentity::parse("project-refused").unwrap()).await.unwrap().session_id.unwrap();
        assert!(fixture.machine.session_input_states(&other).await.unwrap().report.is_empty(), "wrong target cannot enqueue recipient work");
    }))).catch_unwind().await;
    fixture.close().await;
    match result {
        Ok(result) => result.expect("native refusals did not settle"),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn selected_native_targets_keep_audience_revocation_and_cancellation_fences() {
    let fixture = Box::pin(start()).await;
    let result = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT * 6,
        Box::pin(async {
            let session = add(&fixture, ADDED).await;
            add(&fixture, "project-aborted").await;
            ready(&fixture, &session).await;
            let first = original(&fixture, "native-fence-basis").await;
            let request = selection(&fixture, "native-fence-basis").await;
            fixture
                .source
                .prepare_original_native_operations(first.clone(), request.clone())
                .await
                .unwrap();
            run(
                &fixture,
                &session,
                first.clone(),
                "peers",
                serde_json::json!({}),
                Some(true),
            )
            .await;
            let association = fixture
                .source
                .binding_evidence(&first.original)
                .await
                .unwrap()
                .unwrap();
            let directory = meerkat_core::ToolOperationTarget::PeerDirectoryRead;
            fixture
                .source
                .native_operation_values(&association, &directory)
                .unwrap();
            let mut wrong = association.candidate().clone();
            wrong.target.audience = AudienceRef::Principal {
                principal: principal("foreign-audience"),
            };
            let wrong =
                meerkat_authorization_contracts::work_association::InputAuthorityAssociation::new(
                    wrong,
                )
                .unwrap();
            assert!(matches!(
                fixture.source.native_operation_values(&wrong, &directory),
                Err(PrivateOriginalError::Denied)
            ));
            let lineage = association
                .candidate()
                .authority_basis
                .lineage_for(Some(&GrantTarget::PeerDirectory))
                .unwrap();
            let mut mutation = fixture.machine.try_controller_grant_mutation().unwrap();
            let authority = fixture
                .lifetime
                .selected_policy()
                .native_host
                .as_ref()
                .unwrap()
                .remote_operator
                .clone()
                .unwrap();
            assert_eq!(lineage[0].root_authority, authority);
            fixture
                .source
                .owner
                .grants()
                .revoke(
                    &meerkat_core::AdmissionGuard::none(),
                    &authority,
                    &lineage[0],
                    &mut mutation,
                )
                .unwrap();
            drop(mutation);
            let grants = fixture.source.owner.grants();
            let claims = association.candidate();
            assert!(
                matches!(
                    grants.resolve_lineage(
                        lineage,
                        &claims.logical_executor,
                        claims.represented_subject.as_ref()
                    ),
                    Err(meerkat_authorization::grants::GrantRefusal::Denied)
                ),
                "the actual revoked lineage must be unusable before the next submission"
            );
            let model_requests = fixture.provider.0.load(Ordering::SeqCst);
            let next = original(&fixture, "native-revoked-request").await;
            fixture
                .source
                .prepare_original_native_operations(next.clone(), request)
                .await
                .unwrap();
            let next_row = fixture
                .source
                .store
                .get(&fixture.source.key(&next.original).unwrap())
                .await
                .unwrap()
                .unwrap();
            let next_record = fixture
                .source
                .decode_record(&next_row, &next.original)
                .unwrap();
            // Observe this exact original's deterministic directory child. A valid
            // earlier target may issue its own child before directory refusal.
            let directory_child = EvidenceId::new(format!(
                "native-original-target/{}",
                digest(
                    &canonical_json(&(
                        "toolkit.native-original-target.v1",
                        &next_record.source,
                        &next_record.event,
                        &lineage[0].grant_id,
                        &GrantTarget::PeerDirectory,
                    ))
                    .unwrap()
                )
            ))
            .unwrap();
            assert!(grants.issued_reference(&directory_child).unwrap().is_none());
            // Binder refusal is an unavailable native-outcome projection, not an
            // outer Err or native acceptance. Inspect the owners below as well.
            match fixture
                .source
                .submit_authenticated_original(next.clone())
                .await
            {
                Ok(PrivateOriginalSubmission::NativeOutcomeUnavailable) => {}
                Ok(PrivateOriginalSubmission::Admitted { .. }) => {
                    panic!("revoked-root submission returned Admitted")
                }
                Ok(PrivateOriginalSubmission::AdmissionUnresolved) => {
                    panic!("revoked-root submission returned AdmissionUnresolved")
                }
                Err(_) => panic!("revoked-root submission returned unexpected Err"),
            }
            assert!(
                grants.issued_reference(&directory_child).unwrap().is_none(),
                "the revoked directory root cannot issue this original's child"
            );
            for reference in lineage {
                assert_eq!(
                    grants
                        .issued_reference(&reference.grant_id)
                        .unwrap()
                        .as_ref(),
                    Some(reference),
                    "revocation must retain the exact issued references"
                );
            }
            assert!(
                matches!(
                    grants.resolve_lineage(
                        lineage,
                        &claims.logical_executor,
                        claims.represented_subject.as_ref()
                    ),
                    Err(meerkat_authorization::grants::GrantRefusal::Denied)
                ),
                "the revoked root must not become usable after another original selects it"
            );
            assert!(
                fixture
                    .source
                    .binding_evidence(&next.original)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                fixture
                    .machine
                    .session_input_states(&session)
                    .await
                    .unwrap()
                    .report
                    .len(),
                1
            );
            let cancelled = original(&fixture, "native-cancelled-request").await;
            let cancellation_request = selection(&fixture, "native-cancelled-request").await;
            fixture
                .source
                .prepare_original_native_operations(cancelled.clone(), cancellation_request.clone())
                .await
                .unwrap();
            fixture
                .source
                .record_operation_cancelled(&cancelled.original)
                .await
                .unwrap();
            assert!(matches!(
                fixture
                    .source
                    .submit_authenticated_original(cancelled.clone())
                    .await,
                Ok(PrivateOriginalSubmission::NativeOutcomeUnavailable)
            ));
            assert!(
                fixture
                    .source
                    .binding_evidence(&cancelled.original)
                    .await
                    .unwrap()
                    .is_none()
            );
            for selected in cancellation_request.targets {
                assert!(
                    fixture
                        .source
                        .owner
                        .grants()
                        .issued_reference(&selected.issuance_id)
                        .unwrap()
                        .is_none()
                );
            }
            let pending = original(&fixture, "native-retired-recipient").await;
            fixture
                .source
                .prepare_original_native_operations(
                    pending.clone(),
                    selection(&fixture, "native-retired-recipient").await,
                )
                .await
                .unwrap();
            let recipient = fixture
                .policy
                .member_class_admission(&instance("project-aborted").member.member)
                .unwrap()
                .unwrap();
            fixture
                .policy
                .retire_member_class(&recipient.id, &recipient.instance.member.member)
                .await
                .unwrap();
            assert!(matches!(
                fixture
                    .source
                    .submit_authenticated_original(pending.clone())
                    .await,
                Ok(PrivateOriginalSubmission::NativeOutcomeUnavailable)
            ));
            assert!(
                fixture
                    .source
                    .binding_evidence(&pending.original)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert!(
                matches!(
                    fixture
                        .source
                        .native_operation_values(&association, &directory),
                    Err(PrivateOriginalError::Denied)
                ),
                "a retained target admission cannot be replaced by the same visible route"
            );
            assert_eq!(
                fixture
                    .machine
                    .session_input_states(&session)
                    .await
                    .unwrap()
                    .report
                    .len(),
                1
            );
            assert_eq!(
                fixture.provider.0.load(Ordering::SeqCst),
                model_requests,
                "refused submissions cannot dispatch another model turn"
            );
        }),
    ))
    .catch_unwind()
    .await;
    fixture.close().await;
    match result {
        Ok(result) => result.expect("native fences did not settle"),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_issuance_retains_source_and_member_guards_after_observer_cancellation() {
    let captured = Arc::new(std::sync::OnceLock::new());
    let capture = captured.clone();
    let fixture = Box::pin(start_with_policy_store(Some(Box::new(move |inner| {
        let store = Arc::new(super::workflow::HeldSourceRead::new(inner));
        assert!(capture.set(store.clone()).is_ok());
        store
    }))))
    .await;
    let store = captured.get().unwrap().clone();
    let mut observer = None;
    let result = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT * 6,
        Box::pin(async {
            let session = add(&fixture, ADDED).await;
            ready(&fixture, &session).await;
            let submission = original(&fixture, "native-lost-issuer-observer").await;
            let mut request = selection(&fixture, "native-lost-issuer-observer").await;
            request
                .targets
                .retain(|row| matches!(row.target, NativeOriginalTarget::PeerDirectory));
            fixture
                .source
                .prepare_original_native_operations(submission.clone(), request.clone())
                .await
                .unwrap();
            let key = fixture.source.key(&submission.original).unwrap();
            let before = fixture.source.store.get(&key).await.unwrap().unwrap();
            let record = fixture
                .source
                .decode_record(&before, &submission.original)
                .unwrap();
            let admission = fixture
                .policy
                .member_class_admission(&instance(ADDED).member.member)
                .unwrap()
                .unwrap();
            let policy_rows = fixture
                .source
                .store
                .list_records(&fixture.source.scope, None, 256)
                .await
                .unwrap()
                .into_iter()
                .filter(|row| row.data.schema == "toolkit.application-service-tool-policy")
                .collect::<Vec<_>>();
            let [policy_row] = policy_rows.as_slice() else {
                panic!("one actual member-policy owner required");
            };
            let root_id = request.targets[0].issuance_id.clone();
            assert_eq!(
                crate::private_originals::native_operations::selected_targets(&record),
                [GrantTarget::PeerDirectory]
            );
            // The existing deterministic child identity lets the real grant owner
            // prove both writes survived observer loss, before any input is bound.
            let child_id = EvidenceId::new(format!(
                "native-original-target/{}",
                digest(
                    &canonical_json(&(
                        "toolkit.native-original-target.v1",
                        &record.source,
                        &record.event,
                        &root_id,
                        &GrantTarget::PeerDirectory,
                    ))
                    .unwrap()
                )
            ))
            .unwrap();
            for id in [&root_id, &child_id] {
                assert!(
                    fixture
                        .source
                        .owner
                        .grants()
                        .issued_reference(id)
                        .unwrap()
                        .is_none()
                );
            }
            // The first policy read in this issuer is inside with_current_member,
            // after the retained blocking task holds both real owner guards.
            *store.held_key.lock().unwrap() = Some(policy_row.key.clone());
            let source = fixture.source.clone();
            let reference = submission.original.clone();
            let issue_session = session.clone();
            observer = Some(tokio::spawn(async move {
                source
                    .native_operations_basis(
                        &reference,
                        &record,
                        &issue_session,
                        WorkAuthorityBasis::TargetedGrantLineages {
                            base: None,
                            targets: vec![],
                        },
                    )
                    .await
            }));
            store.entered.notified().await;
            let task = observer.take().unwrap();
            task.abort();
            assert!(
                matches!(task.await, Err(error) if error.is_cancelled()),
                "the async observer really was cancelled"
            );

            assert!(
                matches!(
                    fixture.source.owner.try_source_writer(),
                    Err(crate::original_ingress::OriginalWriterError::Unavailable)
                ),
                "dropping the observer must not release the entered issuer's source writer"
            );
            assert!(
                matches!(
                    fixture
                        .source
                        .record_operation_cancelled(&submission.original)
                        .await,
                    Err(PrivateOriginalError::Unavailable)
                ),
                "source cancellation cannot overtake entered issuance"
            );
            assert_eq!(
                fixture.source.store.get(&key).await.unwrap(),
                Some(before.clone())
            );
            let writer_wait = fixture.source.owner.observe_source_writer_wait_for_test();
            let barrier = async {
                drop(fixture.source.owner.source_writer().await);
            };
            tokio::pin!(barrier);
            assert!(futures::poll!(&mut barrier).is_pending());
            writer_wait.await.unwrap();
            let retirement = fixture
                .policy
                .retire_member_class(&admission.id, &admission.instance.member.member);
            tokio::pin!(retirement);
            assert!(
                futures::poll!(&mut retirement).is_pending(),
                "actual member retirement waits for entered issuance"
            );
            assert_eq!(
                fixture
                    .policy
                    .member_class_admission(&admission.instance.member.member)
                    .unwrap(),
                Some(admission.clone())
            );
            assert_eq!(
                fixture.source.store.get(&policy_row.key).await.unwrap(),
                Some(policy_row.clone())
            );
            for id in [&root_id, &child_id] {
                assert!(
                    fixture
                        .source
                        .owner
                        .grants()
                        .issued_reference(id)
                        .unwrap()
                        .is_none()
                );
            }

            store.release.add_permits(1);
            barrier.await; // The same source writer joins the retained issuer's entire effect section.
            let root = fixture
                .source
                .owner
                .grants()
                .issued_reference(&root_id)
                .unwrap()
                .expect("entered root was issued");
            let child = fixture
                .source
                .owner
                .grants()
                .issued_reference(&child_id)
                .unwrap()
                .expect("entered child was issued");
            assert_eq!(
                root.root_authority,
                fixture
                    .lifetime
                    .selected_policy()
                    .native_host
                    .as_ref()
                    .unwrap()
                    .remote_operator
                    .clone()
                    .unwrap()
            );
            fixture
                .source
                .owner
                .grants()
                .resolve_lineage(
                    &[root.clone(), child.clone()],
                    &fixture.route(ADDED).logical_executor,
                    fixture.route(ADDED).represented_subject.as_ref(),
                )
                .unwrap()
                .check_current()
                .unwrap();
            fixture
                .source
                .record_operation_cancelled(&submission.original)
                .await
                .unwrap();
            let after = fixture.source.store.get(&key).await.unwrap().unwrap();
            let cancelled = fixture
                .source
                .decode_record(&after, &submission.original)
                .unwrap();
            assert!(cancelled.operation_cancelled && cancelled.final_association.is_none());
            assert!(
                cancelled.native_operations
                    == fixture
                        .source
                        .decode_record(&before, &submission.original)
                        .unwrap()
                        .native_operations,
                "cancellation retains the exact selected request and member identities"
            );
            // The current route is needed for authorized reads. After retirement,
            // only canonical history may expose this already-acknowledged row.
            retirement.await.unwrap();
            assert!(
                matches!(
                    fixture.source.decode_record(&after, &submission.original),
                    Err(PrivateOriginalError::Unavailable)
                ),
                "the retired caller must no longer authorize a current source read"
            );
            assert_eq!(
                fixture.source.store.get(&key).await.unwrap(),
                Some(after.clone()),
                "retirement must preserve the exact acknowledged cancellation row"
            );
            let historical = fixture.source.decode_stored(&after).unwrap();
            assert_eq!(
                canonical_json(&historical).unwrap(),
                canonical_json(&cancelled).unwrap(),
                "canonical history retains the outcome without restoring caller authority"
            );
            assert!(matches!(
                fixture
                    .policy
                    .member_class_admission(&admission.instance.member.member),
                Err(HostLifetimeError::Denied)
            ));
            assert_eq!(
                fixture
                    .source
                    .owner
                    .grants()
                    .issued_reference(&root_id)
                    .unwrap(),
                Some(root)
            );
            assert_eq!(
                fixture
                    .source
                    .owner
                    .grants()
                    .issued_reference(&child_id)
                    .unwrap(),
                Some(child)
            );
            assert!(
                fixture
                    .machine
                    .session_input_states(&session)
                    .await
                    .unwrap()
                    .report
                    .is_empty(),
                "issuance is not input submission"
            );
        }),
    ))
    .catch_unwind()
    .await;
    // Before the held read, the issuer may still be queued: release and join
    // its observer normally. After the intentional abort, the held writer is
    // proven and its barrier joins the otherwise unobserved effect section.
    store.release.add_permits(1);
    if let Some(task) = observer {
        let _ = task.await;
    }
    drop(fixture.source.owner.source_writer().await);
    fixture.close().await;
    match result {
        Ok(result) => result.expect("lost-observer issuance did not settle"),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn new_add_retains_exact_standing_parents_before_activation_and_revoke_never_refreshes() {
    use crate::installed_host::{
        application_operations, dynamic_members::MemberClassAdmissionPhase,
    };
    use meerkat_authorization_contracts::constraints::{
        ActionRef, DomainRestriction, ExactRestriction,
    };
    let fixture = Box::pin(start()).await;
    let result = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT * 5,
        Box::pin(async {
            let admitted = fixture.admit(ADDED).await;
            assert!(admitted.admission.standing_operations.is_none());
            let policy = fixture.policy.clone();
            let source = fixture.source.clone();
            let finalized = Arc::new(AtomicBool::new(false));
            let checked = finalized.clone();
            let started = fixture
                .gateway
                .add_member_class(
                    &fixture.native.identity_first_context().unwrap(),
                    admitted.clone(),
                    spec(ADDED, &class().profile),
                    fixture.route(ADDED),
                    fixture.intent(ADDED),
                    tokio::time::Instant::now() + WAIT,
                    move || async move {
                        let row = policy
                            .member_class_admission(&instance(ADDED).member.member)?
                            .ok_or(HostLifetimeError::Denied)?;
                        assert!(matches!(
                            row.phase,
                            MemberClassAdmissionPhase::Prepared { .. }
                        ));
                        let standing = row
                            .standing_operations
                            .as_ref()
                            .expect("new Add retains its intent");
                        let issued = standing
                            .issued
                            .as_ref()
                            .expect("both refs precede application finalization");
                        for root in [&issued.peer_message, &issued.recorder_write] {
                            assert_eq!(
                                source
                                    .owner
                                    .grants()
                                    .issued_reference(&root.grant_id)
                                    .unwrap()
                                    .as_ref(),
                                Some(root)
                            );
                        }
                        checked.store(true, Ordering::SeqCst);
                        Ok(())
                    },
                )
                .await
                .unwrap();
            let outcome = match started {
                MemberClassAddStart::Settled(value) => value,
                MemberClassAddStart::Unsettled(value) => value.settled().await.unwrap(),
            };
            assert!(
                outcome.authorization.is_ok() && outcome.cleanup.is_ok(),
                "{outcome:?}"
            );
            assert!(matches!(
                outcome
                    .native
                    .unwrap()
                    .outcomes
                    .get(&AgentIdentity::parse(ADDED).unwrap()),
                Some(RestoreOutcome::Created { .. })
            ));
            assert!(finalized.load(Ordering::SeqCst));
            let row = fixture
                .policy
                .member_class_admission(&instance(ADDED).member.member)
                .unwrap()
                .unwrap();
            let before = serde_json::to_value(&row).unwrap();
            let standing = row.standing_operations.as_ref().unwrap();
            let issued = standing.issued.as_ref().unwrap();
            let route = row.route.as_ref().unwrap();
            let context = fixture.source.callback_grant_context().unwrap();
            let grants = &context.grants;
            let mut expected_peer = application_operations::configured_catalog_parent(
                &context.application,
                &route.logical_executor,
                &row.instance.member.audience,
            );
            expected_peer.actions = ExactRestriction::exact([ActionRef {
                feature: "toolkit".into(),
                action: "peer-message".into(),
            }]);
            expected_peer.resource_domains =
                DomainRestriction::owned_by([context.application.clone()]);
            let expected_memory = application_operations::parent_restrictions(
                application_operations::recorder_operation(
                    &context.application,
                    &route.logical_executor,
                    &row.instance.member.audience,
                    &standing.recorder_scope,
                    meerkat_core::MemoryOperation::Write,
                )
                .unwrap(),
            );
            for (root, bounds) in [
                (&issued.peer_message, &expected_peer),
                (&issued.recorder_write, &expected_memory),
            ] {
                assert_eq!(root.root_authority, context.operator);
                let resolved = grants
                    .resolve_lineage(
                        std::slice::from_ref(root),
                        &context.application,
                        route.represented_subject.as_ref(),
                    )
                    .unwrap();
                assert_eq!(resolved.restrictions(), bounds);
                resolved.check_current().unwrap();
            }
            assert_eq!(
                standing.recorder_scope,
                meerkat_mobkit::memory::records::MemoryScope::Identity {
                    realm: fixture
                        .lifetime
                        .selected_policy()
                        .native_host
                        .as_ref()
                        .unwrap()
                        .realm
                        .to_string(),
                    identity: ADDED.into(),
                }
                .operation_scope_ref()
            );
            let replay = fixture.admit(ADDED).await;
            assert!(replay.add_token.is_none());
            assert_eq!(replay.claim_add(), Err(HostLifetimeError::Denied));
            let same = admitted
                .owner
                .with_current_member(
                    admitted.admission_id(),
                    admitted.class(),
                    admitted.instance(),
                    || admitted.owner.issue_standing_parents(&row),
                )
                .await
                .unwrap();
            assert_eq!(&same, issued);
            let mut mutation = fixture.machine.try_controller_grant_mutation().unwrap();
            grants
                .revoke(
                    &meerkat_core::AdmissionGuard::none(),
                    &context.operator,
                    &issued.peer_message,
                    &mut mutation,
                )
                .unwrap();
            drop(mutation);
            assert_eq!(
                admitted
                    .owner
                    .with_current_member(
                        admitted.admission_id(),
                        admitted.class(),
                        admitted.instance(),
                        || admitted.owner.issue_standing_parents(&row)
                    )
                    .await,
                Err(HostLifetimeError::Denied)
            );
            assert_eq!(
                serde_json::to_value(
                    fixture
                        .policy
                        .member_class_admission(&instance(ADDED).member.member)
                        .unwrap()
                        .unwrap()
                )
                .unwrap(),
                before
            );
            let session = fixture
                .native
                .identity_runtime()
                .unwrap()
                .status(&AgentIdentity::parse(ADDED).unwrap())
                .await
                .unwrap()
                .session_id
                .unwrap();
            assert!(native_input_states(&fixture, &session).await.is_empty());
            assert_eq!(fixture.provider.0.load(Ordering::SeqCst), 0);
            admitted.retire().await.unwrap();
            for root in [&issued.peer_message, &issued.recorder_write] {
                assert_eq!(
                    grants.issued_reference(&root.grant_id).unwrap().as_ref(),
                    Some(root)
                );
                assert!(matches!(
                    grants.resolve_lineage(
                        std::slice::from_ref(root),
                        &context.application,
                        route.represented_subject.as_ref()
                    ),
                    Err(meerkat_authorization::grants::GrantRefusal::Denied)
                ));
            }
        }),
    ))
    .catch_unwind()
    .await;
    fixture.close().await;
    match result {
        Ok(Ok(())) => (),
        Err(panic) => std::panic::resume_unwind(panic),
        _ => panic!("standing Add control timed out"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn partial_standing_parent_issue_retains_ids_and_retires_without_activation() {
    use crate::installed_host::{
        application_operations, dynamic_members::MemberClassAdmissionPhase,
    };
    let fixture = Box::pin(start()).await;
    let result = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT * 5,
        Box::pin(async {
            let admitted = fixture.admit(ADDED).await;
            let bundle = admitted.owner.callback_bundle(&admitted.admission).unwrap();
            let peer_id = EvidenceId::new(format!("{bundle}/peer-message")).unwrap();
            let recorder_id = EvidenceId::new(format!("{bundle}/recorder-write")).unwrap();
            let context = fixture.source.callback_grant_context().unwrap();
            let route = fixture.route(ADDED);
            // The same native owner already has this exact ID with incompatible
            // bounds. Reconciliation must fail after the first parent is issued.
            let wrong = application_operations::configured_catalog_parent(
                &context.application,
                &route.logical_executor,
                &instance(ADDED).member.audience,
            );
            let existing = context
                .grants
                .issue_root(
                    &meerkat_core::AdmissionGuard::none(),
                    &context.operator,
                    recorder_id.clone(),
                    context.application.clone(),
                    route.represented_subject.clone(),
                    wrong,
                )
                .unwrap();
            assert!(context.grants.issued_reference(&peer_id).unwrap().is_none());
            let finalized = Arc::new(AtomicBool::new(false));
            let flag = finalized.clone();
            let started = fixture
                .gateway
                .add_member_class(
                    &fixture.native.identity_first_context().unwrap(),
                    admitted.clone(),
                    spec(ADDED, &class().profile),
                    route.clone(),
                    fixture.intent(ADDED),
                    tokio::time::Instant::now() + WAIT,
                    move || async move {
                        flag.store(true, Ordering::SeqCst);
                        Ok(())
                    },
                )
                .await
                .unwrap();
            let outcome = match started {
                MemberClassAddStart::Settled(value) => value,
                MemberClassAddStart::Unsettled(value) => value.settled().await.unwrap(),
            };
            assert_eq!(outcome.authorization, Err(HostLifetimeError::Denied));
            assert!(outcome.cleanup.is_ok(), "{outcome:?}");
            assert!(!finalized.load(Ordering::SeqCst));
            assert!(!outcome.native.as_ref().is_ok_and(|value| matches!(
                value.outcomes.get(&AgentIdentity::parse(ADDED).unwrap()),
                Some(RestoreOutcome::Created { .. })
            )));
            let observed = fixture
                .policy
                .observe_member_class(&instance(ADDED).member.member)
                .await
                .unwrap();
            assert_eq!(observed.authorization, Err(HostLifetimeError::Denied));
            let row = observed.admission;
            assert_eq!(row.phase, MemberClassAdmissionPhase::Retired);
            let intent = row
                .standing_operations
                .as_ref()
                .expect("partial issue keeps its canonical intent");
            assert_eq!(intent.peer_message_parent, peer_id);
            assert_eq!(intent.recorder_write_parent, recorder_id);
            assert!(
                intent.issued.is_none(),
                "an incomplete pair cannot be committed as complete"
            );
            let first = context
                .grants
                .issued_reference(&peer_id)
                .unwrap()
                .expect("first issue actually happened");
            assert_eq!(
                context.grants.issued_reference(&recorder_id).unwrap(),
                Some(existing.clone())
            );
            for root in [&first, &existing] {
                assert!(matches!(
                    context.grants.resolve_lineage(
                        std::slice::from_ref(root),
                        &context.application,
                        route.represented_subject.as_ref()
                    ),
                    Err(meerkat_authorization::grants::GrantRefusal::Denied)
                ));
            }
            assert!(fixture.source.member_route(&route.id).is_err());
            assert_eq!(
                admitted
                    .owner
                    .with_current_member(
                        admitted.admission_id(),
                        admitted.class(),
                        admitted.instance(),
                        || admitted.owner.issue_standing_parents(&row)
                    )
                    .await,
                Err(HostLifetimeError::Denied)
            );
            assert_eq!(
                context.grants.issued_reference(&peer_id).unwrap(),
                Some(first)
            );
            assert_eq!(
                context.grants.issued_reference(&recorder_id).unwrap(),
                Some(existing)
            );
            let session =
                meerkat_core::SessionId::parse(row.destination.as_ref().unwrap().context.as_str())
                    .unwrap();
            assert!(native_input_states(&fixture, &session).await.is_empty());
            assert_eq!(fixture.provider.0.load(Ordering::SeqCst), 0);
        }),
    ))
    .catch_unwind()
    .await;
    fixture.close().await;
    match result {
        Ok(Ok(())) => (),
        Err(panic) => std::panic::resume_unwind(panic),
        _ => panic!("partial standing Add control timed out"),
    }
}

/// A class input's first send issues its callback root grant inside
/// the bind, before the shared binder's checks. Held at the admitted-custody
/// check, it waits there as shipped and is admitted once: no "not now"
/// escapes, and the mark there names the callback grant.
///
/// RED with the first-send marks dropped: the mark there is unset.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_class_input_first_send_marks_its_callback_grant_and_keeps_its_shipped_wait() {
    use crate::private_originals::governed_submit::tests::first_input_tests::first_send_not_now::{
        clear_probe, hold_at_key,
    };
    use crate::source_hold_probe::Site;
    let fixture = Box::pin(start()).await;
    let result = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT * 5,
        Box::pin(async {
            let f = &fixture;
            let session = add(f, ADDED).await;
            ready(f, &session).await;
            let submission = original(f, "class-input-first-send").await;
            let seen = hold_at_key(
                Site::OriginalAdmitted,
                submission.original.original.as_str(),
            );
            let submitted = f.source.submit_authenticated_original(submission).await;
            clear_probe().await;
            assert!(
                matches!(submitted, Ok(PrivateOriginalSubmission::Admitted { .. })),
                "the shipped wait, then admitted: {}",
                submission_context(&submitted)
            );
            assert_eq!(
                f.machine
                    .session_input_states(&session)
                    .await
                    .unwrap()
                    .report
                    .len(),
                1,
                "admitted once"
            );
            assert!(seen.at(Site::OriginalNotNow).is_empty(), "never not now");
            let admitted = seen.at(Site::OriginalAdmitted);
            assert_eq!(admitted.len(), 1, "one bind: the check waited in place");
            assert_eq!(
                admitted[0].1,
                Some("original.callback_grant"),
                "the check runs after the first send's callback grant issuance"
            );
        }),
    ))
    .catch_unwind()
    .await;
    fixture.close().await;
    match result {
        Ok(Ok(())) => (),
        Err(panic) => std::panic::resume_unwind(panic),
        _ => panic!("class input first send timed out"),
    }
}

/// Save `submission`'s class input selection through the production
/// selection (`class_input_basis`), outside any bind: the class route's
/// callback grants and the selected targets, as a bind dropped right after
/// that write leaves them.
async fn save_class_input(
    fixture: &Fixture,
    session: &meerkat_core::SessionId,
    submission: &PrivateOriginalSubmit,
) {
    let key = fixture.source.key(&submission.original).unwrap();
    let stored = fixture.source.store.get(&key).await.unwrap().unwrap();
    let record = fixture
        .source
        .decode_record(&stored, &submission.original)
        .unwrap();
    let basis = fixture
        .source
        .class_input_basis(&record, &submission.original, session)
        .await
        .unwrap();
    assert!(basis.is_some(), "the class input selection is saved");
}

/// Native operation root grants: after a dropped bind left
/// the class input selection saved and the native operation roots and
/// children unissued, the roots' issuance is the attempt's first write, on
/// the real send path. Marked, the send is admitted; with the roots' mark
/// dropped, the write witness names it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_native_root_issued_first_after_its_class_selection_was_saved_is_marked() {
    let fixture = Box::pin(start()).await;
    let result = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT * 6,
        Box::pin(async {
            let session = add(&fixture, ADDED).await;
            add(&fixture, "project-aborted").await;
            ready(&fixture, &session).await;
            let submission = original(&fixture, "stage-a-saved-class").await;
            fixture
                .source
                .prepare_original_native_operations(
                    submission.clone(),
                    selection(&fixture, "stage-a-saved-class").await,
                )
                .await
                .unwrap();
            save_class_input(&fixture, &session, &submission).await;
            run(
                &fixture,
                &session,
                submission,
                "peers",
                serde_json::json!({}),
                Some(true),
            )
            .await;
        }),
    ))
    .catch_unwind()
    .await;
    fixture.close().await;
    match result {
        Ok(Ok(())) => (),
        Err(panic) => std::panic::resume_unwind(panic),
        _ => panic!("the native root leg timed out"),
    }
}

/// Native operation child grants: after a
/// dropped bind left the parent (the native operation root, shared by its
/// issuance id) issued, the class input selection saved and this original's
/// child unissued, the child's issuance is the attempt's first write, on the
/// real send path. The second original reuses the first one's exact
/// request, so its bind finds the callback grants, its saved selection and
/// the roots, and issues only its own children: marked, it is admitted;
/// with the child's mark dropped, the write witness names it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_native_child_issued_first_under_a_shared_root_is_marked() {
    let fixture = Box::pin(start()).await;
    let result = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT * 8,
        Box::pin(async {
            let session = add(&fixture, ADDED).await;
            add(&fixture, "project-aborted").await;
            ready(&fixture, &session).await;
            let request = selection(&fixture, "stage-a-shared-issuance").await;
            let first = original(&fixture, "stage-a-shared-first").await;
            fixture
                .source
                .prepare_original_native_operations(first.clone(), request.clone())
                .await
                .unwrap();
            run(
                &fixture,
                &session,
                first,
                "peers",
                serde_json::json!({}),
                Some(true),
            )
            .await;
            let second = original(&fixture, "stage-a-shared-second").await;
            fixture
                .source
                .prepare_original_native_operations(second.clone(), request)
                .await
                .unwrap();
            save_class_input(&fixture, &session, &second).await;
            run(
                &fixture,
                &session,
                second,
                "peers",
                serde_json::json!({}),
                Some(true),
            )
            .await;
        }),
    ))
    .catch_unwind()
    .await;
    fixture.close().await;
    match result {
        Ok(Ok(())) => (),
        Err(panic) => std::panic::resume_unwind(panic),
        _ => panic!("the shared-root native child leg timed out"),
    }
}

/// The callback leaf grant: after a dropped bind
/// left the parent (a class callback root) issued and the leaf unissued, the
/// leaf's issuance is the attempt's first write. The production leaf issuer
/// runs on its issuing branch inside a governed bind attempt, under a root
/// the same native grant authority issued: with the leaf's mark the write
/// witness stays quiet and the attempt is marked; with the mark dropped it
/// names the grant write.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_callback_leaf_issued_first_in_a_bind_attempt_is_marked() {
    use meerkat_core::protected_section::{self, ProtectedSection};
    let fixture = Box::pin(start()).await;
    let result = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT * 4,
        Box::pin(async {
            let session = add(&fixture, ADDED).await;
            add(&fixture, "project-aborted").await;
            ready(&fixture, &session).await;
            let context = fixture.source.callback_grant_context().unwrap();
            let bounds =
                meerkat_authorization_contracts::constraints::ExecutionRestrictions::unrestricted();
            let root = context
                .grants
                .issue_root(
                    &meerkat_core::AdmissionGuard::none(),
                    &context.operator,
                    EvidenceId::new("stage-a-callback-root").unwrap(),
                    context.application.clone(),
                    None,
                    bounds.clone(),
                )
                .unwrap();
            let executor = fixture
                .source
                .route(&fixture.route(ADDED).id)
                .unwrap()
                .logical_executor
                .clone();
            let (leaf, effect) =
                protected_section::within_marked(ProtectedSection::GovernedBind, async {
                    crate::installed_host::tool_policy::service_policy::issue_callback_leaf(
                        &context.grants,
                        &context.application,
                        &root,
                        EvidenceId::new("stage-a-callback-leaf").unwrap(),
                        executor,
                        bounds,
                    )
                })
                .await;
            assert!(
                leaf.is_ok(),
                "the leaf is issued under the issued root: {leaf:?}"
            );
            assert_eq!(
                effect,
                Some("original.callback_grant"),
                "the leaf marks the attempt"
            );
        }),
    ))
    .catch_unwind()
    .await;
    fixture.close().await;
    match result {
        Ok(Ok(())) => (),
        Err(panic) => std::panic::resume_unwind(panic),
        _ => panic!("the callback leaf leg timed out"),
    }
}

/// Setup target grants: after a dropped bind left
/// the parent (the targets' selected parent) issued and the targets
/// unissued, the targets' issuance is the attempt's first write. The
/// production issuer (`issue_targets`) runs on its issuing branch for a
/// governed bind attempt, on a blocking writer that enters the attempt and
/// is handed its handle, as the configured setup and setup request writers
/// run it, its parent issued by the same native grant authority: with the
/// targets' mark the write witness stays quiet and the attempt is marked;
/// with the mark dropped it names the grant write.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn setup_targets_issued_first_in_a_bind_attempt_are_marked() {
    use meerkat_authorization_contracts::constraints::{DelegationDepth, ExecutionRestrictions};
    use meerkat_core::protected_section::{self, ProtectedSection};
    let fixture = Box::pin(start()).await;
    let result = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT * 4,
        Box::pin(async {
            let session = add(&fixture, ADDED).await;
            add(&fixture, "project-aborted").await;
            ready(&fixture, &session).await;
            let context = fixture.source.callback_grant_context().unwrap();
            let bounds = ExecutionRestrictions {
                delegation_depth: DelegationDepth::remaining(1),
                ..ExecutionRestrictions::unrestricted()
            };
            let parent = context
                .grants
                .issue_root(
                    &meerkat_core::AdmissionGuard::none(),
                    &context.operator,
                    EvidenceId::new("stage-a-target-parent").unwrap(),
                    context.application.clone(),
                    None,
                    bounds.clone(),
                )
                .unwrap();
            let reference = original(&fixture, "stage-a-targets").await.original;
            let origin = fixture.source.setup_origin_for(&reference).unwrap();
            let executor = fixture
                .source
                .route(&reference.route)
                .unwrap()
                .logical_executor
                .clone();
            let selected = [
                meerkat_toolkit::host_lifetime::policy::CompiledAgentSetupTarget {
                    target: None,
                    parent,
                    restrictions: bounds,
                },
            ];
            let owner = fixture.source.owner.clone();
            let application = context.application.clone();
            let find = EvidenceId::new("stage-a-find").unwrap();
            let (issued, effect) =
                protected_section::within_marked(ProtectedSection::GovernedBind, async move {
                    let attempt = protected_section::effect_mark();
                    tokio::task::spawn_blocking(move || {
                        let _entered = attempt.as_ref().map(protected_section::EffectMark::enter);
                        crate::private_originals::setup_targets::issue_targets(
                            &owner,
                            &application,
                            &executor,
                            None,
                            &origin,
                            &find,
                            &selected,
                            attempt.as_ref(),
                        )
                    })
                    .await
                    .unwrap()
                })
                .await;
            assert!(
                issued.is_ok(),
                "the targets are issued under their parent: {issued:?}"
            );
            assert_eq!(
                effect,
                Some("original.setup_target_grant"),
                "the targets mark the attempt"
            );
        }),
    ))
    .catch_unwind()
    .await;
    fixture.close().await;
    match result {
        Ok(Ok(())) => (),
        Err(panic) => std::panic::resume_unwind(panic),
        _ => panic!("the setup targets leg timed out"),
    }
}
