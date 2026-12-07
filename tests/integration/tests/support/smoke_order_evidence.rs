//! A local tool journey: one principal requests a file checksum and another
//! accepts the work. Both use the agent dispatcher; neither a provider nor an
//! RPC server supplies their identity. The fixture owns the file and database.

use std::sync::Arc;

use meerkat::{
    SqliteWorkGraphStore, WorkActor, WorkGraphService, WorkGraphToolSurface, WorkItem, WorkItemId,
    WorkNamespace, WorkOrderCloseOutcome, WorkOrderEvidenceRef, WorkOrderOutcome,
    WorkOrderReadResult, WorkOrderReceipt, WorkOrderRefusal, WorkOrderState, WorkOwnerKey,
    WorkParticipantRole, WorkRegisterOutcome, WorkRegisterReadback, WorkRegisterReceipt,
    WorkRegisterRole, WorkRegisterService, WorkRegisterStep, WorkStatus,
};
use meerkat_core::{AgentToolDispatcher, error::ToolError, types::ToolCallView};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json, value::to_raw_value};
use sha2::{Digest, Sha256};

type BoxError = Box<dyn std::error::Error>;

async fn tools_for(
    store: &Arc<SqliteWorkGraphStore>,
    key: &WorkOwnerKey,
) -> Result<WorkGraphToolSurface, BoxError> {
    // The host binds the ordinary item writer, the order actor and the
    // register actor to the same principal. Local principals need no mob seat.
    let actor = WorkActor::host_principal(key.clone())?;
    let graph =
        WorkGraphService::with_scope(store.clone(), "order-evidence", WorkNamespace::default())
            .for_caller(key.clone())
            .await?
            .bound_to(actor.clone());
    let register = WorkRegisterService::new(graph.clone(), store.clone()).bound_to(actor);
    Ok(WorkGraphToolSurface::new(graph)
        .with_order_tools()
        .with_register_tools(register))
}

async fn dispatch(
    surface: &WorkGraphToolSurface,
    name: &str,
    args: &Value,
) -> Result<String, ToolError> {
    let raw = to_raw_value(args).map_err(|e| ToolError::invalid_arguments(name, e.to_string()))?;
    let result = surface
        .dispatch(ToolCallView {
            id: name,
            name,
            args: &raw,
        })
        .await?
        .result;
    assert!(!result.is_error, "{name}: {}", result.text_content());
    Ok(result.text_content())
}

async fn call<T: DeserializeOwned>(
    surface: &WorkGraphToolSurface,
    name: &str,
    args: &Value,
) -> Result<T, BoxError> {
    let text = dispatch(surface, name, args)
        .await
        .map_err(|e| format!("{name}: {e}"))?;
    serde_json::from_str(&text)
        .map_err(|e| format!("{name} returned an invalid answer: {e}").into())
}

async fn order_step(
    surface: &WorkGraphToolSurface,
    name: &str,
    args: &Value,
) -> Result<WorkOrderReceipt, BoxError> {
    match call(surface, name, args).await? {
        WorkOrderOutcome::Committed { receipt, .. } => Ok(receipt),
        other => Err(format!("{name}: expected a new order step, got {other:?}").into()),
    }
}

async fn refused_close(
    surface: &WorkGraphToolSurface,
    args: &Value,
) -> Result<WorkOrderRefusal, BoxError> {
    #[derive(Deserialize)]
    struct Refused {
        refusal: WorkOrderRefusal,
    }
    let error = dispatch(surface, "workgraph_order_close", args)
        .await
        .expect_err("completion must be refused before the evidence is on the item");
    let data = error
        .structured_data()
        .ok_or_else(|| format!("close returned no typed refusal: {error}"))?;
    Ok(serde_json::from_value::<Refused>(data)?.refusal)
}

#[derive(Deserialize)]
struct ItemAnswer {
    item: WorkItem,
}

async fn read_item(surface: &WorkGraphToolSurface, id: &WorkItemId) -> Result<WorkItem, BoxError> {
    Ok(
        call::<ItemAnswer>(surface, "workgraph_get", &json!({ "id": id }))
            .await?
            .item,
    )
}

