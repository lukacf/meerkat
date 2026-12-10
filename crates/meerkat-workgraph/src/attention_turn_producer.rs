//! The questions a host's producer of owed attention turns asks.
//!
//! A host runs a producer: the component that learns that a binding's item
//! was written, or that the host started, and asks whether the binding's
//! target is owed a turn. [`WorkGraphService::offer_owed_attention_turn`] is
//! the one thing that producer calls here. It reads two facts of its host
//! from the service, the host's switch for starting attention turns and the
//! store's weighing ledger, and hands the producer's reading of the binding
//! and its item to `crate::attention_turn_start`, the caller of the ledger.
//! The machine decides, the store records a start with that decision, and
//! only a recorded start reaches the producer's hand-over.
//!
//! A producer that finds a start outstanding and does not know whether its
//! hand-over arrived (after a restart, say) has one more question:
//! [`WorkGraphService::hand_over_attention_turn_again`]. It reads the same
//! two facts and hands the attempt to the same caller; only the machine's
//! "hand over again" reaches the producer's hand-over, with the same
//! attempt, and no start is recorded for it.
//!
//! Nothing is decided here and nothing is kept. The switch is passed to the
//! machine as the service carries it: with it off the machine answers
//! "opted out", nothing is handed over and nothing is written. The answer,
//! the attempt's identity and every refusal are the caller's own public
//! types; this module adds none.

use crate::WorkGraphService;
use crate::attention_turn_start::{
    AttentionTurnAttempt, AttentionTurnHandOver, AttentionTurnHandOverAgain,
    AttentionTurnHandOverDeduplication, AttentionTurnRefusal, AttentionTurnStart,
    hand_over_attention_turn_again, start_owed_attention_turn,
};
use crate::types::{WorkAttentionBinding, WorkItem};

impl WorkGraphService {
    /// Ask whether the target of `binding` is owed a turn, and start that
    /// turn if the machine says one may start: the one call a host's
    /// producer of owed attention turns makes.
    ///
    /// `binding` and `item` are the binding and its item as the producer
    /// read them: their revisions are what the start is offered under.
    /// `handover_target` names where the producer would hand the turn (a
    /// member's session): it is passed to the ledger as it is given, the
    /// ledger records it with the start, and nothing here compares it. The
    /// host's switch is read from this service
    /// ([`Self::attention_ledger_opt_in`]) and handed to the machine as it
    /// is. On a recorded start `hand_over` is called once, after the record
    /// is written; on every other answer it is not called. A hand-over that
    /// answers "refused" has its start withdrawn; one that fails leaves the
    /// record at "started". Nothing is retried here.
    ///
    /// With the switch off the machine is asked first and answers "opted
    /// out" whether or not the store has a ledger. With the switch on, a
    /// store that has no ledger answers [`AttentionTurnRefusal::NoLedger`].
    /// A service over a store that is not this crate's answers the same.
    pub async fn offer_owed_attention_turn<H>(
        &self,
        item: &WorkItem,
        binding: &WorkAttentionBinding,
        handover_target: &str,
        hand_over: &H,
    ) -> Result<AttentionTurnStart<H::Error>, AttentionTurnRefusal>
    where
        H: AttentionTurnHandOver + Sync + ?Sized,
        H::Error: Send,
    {
        let Some(handle) = self.store().attention_weighing_ledger() else {
            return Err(AttentionTurnRefusal::NoLedger);
        };
        start_owed_attention_turn(
            handle.ledger(),
            item,
            binding,
            handover_target,
            self.attention_ledger_opt_in().is_opted_in(),
            hand_over,
        )
        .await
    }

