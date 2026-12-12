//! Rows of the supervisor route refresh.
//!
//! Every supervisor command a member's drain takes, the revoke and the
//! observation of a supervisor rotation alone excepted, restates the bound
//! supervisor's route and publishes it to the member's trust store. A refresh
//! whose route is the one already published must leave the supervisor's row
//! in place throughout: while the row is away, a send from the member to its
//! supervisor ends as an unknown peer.
//!
//! The rows watch the store from the outside. [`ObservedRuntime`] passes every
//! call on to the comms runtime under it and notes, for each trust mutation,
//! whether the supervisor's row was in place before and after it and what the
//! store answered. The row leaves a store only through such a mutation, so a
//! refresh that applies no removal and finds the row before and after each of
//! its mutations never showed the member a store without it.

use super::*;
use meerkat_contracts::wire::supervisor_bridge::{
    BridgeRunStartHoldPayload, BridgeRunStartReleasePayload,
};

/// Reads whether the supervisor's row is in the store under the wrapper.
type RowProbe = Arc<
    dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send>> + Send + Sync,
>;

/// Runs once, behind the next add the store takes, before that add returns.
type AfterAdd =
    Box<dyn FnOnce() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send>;

/// One trust mutation as the store under the wrapper took it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SeenTrustMutation {
    removal: bool,
    row_before: bool,
    /// `created` of an add, `removed` of a removal; `None` for a mutation the
    /// store refused.
    answer: Option<bool>,
    row_after: bool,
}

/// The one mutation of a refresh whose route is the one already published:
/// an add that finds the row, is answered `created: false`, and leaves it.
const UNCHANGED_ROUTE: SeenTrustMutation = SeenTrustMutation {
    removal: false,
    row_before: true,
    answer: Some(false),
    row_after: true,
};

/// A comms runtime that passes every call on to the one under it and notes
/// what each trust mutation and each send saw of the supervisor's row.
struct ObservedRuntime {
    inner: Arc<dyn CommsRuntime>,
    supervisor_row: RowProbe,
    mutations: std::sync::Mutex<Vec<SeenTrustMutation>>,
    /// Whether the supervisor's row was in place at each send.
    row_at_sends: std::sync::Mutex<Vec<bool>>,
    after_add: std::sync::Mutex<Option<AfterAdd>>,
}

impl ObservedRuntime {
    fn over(inner: Arc<dyn CommsRuntime>, supervisor_row: RowProbe) -> Arc<Self> {
        Arc::new(Self {
            inner,
            supervisor_row,
            mutations: std::sync::Mutex::new(Vec::new()),
            row_at_sends: std::sync::Mutex::new(Vec::new()),
            after_add: std::sync::Mutex::new(None),
        })
    }

    fn mutations(&self) -> Vec<SeenTrustMutation> {
        self.mutations.lock().expect("seen mutations").clone()
    }

    fn row_at_sends(&self) -> Vec<bool> {
        self.row_at_sends.lock().expect("row at sends").clone()
    }

    fn run_behind_the_next_add(&self, hook: AfterAdd) {
        *self.after_add.lock().expect("after-add hook") = Some(hook);
    }
}

#[async_trait::async_trait]
impl CommsRuntime for ObservedRuntime {
    fn peer_id(&self) -> Option<PeerId> {
        self.inner.peer_id()
    }

    fn public_key(&self) -> Option<String> {
        self.inner.public_key()
    }

    fn public_key_bytes(&self) -> Option<[u8; 32]> {
        self.inner.public_key_bytes()
    }

    fn comms_name(&self) -> Option<String> {
        self.inner.comms_name()
    }

    fn advertised_address(&self) -> Option<String> {
        self.inner.advertised_address()
    }

    fn bridge_bootstrap_token(&self) -> Option<String> {
        self.inner.bridge_bootstrap_token()
    }

    fn inbox_notify(&self) -> Arc<tokio::sync::Notify> {
        self.inner.inbox_notify()
    }

