//! Real order stores. The host stands in for a file owner whose registration
//! and return decision can change between requests.
use super::*;
use crate::{
    WorkOrderCloseOutcome, WorkOrderEvidenceRef, WorkOrderFileAuthority, WorkOrderFileResult,
    WorkOrderFiles, WorkOrderHoldAnswer,
};
use meerkat_core::{
    artifact::{ArtifactId, FileRevision, FileRight},
    auth::{PrincipalKind, PrincipalRef, TrustDomainId},
    connection::RealmId,
};
use std::sync::atomic::{AtomicBool, Ordering};
use uuid::Uuid;

fn file(id: &str, revision: u64) -> FileRevision {
    FileRevision {
        realm: RealmId::parse("files").unwrap(),
        artifact_id: ArtifactId::new(id).unwrap(),
        revision: revision.try_into().unwrap(),
    }
}

fn requester() -> PrincipalRef {
    PrincipalRef::in_domain(
        PrincipalKind::PersonalAgent,
        "agent",
        TrustDomainId::new("test").unwrap(),
    )
    .unwrap()
}

fn offer(acceptor: WorkOwnerKey, need_report: bool) -> OfferWorkOrderRequest {
    let terms = WorkOrderFiles::new(
        vec![file("statement", 1), file("second", 3)],
        4_102_444_800_000,
        requester(),
        "summarize",
        need_report,
    )
    .unwrap();
    OfferWorkOrderRequest::assign(
        WorkOrderDesignation::local(acceptor),
        ProposedWorkItem::new("Assess the request"),
    )
    .with_terms(WorkOrderTerms::default().with_files(terms))
}

#[derive(Default)]
struct Host {
    revoked: AtomicBool,
    registered: Mutex<Option<(WorkOrderId, WorkOrderFileResult)>>,
}

impl WorkOrderFileAuthority for Host {
    fn commit_while_authorized(
        &self,
        order: &WorkOrder,
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        if self.revoked.load(Ordering::SeqCst) {
            return WorkOrderHoldAnswer::NotCurrent;
        }
        if let Some(result) = order
            .closure
            .as_ref()
            .and_then(|c| c.file_result.as_deref())
            && self.registered.lock().unwrap().as_ref() != Some(&(order.id.clone(), result.clone()))
        {
            return WorkOrderHoldAnswer::NotCurrent;
        }
        commit();
        WorkOrderHoldAnswer::Held
    }
    fn may_disclose(&self, _: &WorkActor, _: &WorkOrder, file: &FileRevision) -> bool {
        !(self.revoked.load(Ordering::SeqCst) && file.artifact_id.as_str() != "statement")
    }
}

fn bind(service: &WorkGraphService, host: &Arc<Host>) {
    assert!(service.install_order_file_authority(host.clone()).is_ok());
}