    /// Hand the started turn `attempt` names over a second time, if the
    /// machine says that the same attempt may be handed over again: the
    /// question of a producer that finds a start outstanding and does not
    /// know whether its hand-over arrived.
    ///
    /// `handover_target` is where the producer would hand the turn now and
    /// `deduplication` what it states about that target: both go to the
    /// ledger as they are given, and what backs the statement is the
    /// producer's to show. The host's switch is read from this service and
    /// handed to the machine as it is. Only the machine's "hand over
    /// again" calls `hand_over`, once, with the turn as the record names
    /// it: the same attempt at the revision of its start. No start is
    /// recorded, no count is spent and nothing is taken back, whatever the
    /// second hand-over answers. Nothing is retried here.
    ///
    /// A store that has no ledger answers [`AttentionTurnRefusal::NoLedger`],
    /// as does a service over a store that is not this crate's.
    pub async fn hand_over_attention_turn_again<H>(
        &self,
        attempt: &AttentionTurnAttempt,
        handover_target: &str,
        deduplication: AttentionTurnHandOverDeduplication,
        hand_over: &H,
    ) -> Result<AttentionTurnHandOverAgain<H::Error>, AttentionTurnRefusal>
    where
        H: AttentionTurnHandOver + Sync + ?Sized,
        H::Error: Send,
    {
        let Some(handle) = self.store().attention_weighing_ledger() else {
            return Err(AttentionTurnRefusal::NoLedger);
        };
        hand_over_attention_turn_again(
            handle.ledger(),
            attempt,
            handover_target,
            deduplication,
            self.attention_ledger_opt_in().is_opted_in(),
            hand_over,
        )
        .await
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use chrono::{Duration, Utc};
    use serde_json::json;

    use crate::attention_turn_start::AttentionWeighingLedger;
    use crate::machines::work_attention_lifecycle::AttentionWeighingRecord;
    use crate::store::{AttentionLedgerError, KeptWitness};
    use crate::{
        AttentionLedgerHost, AttentionLedgerOptIn, AttentionTurnAttempt, AttentionTurnHandOver,
        AttentionTurnHandOverAgain, AttentionTurnHandOverDeduplication, AttentionTurnHandOverError,
        AttentionTurnNotHandedOverAgain, AttentionTurnNotStarted, AttentionTurnRefusal,
        AttentionTurnStart, ClaimWorkItemRequest, GoalCreateRequest, SqliteWorkGraphStore,
        StartedAttentionTurn, UpdateWorkItemRequest, WorkAttentionBinding, WorkGraphService,
        WorkItem, WorkNamespace, WorkOwner,
    };

    /// The target every row hands a turn to: a session's name, which the
    /// entry passes on and compares nowhere.
    const TARGET: &str = "the-rows-session";

    // --- a host: a durable store in a temporary directory and its service ---

    /// One host over a WorkGraph file, with the switch as the row states
    /// it. A second host beside this one is a new store object over the
    /// same file.
    struct Host {
        store: Arc<SqliteWorkGraphStore>,
        service: WorkGraphService,
    }

    impl Host {
        fn over(dir: &tempfile::TempDir, opt_in: AttentionLedgerOptIn) -> Self {
            let store = Arc::new(
                SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite")).expect("open"),
            );
            Self::of(store, opt_in)
        }

        /// A host over the file whose store object holds `witness`, the
        /// ledger's own witness for rows: kept in the row's memory, outside
        /// the store's file. Two hosts of one row hold the same one.
        fn holding_the_witness(
            dir: &tempfile::TempDir,
            opt_in: AttentionLedgerOptIn,
            witness: &Arc<KeptWitness>,
        ) -> Self {
            let store = Arc::new(
                SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite")).expect("open"),
            );
            store
                .hold_attention_continuity_witness(witness.clone())
                .expect("the store holds the row's witness");
            Self::of(store, opt_in)
        }

        fn of(store: Arc<SqliteWorkGraphStore>, opt_in: AttentionLedgerOptIn) -> Self {
            let service =
                WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default())
                    .with_attention_ledger_host(AttentionLedgerHost::of_sqlite_store(
                        Arc::clone(&store),
                        opt_in,
                    ));
            Self { store, service }
        }

        fn with_ledger(self) -> Self {
            self.store
                .ensure_attention_weighing_ledger()
                .expect("the ledger");
            self
        }

        /// The producer's question: the binding and its item as they stand
        /// now, read through the host's service.
        async fn ask(&self, binding: &WorkAttentionBinding, runner: &Runner) -> Asked {
            let item = item_of(&self.service, binding).await;
            self.service
                .offer_owed_attention_turn(&item, binding, TARGET, runner)
                .await
        }

        /// The binding's record and its row's revision, as the ledger
        /// stores them.
        async fn row(
            &self,
            binding: &WorkAttentionBinding,
        ) -> Option<(AttentionWeighingRecord, u64)> {
            self.store
                .ledger_row(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                )
                .await
                .expect("the ledger's read")
                .map(|row| (row.weighing.record, row.row_revision))
        }
    }

    type Asked = Result<AttentionTurnStart<HandOverLost>, AttentionTurnRefusal>;

    // --- the hand-over a row gives the entry ---

    #[derive(Debug, PartialEq, Eq)]
    struct HandOverLost;

    /// The hand-over of a row: it keeps every turn it was handed and
    /// answers that the turn reached its runner.
    #[derive(Default)]
    struct Runner {
        seen: Mutex<Vec<StartedAttentionTurn>>,
    }

    impl Runner {
        fn seen(&self) -> Vec<StartedAttentionTurn> {
            self.seen.lock().expect("the hand-overs seen").clone()
        }
    }

    #[async_trait]
    impl AttentionTurnHandOver for Runner {
        type Error = HandOverLost;

        async fn hand_over(
            &self,
            turn: &StartedAttentionTurn,
        ) -> Result<(), AttentionTurnHandOverError<HandOverLost>> {
            self.seen
                .lock()
                .expect("the hand-overs seen")
                .push(turn.clone());
            Ok(())
        }
    }

    // --- what the rows do to the store ---

    /// The principal of the host operator the rows name as the maker of a
    /// goal.
    const OPERATOR: &str = "operator-of-the-rows";

    /// `service` as a door hands it to the requests of a host operator it
    /// signed in: the operator is the origin of its writes.
    fn as_operator(service: &WorkGraphService) -> WorkGraphService {
        service
            .clone()
            .with_commit_origin(crate::WorkGraphCommitOrigin::Operator {
                principal: OPERATOR.to_string(),
            })
    }

    /// A pursued goal bound to a new session: an item and its binding. A
    /// host operator makes it, who is another than its target: the
    /// binding's record owes the first turn.
    async fn goal(service: &WorkGraphService, title: &str) -> (WorkItem, WorkAttentionBinding) {
        let request: GoalCreateRequest = serde_json::from_value(json!({
            "title": title,
            "target": { "kind": "session", "session_id": meerkat_core::SessionId::new() },
            "mode": "pursue",
        }))
        .expect("a goal request");
        let goal = as_operator(service)
            .create_goal(request)
            .await
            .expect("create goal");
        (goal.item, goal.attention)
    }