    fn peer_interaction_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::handles::PeerInteractionHandle>> {
        self.inner.peer_interaction_handle()
    }

    fn peer_request_response_authority_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::handles::PeerInteractionHandle>> {
        self.inner.peer_request_response_authority_handle()
    }

    fn mark_interaction_complete(&self, id: &InteractionId) {
        self.inner.mark_interaction_complete(id);
    }

    async fn stage_declared_reply_endpoint(
        &self,
        dest: PeerId,
        signer_pubkey: [u8; 32],
        declared_address: String,
    ) -> Result<(), SendError> {
        self.inner
            .stage_declared_reply_endpoint(dest, signer_pubkey, declared_address)
            .await
    }

    async fn stage_correlated_reply_endpoint(
        &self,
        dest: PeerId,
        in_reply_to: InteractionId,
        signer_pubkey: [u8; 32],
        declared_endpoint: PeerAddress,
    ) -> Result<(), SendError> {
        self.inner
            .stage_correlated_reply_endpoint(dest, in_reply_to, signer_pubkey, declared_endpoint)
            .await
    }

    async fn unstage_correlated_reply_endpoint(
        &self,
        dest: PeerId,
        in_reply_to: InteractionId,
    ) -> Result<(), SendError> {
        self.inner
            .unstage_correlated_reply_endpoint(dest, in_reply_to)
            .await
    }

    async fn apply_trust_mutation(
        &self,
        mutation: CommsTrustMutation,
    ) -> Result<CommsTrustMutationResult, SendError> {
        let removal = matches!(
            mutation,
            CommsTrustMutation::RemoveTrustedPeer { .. }
                | CommsTrustMutation::RemovePrivateTrustedPeer { .. }
        );
        let row_before = (self.supervisor_row)().await;
        let result = self.inner.apply_trust_mutation(mutation).await;
        let answer = match &result {
            Ok(CommsTrustMutationResult::Added { created }) => Some(*created),
            Ok(CommsTrustMutationResult::Removed { removed }) => Some(*removed),
            Err(_) => None,
        };
        let row_after = (self.supervisor_row)().await;
        self.mutations
            .lock()
            .expect("seen mutations")
            .push(SeenTrustMutation {
                removal,
                row_before,
                answer,
                row_after,
            });
        if !removal && result.is_ok() {
            let hook = self.after_add.lock().expect("after-add hook").take();
            if let Some(hook) = hook {
                hook().await;
            }
        }
        result
    }

    async fn send(&self, cmd: CommsCommand) -> Result<meerkat_core::SendReceipt, SendError> {
        let row = (self.supervisor_row)().await;
        self.row_at_sends.lock().expect("row at sends").push(row);
        self.inner.send(cmd).await
    }

    async fn peer_ingress_runtime_snapshot(
        &self,
    ) -> Result<
        meerkat_core::interaction::PeerIngressRuntimeSnapshot,
        meerkat_core::CommsCapabilityError,
    > {
        self.inner.peer_ingress_runtime_snapshot().await
    }
}

/// The supervisor's row in the test double's trusted set.
fn double_row_probe(
    trusted_peer_ids: Arc<tokio::sync::Mutex<HashSet<String>>>,
    supervisor_peer_id: String,
) -> RowProbe {
    Arc::new(move || {
        let trusted_peer_ids = Arc::clone(&trusted_peer_ids);
        let supervisor_peer_id = supervisor_peer_id.clone();
        Box::pin(async move { trusted_peer_ids.lock().await.contains(&supervisor_peer_id) })
    })
}

/// The supervisor's row in a real comms runtime's trust store.
fn store_row_probe(member: Arc<meerkat_comms::CommsRuntime>, supervisor: PeerId) -> RowProbe {
    Arc::new(move || {
        let in_place = member
            .router()
            .trusted_peers_snapshot()
            .contains(&supervisor);
        Box::pin(async move { in_place })
    })
}

