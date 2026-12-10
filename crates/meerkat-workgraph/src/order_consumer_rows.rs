//! Consumer rows for the work order types.
//!
//! Each row walks one step of the order service's path for host principals
//! (an offer of a transfer, a repeated key, a decline, a withdrawal, a
//! replacement, an observed expiry) through the public items of the `order`
//! module alone. Nothing here is product code, nothing is stored and no item
//! is touched: a row holds its records in local variables. The rows show that
//! a consumer inside this crate reaches every step without a private item of
//! the module, and they fail to build or fail outright when a later change of
//! the types would reach the service unseen.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::path::PathBuf;

use chrono::{DateTime, TimeZone, Utc};

use crate::order::{
    OfferWorkOrderRequest, WORK_ORDER_REFUSAL_CODES, WorkActor, WorkActorSource,
    WorkAuthorityBasis, WorkCounterpartPartyRef, WorkExchangeId, WorkMemberSeat,
    WorkOfferApplyFact, WorkOrder, WorkOrderCloseOutcome, WorkOrderDecision, WorkOrderDesignation,
    WorkOrderDigestForm, WorkOrderError, WorkOrderEvent, WorkOrderEventKind, WorkOrderId,
    WorkOrderInput, WorkOrderInputKind, WorkOrderInputRequest, WorkOrderLapseCause,
    WorkOrderOutcome, WorkOrderParty, WorkOrderPinFact, WorkOrderReason, WorkOrderReasonCode,
    WorkOrderRefusal, WorkOrderScope, WorkOrderStanding, WorkOrderState, WorkOrderStep,
    WorkOrderTerms,
};
use crate::types::{WorkAdmissionKey, WorkItemId, WorkNamespace, WorkOwnerKey};

const REALM: &str = "realm.alpha";
const INCARNATION: &str = "0190a7c8-1111-4222-8333-444455556666";

fn offerer() -> WorkActor {
    WorkActor::host_principal(WorkOwnerKey::principal("alice").expect("offerer key"))
        .expect("offerer")
}

fn acceptor_key() -> WorkOwnerKey {
    WorkOwnerKey::principal("bob").expect("acceptor key")
}

fn acceptor() -> WorkActor {
    WorkActor::host_principal(acceptor_key()).expect("acceptor")
}

fn scope() -> WorkOrderScope {
    WorkOrderScope::new(REALM, WorkNamespace::default())
}

/// The basis a commit records when no authority is installed.
fn grant() -> WorkAuthorityBasis {
    WorkAuthorityBasis::NamespaceGrant {
        realm_id: REALM.to_string(),
        namespace: WorkNamespace::default(),
    }
}

fn item() -> WorkItemId {
    WorkItemId::new("work_0001").expect("item id")
}

fn key(text: &str) -> WorkAdmissionKey {
    WorkAdmissionKey::new(text).expect("input key")
}

fn at(second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 24, 17, 18, second)
        .single()
        .expect("fixed time")
}

/// What a service with no authority installed can answer for a local owner:
/// no seat stands.
const NO_SEAT: WorkOrderPinFact = WorkOrderPinFact::LocalSeat(None);

/// What a commit that has no answer about an apply holds.
const NO_APPLY_ANSWER: WorkOfferApplyFact = WorkOfferApplyFact::NotApplied;

/// An offer of the whole item, as it is at revision 7, to the acceptor.
fn transfer_offer() -> OfferWorkOrderRequest {
    OfferWorkOrderRequest::transfer(WorkOrderDesignation::local(acceptor_key()), item(), 7)
}

/// The record an offer's commit writes, made the way the service makes it:
/// the identity from the request and the bound actor, the acceptor from the
/// one pin function, the offerer from the bound actor.
fn offered(
    request: &OfferWorkOrderRequest,
    actor: &WorkActor,
    input_key: &str,
    answer: WorkOrderPinFact,
    committed_at: DateTime<Utc>,
) -> WorkOrder {
    let identity = request
        .input_identity(key(input_key), &scope(), actor)
        .expect("offer identity");
    let acceptor = request
        .acceptor
        .pin_new_offer_acceptor(answer, NO_APPLY_ANSWER, actor.party())
        .expect("pinned acceptor");
    WorkOrder {
        id: WorkOrderId::generated(),
        realm_id: REALM.to_string(),
        namespace: WorkNamespace::default(),
        protocol: request.protocol,
        version: 1,
        kind: request.kind,
        offerer: actor.party().clone(),
        acceptor,
        subject: request.subject.clone(),
        parent: request.parent.clone(),
        terms: request.terms.clone(),
        state: WorkOrderInputKind::Offer.resulting_state(),
        closure: None,
        supersedes: request.supersedes.clone(),
        superseded_by: None,
        counterpart_order: request.counterpart_order.clone(),
        decisions: vec![WorkOrderDecision {
            step: WorkOrderStep::Offer,
            input: WorkOrderInputKind::Offer,
            actor: Some(actor.record()),
            authority: grant(),
            identity: Some(identity),
            order_version: 1,
            item_revision_before: None,
            item_revision_after: None,
            reason: None,
            lapse_cause: None,
            sever_cause: None,
            at: committed_at,
        }],
        created_at: committed_at,
        updated_at: committed_at,
        terminal_at: None,
    }
}