    async fn item_of(service: &WorkGraphService, binding: &WorkAttentionBinding) -> WorkItem {
        service
            .get(None, None, binding.work_ref.item_id.clone())
            .await
            .expect("item")
    }

    /// A write that raises the item's revision and keeps its claim.
    async fn move_item(service: &WorkGraphService, binding: &WorkAttentionBinding) -> WorkItem {
        let current = item_of(service, binding).await;
        let update: UpdateWorkItemRequest = serde_json::from_value(json!({
            "id": current.id,
            "expected_revision": current.revision,
            "title": format!("{} (moved)", current.title),
        }))
        .expect("an update request");
        let moved = service.update(update).await.expect("update");
        assert!(
            moved.revision > current.revision,
            "the write raises the revision"
        );
        moved
    }

    /// The binding's target claims its item with a lease of an hour.
    async fn claim(service: &WorkGraphService, binding: &WorkAttentionBinding) -> WorkItem {
        let current = item_of(service, binding).await;
        service
            .claim(ClaimWorkItemRequest {
                id: current.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: current.revision,
                owner: WorkOwner::new(binding.target.owner_key().expect("target key")),
                lease_seconds: None,
                lease_expires_at: Some(Utc::now() + Duration::hours(1)),
            })
            .await
            .expect("claim")
    }

    fn handed_over(asked: Asked) -> StartedAttentionTurn {
        match asked {
            Ok(AttentionTurnStart::HandedOver(turn)) => turn,
            other => panic!("expected a turn handed over, got {other:?}"),
        }
    }

    // --- the rows ---

    /// THE SWITCH IS THE SERVICE'S. Two hosts stand over one store that has
    /// its ledger; a turn is owed. The host that did not opt in is answered
    /// "opted out" by the machine: nothing is handed over and the record's
    /// row is not written. The host that opted in, asked about the same
    /// binding at the same revision, starts the turn, with the attempt the
    /// ledger minted; asked again it is told that start by its identity.
    #[tokio::test]
    async fn the_hosts_switch_is_read_from_the_service_and_the_machine_answers_it() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let witness = Arc::new(KeptWitness::default());
        let opted_out =
            Host::holding_the_witness(&dir, AttentionLedgerOptIn::OptedOut, &witness).with_ledger();
        let opted_in = Host::holding_the_witness(&dir, AttentionLedgerOptIn::OptedIn, &witness);
        let (_, binding) = goal(&opted_in.service, "the switch").await;
        let item = claim(&opted_out.service, &binding).await;
        let before = opted_out.row(&binding).await;
        // The goal was made through the service of the host that opted in,
        // by a value a host operator is named for, in the pursue mode: the
        // operator is another than its target, and its record owes the
        // first turn.
        assert_eq!(
            before.map(|(record, _)| record),
            Some(AttentionWeighingRecord::NeverWeighed)
        );

        let runner = Runner::default();
        match opted_out.ask(&binding, &runner).await {
            Ok(AttentionTurnStart::NotStarted(AttentionTurnNotStarted::OptedOut)) => {}
            other => panic!("expected the machine's opted out, got {other:?}"),
        }
        assert_eq!(runner.seen(), Vec::new());
        assert_eq!(
            opted_out.row(&binding).await,
            before,
            "the record's row is as it was"
        );

        let turn = handed_over(opted_in.ask(&binding, &runner).await);
        assert_eq!(
            turn.attempt(),
            &AttentionTurnAttempt {
                realm_id: binding.work_ref.realm_id.clone(),
                namespace: binding.work_ref.namespace.clone(),
                binding_id: binding.binding_id.clone(),
                starts: 1,
            }
        );
        assert_eq!(turn.item_revision(), item.revision);
        assert_eq!(runner.seen(), vec![turn.clone()]);