#[tokio::test]
async fn pinned_files_are_keyed_and_registration_is_required_for_completion() {
    for graph in SeverGraph::both(RowFacts::default) {
        let requester = graph.as_principal("agent");
        let holder = graph
            .as_principal("finance")
            .with_operational_policy_of(&requester);
        let host = Arc::new(Host::default());
        let request = offer(principal("finance"), true);
        let send = |req| requester.offer_order(req, key("file-offer"));
        assert_eq!(
            refusal(send(request.clone()).await),
            WorkOrderRefusal::AuthorityNotInstalled
        );
        bind(&requester, &host);
        assert!(holder.install_order_file_authority(host.clone()).is_err());
        host.revoked.store(true, Ordering::SeqCst);
        assert_eq!(
            refusal(send(request.clone()).await),
            WorkOrderRefusal::AuthorityNotLive
        );
        assert!(graph.ledger().await.is_empty());
        host.revoked.store(false, Ordering::SeqCst);
        let id = committed(send(request.clone()).await.unwrap()).order_id;
        assert!(matches!(
            send(request.clone()).await.unwrap(),
            WorkOrderOutcome::Replayed { .. }
        ));
        for change in 0..6 {
            let mut changed = request.clone();
            let terms = changed.terms.files.as_mut().unwrap();
            match change {
                0 => terms.inputs[0] = file("statement", 2),
                1 => terms.purpose.push('!'),
                2 => terms.expires_at_ms -= 1,
                3 => {
                    terms.result_required = false;
                    terms.rights.pop();
                }
                4 => terms.return_to.kind = PrincipalKind::Human,
                _ => terms.grant_temporary = true,
            }
            assert!(matches!(
                send(changed).await.unwrap(),
                WorkOrderOutcome::Conflict { .. }
            ));
        }
        let offered = read(&holder, &id).await;
        assert!(offered.files_unavailable && offered.terms.files.is_none());
        assert!(holder.current_file_order(&id).await.is_err());
        let accept = acceptance_of(&offered);
        host.revoked.store(true, Ordering::SeqCst);
        assert_eq!(
            refusal(holder.order_input(accept.clone(), key("accept")).await),
            WorkOrderRefusal::AuthorityNotLive
        );
        host.revoked.store(false, Ordering::SeqCst);
        committed(
            holder
                .order_input(accept.clone(), key("accept"))
                .await
                .unwrap(),
        );
        let held = read(&holder, &id).await;
        assert_eq!(held.terms.files, request.terms.files);
        assert_eq!(
            holder
                .with_current_file_order(&id, |o| o.terms.files.clone())
                .await
                .unwrap(),
            request.terms.files
        );
        assert!(requester.current_file_order(&id).await.is_err());
        record_evidence(&graph, &holder, &held).await;
        let refs = || vec![WorkOrderEvidenceRef::item("ev-1")];
        let close = |input| {
            holder.order_input(
                WorkOrderInputRequest::new(id.clone(), held.version, input),
                key("complete"),
            )
        };
        let plain = WorkOrderInput::close(WorkOrderCloseOutcome::Completed, refs());
        assert_eq!(
            refusal(close(plain).await),
            WorkOrderRefusal::EvidenceRequired
        );
        let report = WorkOrderFileResult::new(file("report", 1), "ev-1", Uuid::new_v4());
        let complete = |output| WorkOrderInput::complete_with_file(refs(), None, output);
        assert_eq!(
            refusal(close(complete(report.clone())).await),
            WorkOrderRefusal::AuthorityNotLive
        );
        *host.registered.lock().unwrap() = Some((id.clone(), report.clone()));
        host.revoked.store(true, Ordering::SeqCst);
        assert_eq!(
            refusal(close(complete(report.clone())).await),
            WorkOrderRefusal::AuthorityNotLive
        );
        // One unavailable member withholds the exact set.
        assert!(read(&holder, &id).await.terms.files.is_none());
        host.revoked.store(false, Ordering::SeqCst);
        let completed = committed(close(complete(report.clone())).await.unwrap());
        assert!(holder.current_file_order(&id).await.is_err());
        assert_eq!(
            read(&requester, &id).await.closure.unwrap().file_result,
            Some(Box::new(report.clone()))
        );
        assert!(
            read(&holder, &id)
                .await
                .closure
                .unwrap()
                .file_result
                .is_none()
        );
        host.revoked.store(true, Ordering::SeqCst);
        let hidden = read(&requester, &id).await;
        assert!(
            hidden.files_unavailable
                && hidden.terms.files.is_none()
                && hidden.closure.unwrap().file_result.is_none()
        );
        assert_eq!(
            close(complete(report.clone())).await.unwrap().receipt(),
            Some(&completed)
        );
        let mut changed = report.clone();
        changed.operation_id = Uuid::new_v4().to_string();
        assert!(matches!(
            close(complete(changed)).await.unwrap(),
            WorkOrderOutcome::Conflict { .. }
        ));
        assert!(matches!(
            holder.order_input(accept, key("accept")).await.unwrap(),
            WorkOrderOutcome::Replayed { .. }
        ));
        assert!(holder.current_file_order(&id).await.is_err());
        assert_eq!(graph.ledger().await.len(), 3);
    }
}