// The order acceptance gives the holder an item claim. Opening its
// responsibility and naming an informed party are separate register inputs.
async fn record_responsibility(
    holder: &WorkGraphToolSurface,
    item: &WorkItemId,
    inform: &WorkOwnerKey,
) -> Result<WorkRegisterReceipt, BoxError> {
    #[derive(Deserialize)]
    struct FullAnswer {
        #[serde(flatten)]
        outcome: WorkRegisterOutcome,
        readback: WorkRegisterReadback,
    }
    let open = json!({ "work_id": item, "input_key": "open-checksum", "answer": "full" });
    let fresh: FullAnswer = call(holder, "workgraph_register_open", &open).await?;
    let WorkRegisterOutcome::Committed {
        receipt: opened, ..
    } = fresh.outcome
    else {
        return Err("the holder did not open a new responsibility".into());
    };
    assert_eq!(opened.step, WorkRegisterStep::Open);
    assert_eq!(fresh.readback.responsibility.id, opened.responsibility_id);
    assert_eq!(
        fresh.readback.responsibility.version,
        opened.responsibility_version
    );
    assert_eq!(&fresh.readback.responsibility.work, item);
    assert_eq!(fresh.readback.reader_role, WorkRegisterRole::Responsible);

    let name = json!({
        "responsibility_id": opened.responsibility_id, "expected_version": opened.responsibility_version,
        "participant": { "kind": "local", "key": inform }, "role": "informed", "input_key": "inform-requester"
    });
    let named: WorkRegisterOutcome = call(holder, "workgraph_register_name", &name).await?;
    let WorkRegisterOutcome::Committed { receipt: named, .. } = named else {
        return Err("naming the requester did not commit".into());
    };
    assert_eq!(named.step, WorkRegisterStep::Name);
    assert_eq!(named.responsibility_id, opened.responsibility_id);
    assert!(named.responsibility_version > opened.responsibility_version);

    // Same input: the original receipt, but the full read is current.
    let again: FullAnswer = call(holder, "workgraph_register_open", &open).await?;
    let WorkRegisterOutcome::Replayed { receipt, .. } = again.outcome else {
        return Err("repeating the open did not replay its receipt".into());
    };
    assert_eq!(receipt, opened);
    assert_eq!(
        again.readback.responsibility.version,
        named.responsibility_version
    );
    let current: WorkRegisterReadback = call(
        holder,
        "workgraph_register_read",
        &json!({ "work_id": item }),
    )
    .await?;
    assert_eq!(again.readback, current);
    Ok(named)
}