        match opted_in.ask(&binding, &runner).await {
            Ok(AttentionTurnStart::NotStarted(AttentionTurnNotStarted::AlreadyStarted {
                outstanding,
            })) => assert_eq!(outstanding, Some(turn.clone())),
            other => panic!("expected the outstanding start, got {other:?}"),
        }
        // The host that did not opt in is still answered so, with a start
        // outstanding, and still writes nothing.
        let started = opted_out.row(&binding).await;
        match opted_out.ask(&binding, &runner).await {
            Ok(AttentionTurnStart::NotStarted(AttentionTurnNotStarted::OptedOut)) => {}
            other => panic!("expected the machine's opted out, got {other:?}"),
        }
        assert_eq!(opted_out.row(&binding).await, started);
        assert_eq!(runner.seen(), vec![turn]);
    }

    /// THE MAKER OF A BINDING IS STATED ONLY BY A HOST THAT OPTED IN. Two
    /// hosts stand over one store that holds its witness and has its
    /// ledger. Through the host that did not opt in, a goal a named host
    /// operator makes and a goal a member makes for somebody else state no
    /// maker: each record begins as a creation that names nobody begins
    /// it, baselined. The same two makers through the host that opted in
    /// are another than the target: each record owes its first turn.
    #[tokio::test]
    async fn a_host_that_did_not_opt_in_states_no_maker_of_a_binding() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let witness = Arc::new(KeptWitness::default());
        let opted_out =
            Host::holding_the_witness(&dir, AttentionLedgerOptIn::OptedOut, &witness).with_ledger();
        let opted_in = Host::holding_the_witness(&dir, AttentionLedgerOptIn::OptedIn, &witness);
        let member = crate::WorkOwnerKey::agent("member").expect("the member's key");
        let owner_form = |name: &str| {
            json!({
                "kind": "owner",
                "owner_key": crate::WorkOwnerKey::agent(name).expect("a target's key"),
            })
        };
        let as_member = |service: &WorkGraphService| {
            service
                .clone()
                .with_commit_origin(crate::WorkGraphCommitOrigin::Member(member.clone()))
        };

        for (maker, service, target) in [
            ("an operator", as_operator(&opted_out.service), "target-one"),
            ("a member", as_member(&opted_out.service), "target-two"),
        ] {
            let (_, binding) = goal_onto(
                &service,
                "made on a host that did not opt in",
                owner_form(target),
            )
            .await;
            assert_eq!(
                opted_out.row(&binding).await.map(|(record, _)| record),
                Some(AttentionWeighingRecord::Baselined),
                "{maker} on a host that did not opt in states no maker"
            );
        }
        for (maker, service, target) in [
            (
                "an operator",
                as_operator(&opted_in.service),
                "target-three",
            ),
            ("a member", as_member(&opted_in.service), "target-four"),
        ] {
            let (_, binding) =
                goal_onto(&service, "made on a host that opted in", owner_form(target)).await;
            assert_eq!(
                opted_in.row(&binding).await.map(|(record, _)| record),
                Some(AttentionWeighingRecord::NeverWeighed),
                "{maker} on a host that opted in is another than the target"
            );
        }
    }

    /// A HOST'S OWN VALUE IS ANOTHER THAN THE TARGET, ON A HOST THAT OPTED
    /// IN. Two hosts stand over one store that holds its witness and has
    /// its ledger. A pursued goal made through the service value of the
    /// host that opted in, a value bound to no caller that was given no
    /// commit origin, is made by another than its target: its record owes
    /// the first turn, and the host's question starts it at the creation's
    /// own revision. The same creation through the host that did not opt
    /// in states no maker: its record begins baselined, and the host that
    /// opted in, asked about it, starts nothing.
    #[tokio::test]
    async fn a_goal_a_host_makes_through_its_own_value_owes_the_first_turn_where_it_opted_in() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let witness = Arc::new(KeptWitness::default());
        let opted_out =
            Host::holding_the_witness(&dir, AttentionLedgerOptIn::OptedOut, &witness).with_ledger();
        let opted_in = Host::holding_the_witness(&dir, AttentionLedgerOptIn::OptedIn, &witness);
        let session_form =
            || json!({ "kind": "session", "session_id": meerkat_core::SessionId::new() });

        let (item, binding) = goal_onto(
            &opted_in.service,
            "made by the host that opted in",
            session_form(),
        )
        .await;
        assert_eq!(
            opted_in.row(&binding).await.map(|(record, _)| record),
            Some(AttentionWeighingRecord::NeverWeighed),
            "the host's own value on a host that opted in is another than the target"
        );
        let runner = Runner::default();
        let turn = handed_over(opted_in.ask(&binding, &runner).await);
        assert_eq!(turn.attempt().starts, 1);
        assert_eq!(turn.item_revision(), item.revision);
        assert_eq!(runner.seen(), vec![turn.clone()]);

        let (_, unstated) = goal_onto(
            &opted_out.service,
            "made by the host that did not opt in",
            session_form(),
        )
        .await;
        assert_eq!(
            opted_out.row(&unstated).await.map(|(record, _)| record),
            Some(AttentionWeighingRecord::Baselined),
            "the host's own value on a host that did not opt in states no maker"
        );
        match opted_in.ask(&unstated, &runner).await {
            Ok(AttentionTurnStart::NotStarted(AttentionTurnNotStarted::UpToDate)) => {}
            other => panic!("expected nothing owed for the baselined record, got {other:?}"),
        }
        assert_eq!(runner.seen(), vec![turn]);
    }

    /// A REPLACEMENT THROUGH THE HOST'S OWN VALUE STATES NO MAKER. On a host
    /// that opted in, a pursued goal made through the host's own value owes
    /// its target the first turn, and nobody starts it. A reassignment of
    /// that binding through the same value replaces a standing binding:
    /// nobody can authenticate who replaced it, so no maker is stated, the
    /// replacement over a binding that was owed a turn begins unresolved,
    /// and the owed work waits for a reconciliation: it is not dropped, and
    /// the new target is handed no turn. A binding made through the same
    /// value onto an item that exists replaces nothing: it is made by
    /// another than its target and owes the first turn.
    #[tokio::test]
    async fn a_replacement_through_a_hosts_own_value_states_no_maker() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let witness = Arc::new(KeptWitness::default());
        let host =
            Host::holding_the_witness(&dir, AttentionLedgerOptIn::OptedIn, &witness).with_ledger();
        let owner_form = |name: &str| {
            json!({
                "kind": "owner",
                "owner_key": crate::WorkOwnerKey::agent(name).expect("a target's key"),
            })
        };
        let runner = Runner::default();

        let (_, owed) = goal_onto(
            &host.service,
            "made by the host, to be reassigned",
            owner_form("first-target"),
        )
        .await;
        assert_eq!(
            host.row(&owed).await.map(|(record, _)| record),
            Some(AttentionWeighingRecord::NeverWeighed),
            "the host's goal owes its first turn, and nobody started it"
        );
        let request: crate::BreakGlassAttentionReassignRequest = serde_json::from_value(json!({
            "binding_id": owed.binding_id,
            "expected_revision": owed.machine_state.revision,
            "target": owner_form("second-target"),
            "principal": "a principal the request types",
            "reason": "a reassignment through the host's own value",
        }))
        .expect("a reassignment request");
        let replacement = host
            .service
            .break_glass_reassign_attention(request)
            .await
            .expect("the host's own value reassigns the binding")
            .attention;
        assert_eq!(
            host.row(&replacement).await.map(|(record, _)| record),
            Some(AttentionWeighingRecord::Unresolved),
            "a replacement nobody can authenticate, over a binding that was owed a turn, is \
             unresolved"
        );
        if let Ok(AttentionTurnStart::HandedOver(turn)) = host.ask(&replacement, &runner).await {
            panic!("the owed turn waits for a reconciliation, but a turn was started: {turn:?}");
        }
        assert_eq!(runner.seen(), Vec::new());

        let existing = host
            .service
            .create(crate::CreateWorkItemRequest {
                title: "an item that exists".to_string(),
                ..Default::default()
            })
            .await
            .expect("create the item");
        let bind: crate::GoalBindExistingRequest = serde_json::from_value(json!({
            "item_id": existing.id,
            "expected_item_revision": existing.revision,
            "target": owner_form("third-target"),
            "mode": "pursue",
        }))
        .expect("a bind request");
        let bound = host
            .service
            .bind_goal_attention(bind)
            .await
            .expect("bind the item")
            .attention;
        assert_eq!(
            host.row(&bound).await.map(|(record, _)| record),
            Some(AttentionWeighingRecord::NeverWeighed),
            "a first binding onto an item that exists replaces nothing and owes its first turn"
        );
        let turn = handed_over(host.ask(&bound, &runner).await);
        assert_eq!(turn.starts(), 1);
        assert_eq!(runner.seen(), vec![turn]);
    }

    /// THE SAME ATTEMPT AGAIN, AND THE SWITCH IS THE SERVICE'S. A start is
    /// outstanding and was handed over once. Asked to hand it over again,
    /// the host that opted in is answered by the machine: with nothing
    /// stated about the target, "do not resubmit"; to another target,
    /// "another target"; and nothing is handed over. With the same target
    /// and the de-duplication stated the hand-over is called once more,
    /// with the same attempt at the revision of its start, and the record's
    /// row is as it was: no start was recorded for it. The host that did
    /// not opt in asks the same last question and is answered "closed":
    /// the attempt is not known to be over, and nothing is handed over. A
    /// store with no ledger answers "no ledger".
    #[tokio::test]
    async fn the_same_attempt_is_handed_over_again_only_on_the_machines_word() {
        use AttentionTurnHandOverDeduplication::{DurableForTheTarget, NotStated};

        let dir = tempfile::tempdir().expect("temporary directory");
        let witness = Arc::new(KeptWitness::default());
        let opted_in =
            Host::holding_the_witness(&dir, AttentionLedgerOptIn::OptedIn, &witness).with_ledger();
        let opted_out = Host::holding_the_witness(&dir, AttentionLedgerOptIn::OptedOut, &witness);
        let (_, binding) = goal(&opted_in.service, "the same attempt again").await;
        let item = claim(&opted_in.service, &binding).await;
        let first = Runner::default();
        let turn = handed_over(opted_in.ask(&binding, &first).await);
        let started = opted_in.row(&binding).await;

        let again = Runner::default();
        let not_again = |asked| match asked {
            Ok(AttentionTurnHandOverAgain::NotHandedOver(answer)) => answer,
            other => panic!("expected no second hand-over, got {other:?}"),
        };
        assert_eq!(
            not_again(
                opted_in
                    .service
                    .hand_over_attention_turn_again(turn.attempt(), TARGET, NotStated, &again)
                    .await
            ),
            AttentionTurnNotHandedOverAgain::DoNotResubmit
        );
        assert_eq!(
            not_again(
                opted_in
                    .service
                    .hand_over_attention_turn_again(
                        turn.attempt(),
                        "another-session",
                        DurableForTheTarget,
                        &again,
                    )
                    .await
            ),
            AttentionTurnNotHandedOverAgain::AnotherTarget
        );
        assert_eq!(
            not_again(
                opted_out
                    .service
                    .hand_over_attention_turn_again(
                        turn.attempt(),
                        TARGET,
                        DurableForTheTarget,
                        &again,
                    )
                    .await
            ),
            AttentionTurnNotHandedOverAgain::Closed,
            "the host's switch is read from the service"
        );
        assert_eq!(again.seen(), Vec::new());
        assert_eq!(opted_in.row(&binding).await, started);

        match opted_in
            .service
            .hand_over_attention_turn_again(turn.attempt(), TARGET, DurableForTheTarget, &again)
            .await
        {
            Ok(AttentionTurnHandOverAgain::HandedOver(second)) => {
                assert_eq!(
                    second, turn,
                    "the same attempt at the revision of its start"
                );
                assert_eq!(second.item_revision(), item.revision);
            }
            other => panic!("expected the turn handed over again, got {other:?}"),
        }
        assert_eq!(again.seen(), vec![turn.clone()]);
        assert_eq!(
            opted_in.row(&binding).await,
            started,
            "no start was recorded for the second hand-over"
        );

        let bare_dir = tempfile::tempdir().expect("temporary directory");
        let bare = Host::over(&bare_dir, AttentionLedgerOptIn::OptedIn);
        assert!(matches!(
            bare.service
                .hand_over_attention_turn_again(turn.attempt(), TARGET, DurableForTheTarget, &again)
                .await,
            Err(AttentionTurnRefusal::NoLedger)
        ));
        assert_eq!(again.seen(), vec![turn]);
    }

    /// The resolver of a row: it says that the one session it was given is
    /// the member's whose key it holds, and knows no other session.
    struct OneMembersSession {
        session_id: meerkat_core::SessionId,
        member: crate::WorkOwnerKey,
    }

    #[async_trait]
    impl crate::AttentionTargetRealmResolver for OneMembersSession {
        async fn member_owner_key_for_session(
            &self,
            session_id: &meerkat_core::SessionId,
        ) -> Result<Option<crate::WorkOwnerKey>, crate::WorkGraphError> {
            Ok((session_id == &self.session_id).then(|| self.member.clone()))
        }
    }

    /// A pursued goal made through `service` and bound to `target`.
    async fn goal_onto(
        service: &WorkGraphService,
        title: &str,
        target: serde_json::Value,
    ) -> (WorkItem, WorkAttentionBinding) {
        let request: GoalCreateRequest = serde_json::from_value(json!({
            "title": title,
            "target": target,
            "mode": "pursue",
        }))
        .expect("a goal request");
        let goal = service.create_goal(request).await.expect("create goal");
        (goal.item, goal.attention)
    }

    /// WHO MAKES A BINDING. The service says who makes a new binding from
    /// its own commit origin and the binding's target, never from the
    /// request, and the ledger records the binding's first record by it.
    /// A goal a host operator makes (a service value that carries the
    /// operator's principal) owes its target the first turn: asked at the
    /// creation's own revision, with no
    /// second write, the entry starts it once. A goal a member makes for
    /// itself through its own tools (a service value that carries its key)
    /// owes nothing until the item is written, in the owner form and, where
    /// the host's resolver says the session is that member's, in the
    /// session form. A goal a member makes for somebody else owes that
    /// somebody the first turn, and so does a binding an operator makes
    /// onto an item that exists. Where the target cannot be told (a session
    /// the resolver does not know) nothing is stated and the binding is
    /// baselined: a target never owes itself a start for want of knowing.
    /// A reassignment by an operator follows the same rule beside what its
    /// predecessor left: owed over a baselined and over a never weighed
    /// predecessor, unresolved over one whose start is outstanding.
    #[tokio::test]
    async fn a_binding_owes_its_first_turn_unless_its_target_made_it() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let witness = Arc::new(KeptWitness::default());
        let host =
            Host::holding_the_witness(&dir, AttentionLedgerOptIn::OptedIn, &witness).with_ledger();
        let member = crate::WorkOwnerKey::agent("member").expect("the member's key");
        let somebody_else = crate::WorkOwnerKey::agent("somebody-else").expect("another key");
        // One active binding stands onto a target at a time: each case
        // binds onto a target of its own.
        let idle = crate::WorkOwnerKey::agent("idle-member").expect("an idle member's key");
        let a_third = crate::WorkOwnerKey::agent("a-third").expect("a third key");
        let members_own = host
            .service
            .clone()
            .with_commit_origin(crate::WorkGraphCommitOrigin::Member(member.clone()));
        let owner_form = |key: &crate::WorkOwnerKey| json!({ "kind": "owner", "owner_key": key });
        let operators = as_operator(&host.service);
        let runner = Runner::default();

        // An operator's creation: owed, and started once with no second
        // write.
        let (item, binding) =
            goal_onto(&operators, "made by a host operator", owner_form(&idle)).await;
        assert_eq!(
            host.row(&binding).await.map(|(record, _)| record),
            Some(AttentionWeighingRecord::NeverWeighed)
        );
        let turn = handed_over(host.ask(&binding, &runner).await);
        assert_eq!((turn.starts(), turn.item_revision()), (1, item.revision));
        match host.ask(&binding, &runner).await {
            Ok(AttentionTurnStart::NotStarted(AttentionTurnNotStarted::AlreadyStarted {
                ..
            })) => {}
            other => panic!("expected the one start outstanding, got {other:?}"),
        }
        assert_eq!(runner.seen(), vec![turn]);

        // A member's own creation, in the owner form: nothing is owed until
        // the item is written.
        let (_, own) = goal_onto(&members_own, "made by its target", owner_form(&member)).await;
        assert_eq!(
            host.row(&own).await.map(|(record, _)| record),
            Some(AttentionWeighingRecord::Baselined)
        );
        match host.ask(&own, &runner).await {
            Ok(AttentionTurnStart::NotStarted(AttentionTurnNotStarted::UpToDate)) => {}
            other => panic!("expected nothing owed for a member's own goal, got {other:?}"),
        }
        move_item(&operators, &own).await;
        let after_a_write = handed_over(host.ask(&own, &runner).await);
        assert_eq!(after_a_write.starts(), 1);

        // A member's own creation, in the session form: the host's resolver
        // says whose session it is.
        let session_id = meerkat_core::SessionId::new();
        let resolving =
            members_own
                .clone()
                .with_attention_realm_resolver(Arc::new(OneMembersSession {
                    session_id: session_id.clone(),
                    member: member.clone(),
                }));
        let (_, own_session) = goal_onto(
            &resolving,
            "made by its target, onto its session",
            json!({ "kind": "session", "session_id": session_id }),
        )
        .await;
        assert_eq!(
            host.row(&own_session).await.map(|(record, _)| record),
            Some(AttentionWeighingRecord::Baselined),
            "a session the resolver says is the member's is the member's own target"
        );

        // A member's creation for somebody else: the first turn is owed. For
        // a session nobody here can place: nothing is stated, baselined.
        let (_, for_another) = goal_onto(
            &members_own,
            "made for somebody else",
            owner_form(&somebody_else),
        )
        .await;
        assert_eq!(
            host.row(&for_another).await.map(|(record, _)| record),
            Some(AttentionWeighingRecord::NeverWeighed)
        );
        let (_, unplaced) = goal_onto(
            &resolving,
            "made onto a session the resolver does not know",
            json!({ "kind": "session", "session_id": meerkat_core::SessionId::new() }),
        )
        .await;
        assert_eq!(
            host.row(&unplaced).await.map(|(record, _)| record),
            Some(AttentionWeighingRecord::Baselined)
        );

        // A binding an operator makes onto an item that exists.
        let existing = host
            .service
            .create(crate::CreateWorkItemRequest {
                title: "an item that exists".to_string(),
                ..Default::default()
            })
            .await
            .expect("create the item");
        let bind: crate::GoalBindExistingRequest = serde_json::from_value(json!({
            "item_id": existing.id,
            "expected_item_revision": existing.revision,
            "target": owner_form(&a_third),
            "mode": "pursue",
        }))
        .expect("a bind request");
        let bound = operators
            .bind_goal_attention(bind)
            .await
            .expect("bind the item")
            .attention;
        assert_eq!(
            host.row(&bound).await.map(|(record, _)| record),
            Some(AttentionWeighingRecord::NeverWeighed)
        );

        // An operator reassigns three bindings: one baselined (a member's
        // own goal nobody wrote), one whose start is outstanding (the
        // operator's first goal, handed over above), one never weighed.
        let member_two = crate::WorkOwnerKey::agent("member-two").expect("a key");
        let (_, baselined) = goal_onto(
            &host
                .service
                .clone()
                .with_commit_origin(crate::WorkGraphCommitOrigin::Member(member_two.clone())),
            "a member's own goal, to be reassigned",
            owner_form(&member_two),
        )
        .await;
        assert_eq!(
            host.row(&baselined).await.map(|(record, _)| record),
            Some(AttentionWeighingRecord::Baselined)
        );
        for (previous, onto, expected) in [
            (
                &baselined,
                "onto-one",
                AttentionWeighingRecord::NeverWeighed,
            ),
            (&binding, "onto-two", AttentionWeighingRecord::Unresolved),
            (
                &for_another,
                "onto-three",
                AttentionWeighingRecord::NeverWeighed,
            ),
        ] {
            let onto = crate::WorkOwnerKey::agent(onto).expect("a key");
            let request: crate::BreakGlassAttentionReassignRequest =
                serde_json::from_value(json!({
                    "binding_id": previous.binding_id,
                    "expected_revision": previous.machine_state.revision,
                    "target": owner_form(&onto),
                    "principal": OPERATOR,
                    "reason": "a reassignment by a host operator",
                }))
                .expect("a reassignment request");
            let replacement = operators
                .break_glass_reassign_attention(request)
                .await
                .expect("the operator reassigns the binding")
                .attention;
            assert_eq!(
                host.row(&replacement).await.map(|(record, _)| record),
                Some(expected),
                "the replacement onto {}",
                onto.id
            );
        }
    }

    /// Keeps every resolved start it is told.
    #[derive(Default)]
    struct ToldOfResolvedStarts {
        told: Mutex<Vec<crate::AttentionTurnResolvedNotice>>,
    }

    impl crate::WorkGraphCommitObserver for ToldOfResolvedStarts {
        fn committed(&self, _notice: crate::WorkGraphCommitNotice) {}

        fn attention_turn_resolved(&self, notice: crate::AttentionTurnResolvedNotice) {
            self.told.lock().expect("told").push(notice);
        }
    }

    /// A RESOLVED START IS TOLD. The service tells its commit observer when
    /// a started turn is resolved through it: once for the completion the
    /// ledger recorded, once for a withdrawal it recorded, each naming the
    /// binding. A resolution the ledger refuses (the same completion a
    /// second time) is told to nobody, and neither is the start itself.
    #[tokio::test]
    async fn a_start_resolved_through_the_service_is_told_to_its_observer() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let witness = Arc::new(KeptWitness::default());
        let host =
            Host::holding_the_witness(&dir, AttentionLedgerOptIn::OptedIn, &witness).with_ledger();
        let observer = Arc::new(ToldOfResolvedStarts::default());
        let observed = host.service.clone().with_commit_observer(observer.clone());
        let told = || observer.told.lock().expect("told").clone();
        let of = |binding: &WorkAttentionBinding| crate::AttentionTurnResolvedNotice {
            realm_id: binding.work_ref.realm_id.clone(),
            namespace: binding.work_ref.namespace.clone(),
            binding_id: binding.binding_id.clone(),
        };
        let runner = Runner::default();

        let (_, completed) = goal(&observed, "a turn that completes").await;
        let turn = handed_over(
            observed
                .offer_owed_attention_turn(
                    &item_of(&observed, &completed).await,
                    &completed,
                    TARGET,
                    &runner,
                )
                .await,
        );
        assert_eq!(told(), Vec::new(), "a start is not a resolution");
        observed
            .complete_attention_turn(&turn)
            .await
            .expect("the turn's completion");
        assert_eq!(told(), vec![of(&completed)]);
        assert!(
            observed.complete_attention_turn(&turn).await.is_err(),
            "the same completion a second time is refused"
        );
        assert_eq!(
            told(),
            vec![of(&completed)],
            "a refused resolution is told to nobody"
        );

        let (_, withdrawn) = goal(&observed, "a start that is taken back").await;
        let turn = handed_over(
            observed
                .offer_owed_attention_turn(
                    &item_of(&observed, &withdrawn).await,
                    &withdrawn,
                    TARGET,
                    &runner,
                )
                .await,
        );
        observed
            .withdraw_attention_turn_start(&turn)
            .await
            .expect("the start's withdrawal");
        assert_eq!(told(), vec![of(&completed), of(&withdrawn)]);
    }

    /// Whether the store's file has a weighing ledger: its ledger's read
    /// answers a row or none where there is one, and "no ledger" where
    /// there is none.
    async fn has_ledger(host: &Host, binding: &WorkAttentionBinding) -> bool {
        !matches!(
            host.store
                .ledger_row(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                )
                .await,
            Err(AttentionLedgerError::NoLedger)
        )
    }

    /// A STORE WITH NO LEDGER, THE SWITCH OFF. A host that did not opt in
    /// stands over a store that was never given a ledger, and a turn would
    /// be owed. The machine is asked with the switch as it is and answers
    /// "opted out": nothing is handed over, and the store has no ledger
    /// before the question and none after it.
    #[tokio::test]
    async fn a_host_that_did_not_opt_in_is_answered_opted_out_on_a_store_with_no_ledger() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let host = Host::over(&dir, AttentionLedgerOptIn::OptedOut);
        let (_, binding) = goal(&host.service, "no ledger, the switch off").await;
        claim(&host.service, &binding).await;
        assert!(!has_ledger(&host, &binding).await);

        let runner = Runner::default();
        match host.ask(&binding, &runner).await {
            Ok(AttentionTurnStart::NotStarted(AttentionTurnNotStarted::OptedOut)) => {}
            other => panic!("expected the machine's opted out, got {other:?}"),
        }
        assert_eq!(runner.seen(), Vec::new());
        assert!(
            !has_ledger(&host, &binding).await,
            "the question made no ledger"
        );
    }

    /// A STORE WITH NO LEDGER, THE SWITCH ON. A host that opted in stands
    /// over a store that was never given a ledger: the answer is the
    /// store's "no ledger", nothing is handed over, and no ledger comes
    /// into being by the question.
    #[tokio::test]
    async fn a_host_that_opted_in_is_answered_no_ledger_on_a_store_with_no_ledger() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let host = Host::over(&dir, AttentionLedgerOptIn::OptedIn);
        let (_, binding) = goal(&host.service, "no ledger, the switch on").await;
        claim(&host.service, &binding).await;

        let runner = Runner::default();
        assert!(matches!(
            host.ask(&binding, &runner).await,
            Err(AttentionTurnRefusal::NoLedger)
        ));
        assert_eq!(runner.seen(), Vec::new());
        assert!(!has_ledger(&host, &binding).await);
    }

    /// TWO HOSTS ON ONE STORE. Two opted-in hosts over the same file ask
    /// about the same binding at once, round after round. The store's
    /// decision is one transaction, so in every round exactly one of them
    /// is handed the turn; the other is told that a start is outstanding,
    /// or that its offer was made under a count the record has passed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_hosts_asking_at_once_start_one_turn_between_them() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let witness = Arc::new(KeptWitness::default());
        let one = Arc::new(
            Host::holding_the_witness(&dir, AttentionLedgerOptIn::OptedIn, &witness).with_ledger(),
        );
        let two = Arc::new(Host::holding_the_witness(
            &dir,
            AttentionLedgerOptIn::OptedIn,
            &witness,
        ));
        let (_, binding) = goal(&one.service, "two hosts").await;
        claim(&one.service, &binding).await;

        for round in 1..=12_u64 {
            let ask = |host: &Arc<Host>| {
                let host = Arc::clone(host);
                let binding = binding.clone();
                tokio::spawn(async move {
                    let runner = Runner::default();
                    let asked = host.ask(&binding, &runner).await;
                    (asked, runner.seen())
                })
            };
            let (first, second) = (ask(&one), ask(&two));
            let answers = [
                first.await.expect("the first host's question"),
                second.await.expect("the second host's question"),
            ];

            let mut started = Vec::new();
            for (asked, seen) in answers {
                match asked {
                    Ok(AttentionTurnStart::HandedOver(turn)) => {
                        assert_eq!(seen, vec![turn.clone()]);
                        started.push(turn);
                    }
                    Ok(AttentionTurnStart::NotStarted(
                        AttentionTurnNotStarted::AlreadyStarted { .. }
                        | AttentionTurnNotStarted::OfferRefused,
                    )) => assert_eq!(seen, Vec::new()),
                    other => panic!("round {round}: unexpected answer {other:?}"),
                }
            }
            assert_eq!(
                started.len(),
                1,
                "round {round}: exactly one host is handed the turn"
            );
            assert_eq!(started[0].attempt().starts, round);

            one.service
                .complete_attention_turn(&started[0])
                .await
                .expect("the turn's own completion");
            move_item(&one.service, &binding).await;
        }
    }
}