/// `input` on `order` at the version the caller read.
fn input_on(order: &WorkOrder, input: WorkOrderInput) -> WorkOrderInputRequest {
    WorkOrderInputRequest::new(order.id.clone(), order.version, input)
}

/// The record after a party's input on `order` committed: the fields the
/// commit moves and the decision record it appends.
fn decided(
    order: &WorkOrder,
    request: &WorkOrderInputRequest,
    actor: &WorkActor,
    input_key: &str,
    committed_at: DateTime<Utc>,
) -> WorkOrder {
    let identity = request
        .input_identity(key(input_key), &scope(), actor)
        .expect("input identity");
    let input = request.input.kind();
    let mut next = order.clone();
    next.version += 1;
    next.state = input.resulting_state();
    next.updated_at = committed_at;
    next.terminal_at = next.state.is_terminal().then_some(committed_at);
    next.decisions.push(WorkOrderDecision {
        step: order
            .state
            .ending_step()
            .expect("a live order has a step to end"),
        input,
        actor: Some(actor.record()),
        authority: grant(),
        identity: Some(identity),
        order_version: next.version,
        item_revision_before: None,
        item_revision_after: None,
        reason: request.stated_reason().cloned(),
        lapse_cause: None,
        sever_cause: None,
        at: committed_at,
    });
    next
}

/// The record after a commit made by no party ended `order` with `input`.
fn ended_by_no_party(
    order: &WorkOrder,
    input: WorkOrderInputKind,
    committed_at: DateTime<Utc>,
) -> WorkOrder {
    let mut next = order.clone();
    next.version += 1;
    next.state = input.resulting_state();
    next.updated_at = committed_at;
    next.terminal_at = Some(committed_at);
    next.decisions.push(WorkOrderDecision {
        step: order
            .state
            .ending_step()
            .expect("a live order has a step to end"),
        input,
        actor: None,
        authority: grant(),
        identity: None,
        order_version: next.version,
        item_revision_before: None,
        item_revision_after: None,
        reason: None,
        lapse_cause: None,
        sever_cause: None,
        at: committed_at,
    });
    next
}

/// How a read classifies `order` at `now` without writing: the stored state,
/// unless the offer has run out and no commit has observed it. Where exactly
/// the instant of the expiry falls is the service's to say, and it says it
/// in one function, which this uses.
fn standing(order: &WorkOrder, now: DateTime<Utc>) -> WorkOrderStanding {
    match order.state {
        WorkOrderState::Offered => match crate::order_read::offer_ran_out_at(order, now) {
            Some(_) => WorkOrderStanding::OfferExpiredUnobserved,
            None => WorkOrderStanding::Current,
        },
        WorkOrderState::Accepted
        | WorkOrderState::Declined
        | WorkOrderState::Withdrawn
        | WorkOrderState::Superseded
        | WorkOrderState::Expired
        | WorkOrderState::Closed
        | WorkOrderState::Lapsed
        | WorkOrderState::Severed => WorkOrderStanding::Current,
    }
}