/// Commands of the bound supervisor whose route did not change: two ordinary
/// arms, a cleanup arm, and the two idempotent acknowledgements. Each one
/// publishes the route. None may take the supervisor's row out of the store,
/// not even for the length of one call, and each reply must leave with the
/// row in place.
#[tokio::test]
async fn a_command_of_the_bound_supervisor_never_takes_its_row_out_of_the_store() {
    let supervisor = sample_bind_payload().supervisor;
    let sender = pubkey_sender_for_bridge_spec(&supervisor);
    let double = bootstrap_runtime(
        PEER_ID_RECEIVER,
        "inproc://receiver",
        Some("expected-token"),
    );
    let trusted_peer_ids = Arc::clone(&double.trusted_peer_ids);
    let observed = ObservedRuntime::over(
        Arc::new(double),
        double_row_probe(Arc::clone(&trusted_peer_ids), supervisor.peer_id.clone()),
    );
    let runtime: Arc<dyn CommsRuntime> = observed.clone();
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    adapter
        .register_session(session_id.clone())
        .await
        .expect("register session");

    let bind = bridge_candidate(&sender, &BridgeCommand::BindMember(sample_bind_payload()));
    assert!(
        try_handle_supervisor_bridge_command(&adapter, &session_id, &runtime, &bind).await,
        "the bridge handler owns the bind"
    );
    assert!(
        trusted_peer_ids.lock().await.contains(&supervisor.peer_id),
        "the bind publishes the supervisor's row"
    );
    let mutations_at_bind = observed.mutations().len();
    let sends_at_bind = observed.row_at_sends().len();

    let route = BridgeSupervisorPayload {
        supervisor: supervisor.clone(),
        epoch: 1,
        protocol_version: SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
    };
    let commands = [
        (
            "hold run starts",
            BridgeCommand::HoldRunStarts(BridgeRunStartHoldPayload {
                supervisor: supervisor.clone(),
                epoch: 1,
                protocol_version: SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
                expected_member: None,
                cancel_current_run: false,
            }),
        ),
        (
            "release run starts",
            BridgeCommand::ReleaseRunStarts(BridgeRunStartReleasePayload {
                supervisor,
                epoch: 1,
                protocol_version: SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
                expected_member: None,
            }),
        ),
        (
            "observe member",
            BridgeCommand::ObserveMember(route.clone()),
        ),
        (
            "the same bind again",
            BridgeCommand::BindMember(sample_bind_payload()),
        ),
        (
            "the same authorization again",
            BridgeCommand::AuthorizeSupervisor(route),
        ),
    ];
    for (label, command) in &commands {
        let mutations_before = observed.mutations().len();
        let candidate = bridge_candidate(&sender, command);
        assert!(
            try_handle_supervisor_bridge_command(&adapter, &session_id, &runtime, &candidate).await,
            "the bridge handler owns {label}"
        );
        assert!(
            observed.mutations().len() > mutations_before,
            "{label} publishes the supervisor's route"
        );
    }

    let seen = observed.mutations();
    for mutation in &seen[mutations_at_bind..] {
        assert_eq!(
            *mutation,
            UNCHANGED_ROUTE,
            "a command whose route is the published one adds and never removes; every \
             mutation after the bind: {:?}",
            &seen[mutations_at_bind..]
        );
    }
    let row_at_sends = observed.row_at_sends();
    assert!(
        row_at_sends.len() >= sends_at_bind + commands.len(),
        "each command is answered: {row_at_sends:?}"
    );
    assert!(
        row_at_sends[sends_at_bind..]
            .iter()
            .all(|in_place| *in_place),
        "every reply leaves with the supervisor's row in place: {row_at_sends:?}"
    );
}