pub(super) async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("workgraph.sqlite3");
    let sample = dir.path().join("sample.txt");
    std::fs::write(&sample, b"abc")?;
    let store = Arc::new(SqliteWorkGraphStore::open(&db)?);
    let requester = WorkOwnerKey::principal("checksum-requester")?;
    let verifier = WorkOwnerKey::principal("checksum-verifier")?;
    let offerer = tools_for(&store, &requester).await?;
    let holder = tools_for(&store, &verifier).await?;

    let title = "Verify the SHA-256 of sample.txt";
    let offer = order_step(&offerer, "workgraph_order_offer", &json!({
        "kind": "assign", "acceptor": { "kind": "local", "key": verifier },
        "subject": { "proposed": { "title": title, "description": "Record the file's checksum as item evidence." } },
        "input_key": "offer-checksum"
    })).await?;
    assert_eq!(offer.state, WorkOrderState::Offered);
    assert!(
        offer.item.is_none(),
        "an assign creates the item on acceptance"
    );
    let accepted = order_step(&holder, "workgraph_order_accept", &json!({
        "order_id": offer.order_id, "expected_version": offer.order_version, "input_key": "accept-checksum"
    })).await?;
    assert_eq!(accepted.order_id, offer.order_id);
    assert_eq!(accepted.state, WorkOrderState::Accepted);
    let created = accepted
        .item
        .as_ref()
        .ok_or("acceptance did not create the subject item")?;
    assert!(created.revision_before.is_none());
    let id = &created.item_id;
    let initial = read_item(&holder, id).await?;
    assert_eq!(&initial.id, id);
    assert_eq!(initial.revision, created.revision_after);
    assert_eq!(initial.title, title);
    assert_eq!(initial.status, WorkStatus::InProgress);
    assert_eq!(
        initial.claim.as_ref().map(|claim| &claim.owner.key),
        Some(&verifier)
    );
    assert!(initial.evidence_refs.is_empty());

    let digest = format!("{:x}", Sha256::digest(std::fs::read(&sample)?));
    assert_eq!(
        digest,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let evidence_id = format!("sha256:{digest}");
    let close = |ids: &[&str]| {
        json!({
            "order_id": offer.order_id, "expected_version": accepted.order_version,
            "outcome": "completed", "evidence_ids": ids, "input_key": "close-checksum"
        })
    };
    assert_eq!(
        refused_close(&holder, &close(&[])).await?,
        WorkOrderRefusal::EvidenceRequired
    );
    let close_with_checksum = close(&[&evidence_id]);
    let missing = refused_close(&holder, &close_with_checksum).await?;
    assert!(
        matches!(missing, WorkOrderRefusal::EvidenceUnknown { evidence_id: ref absent, .. } if absent == &evidence_id),
        "{missing:?}"
    );
    let lookup = json!({ "order_id": offer.order_id });
    let unchanged = call::<WorkOrderReadResult>(&offerer, "workgraph_order_get", &lookup)
        .await?
        .order;
    assert_eq!(unchanged.state, WorkOrderState::Accepted);
    assert_eq!(unchanged.version, accepted.order_version);
    assert!(unchanged.closure.is_none());
    assert_eq!(read_item(&holder, id).await?, initial);

    let named = record_responsibility(&holder, id, &requester).await?;
    let attach = |item: &WorkItem| {
        json!({
            "id": item.id, "expected_revision": item.revision, "answer": "full",
            "evidence": { "kind": "checksum", "id": evidence_id, "label": "sample.txt" }
        })
    };
    // The same live evidence in the same store is not evidence on this order's subject.
    let other: ItemAnswer = call(
        &holder,
        "workgraph_create",
        &json!({ "title": "An independent checksum", "answer": "full" }),
    )
    .await?;
    assert_ne!(&other.item.id, id);
    let added_elsewhere: ItemAnswer =
        call(&holder, "workgraph_add_evidence", &attach(&other.item)).await?;
    let elsewhere = read_item(&holder, &other.item.id).await?;
    assert_eq!(added_elsewhere.item, elsewhere);
    let [other_ref] = elsewhere.evidence_refs.as_slice() else {
        return Err("the other item did not retain exactly one checksum".into());
    };
    assert_eq!(other_ref.id, evidence_id);
    assert!(!elsewhere.is_evidence_withdrawn(0));
    assert_eq!(refused_close(&holder, &close_with_checksum).await?, missing);
    assert_eq!(read_item(&holder, id).await?, initial);
    assert_eq!(
        call::<WorkOrderReadResult>(&offerer, "workgraph_order_get", &lookup)
            .await?
            .order,
        unchanged
    );

    let added: ItemAnswer = call(&holder, "workgraph_add_evidence", &attach(&initial)).await?;
    let witnessed = read_item(&holder, id).await?;
    assert_eq!(added.item, witnessed);
    assert_eq!(&witnessed.id, id);
    let [recorded] = witnessed.evidence_refs.as_slice() else {
        return Err("expected exactly the file checksum on the accepted item".into());
    };
    assert_eq!(recorded.id, evidence_id);
    assert_eq!(recorded.kind, "checksum");
    assert_eq!(recorded.label.as_deref(), Some("sample.txt"));
    assert!(!witnessed.is_evidence_withdrawn(0));

    let closed = order_step(&holder, "workgraph_order_close", &close(&[&recorded.id])).await?;
    assert_eq!(closed.order_id, offer.order_id);
    assert_eq!(closed.state, WorkOrderState::Closed);
    let effect = closed
        .item
        .as_ref()
        .ok_or("closure returned no item change")?;
    assert_eq!(&effect.item_id, id);
    assert_eq!(effect.revision_before, Some(witnessed.revision));

    // Read both owners through a freshly bound requester on the reopened
    // database, not from the holder's acknowledgement or a model's prose.
    drop((holder, offerer, store));
    let reopened = Arc::new(SqliteWorkGraphStore::open(&db)?);
    let reader = tools_for(&reopened, &requester).await?;
    let order = call::<WorkOrderReadResult>(&reader, "workgraph_order_get", &lookup)
        .await?
        .order;
    assert_eq!(order.id, offer.order_id);
    assert_eq!(order.state, WorkOrderState::Closed);
    assert_eq!(order.version, closed.order_version);
    assert_eq!(order.subject.item_id(), Some(id));
    assert_eq!(order.offerer.owner_key(), Some(&requester));
    assert_eq!(order.acceptor.owner_key(), Some(&verifier));
    let closure = order.closure.ok_or("closed order has no closure")?;
    assert_eq!(closure.outcome, WorkOrderCloseOutcome::Completed);
    assert_eq!(
        closure.evidence,
        [WorkOrderEvidenceRef::item(recorded.id.as_str())]
    );
    let item = read_item(&reader, id).await?;
    assert_eq!(&item.id, id);
    assert_eq!(item.status, WorkStatus::Completed);
    assert_eq!(item.revision, effect.revision_after);
    assert_eq!(item.evidence_refs, witnessed.evidence_refs);
    let read: WorkRegisterReadback = call(
        &reader,
        "workgraph_register_read",
        &json!({
            "responsibility_id": named.responsibility_id
        }),
    )
    .await?;
    assert_eq!(read.reader_role, WorkRegisterRole::Informed);
    assert_eq!(read.responsibility.id, named.responsibility_id);
    assert_eq!(read.responsibility.version, named.responsibility_version);
    assert_eq!(&read.responsibility.work, id);
    assert_eq!(read.responsibility.responsible.owner_key(), Some(&verifier));
    let [informed] = read.responsibility.participants.as_slice() else {
        return Err("the reopened responsibility did not retain its named participant".into());
    };
    assert_eq!(informed.party.owner_key(), Some(&requester));
    assert_eq!(informed.role, WorkParticipantRole::Informed);
    Ok(())
}