#[test]
fn offer_of_a_transfer_between_principals_walks_identity_pin_record_and_receipt() {
    let request =
        transfer_offer().with_terms(WorkOrderTerms::default().with_holder_lease_seconds(600));
    let actor = offerer();

    // The shape is checked for the actor before anything is hashed, and the
    // identity names the form of its digest.
    request.validate_for(&actor).expect("a valid offer");
    let identity = request
        .input_identity(key("offer-1"), &scope(), &actor)
        .expect("offer identity");
    assert_eq!(
        WorkOrderDigestForm::of_stored(&identity.request_digest).expect("a digest of this build"),
        WorkOrderDigestForm::CURRENT
    );

    let order = offered(&request, &actor, "offer-1", NO_SEAT, at(0));

    // The offerer is the bound actor; the acceptor is what the pin made of
    // the designation, and a principal is pinned with no seat.
    assert_eq!(&order.offerer, actor.party());
    assert_eq!(
        order.acceptor,
        WorkOrderParty::local(acceptor_key()).expect("a principal party")
    );
    assert_eq!(order.acceptor.designation(), request.acceptor);
    assert_eq!(order.acceptor.seat(), None);
    assert_eq!(order.state, WorkOrderState::Offered);
    assert_eq!(order.version, 1);
    assert!(order.is_live());
    assert_eq!(order.holder(), None);

    // The receipt of the fresh commit is rebuilt from the record, by the
    // function a replay uses. An offer touches no item.
    let receipt = order.receipt(WorkOrderStep::Offer).expect("offer receipt");
    assert_eq!(receipt.order_id, order.id);
    assert_eq!(receipt.identity, identity);
    assert_eq!(receipt.input, WorkOrderInputKind::Offer);
    assert_eq!(receipt.order_version, 1);
    assert_eq!(receipt.state, WorkOrderState::Offered);
    assert_eq!(receipt.item, None);
    assert_eq!(receipt.supersedes, None);
    let outcome = WorkOrderOutcome::Committed {
        receipt: receipt.clone(),
    };
    assert_eq!(outcome.receipt(), Some(&receipt));

    // With no authority installed the commit would record the namespace grant,
    // and the actor is kept as provenance.
    let decision = order
        .decision(WorkOrderStep::Offer)
        .expect("offer decision");
    assert_eq!(decision.authority, grant());
    assert_eq!(
        decision.actor.as_ref().map(|record| record.source),
        Some(WorkActorSource::HostPrincipal)
    );

    // The ledger entry carries the whole order and reads back unchanged.
    let event = WorkOrderEvent {
        seq: None,
        realm_id: order.realm_id.clone(),
        namespace: order.namespace.clone(),
        kind: WorkOrderEventKind::Offered,
        at: at(0),
        order: order.clone(),
        transfer: None,
    };
    let wire = serde_json::to_value(&event).expect("ledger entry");
    assert_eq!(
        serde_json::from_value::<WorkOrderEvent>(wire).expect("ledger entry read back"),
        event
    );
    assert_eq!(event.order, order);
}

#[test]
fn a_repeated_key_is_classified_by_the_stored_digest_and_answered_with_the_first_receipt() {
    let request = transfer_offer();
    let actor = offerer();
    let order = offered(&request, &actor, "offer-1", NO_SEAT, at(0));
    let first = order.receipt(WorkOrderStep::Offer).expect("first receipt");
    let stored = first.identity.request_digest.clone();

    // The same request by the same actor: a replay, answered with the
    // receipt the record gives again.
    assert!(
        request
            .matches_stored_digest(&scope(), &actor, &stored)
            .expect("replay verdict")
    );
    let replayed = WorkOrderOutcome::Replayed {
        receipt: order.receipt(WorkOrderStep::Offer).expect("receipt again"),
    };
    assert_eq!(replayed.receipt(), Some(&first));

    // Other content under the same key: a conflict, which names the key, the
    // order that owns it and the step.
    let other =
        OfferWorkOrderRequest::transfer(WorkOrderDesignation::local(acceptor_key()), item(), 8);
    assert!(
        !other
            .matches_stored_digest(&scope(), &actor, &stored)
            .expect("conflict verdict")
    );
    let conflict = WorkOrderOutcome::Conflict {
        input_key: first.identity.key.clone(),
        order_id: order.id.clone(),
        step: WorkOrderStep::Offer,
    };
    assert_eq!(conflict.receipt(), None);

    // The same content by another actor is other content.
    assert!(
        !request
            .matches_stored_digest(&scope(), &acceptor(), &stored)
            .expect("another actor's verdict")
    );

    // After the order has moved on, the offer's key still gets the first
    // receipt, and the decline's key gets its own.
    let decline = input_on(
        &order,
        WorkOrderInput::decline(WorkOrderReason::new(
            WorkOrderReasonCode::ProtocolUnsupported,
        )),
    );
    let declined = decided(&order, &decline, &acceptor(), "decline-1", at(30));
    assert_eq!(declined.receipt(WorkOrderStep::Offer), Some(first));
    let decision = declined
        .receipt(WorkOrderStep::Decision)
        .expect("decline receipt");
    assert!(
        decline
            .matches_stored_digest(&scope(), &acceptor(), &decision.identity.request_digest)
            .expect("decline replay verdict")
    );
    let reworded = input_on(&order, WorkOrderInput::decline(WorkOrderReason::default()));
    assert!(
        !reworded
            .matches_stored_digest(&scope(), &acceptor(), &decision.identity.request_digest)
            .expect("decline conflict verdict")
    );

    // A key of the derived form is the service's own to make: a caller's
    // request under one is refused before it has an identity, so it can
    // neither replay nor conflict with a derived input.
    assert!(matches!(
        request.input_identity(key("order-derived:sever-withdrawal:mine"), &scope(), &actor),
        Err(WorkOrderError::Graph(_))
    ));

    // A stored digest of a form this build cannot compute, or of no form, is
    // an error: neither a replay nor a conflict.
    let later_form = stored.replacen("v1:", "v2:", 1);
    assert!(matches!(
        request.matches_stored_digest(&scope(), &actor, &later_form),
        Err(WorkOrderError::DigestFormUnknown { form }) if form == "v2"
    ));
    assert!(matches!(
        request.matches_stored_digest(&scope(), &actor, "not a digest"),
        Err(WorkOrderError::DigestMalformed)
    ));
}