/// A member session bound to a supervisor, on a real comms runtime whose
/// trust store does not hold the supervisor yet.
struct RealStoreFixture {
    adapter: Arc<MeerkatMachine>,
    session_id: SessionId,
    member: Arc<meerkat_comms::CommsRuntime>,
    observed: Arc<ObservedRuntime>,
    supervisor: TrustedPeerDescriptor,
}

fn supervisor_at(address: &str) -> TrustedPeerDescriptor {
    TrustedPeerDescriptor::try_from(bridge_peer_spec_with_seed(
        "mob/__mob_supervisor__",
        0xbb,
        address,
    ))
    .expect("valid supervisor spec")
}

async fn bound_member_on_a_real_store(address: &str) -> RealStoreFixture {
    let member_name = format!("route-refresh-member-{}", Uuid::new_v4().simple());
    let member =
        Arc::new(meerkat_comms::CommsRuntime::inproc_only(&member_name).expect("member runtime"));
    let supervisor = supervisor_at(address);
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    adapter
        .register_session(session_id.clone())
        .await
        .expect("register session");
    adapter
        .stage_supervisor_bind(
            &session_id,
            supervisor.name.to_string(),
            supervisor.peer_id.as_str(),
            supervisor.address.to_string(),
            signing_public_key_for_descriptor(&supervisor),
            1,
        )
        .await
        .expect("bind the supervisor in the machine");
    adapter
        .test_install_session_peer_comms_handle_on_runtime(&session_id, member.as_ref())
        .await
        .expect("install the session's peer-comms handle on the member runtime");
    let observed = ObservedRuntime::over(
        Arc::clone(&member) as Arc<dyn CommsRuntime>,
        store_row_probe(Arc::clone(&member), supervisor.peer_id),
    );
    RealStoreFixture {
        adapter,
        session_id,
        member,
        observed,
        supervisor,
    }
}

impl RealStoreFixture {
    /// One route refresh, as the arm of a command that restates the bound
    /// supervisor's route runs it.
    async fn refresh(&self, supervisor: &TrustedPeerDescriptor) -> Result<(), String> {
        refresh_and_publish_bound_supervisor_route(
            self.adapter.as_ref(),
            &self.session_id,
            self.observed.as_ref(),
            supervisor,
            1,
            Some(supervisor.peer_id.as_str()),
            "route refresh row",
        )
        .await
    }

    fn store_row(&self) -> Option<meerkat_comms::TrustEntry> {
        self.member
            .router()
            .trusted_peers_snapshot()
            .get(&self.supervisor.peer_id)
            .cloned()
    }

    fn row_is_private(&self) -> bool {
        self.member
            .router()
            .is_private(&meerkat_comms::PubKey::new(self.supervisor.pubkey))
    }
}

/// The store's own answer: a refresh with the published route applies one
/// add, the store answers it `created: false`, and the row it held before is
/// the row it holds after.
#[tokio::test]
async fn a_refresh_with_the_published_route_leaves_the_stores_row_as_it_is() {
    let fixture = bound_member_on_a_real_store("tcp://127.0.0.1:4801").await;
    fixture
        .refresh(&fixture.supervisor)
        .await
        .expect("the first refresh publishes the route");
    let published = fixture
        .store_row()
        .expect("the first refresh puts the supervisor's row into the store");
    let mutations_at_first = fixture.observed.mutations().len();

    for _ in 0..3 {
        fixture
            .refresh(&fixture.supervisor)
            .await
            .expect("a refresh with the published route succeeds");
    }

    let seen = fixture.observed.mutations();
    assert_eq!(
        seen[mutations_at_first..],
        [UNCHANGED_ROUTE; 3],
        "each refresh with the published route is one add that finds the row and leaves it"
    );
    let row = fixture
        .store_row()
        .expect("the supervisor's row is still in the store");
    assert_eq!(
        (&row.address, &row.pubkey, &row.name),
        (&published.address, &published.pubkey, &published.name),
        "the row is the one the first refresh published"
    );
    assert!(
        fixture.row_is_private(),
        "the supervisor's row stays a private one"
    );
}