#[tokio::test]
async fn an_unobserved_lease_expiry_or_recreated_seat_ends_file_access() {
    let owner = member("finance");
    let rig = Rig::new(
        RowFacts::default()
            .with_member(&owner, Some(seat(1)))
            .with_apply(&owner, WorkOfferApplyFact::AppliedInThisLoad(seat(1))),
    );
    let requester = rig.as_principal("agent");
    let holder = rig
        .bound(WorkActor::mob_member(owner.clone(), seat(1)).unwrap())
        .with_operational_policy_of(&requester);
    let host = Arc::new(Host::default());
    bind(&requester, &host);
    let mut request = offer(owner.clone(), false);
    request.terms.holder_lease_seconds = Some(60);
    let id = committed(requester.offer_order(request, key("offer")).await.unwrap()).order_id;
    let accept = acceptance_of(&read(&holder, &id).await);
    committed(holder.order_input(accept, key("accept")).await.unwrap());
    let accepted_at = holder.current_file_order(&id).await.unwrap().updated_at;
    assert_eq!(
        holder
            .with_current_file_order_lease(&id, |_, lease| lease)
            .await
            .unwrap(),
        Some(crate::order_lifecycle::whole_ms(accepted_at) + 60_000)
    );
    let facts = Arc::clone(&rig.facts);
    let replaced = owner.clone();
    rig.facts.after_answer(
        "seat",
        Box::pin(async move {
            facts.seat(&replaced, Some(seat(2)));
        }),
    );
    assert!(
        holder
            .with_current_file_order(&id, |_| panic!("stale seat ran"))
            .await
            .is_err()
    );
    assert!(holder.current_file_order(&id).await.is_err());
    assert!(read(&holder, &id).await.terms.files.is_none());
    rig.facts.seat(&owner, Some(seat(1)));
    rig.store.advance_time(chrono::Duration::seconds(61));
    assert!(
        holder
            .with_current_file_order(&id, |_| panic!("expired holder ran"))
            .await
            .is_err()
    );
    let lapsed = read(&holder, &id).await;
    assert_eq!(lapsed.standing, WorkOrderStanding::HolderLapsedUnobserved);
    assert!(lapsed.terms.files.is_none());
}

#[test]
fn assignment_shape_never_expands_the_requested_access() {
    let request = offer(principal("finance"), true);
    for change in 0..7 {
        let mut invalid = request.clone();
        let files = invalid.terms.files.as_mut().unwrap();
        match change {
            0 => files.rights.push(FileRight::Deliver),
            1 => files.rights.push(FileRight::Reshare),
            2 => files.rights = vec![FileRight::Read],
            3 => files.inputs[1] = files.inputs[0].clone(),
            4 => files.inputs[1].realm = RealmId::parse("different").unwrap(),
            5 => files.return_to = PrincipalRef::new(PrincipalKind::Human, "agent").unwrap(),
            _ => files.inputs.clear(),
        }
        assert!(invalid.validate().is_err());
    }
}

#[tokio::test]
async fn reopened_order_requires_live_authority_and_remains_cancellable_after_revocation() {
    let host = Arc::new(Host::default());
    let mut graph = SeverGraph::sqlite(RowFacts::default());
    let request = offer(principal("finance"), false);
    let (id, accept) = {
        let requester = graph.as_principal("agent");
        bind(&requester, &host);
        let holder = requester.clone().bound_to(principal_actor("finance"));
        let id = committed(
            requester
                .offer_order(request.clone(), key("send"))
                .await
                .unwrap(),
        )
        .order_id;
        let accept = acceptance_of(&read(&holder, &id).await);
        committed(
            holder
                .order_input(accept.clone(), key("take"))
                .await
                .unwrap(),
        );
        (id, accept)
    };
    let dir = graph._dir.take().unwrap();
    drop(graph);
    let store =
        Arc::new(crate::SqliteWorkGraphStore::open(dir.path().join("work.sqlite")).unwrap());
    let holder = WorkGraphService::with_scope(store.clone(), REALM, WorkNamespace::default())
        .bound_to(principal_actor("finance"));
    assert!(read(&holder, &id).await.terms.files.is_none());
    assert!(holder.current_file_order(&id).await.is_err());
    bind(&holder, &host);
    let accepted = read(&holder, &id).await;
    assert_eq!(accepted.terms.files, request.terms.files);
    assert!(matches!(
        holder.order_input(accept, key("take")).await.unwrap(),
        WorkOrderOutcome::Replayed { .. }
    ));
    host.revoked.store(true, Ordering::SeqCst);
    assert!(read(&holder, &id).await.files_unavailable);
    let close = WorkOrderInputRequest::new(
        id.clone(),
        accepted.version,
        WorkOrderInput::close(WorkOrderCloseOutcome::Failed, vec![]),
    );
    committed(holder.order_input(close, key("stop")).await.unwrap());
    assert!(holder.current_file_order(&id).await.is_err());
    assert_eq!(
        store
            .list_order_events(WorkOrderEventQuery::new(REALM, WorkNamespace::default()))
            .await
            .unwrap()
            .len(),
        3
    );
}