#[test]
fn a_decline_and_a_withdrawal_record_the_stated_reason_in_one_form() {
    let order = offered(&transfer_offer(), &offerer(), "offer-1", NO_SEAT, at(0));

    // A decline by the intended acceptor: the record keeps the reason the
    // request states, and the receipt names the state the input leaves.
    let reason = WorkOrderReason::new(WorkOrderReasonCode::ProtocolUnsupported)
        .with_note("speaks another protocol");
    let decline = input_on(&order, WorkOrderInput::decline(reason.clone()));
    decline.validate_for(&acceptor()).expect("a valid decline");
    assert_eq!(decline.stated_reason(), Some(&reason));
    let declined = decided(&order, &decline, &acceptor(), "decline-1", at(30));
    assert_eq!(declined.state, WorkOrderState::Declined);
    assert_eq!(declined.version, 2);
    assert_eq!(declined.terminal_at, Some(at(30)));
    let record = declined
        .decision(WorkOrderStep::Decision)
        .expect("the decline's record");
    assert_eq!(record.input, WorkOrderInputKind::Decline);
    assert_eq!(record.reason.as_ref(), Some(&reason));
    let receipt = declined
        .receipt(WorkOrderStep::Decision)
        .expect("decline receipt");
    assert_eq!(receipt.state, WorkOrderState::Declined);
    assert_eq!(receipt.order_version, 2);

    // A decline always states a reason, also one that says nothing.
    let bare = input_on(&order, WorkOrderInput::decline(WorkOrderReason::default()));
    assert_eq!(bare.stated_reason(), Some(&WorkOrderReason::default()));

    // A withdrawal with no reason and one whose reason says nothing are one
    // input: one stored form and one digest.
    let silent = input_on(&order, WorkOrderInput::withdraw());
    let empty = input_on(
        &order,
        WorkOrderInput::withdraw_because(WorkOrderReason::default()),
    );
    assert_eq!(silent.stated_reason(), None);
    assert_eq!(empty.stated_reason(), None);
    assert_eq!(
        silent
            .input_digest(&scope(), &offerer())
            .expect("digest with no reason"),
        empty
            .input_digest(&scope(), &offerer())
            .expect("digest with an empty reason")
    );
    let withdrawn = decided(&order, &empty, &offerer(), "withdraw-1", at(40));
    assert_eq!(withdrawn.state, WorkOrderState::Withdrawn);
    let stored = withdrawn
        .receipt(WorkOrderStep::Decision)
        .expect("withdrawal receipt")
        .identity
        .request_digest;
    assert_eq!(
        withdrawn
            .decision(WorkOrderStep::Decision)
            .expect("the withdrawal's record")
            .reason,
        None
    );
    assert!(
        silent
            .matches_stored_digest(&scope(), &offerer(), &stored)
            .expect("one meaning, one replay")
    );

    // A withdrawal that says something is other content.
    let said = input_on(
        &order,
        WorkOrderInput::withdraw_because(WorkOrderReason::default().with_note("offered elsewhere")),
    );
    assert!(said.stated_reason().is_some());
    assert!(
        !said
            .matches_stored_digest(&scope(), &offerer(), &stored)
            .expect("other content")
    );
}