/// A refresh that carries another address for the same supervisor replaces
/// the row: the store holds the new address, the machine's binding names it,
/// and the publish is closed.
#[tokio::test]
async fn a_refresh_with_another_address_replaces_the_stores_row() {
    let fixture = bound_member_on_a_real_store("tcp://127.0.0.1:4801").await;
    fixture
        .refresh(&fixture.supervisor)
        .await
        .expect("the first refresh publishes the route");
    let moved = supervisor_at("tcp://127.0.0.1:4802");
    assert_eq!(
        moved.peer_id, fixture.supervisor.peer_id,
        "the same supervisor, at another address"
    );

    fixture
        .refresh(&moved)
        .await
        .expect("a refresh with the supervisor's new address succeeds");

    let row = fixture
        .store_row()
        .expect("the supervisor's row is in the store");
    assert_eq!(
        row.address, moved.address,
        "the row carries the new address"
    );
    assert!(
        fixture.row_is_private(),
        "the replaced row is a private one"
    );
    let last = fixture.observed.mutations().last().copied();
    assert_eq!(
        last,
        Some(SeenTrustMutation {
            removal: false,
            row_before: false,
            answer: Some(true),
            row_after: true,
        }),
        "the replacement ends with the add that creates the new row"
    );
    let binding = fixture
        .adapter
        .supervisor_binding(&fixture.session_id)
        .await;
    assert!(
        matches!(
            &binding,
            SupervisorBinding::Bound { address, .. } if *address == moved.address.to_string()
        ),
        "the machine's binding names the new address: {binding:?}"
    );
    let second_acknowledgement = fixture
        .adapter
        .stage_supervisor_trust_published(&fixture.session_id, moved.peer_id.as_str(), 1)
        .await;
    assert!(
        matches!(
            second_acknowledgement,
            Err(SupervisorBindingStageError::Dsl(_))
        ),
        "the refresh closed its publish, so a second acknowledgement finds none open: \
         {second_acknowledgement:?}"
    );
}

/// A publish the machine does not acknowledge leaves no row behind, also when
/// its add found the row already in place.
#[tokio::test]
async fn a_refresh_whose_acknowledgement_the_machine_refuses_leaves_no_row() {
    let fixture = bound_member_on_a_real_store("tcp://127.0.0.1:4801").await;
    fixture
        .refresh(&fixture.supervisor)
        .await
        .expect("the first refresh publishes the route");
    assert!(fixture.store_row().is_some(), "the row is published");

    // Behind the refresh's add, the machine is told that the publish failed.
    // That closes the pending publish, so the acknowledgement the refresh
    // sends next finds none open.
    let adapter = Arc::clone(&fixture.adapter);
    let session_id = fixture.session_id.clone();
    let supervisor_peer_id = fixture.supervisor.peer_id.as_str();
    fixture.observed.run_behind_the_next_add(Box::new(move || {
        Box::pin(async move {
            adapter
                .stage_supervisor_trust_publish_failed(
                    &session_id,
                    supervisor_peer_id,
                    1,
                    "row: the publish is reported failed".to_string(),
                )
                .await
                .expect("the machine takes the failure report");
        })
    }));

    let refreshed = fixture.refresh(&fixture.supervisor).await;

    assert!(
        refreshed.is_err(),
        "the machine refuses the acknowledgement: {refreshed:?}"
    );
    assert!(
        fixture.store_row().is_none(),
        "a publish the machine did not acknowledge leaves no row behind"
    );
    assert!(
        !fixture.row_is_private(),
        "nor a private mark for the supervisor"
    );
}