async fn record_evidence(graph: &SeverGraph, holder: &WorkGraphService, held: &WorkOrderRead) {
    let item = graph
        .store
        .get_item(
            REALM,
            &WorkNamespace::default(),
            held.subject.item_id().unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    let evidence = crate::AddEvidenceRequest {
        id: item.id,
        realm_id: None,
        namespace: None,
        expected_revision: item.revision,
        evidence: crate::WorkEvidenceRef::new("report", "ev-1"),
    };
    holder
        .add_evidence_idempotent(evidence.clone())
        .await
        .unwrap();
    holder.add_evidence_idempotent(evidence).await.unwrap();
}

#[tokio::test]
async fn binary_handoff_can_report_unavailable_processing_without_deriving_a_file() {
    for graph in SeverGraph::both(RowFacts::default) {
        let requester = graph.as_principal("agent");
        bind(&requester, &Arc::new(Host::default()));
        let holder = requester.clone().bound_to(principal_actor("finance"));
        let mut request = offer(principal("finance"), false);
        let files = request.terms.files.as_mut().unwrap();
        files.inputs = vec![file("model", 2)];
        files.purpose = "inspect processing options".into();
        let id = committed(requester.offer_order(request, key("send")).await.unwrap()).order_id;
        let accept = acceptance_of(&read(&holder, &id).await);
        committed(holder.order_input(accept, key("take")).await.unwrap());
        let accepted = read(&holder, &id).await;
        record_evidence(&graph, &holder, &accepted).await;
        let evidence = vec![WorkOrderEvidenceRef::item("ev-1")];
        let close = |input| {
            holder.order_input(
                WorkOrderInputRequest::new(id.clone(), accepted.version, input),
                key("done"),
            )
        };
        let extra = WorkOrderFileResult::new(file("preview", 1), "ev-1", Uuid::new_v4());
        assert!(
            close(WorkOrderInput::complete_with_file(
                evidence.clone(),
                None,
                extra
            ))
            .await
            .is_err()
        );
        let input = WorkOrderInput::close_with(
            WorkOrderCloseOutcome::Completed,
            evidence,
            None,
            Some("No renderer available".into()),
        );
        committed(close(input).await.unwrap());
        let closure = read(&requester, &id).await.closure.unwrap();
        assert_eq!(closure.result.as_deref(), Some("No renderer available"));
        assert!(closure.file_result.is_none());
        assert!(holder.current_file_order(&id).await.is_err());
    }
}

#[test]
fn existing_positional_terms_keep_their_original_fields() {
    let terms: WorkOrderTerms =
        serde_json::from_value(serde_json::json!([null, 60, "legacy"])).unwrap();
    assert!(terms.files.is_none());
    assert_eq!(terms.holder_lease_seconds, Some(60));
    assert_eq!(terms.note.as_deref(), Some("legacy"));
    assert_eq!(
        serde_json::to_value(&terms).unwrap(),
        serde_json::json!({"holder_lease_seconds":60, "note":"legacy"})
    );
}