#[test]
fn a_replacement_is_one_key_on_two_records_and_one_receipt() {
    let actor = offerer();
    let older = offered(&transfer_offer(), &actor, "offer-1", NO_SEAT, at(0));
    // Every input an offered order takes leaves the offered state, so an
    // offered order is at version 1 and a replacement states no version.
    assert_eq!(older.version, 1);

    // A replacement is an offer that names the order it replaces.
    let request = transfer_offer()
        .with_terms(WorkOrderTerms::default().with_note("with the review notes"))
        .with_supersedes(older.id.clone());
    let newer = offered(&request, &actor, "replace-1", NO_SEAT, at(20));
    let identity = newer
        .decision(WorkOrderStep::Offer)
        .and_then(|decision| decision.identity.clone())
        .expect("the replacement's identity");

    // The same commit ends the replaced order under the same key.
    let mut replaced = older.clone();
    replaced.version += 1;
    replaced.state = WorkOrderInputKind::Supersede.resulting_state();
    replaced.superseded_by = Some(newer.id.clone());
    replaced.updated_at = at(20);
    replaced.terminal_at = Some(at(20));
    replaced.decisions.push(WorkOrderDecision {
        step: older.state.ending_step().expect("an offered order"),
        input: WorkOrderInputKind::Supersede,
        actor: Some(actor.record()),
        authority: grant(),
        identity: Some(identity.clone()),
        order_version: replaced.version,
        item_revision_before: None,
        item_revision_after: None,
        reason: None,
        lapse_cause: None,
        sever_cause: None,
        at: at(20),
    });
    assert_eq!(replaced.state, WorkOrderState::Superseded);
    assert_eq!(newer.supersedes.as_ref(), Some(&older.id));
    assert_eq!(replaced.superseded_by.as_ref(), Some(&newer.id));

    // One key, one receipt: the new order's offer owns it and names the
    // order it replaced; the replaced order has none for it.
    let receipt = newer
        .receipt(WorkOrderStep::Offer)
        .expect("the one receipt");
    assert_eq!(receipt.identity, identity);
    assert_eq!(receipt.supersedes.as_ref(), Some(&older.id));
    assert_eq!(replaced.receipt(WorkOrderStep::Decision), None);

    // The replaced order's own offer keeps its own receipt under its own key.
    let own = replaced
        .receipt(WorkOrderStep::Offer)
        .expect("the replaced order's offer receipt");
    assert_ne!(own.identity.key, identity.key);
    assert_eq!(Some(own), older.receipt(WorkOrderStep::Offer));

    // A replay of the replacement is classified against the new order's
    // offer, and a conflict on that key names the new order and its offer.
    assert!(
        request
            .matches_stored_digest(&scope(), &actor, &identity.request_digest)
            .expect("replacement replay verdict")
    );
    let conflict = WorkOrderOutcome::Conflict {
        input_key: identity.key,
        order_id: newer.id.clone(),
        step: WorkOrderStep::Offer,
    };
    assert!(matches!(
        &conflict,
        WorkOrderOutcome::Conflict {
            order_id,
            step: WorkOrderStep::Offer,
            ..
        } if *order_id == newer.id
    ));
}

#[test]
fn an_observed_expiry_records_no_party_and_has_no_receipt() {
    let request =
        transfer_offer().with_terms(WorkOrderTerms::default().with_offer_expires_at(at(10)));
    let order = offered(&request, &offerer(), "offer-1", NO_SEAT, at(0));

    // Before any commit observes it, a read would say so and the stored state
    // stays offered. An offer that states no expiry never runs out.
    assert_eq!(standing(&order, at(5)), WorkOrderStanding::Current);
    assert_eq!(
        standing(&order, at(30)),
        WorkOrderStanding::OfferExpiredUnobserved
    );
    assert_eq!(order.state, WorkOrderState::Offered);
    let open = offered(&transfer_offer(), &offerer(), "offer-2", NO_SEAT, at(0));
    assert_eq!(standing(&open, at(30)), WorkOrderStanding::Current);

    // The commit that observes it records a decision no party made: no
    // actor, no identity, and so no receipt.
    let expired = ended_by_no_party(&order, WorkOrderInputKind::Expire, at(30));
    assert_eq!(expired.state, WorkOrderState::Expired);
    assert_eq!(expired.version, 2);
    assert!(!expired.is_live());
    assert_eq!(standing(&expired, at(30)), WorkOrderStanding::Current);
    let record = expired
        .decision(WorkOrderStep::Decision)
        .expect("the observed expiry");
    assert_eq!(record.input, WorkOrderInputKind::Expire);
    assert_eq!(record.actor, None);
    assert_eq!(record.identity, None);
    assert_eq!(record.authority, grant());
    let wire = serde_json::to_value(record).expect("decision record");
    assert!(wire.get("actor").is_none());
    assert!(wire.get("identity").is_none());
    assert_eq!(expired.receipt(WorkOrderStep::Decision), None);

    // The offer's receipt is what it was.
    assert_eq!(
        expired.receipt(WorkOrderStep::Offer),
        order.receipt(WorkOrderStep::Offer)
    );

    // What a later input on the order would be told, by code.
    let ran_out = WorkOrderRefusal::OfferExpired {
        order_id: expired.id.clone(),
        expired_at: at(10),
    };
    let ended = WorkOrderRefusal::OrderStateMismatch {
        order_id: expired.id.clone(),
        state: expired.state,
        version: expired.version,
        holder: expired.holder().cloned(),
    };
    assert_eq!(ran_out.code(), "offer_expired");
    assert_eq!(ended.code(), "order_state_mismatch");
    assert!(WORK_ORDER_REFUSAL_CODES.contains(&ran_out.code()));
    assert!(WORK_ORDER_REFUSAL_CODES.contains(&ended.code()));
    assert_eq!(expired.holder(), None);
}