/// A first publish the machine does not acknowledge leaves no row behind: the
/// row its add created is taken out again.
#[tokio::test]
async fn a_first_publish_whose_acknowledgement_the_machine_refuses_leaves_no_row() {
    let fixture = bound_member_on_a_real_store("tcp://127.0.0.1:4801").await;
    assert!(
        fixture.store_row().is_none(),
        "the store holds no row before the first publish"
    );

    // Behind the publish's add, the machine is told that the publish failed.
    // That closes the pending publish, so the acknowledgement finds none open.
    let adapter = Arc::clone(&fixture.adapter);
    let session_id = fixture.session_id.clone();
    let supervisor_peer_id = fixture.supervisor.peer_id.as_str();
    fixture.observed.run_behind_the_next_add(Box::new(move || {
        Box::pin(async move {
            adapter
                .stage_supervisor_trust_publish_failed(
                    &session_id,
                    supervisor_peer_id,
                    1,
                    "row: the publish is reported failed".to_string(),
                )
                .await
                .expect("the machine takes the failure report");
        })
    }));

    let refreshed = fixture.refresh(&fixture.supervisor).await;

    assert!(
        refreshed.is_err(),
        "the machine refuses the acknowledgement: {refreshed:?}"
    );
    assert_eq!(
        fixture.observed.mutations(),
        [
            SeenTrustMutation {
                removal: false,
                row_before: false,
                answer: Some(true),
                row_after: true,
            },
            SeenTrustMutation {
                removal: true,
                row_before: true,
                answer: Some(true),
                row_after: false,
            },
        ],
        "the add creates the row and the cleanup takes it out again"
    );
    assert!(
        fixture.store_row().is_none(),
        "a publish the machine did not acknowledge leaves no row behind"
    );
    assert!(
        !fixture.row_is_private(),
        "nor a private mark for the supervisor"
    );
}

/// A replacement the machine does not acknowledge leaves no row behind: not
/// the row at the new address, and not the one it replaced.
#[tokio::test]
async fn a_replacement_whose_acknowledgement_the_machine_refuses_leaves_no_row() {
    let fixture = bound_member_on_a_real_store("tcp://127.0.0.1:4801").await;
    fixture
        .refresh(&fixture.supervisor)
        .await
        .expect("the first refresh publishes the route");
    let moved = supervisor_at("tcp://127.0.0.1:4802");
    let mutations_at_first = fixture.observed.mutations().len();

    // The hook runs behind the next add the store takes. The first add of an
    // address change is refused, so that is the replacement's add.
    let adapter = Arc::clone(&fixture.adapter);
    let session_id = fixture.session_id.clone();
    let supervisor_peer_id = fixture.supervisor.peer_id.as_str();
    fixture.observed.run_behind_the_next_add(Box::new(move || {
        Box::pin(async move {
            adapter
                .stage_supervisor_trust_publish_failed(
                    &session_id,
                    supervisor_peer_id,
                    1,
                    "row: the publish is reported failed".to_string(),
                )
                .await
                .expect("the machine takes the failure report");
        })
    }));

    let refreshed = fixture.refresh(&moved).await;

    assert!(
        refreshed.is_err(),
        "the machine refuses the acknowledgement: {refreshed:?}"
    );
    assert_eq!(
        fixture.observed.mutations()[mutations_at_first..],
        [
            SeenTrustMutation {
                removal: false,
                row_before: true,
                answer: None,
                row_after: true,
            },
            SeenTrustMutation {
                removal: true,
                row_before: true,
                answer: Some(true),
                row_after: false,
            },
            SeenTrustMutation {
                removal: false,
                row_before: false,
                answer: Some(true),
                row_after: true,
            },
            SeenTrustMutation {
                removal: true,
                row_before: true,
                answer: Some(true),
                row_after: false,
            },
        ],
        "a refused add, the replacement's removal and add, then the cleanup"
    );
    assert!(
        fixture.store_row().is_none(),
        "a replacement the machine did not acknowledge leaves no row behind"
    );
    assert!(
        !fixture.row_is_private(),
        "nor a private mark for the supervisor"
    );
}