#[test]
fn without_an_authority_the_pin_admits_principals_only() {
    // What a service with no authority installed can answer: no seat stands
    // for a local owner, no declaration stands for an exchange.
    let no_declaration = WorkOrderPinFact::ExchangeGeneration(None);

    // A principal is pinned with no seat.
    let principal = WorkOrderDesignation::local(acceptor_key())
        .pin(NO_SEAT)
        .expect("a principal is pinned with no seat");
    assert!(principal.is_local());
    assert_eq!(principal.seat(), None);
    assert_eq!(principal.owner_key(), Some(&acceptor_key()));

    // An offer that names a mob member has nothing to pin it to.
    let member = WorkOrderDesignation::local(
        WorkOwnerKey::mob_agent("alpha", "reviewer").expect("member key"),
    );
    assert!(matches!(
        member.pin(NO_SEAT),
        Err(WorkOrderError::Refused(WorkOrderRefusal::AcceptorNotSeated))
    ));

    // A counterpart exists only under a declaration.
    let counterpart = WorkOrderDesignation::counterpart(
        WorkExchangeId::new("ops-to-research").expect("exchange id"),
        WorkCounterpartPartyRef::new("ops").expect("party reference"),
    );
    assert!(matches!(
        counterpart.pin(no_declaration),
        Err(WorkOrderError::Refused(WorkOrderRefusal::AuthorityNotLive))
    ));

    // The same member is a party once the host answers with a seat.
    let seat = WorkMemberSeat::new(INCARNATION.parse().expect("incarnation"), 1);
    let seated = member
        .pin(WorkOrderPinFact::LocalSeat(Some(seat)))
        .expect("a seated member is pinned");
    assert_eq!(seated.seat(), Some(seat));
}

/// The step still open on an order in `state`. No wildcard arm: a state
/// added to the vocabulary does not build here until the consumer says what
/// it does with it.
fn open_step(state: WorkOrderState) -> Option<WorkOrderStep> {
    match state {
        WorkOrderState::Offered => Some(WorkOrderStep::Decision),
        WorkOrderState::Accepted => Some(WorkOrderStep::Closure),
        WorkOrderState::Declined
        | WorkOrderState::Withdrawn
        | WorkOrderState::Superseded
        | WorkOrderState::Expired
        | WorkOrderState::Closed
        | WorkOrderState::Lapsed
        | WorkOrderState::Severed => None,
    }
}

/// Who makes an input, as the consumer checks it against the bound actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Maker {
    Offerer,
    Acceptor,
    Holder,
    NoParty,
}

/// Who makes an input of this kind. No wildcard arm.
fn maker(input: WorkOrderInputKind) -> Maker {
    match input {
        // A request to take an offer back is the offerer's withdraw, as
        // the record names it where the other side decides. A REQUEST
        // to withdraw is the offerer's to make here; a RECORDED withdraw
        // is the offerer's too, except on an order whose offerer asked
        // the other side to take it back, where that side made it: the
        // decision's actor says who withdrew, and a consumer reads it
        // there, never from the input's kind.
        WorkOrderInputKind::Offer
        | WorkOrderInputKind::Withdraw
        | WorkOrderInputKind::TakeBack
        | WorkOrderInputKind::Supersede => Maker::Offerer,
        WorkOrderInputKind::Accept | WorkOrderInputKind::Decline => Maker::Acceptor,
        WorkOrderInputKind::Close => Maker::Holder,
        WorkOrderInputKind::HandOver
        | WorkOrderInputKind::Expire
        | WorkOrderInputKind::Lapse
        | WorkOrderInputKind::Sever => Maker::NoParty,
    }
}

/// The state an order is in after the commit a ledger entry of this kind
/// records. No wildcard arm.
fn state_after(kind: WorkOrderEventKind) -> WorkOrderState {
    match kind {
        WorkOrderEventKind::Offered => WorkOrderState::Offered,
        // A request to take an offer back ends nothing: the offer stands.
        WorkOrderEventKind::TakeBackRequested => WorkOrderState::Offered,
        WorkOrderEventKind::Accepted => WorkOrderState::Accepted,
        WorkOrderEventKind::Declined => WorkOrderState::Declined,
        WorkOrderEventKind::Withdrawn => WorkOrderState::Withdrawn,
        WorkOrderEventKind::Superseded => WorkOrderState::Superseded,
        WorkOrderEventKind::Expired => WorkOrderState::Expired,
        WorkOrderEventKind::Closed => WorkOrderState::Closed,
        WorkOrderEventKind::Lapsed => WorkOrderState::Lapsed,
        WorkOrderEventKind::Severed => WorkOrderState::Severed,
    }
}

/// What a read reported of an accepted order before a commit observed the
/// lapse with this cause. No wildcard arm.
fn standing_before(cause: WorkOrderLapseCause) -> WorkOrderStanding {
    match cause {
        WorkOrderLapseCause::HolderClaimEnded => WorkOrderStanding::HolderLapsedUnobserved,
        WorkOrderLapseCause::ItemEndedOutsideOrder => WorkOrderStanding::ItemEndedUnobserved,
        // A holder's ended seat is observed as a lapse; a read before it
        // reports the holder's hold as gone.
        WorkOrderLapseCause::HolderSeatEnded => WorkOrderStanding::HolderLapsedUnobserved,
    }
}

#[test]
fn every_state_input_kind_event_kind_and_lapse_cause_has_an_arm_in_the_consumer() {
    let states = [
        WorkOrderState::Offered,
        WorkOrderState::Accepted,
        WorkOrderState::Declined,
        WorkOrderState::Withdrawn,
        WorkOrderState::Superseded,
        WorkOrderState::Expired,
        WorkOrderState::Closed,
        WorkOrderState::Lapsed,
        WorkOrderState::Severed,
    ];
    let inputs = [
        WorkOrderInputKind::Offer,
        WorkOrderInputKind::Accept,
        WorkOrderInputKind::Decline,
        WorkOrderInputKind::Withdraw,
        WorkOrderInputKind::TakeBack,
        WorkOrderInputKind::Supersede,
        WorkOrderInputKind::Close,
        WorkOrderInputKind::HandOver,
        WorkOrderInputKind::Expire,
        WorkOrderInputKind::Lapse,
        WorkOrderInputKind::Sever,
    ];
    let kinds = [
        WorkOrderEventKind::Offered,
        WorkOrderEventKind::Accepted,
        WorkOrderEventKind::Declined,
        WorkOrderEventKind::Withdrawn,
        WorkOrderEventKind::Superseded,
        WorkOrderEventKind::Expired,
        WorkOrderEventKind::Closed,
        WorkOrderEventKind::Lapsed,
        WorkOrderEventKind::Severed,
        WorkOrderEventKind::TakeBackRequested,
    ];

    // A step is open exactly while the order is live.
    for state in states {
        assert_eq!(open_step(state).is_some(), state.is_live(), "{state:?}");
        assert_eq!(open_step(state), state.ending_step(), "{state:?}");
    }

    // An input leaves the order with the next step open, or with none: the
    // offer opens the decision, a request to take the offer back leaves it
    // open, the acceptance opens the closure, every other input ends the
    // order.
    for input in inputs {
        let after = open_step(input.resulting_state());
        let expected = match input {
            WorkOrderInputKind::Offer | WorkOrderInputKind::TakeBack => {
                Some(WorkOrderStep::Decision)
            }
            WorkOrderInputKind::Accept => Some(WorkOrderStep::Closure),
            WorkOrderInputKind::Decline
            | WorkOrderInputKind::Withdraw
            | WorkOrderInputKind::Supersede
            | WorkOrderInputKind::Close
            | WorkOrderInputKind::HandOver
            | WorkOrderInputKind::Expire
            | WorkOrderInputKind::Lapse
            | WorkOrderInputKind::Sever => None,
        };
        assert_eq!(after, expected, "{input:?}");
    }

    // The inputs no party makes are the four that no request of either kind
    // can state.
    let by_no_party: Vec<WorkOrderInputKind> = inputs
        .into_iter()
        .filter(|input| maker(*input) == Maker::NoParty)
        .collect();
    assert_eq!(
        by_no_party,
        [
            WorkOrderInputKind::HandOver,
            WorkOrderInputKind::Expire,
            WorkOrderInputKind::Lapse,
            WorkOrderInputKind::Sever,
        ]
    );
    let requested = [
        (WorkOrderInput::accept(), Maker::Acceptor),
        (
            WorkOrderInput::decline(WorkOrderReason::default()),
            Maker::Acceptor,
        ),
        (WorkOrderInput::withdraw(), Maker::Offerer),
        (
            WorkOrderInput::close(WorkOrderCloseOutcome::Failed, Vec::new()),
            Maker::Holder,
        ),
    ];
    for (input, expected) in requested {
        assert_eq!(maker(input.kind()), expected, "{input:?}");
    }

    // Every ledger kind names the state its commit leaves, under one wire
    // name, and every input's resulting state has its ledger kind. The one
    // kind with a name of its own is the request to take an offer back: its
    // commit leaves the order offered, as the offer's did.
    for kind in kinds {
        if kind == WorkOrderEventKind::TakeBackRequested {
            assert_eq!(state_after(kind), WorkOrderState::Offered);
            assert_eq!(kind.as_str(), "take_back_requested");
            continue;
        }
        assert_eq!(state_after(kind).as_str(), kind.as_str());
    }
    for input in inputs {
        let state = input.resulting_state();
        assert!(
            kinds.into_iter().any(|kind| state_after(kind) == state),
            "{input:?}"
        );
    }

    // A lapse's cause names what a read said before the lapse was observed.
    assert_eq!(
        standing_before(WorkOrderLapseCause::HolderClaimEnded),
        WorkOrderStanding::HolderLapsedUnobserved
    );
    assert_eq!(
        standing_before(WorkOrderLapseCause::ItemEndedOutsideOrder),
        WorkOrderStanding::ItemEndedUnobserved
    );
}

/// The texts that write a variant of an order's party by name, or that would
/// hide such a text behind another name. They are built from parts, so that
/// this file does not hold them.
fn party_variant_texts() -> Vec<String> {
    let party = "WorkOrderParty";
    vec![
        format!("{party}::Local"),
        format!("{party}::Counterpart"),
        format!("{party}::{{"),
        format!("{party}::*"),
        format!("{party} as "),
        format!("{party}Repr"),
        // The three ways of writing a variant without the party's name in
        // front of it: inside an impl of the party or for the party placed
        // in another file, through an alias of its type, and through an
        // angle-bracket path.
        format!("impl {party}"),
        format!(" for {party}"),
        format!("= {party};"),
        format!("<{party}>::"),
    ]
}

/// Every place in `source` that holds one of `texts`.
fn findings(source: &str, texts: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for (index, line) in source.lines().enumerate() {
        let number = index + 1;
        for text in texts {
            if line.contains(text.as_str()) {
                found.push(format!("line {number}: {text}"));
            }
        }
    }
    found
}

/// Every `.rs` file under this crate's `src`, by its path relative to it,
/// with its text. Read when the test runs: cargo, nextest (also from an
/// archive) and the Bazel test rule set CARGO_MANIFEST_DIR for the test
/// process.
fn crate_sources() -> Vec<(String, String)> {
    let root = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("CARGO_MANIFEST_DIR is set for test processes"),
    )
    .join("src");
    let mut pending = vec![root.clone()];
    let mut sources = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).expect("read source directory") {
            let path = entry.expect("source entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let relative = path
                    .strip_prefix(&root)
                    .expect("under src")
                    .to_string_lossy()
                    .replace('\\', "/");
                let text = std::fs::read_to_string(&path).expect("read source file");
                sources.push((relative, text));
            }
        }
    }
    sources.sort();
    sources
}

#[test]
fn no_party_literal_is_written_outside_the_types_file() {
    let texts = party_variant_texts();

    // The scan sees each text where it is written, and nothing in a line
    // that makes a party through a constructor.
    for text in &texts {
        let sample = format!("let party = {text} {{ key, seat: None }};");
        assert_eq!(findings(&sample, &texts).len(), 1, "{text}");
    }
    assert!(findings("let party = WorkOrderParty::local(key)?;", &texts).is_empty());
    assert!(findings("fn read(party: &WorkOrderParty) -> &str {", &texts).is_empty());

    // The three ways of writing a variant without the party's name in front
    // of it are each seen in the line that opens them: a second impl of the
    // party (where `Self::` names a variant), an impl of a trait for it, an
    // alias of its type, and an angle-bracket path.
    let party = "WorkOrderParty";
    for line in [
        format!("impl {party} {{"),
        format!("impl From<WorkOrderDesignation> for {party} {{"),
        format!("type Party = {party};"),
        format!("let party = <{party}>::Local {{ key, seat: None }};"),
    ] {
        assert_eq!(findings(&line, &texts).len(), 1, "{line}");
    }

    // The types' file is the one place that writes a party's variants: it
    // holds the party's own impl and the form its record is decoded through,
    // and the scan sees both there.
    let sources = crate_sources();
    let types_file = sources
        .iter()
        .find(|(path, _)| path.as_str() == "order.rs")
        .expect("the types' file is among the sources read");
    let in_types_file = findings(&types_file.1, &texts);
    for text in [format!("impl {party}"), format!("{party}Repr")] {
        assert!(
            in_types_file.iter().any(|finding| finding.ends_with(&text)),
            "the types' file holds {text}"
        );
    }

    // Everywhere else a party comes from the pin, from a constructor or from
    // a decoded record, and is read through its accessors.
    let mut written = Vec::new();
    for (path, text) in &sources {
        if path.as_str() != "order.rs" {
            for finding in findings(text, &texts) {
                written.push(format!("{path} {finding}"));
            }
        }
    }
    assert!(
        written.is_empty(),
        "an order's party is written by variant outside the types' file: {written:#?}"
    );
    assert!(sources.len() > 2);
}
