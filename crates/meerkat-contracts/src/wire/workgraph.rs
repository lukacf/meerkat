//! Wire contracts for `workgraph/*` surfaces.
//!
//! The item/event element schemas are owned by `meerkat-workgraph`; these
//! wrappers fix the response envelope shape (K17) so surfaces serialize a
//! named contract instead of hand-shaping `{"items": ...}` JSON.
//!
//! The work order reads (`workgraph/orders/get`, `workgraph/orders/list`)
//! follow the same split. What a party reads of an order
//! (`meerkat_workgraph::WorkOrderRead`) and the filter are `meerkat-workgraph`
//! types; the request, result and error-data envelopes are fixed here. The
//! stored order record never has a wire form: a read is made for its reader
//! and holds the key and digest of an input only where the reader made it.
//! The refusal a caller may see is mirrored here
//! ([`WireWorkOrderRefusal`]), because the service's own refusal type also
//! names a reason that is the host's alone.
//!
//! The responsibility register's history read (`workgraph/register/read`) is
//! split the same way: what a party reads of a responsibility
//! (`meerkat_workgraph::WorkRegisterReadback`, exactly what the tool
//! `workgraph_register_read` answers) is a `meerkat-workgraph` type; the
//! request ([`WorkRegisterReadParams`]) and the error data
//! ([`WorkRegisterErrorData`], with the refusal mirror
//! [`WireWorkRegisterRefusal`]) are fixed here. A separately authorized
//! input uses [`WorkRegisterInputParams`] and the service's own outcome.
//! A fresh, source-checked read (`workgraph/register/cite`) has
//! its own request and result.

use chrono::{DateTime, Utc};
use meerkat_workgraph::{
    WorkItemId, WorkOrderId, WorkOrderOperation, WorkOrderParty, WorkOrderRead, WorkOrderRefusal,
    WorkOrderState, WorkRegisterRefusal, WorkResponsibilityId, WorkStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Result envelope for work-item list reads (`workgraph/list`, `workgraph/ready`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkItemsResult {
    pub items: Vec<Value>,
    /// Items that matched the filter at this read (for `workgraph/ready`, the
    /// ready items), before the cursor and `limit` cut them. Absent only from
    /// a server that predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_items: Option<usize>,
    /// Matching items exist after the last item returned. Absent only from a
    /// server that predates the field, which does not mean the page is
    /// complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// Pass back as `cursor` for the next page. Present exactly when
    /// `truncated` is true, except on a `limit: 0` page, which returns only
    /// the totals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// The event ledger's high-water mark when the walk began: read before
    /// the first page's rows, then carried by the cursor. Absent when the
    /// ledger had no event then, and from a server that predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_event_seq: Option<i64>,
    /// The ledger has moved past `anchor_event_seq`: an item can have
    /// changed or appeared since the walk began, and a later page can miss
    /// it. `workgraph/events` with `after_seq` set to `anchor_event_seq`
    /// names every such item. Absent only from a server that predates the
    /// field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_since_anchor: Option<bool>,
}

/// Result envelope for work-event list reads (`workgraph/events`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkEventsResult {
    pub events: Vec<Value>,
    /// Matching events exist after the last event returned. Absent only from
    /// a server that predates the field, which does not mean the page is
    /// complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// Pass back as `after_seq` for the next page: the `seq` of the last
    /// event returned. Present exactly when `truncated` is true, except on a
    /// `limit: 0` page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_after_seq: Option<i64>,
    /// The ledger's highest sequence in the namespace at this read, internal
    /// execution events included, so it can pass the last public event.
    /// Absent when the ledger is empty, and from a server that predates the
    /// field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_high_water_mark: Option<i64>,
}

/// Parameters of `workgraph/orders/get`: the order to read.
///
/// The request names no party: the read is made for the party the host
/// bound on the server's WorkGraph service, in that service's own scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkOrderIdParams {
    /// The order's id, as an offer's receipt or a page of
    /// `workgraph/orders/list` returned it.
    pub order_id: WorkOrderId,
}

impl WorkOrderIdParams {
    /// The parameters that name the order `order_id`.
    pub const fn new(order_id: WorkOrderId) -> Self {
        Self { order_id }
    }
}

/// Result envelope of `workgraph/orders/list`: one page of the reader's
/// orders, newest first, each as that reader may have it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkOrdersResult {
    /// The orders of this page.
    pub orders: Vec<WorkOrderRead>,
    /// Pass back as the filter's `cursor` for the next page. Present exactly
    /// when orders remain after this page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

impl WorkOrdersResult {
    /// One page: its orders and, where orders remain, the cursor that
    /// continues after it.
    pub fn new(orders: Vec<WorkOrderRead>, next_cursor: Option<String>) -> Self {
        Self {
            orders,
            next_cursor,
        }
    }
}

/// A work order refusal as a caller may see it: `code` is the stable error
/// code string and the fields beside it are that refusal's own.
///
/// The code set is closed: an SDK rejects a code it does not know and never
/// reads it as another.
// It mirrors `meerkat_workgraph::WorkOrderRefusal` variant for variant, with
// the same wire form, except the one reason that is the host's alone (a host
// that is not set up: `authority_not_installed`), which has no wire form at
// all. That is said in this comment and not in the type's documentation,
// because the documentation becomes the schema's description and the SDKs'
// type comment, and neither names that code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "code", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WireWorkOrderRefusal {
    /// The server's WorkGraph service is bound to no party. Only a host can
    /// bind one.
    ActorRequired,
    /// The bound party is not the order's intended acceptor.
    NotIntendedAcceptor,
    /// The bound party is not the order's offerer.
    NotOfferer,
    /// The item is held under an accepted order by another party.
    NotHolder {
        order_id: WorkOrderId,
        holder: WorkOrderParty,
    },
    /// The input expected another version of the order.
    StaleOrderVersion {
        order_id: WorkOrderId,
        expected: u64,
        current: u64,
    },
    /// The order is not in a state that takes this input.
    OrderStateMismatch {
        order_id: WorkOrderId,
        state: WorkOrderState,
        version: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        holder: Option<WorkOrderParty>,
    },
    /// The offer ran out before the decision.
    OfferExpired {
        order_id: WorkOrderId,
        expired_at: DateTime<Utc>,
    },
    /// The item moved after the offer pinned its revision.
    ItemRevisionMoved {
        item_id: WorkItemId,
        pinned: u64,
        current: u64,
    },
    /// The offerer does not hold the item's claim.
    OldOwnerMismatch { item_id: WorkItemId },
    /// The offerer's claim on the item has a lease that already ran out.
    OldOwnerLeaseExpired { item_id: WorkItemId },
    /// The item is not in a status that can change hands.
    ItemNotTransferable {
        item_id: WorkItemId,
        status: WorkStatus,
    },
    /// The designated acceptor has no seat now.
    AcceptorNotSeated,
    /// The offerer does not hold the parent item.
    ParentNotHeld { item_id: WorkItemId },
    /// The item already has an order in the slot this input needs.
    OrderPending {
        item_id: WorkItemId,
        order_id: WorkOrderId,
    },
    /// The item is held under an accepted order.
    OrderHeld {
        item_id: WorkItemId,
        order_id: WorkOrderId,
    },
    /// The item must be closed through the order it is held under.
    OrderCloseRequired {
        item_id: WorkItemId,
        order_id: WorkOrderId,
    },
    /// A completed closure named no evidence.
    EvidenceRequired,
    /// A closure named evidence the subject item does not hold.
    EvidenceUnknown { evidence_id: String },
    /// The acceptor already has attention that excludes the item's.
    AttentionTargetOccupied,
    /// The host's authority for this act is not current.
    AuthorityNotLive,
    /// The store cannot hold the host's authority fence across the commit.
    AuthorityFenceUnsupported,
    /// The offered order protocol is not one this release speaks.
    ProtocolUnsupported { offered: u32, supported: u32 },
    /// A whole item cannot be transferred to a counterpart of another mob.
    CustodyStaysLocal,
    /// The order is decided on the other side of its exchange.
    CounterpartDecides { order_id: WorkOrderId },
    /// No such order for this caller: an order the caller is no party of
    /// answers exactly like one that does not exist.
    OrderNotFound { order_id: WorkOrderId },
    /// This build's order service does not serve the stated operation.
    OperationNotServed { operation: WorkOrderOperation },
    /// The host could not read, now, what this input stands on, or
    /// could not hold its answer across the write. Nothing was written:
    /// make the same input again, under the same key.
    AuthorityNotKnown,
}

impl WireWorkOrderRefusal {
    /// The stable wire code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ActorRequired => "actor_required",
            Self::NotIntendedAcceptor => "not_intended_acceptor",
            Self::NotOfferer => "not_offerer",
            Self::NotHolder { .. } => "not_holder",
            Self::StaleOrderVersion { .. } => "stale_order_version",
            Self::OrderStateMismatch { .. } => "order_state_mismatch",
            Self::OfferExpired { .. } => "offer_expired",
            Self::ItemRevisionMoved { .. } => "item_revision_moved",
            Self::OldOwnerMismatch { .. } => "old_owner_mismatch",
            Self::OldOwnerLeaseExpired { .. } => "old_owner_lease_expired",
            Self::ItemNotTransferable { .. } => "item_not_transferable",
            Self::AcceptorNotSeated => "acceptor_not_seated",
            Self::ParentNotHeld { .. } => "parent_not_held",
            Self::OrderPending { .. } => "order_pending",
            Self::OrderHeld { .. } => "order_held",
            Self::OrderCloseRequired { .. } => "order_close_required",
            Self::EvidenceRequired => "evidence_required",
            Self::EvidenceUnknown { .. } => "evidence_unknown",
            Self::AttentionTargetOccupied => "attention_target_occupied",
            Self::AuthorityNotLive => "authority_not_live",
            Self::AuthorityFenceUnsupported => "authority_fence_unsupported",
            Self::ProtocolUnsupported { .. } => "protocol_unsupported",
            Self::CustodyStaysLocal => "custody_stays_local",
            Self::CounterpartDecides { .. } => "counterpart_decides",
            Self::OrderNotFound { .. } => "order_not_found",
            Self::OperationNotServed { .. } => "operation_not_served",
            Self::AuthorityNotKnown => "authority_not_known",
        }
    }
}

/// A refusal of the order service that no caller may see: it has no wire
/// form, no code and no message for a caller. A surface answers it as its
/// own fault and says nothing of the reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the work order service gave a reason that has no wire form")]
#[non_exhaustive]
pub struct WorkOrderRefusalNotOnWire;

impl TryFrom<WorkOrderRefusal> for WireWorkOrderRefusal {
    type Error = WorkOrderRefusalNotOnWire;

    /// The caller's form of `refusal`. The reason that is the host's alone,
    /// and any refusal a later release adds before this mirror names it,
    /// has none.
    fn try_from(refusal: WorkOrderRefusal) -> Result<Self, Self::Error> {
        Ok(match refusal {
            WorkOrderRefusal::ActorRequired => Self::ActorRequired,
            WorkOrderRefusal::NotIntendedAcceptor => Self::NotIntendedAcceptor,
            WorkOrderRefusal::NotOfferer => Self::NotOfferer,
            WorkOrderRefusal::NotHolder {
                order_id, holder, ..
            } => Self::NotHolder { order_id, holder },
            WorkOrderRefusal::StaleOrderVersion {
                order_id,
                expected,
                current,
                ..
            } => Self::StaleOrderVersion {
                order_id,
                expected,
                current,
            },
            WorkOrderRefusal::OrderStateMismatch {
                order_id,
                state,
                version,
                holder,
                ..
            } => Self::OrderStateMismatch {
                order_id,
                state,
                version,
                holder,
            },
            WorkOrderRefusal::OfferExpired {
                order_id,
                expired_at,
                ..
            } => Self::OfferExpired {
                order_id,
                expired_at,
            },
            WorkOrderRefusal::ItemRevisionMoved {
                item_id,
                pinned,
                current,
                ..
            } => Self::ItemRevisionMoved {
                item_id,
                pinned,
                current,
            },
            WorkOrderRefusal::OldOwnerMismatch { item_id, .. } => {
                Self::OldOwnerMismatch { item_id }
            }
            WorkOrderRefusal::OldOwnerLeaseExpired { item_id, .. } => {
                Self::OldOwnerLeaseExpired { item_id }
            }
            WorkOrderRefusal::ItemNotTransferable {
                item_id, status, ..
            } => Self::ItemNotTransferable { item_id, status },
            WorkOrderRefusal::AcceptorNotSeated => Self::AcceptorNotSeated,
            WorkOrderRefusal::ParentNotHeld { item_id, .. } => Self::ParentNotHeld { item_id },
            WorkOrderRefusal::OrderPending {
                item_id, order_id, ..
            } => Self::OrderPending { item_id, order_id },
            WorkOrderRefusal::OrderHeld {
                item_id, order_id, ..
            } => Self::OrderHeld { item_id, order_id },
            WorkOrderRefusal::OrderCloseRequired {
                item_id, order_id, ..
            } => Self::OrderCloseRequired { item_id, order_id },
            WorkOrderRefusal::EvidenceRequired => Self::EvidenceRequired,
            WorkOrderRefusal::EvidenceUnknown { evidence_id, .. } => {
                Self::EvidenceUnknown { evidence_id }
            }
            WorkOrderRefusal::AttentionTargetOccupied => Self::AttentionTargetOccupied,
            WorkOrderRefusal::AuthorityNotLive => Self::AuthorityNotLive,
            WorkOrderRefusal::AuthorityFenceUnsupported => Self::AuthorityFenceUnsupported,
            WorkOrderRefusal::ProtocolUnsupported {
                offered, supported, ..
            } => Self::ProtocolUnsupported { offered, supported },
            WorkOrderRefusal::CustodyStaysLocal => Self::CustodyStaysLocal,
            WorkOrderRefusal::CounterpartDecides { order_id, .. } => {
                Self::CounterpartDecides { order_id }
            }
            WorkOrderRefusal::OrderNotFound { order_id, .. } => Self::OrderNotFound { order_id },
            WorkOrderRefusal::OperationNotServed { operation, .. } => {
                Self::OperationNotServed { operation }
            }
            WorkOrderRefusal::AuthorityNotKnown => Self::AuthorityNotKnown,
            // The host's alone (`authority_not_installed`), and whatever a
            // later release adds until this mirror names it.
            _ => return Err(WorkOrderRefusalNotOnWire),
        })
    }
}

/// The `data` of a JSON-RPC error that refuses a work order call: the
/// refusal as a caller may see it, whose `code` is the stable error code
/// string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkOrderErrorData {
    /// The refusal.
    pub work_order_refusal: WireWorkOrderRefusal,
}

impl WorkOrderErrorData {
    /// The error data that carries `refusal`.
    pub const fn new(refusal: WireWorkOrderRefusal) -> Self {
        Self {
            work_order_refusal: refusal,
        }
    }
}

/// A keyed input for the authenticated party the host has bound. Retry
/// with the same key and input to recover the original receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WorkRegisterInputParams {
    pub input_key: meerkat_workgraph::WorkAdmissionKey,
    pub input: meerkat_workgraph::WorkRegisterInput,
}

impl From<WorkRegisterInputParams> for meerkat_workgraph::WorkRegisterRequest {
    fn from(params: WorkRegisterInputParams) -> Self {
        Self::new(params.input_key, params.input)
    }
}

/// Parameters of `workgraph/register/read`: the responsibility to read, by
/// its id or by the work item it stands for. Exactly one of the two is
/// given.
///
/// The request names no party: the read is made for the party the host
/// bound on the server's register service, in that service's own scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkRegisterReadParams {
    /// The responsibility, by its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub responsibility_id: Option<WorkResponsibilityId>,
    /// The responsibility, by the work item it stands for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<WorkItemId>,
}

impl WorkRegisterReadParams {
    /// The read of the responsibility `id`.
    pub const fn by_responsibility(id: WorkResponsibilityId) -> Self {
        Self {
            responsibility_id: Some(id),
            work_id: None,
        }
    }

    /// The read of the responsibility that stands for `work`.
    pub const fn for_work(work: WorkItemId) -> Self {
        Self {
            responsibility_id: None,
            work_id: Some(work),
        }
    }
}

/// Check one specific ruling against its work, topic and operator slot.
/// The host alone identifies the authenticated reader and source session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WorkRegisterCiteParams {
    pub responsibility_id: WorkResponsibilityId,
    pub proposal_id: meerkat_workgraph::WorkProposalId,
    pub ruling_id: meerkat_workgraph::WorkRulingId,
    pub work_id: WorkItemId,
    pub topic: meerkat_workgraph::WorkDecisionTopic,
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub namespace: meerkat_core::InstructionNamespace,
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub key: meerkat_core::InstructionKey,
}

/// A point-in-time citation of the exact operator words. An instruction
/// does not identify the original speaker. Neither the proposer nor the
/// deciding party can be substituted for that person. This grants nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkRegisterCitation {
    pub session_id: meerkat_core::SessionId,
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub namespace: meerkat_core::InstructionNamespace,
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub key: meerkat_core::InstructionKey,
    /// Decimal string, so even large revisions round-trip in JavaScript.
    pub revision: String,
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub content_sha256: meerkat_core::InstructionContentDigest,
    pub body_bytes: u64,
    pub words: String,
    pub proposed_by: meerkat_workgraph::WorkActorRecord,
    pub approval: meerkat_workgraph::WorkRuling,
    /// Always `unavailable` for session-owned instructions.
    pub original_speaker: String,
}

impl WorkRegisterCitation {
    /// Never follow a supersession or apply a decision to another task
    /// or topic. Approval of one action is not general permission.
    pub fn checked(
        request: &WorkRegisterCiteParams,
        citation: &meerkat_workgraph::WorkInstructionCitation,
    ) -> Option<Self> {
        let approval = citation.approval();
        let entry = citation.instruction();
        if request.responsibility_id != approval.responsibility
            || request.proposal_id != approval.proposal
            || request.ruling_id != approval.id
            || approval.affects.as_slice() != std::slice::from_ref(&request.work_id)
            || !approval.scope.topics().any(|t| t == &request.topic)
            || request.namespace != entry.namespace
            || request.key != entry.key
            || citation.original_speaker() != meerkat_workgraph::WorkInstructionSpeaker::Unavailable
        {
            return None;
        }
        Some(Self {
            session_id: citation.session_id().clone(),
            namespace: entry.namespace.clone(),
            key: entry.key.clone(),
            revision: entry.revision.to_string(),
            content_sha256: entry.content_sha256.clone(),
            body_bytes: entry.body_bytes,
            words: citation.words().to_owned(),
            proposed_by: citation.proposed_by().clone(),
            approval: approval.clone(),
            original_speaker: "unavailable".to_owned(),
        })
    }
}

/// A refusal of the responsibility register as a caller may see it: `code`
/// is the stable error code string, and the one refusal that names
/// versions carries them beside it.
///
/// The code set is closed: an SDK rejects a code it does not know and never
/// reads it as another. `workgraph/register/read` answers three of them:
/// `actor_required`, `responsibility_not_found` and `authority_not_known`
/// (the host could not read its roster; it says nothing about any
/// responsibility).
// It mirrors `meerkat_workgraph::WorkRegisterRefusal` variant for variant,
// in the wire form the register tools give a refusal (the code, and the two
// versions of `stale_register_version`). That is said here and not in the
// type's documentation, because the documentation becomes the schema's
// description and the SDKs' type comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "code", rename_all = "snake_case")]
#[non_exhaustive]
pub enum WireWorkRegisterRefusal {
    /// The server's register service is bound to no party. Only a host can
    /// bind one.
    ActorRequired,
    /// No such responsibility for this caller: one the caller takes no part
    /// in answers exactly like one that does not exist.
    ResponsibilityNotFound,
    /// A responsibility already stands for that piece of work.
    ResponsibilityExists,
    /// The party that would answer for the work does not hold it.
    WorkNotHeld,
    /// The delegated work is not a child of the responsibility's work.
    NotAChild,
    /// Only the responsible party makes this input.
    NotResponsible,
    /// The named member sits in no seat now.
    ParticipantNotSeated,
    /// The party is already named in that role.
    ParticipantExists,
    /// There is no such proposal on this responsibility.
    ProposalNotFound,
    /// The proposal was already ruled on.
    ProposalNotOpen,
    /// The caller is not the decider bound for this responsibility.
    NotTheDecider,
    /// The proposal is about more than the decider's bound scope covers.
    OutsideDeciderScope,
    /// A named piece of work is neither the responsibility's own nor
    /// delegated under it.
    WorkNotUnderResponsibility,
    /// The ruling to replace is not an operative ruling of this
    /// responsibility.
    RulingNotOperative,
    /// The responsibility moved since the version the input was made on.
    StaleRegisterVersion { expected: u64, current: u64 },
    /// The host did not seat the caller on this responsibility.
    NotTheSuccessor,
    /// What the input stands on is not the host's answer, or no longer is.
    AuthorityNotLive,
    /// The host could not read, or could not hold across the write, what
    /// the input stands on. Nothing was written: make it again.
    AuthorityNotKnown,
    /// A ruling that replaces another must decide at least what that one
    /// decided.
    ReplacementTooNarrow,
}

impl WireWorkRegisterRefusal {
    /// The stable wire code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ActorRequired => "actor_required",
            Self::ResponsibilityNotFound => "responsibility_not_found",
            Self::ResponsibilityExists => "responsibility_exists",
            Self::WorkNotHeld => "work_not_held",
            Self::NotAChild => "not_a_child",
            Self::NotResponsible => "not_responsible",
            Self::ParticipantNotSeated => "participant_not_seated",
            Self::ParticipantExists => "participant_exists",
            Self::ProposalNotFound => "proposal_not_found",
            Self::ProposalNotOpen => "proposal_not_open",
            Self::NotTheDecider => "not_the_decider",
            Self::OutsideDeciderScope => "outside_decider_scope",
            Self::WorkNotUnderResponsibility => "work_not_under_responsibility",
            Self::RulingNotOperative => "ruling_not_operative",
            Self::StaleRegisterVersion { .. } => "stale_register_version",
            Self::NotTheSuccessor => "not_the_successor",
            Self::AuthorityNotLive => "authority_not_live",
            Self::AuthorityNotKnown => "authority_not_known",
            Self::ReplacementTooNarrow => "replacement_too_narrow",
        }
    }
}

/// A refusal of the register service that this mirror does not name: it
/// has no wire form, no code and no message for a caller. A surface answers
/// it as its own fault and says nothing of the reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the register service gave a reason that has no wire form")]
#[non_exhaustive]
pub struct WorkRegisterRefusalNotOnWire;

impl TryFrom<WorkRegisterRefusal> for WireWorkRegisterRefusal {
    type Error = WorkRegisterRefusalNotOnWire;

    /// The caller's form of `refusal`. A refusal a later release adds
    /// before this mirror names it has none.
    fn try_from(refusal: WorkRegisterRefusal) -> Result<Self, Self::Error> {
        Ok(match refusal {
            WorkRegisterRefusal::ActorRequired => Self::ActorRequired,
            WorkRegisterRefusal::ResponsibilityNotFound => Self::ResponsibilityNotFound,
            WorkRegisterRefusal::ResponsibilityExists => Self::ResponsibilityExists,
            WorkRegisterRefusal::WorkNotHeld => Self::WorkNotHeld,
            WorkRegisterRefusal::NotAChild => Self::NotAChild,
            WorkRegisterRefusal::NotResponsible => Self::NotResponsible,
            WorkRegisterRefusal::ParticipantNotSeated => Self::ParticipantNotSeated,
            WorkRegisterRefusal::ParticipantExists => Self::ParticipantExists,
            WorkRegisterRefusal::ProposalNotFound => Self::ProposalNotFound,
            WorkRegisterRefusal::ProposalNotOpen => Self::ProposalNotOpen,
            WorkRegisterRefusal::NotTheDecider => Self::NotTheDecider,
            WorkRegisterRefusal::OutsideDeciderScope => Self::OutsideDeciderScope,
            WorkRegisterRefusal::WorkNotUnderResponsibility => Self::WorkNotUnderResponsibility,
            WorkRegisterRefusal::RulingNotOperative => Self::RulingNotOperative,
            WorkRegisterRefusal::StaleRegisterVersion {
                expected, current, ..
            } => Self::StaleRegisterVersion { expected, current },
            WorkRegisterRefusal::NotTheSuccessor => Self::NotTheSuccessor,
            WorkRegisterRefusal::AuthorityNotLive => Self::AuthorityNotLive,
            WorkRegisterRefusal::AuthorityNotKnown => Self::AuthorityNotKnown,
            WorkRegisterRefusal::ReplacementTooNarrow => Self::ReplacementTooNarrow,
            // Whatever a later release adds until this mirror names it.
            _ => return Err(WorkRegisterRefusalNotOnWire),
        })
    }
}

/// The `data` of a JSON-RPC error that refuses a register call: the
/// refusal as a caller may see it, whose `code` is the stable error code
/// string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkRegisterErrorData {
    /// The refusal.
    pub work_register_refusal: WireWorkRegisterRefusal,
}

impl WorkRegisterErrorData {
    /// The error data that carries `refusal`.
    pub const fn new(refusal: WireWorkRegisterRefusal) -> Self {
        Self {
            work_register_refusal: refusal,
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use meerkat_workgraph::{
        MemoryWorkGraphStore, OfferWorkOrderRequest, ProposedWorkItem, WORK_ORDER_REFUSAL_CODES,
        WORK_REGISTER_REFUSAL_CODES, WorkActor, WorkAdmissionKey, WorkGraphService,
        WorkOrderDesignation, WorkOrderEventKind, WorkOrderFilter, WorkOrderKind, WorkOrderOutcome,
        WorkOrderStanding, WorkOwnerKey,
    };
    use serde_json::json;

    const INCARNATION: &str = "0190a7c8-1111-4222-8333-444455556666";

    /// The one refusal code of the service that is the host's alone.
    const HOST_ONLY_CODE: &str = "authority_not_installed";

    fn member(name: &str, generation: u64) -> Value {
        json!({
            "kind": "local",
            "key": {"kind": "agent", "id": format!("mob/alpha/agent/{name}")},
            "seat": {"mob_incarnation": INCARNATION, "member_generation": generation}
        })
    }

    /// An accepted transfer order as the reviewer (its acceptor) reads it:
    /// the key and digest of its own acceptance, and not of the liaison's
    /// offer.
    fn accepted_transfer_read_json() -> Value {
        json!({
            "id": "order_0001",
            "realm_id": "mob.alpha",
            "namespace": "default",
            "protocol": 1,
            "version": 2,
            "kind": "transfer",
            "offerer": member("liaison", 3),
            "acceptor": member("reviewer", 1),
            "subject": {"item": {"item_id": "work_0001", "item_revision": 8}},
            "terms": {"holder_lease_seconds": 3600},
            "state": "accepted",
            "decisions": [
                {
                    "step": "offer",
                    "input": "offer",
                    "actor": {"party": member("liaison", 3), "source": "mob_member"},
                    "authority": {
                        "kind": "namespace_grant",
                        "realm_id": "mob.alpha",
                        "namespace": "default"
                    },
                    "order_version": 1,
                    "at": "2026-11-24T17:18:00Z"
                },
                {
                    "step": "decision",
                    "input": "accept",
                    "actor": {"party": member("reviewer", 1), "source": "mob_member"},
                    "authority": {"kind": "host_fence", "reference": "declaration/7"},
                    "identity": {"key": "accept-key", "request_digest": "v1:sha256:bb"},
                    "order_version": 2,
                    "item_revision_before": 7,
                    "item_revision_after": 8,
                    "at": "2026-11-24T17:18:30Z"
                }
            ],
            "created_at": "2026-11-24T17:18:00Z",
            "updated_at": "2026-11-24T17:18:30Z",
            "standing": "current"
        })
    }

    /// Both directions against one fixed JSON document.
    fn assert_round_trip<T>(fixed: &Value) -> T
    where
        T: Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let read: T = serde_json::from_value(fixed.clone()).expect("the fixed document reads");
        assert_eq!(
            &serde_json::to_value(&read).expect("the value writes"),
            fixed,
            "the value is written as it was read"
        );
        let again: T = serde_json::from_value(serde_json::to_value(&read).expect("writes"))
            .expect("the written document reads");
        assert_eq!(again, read);
        read
    }

    /// One JSON document of every refusal the service's type names, by
    /// code, with the fields of its variant.
    fn refusal_json(code: &str) -> Value {
        let order = json!("order_0001");
        let item = json!("work_0001");
        let mut fields = match code {
            "not_holder" => json!({"order_id": order, "holder": member("reviewer", 1)}),
            "stale_order_version" => json!({"order_id": order, "expected": 1, "current": 2}),
            "order_state_mismatch" => json!({
                "order_id": order,
                "state": "accepted",
                "version": 2,
                "holder": member("reviewer", 1)
            }),
            "offer_expired" => json!({"order_id": order, "expired_at": "2026-11-24T17:18:30Z"}),
            "item_revision_moved" => json!({"item_id": item, "pinned": 7, "current": 8}),
            "old_owner_mismatch" | "old_owner_lease_expired" | "parent_not_held" => {
                json!({"item_id": item})
            }
            "item_not_transferable" => json!({"item_id": item, "status": "completed"}),
            "order_pending" | "order_held" | "order_close_required" => {
                json!({"item_id": item, "order_id": order})
            }
            "evidence_unknown" => json!({"evidence_id": "evidence-1"}),
            "protocol_unsupported" => json!({"offered": 2, "supported": 1}),
            "counterpart_decides" | "order_not_found" => json!({"order_id": order}),
            "operation_not_served" => json!({"operation": "accept"}),
            _ => json!({}),
        };
        fields["code"] = json!(code);
        fields
    }

    /// `workgraph/orders/get` takes the order id and nothing else.
    #[test]
    fn order_id_params_round_trip_and_refuse_another_field() {
        let params: WorkOrderIdParams = assert_round_trip(&json!({"order_id": "order_0001"}));
        assert_eq!(params.order_id.as_str(), "order_0001");

        for refused in [
            json!({}),
            json!({"order_id": ""}),
            json!({"order_id": " order_0001"}),
            json!({"order_id": "order_0001", "actor": member("liaison", 3)}),
            json!({"order_id": "order_0001", "realm_id": "mob.alpha"}),
        ] {
            assert!(
                serde_json::from_value::<WorkOrderIdParams>(refused.clone()).is_err(),
                "{refused}"
            );
        }
    }

    /// `workgraph/orders/get` answers what a party reads of an order: the
    /// order's fields, how it stood, and its closed vocabularies.
    #[test]
    fn an_order_read_round_trips_with_its_closed_vocabularies() {
        let order: WorkOrderRead = assert_round_trip(&accepted_transfer_read_json());
        assert_eq!(order.state, WorkOrderState::Accepted);
        assert_eq!(order.kind, WorkOrderKind::Transfer);
        assert_eq!(order.standing, WorkOrderStanding::Current);

        // State, kind and the party kind are closed on this side too.
        for (pointer, value) in [
            ("/state", json!("levitating")),
            ("/kind", json!("loan")),
            ("/offerer/kind", json!("stranger")),
        ] {
            let mut altered = accepted_transfer_read_json();
            *altered.pointer_mut(pointer).expect("the field is there") = value;
            assert!(
                serde_json::from_value::<WorkOrderRead>(altered).is_err(),
                "{pointer} takes only a value this release knows"
            );
        }
    }

    /// `workgraph/orders/list` takes the order filter and answers a page.
    #[test]
    fn the_order_filter_and_page_round_trip() {
        let filter: WorkOrderFilter = assert_round_trip(&json!({
            "mine": "acceptor",
            "acceptor": {
                "kind": "local",
                "key": {"kind": "agent", "id": "mob/alpha/agent/reviewer"}
            },
            "item_id": "work_0001",
            "states": ["offered", "accepted"],
            "limit": 25,
            "cursor": "page-2"
        }));
        assert_eq!(filter.limit, Some(25));
        assert_eq!(
            serde_json::to_value(WorkOrderFilter::default()).expect("writes"),
            json!({}),
            "an empty filter is an empty object"
        );
        assert!(
            serde_json::from_value::<WorkOrderFilter>(json!({"offered_by": "liaison"})).is_err(),
            "a filter refuses a field it does not know"
        );

        let page: WorkOrdersResult = assert_round_trip(&json!({
            "orders": [accepted_transfer_read_json()],
            "next_cursor": "page-2"
        }));
        assert_eq!(page.orders.len(), 1);
        assert_eq!(page.next_cursor.as_deref(), Some("page-2"));

        let last: WorkOrdersResult = assert_round_trip(&json!({"orders": []}));
        assert!(last.orders.is_empty());
        assert_eq!(last.next_cursor, None, "the last page names no cursor");
    }

    /// The wire page is made from the service's own read, never from the
    /// stored record: each reader gets the key and digest of the input it
    /// made and of no other party's.
    #[tokio::test]
    async fn the_page_a_party_reads_holds_only_its_own_input_keys() {
        let store = Arc::new(MemoryWorkGraphStore::new());
        let service = WorkGraphService::with_scope(
            store,
            "realm-a",
            meerkat_workgraph::WorkNamespace::default(),
        );
        let actor = |name: &str| {
            WorkActor::host_principal(WorkOwnerKey::principal(name).expect("owner key"))
                .expect("actor")
        };
        let liaison = service.clone().bound_to(actor("liaison"));
        let reviewer = service.clone().bound_to(actor("reviewer"));
        let outsider = service.clone().bound_to(actor("outsider"));

        let offer = OfferWorkOrderRequest::assign(
            WorkOrderDesignation::local(WorkOwnerKey::principal("reviewer").expect("owner key")),
            ProposedWorkItem::new("Write the release notes"),
        );
        let key = WorkAdmissionKey::new("liaison-offer-key").expect("key");
        let outcome = liaison
            .offer_order(offer, key)
            .await
            .expect("the offer commits");
        assert!(
            matches!(outcome, WorkOrderOutcome::Committed { .. }),
            "{outcome:?}"
        );

        let page_of = |service: WorkGraphService| async move {
            let (orders, next_cursor) = service
                .orders_page(WorkOrderFilter::default())
                .await
                .expect("a party lists its orders");
            serde_json::to_value(WorkOrdersResult {
                orders,
                next_cursor,
            })
            .expect("the page writes")
        };
        let as_liaison = page_of(liaison).await;
        let as_reviewer = page_of(reviewer).await;
        let as_outsider = page_of(outsider).await;

        let offer_decision = |page: &Value| page["orders"][0]["decisions"][0].clone();
        assert_eq!(
            offer_decision(&as_liaison)["identity"]["key"],
            json!("liaison-offer-key"),
            "the offerer reads the key of its own offer: {as_liaison}"
        );
        assert_eq!(
            offer_decision(&as_reviewer)["step"],
            json!("offer"),
            "the acceptor reads the same order: {as_reviewer}"
        );
        assert!(
            offer_decision(&as_reviewer).get("identity").is_none(),
            "and neither the key nor the digest of the offerer's input: {as_reviewer}"
        );
        assert!(
            !as_reviewer.to_string().contains("liaison-offer-key"),
            "{as_reviewer}"
        );
        assert_eq!(as_reviewer["orders"][0]["standing"], json!("current"));
        assert_eq!(
            as_outsider,
            json!({"orders": []}),
            "a party of no order reads none"
        );

        // The page reads back as the wire envelope.
        let read: WorkOrdersResult =
            serde_json::from_value(as_reviewer).expect("the page is the wire envelope");
        assert_eq!(read.orders.len(), 1);
    }

    /// Every caller-visible refusal has the service's own wire form, code
    /// for code and field for field, and the wire vocabulary is the
    /// service's vocabulary without the one code that is the host's alone.
    #[test]
    fn the_wire_refusal_mirrors_every_caller_visible_refusal() {
        let visible = WORK_ORDER_REFUSAL_CODES
            .iter()
            .copied()
            .filter(|code| *code != HOST_ONLY_CODE)
            .collect::<Vec<_>>();
        assert_eq!(visible.len(), WORK_ORDER_REFUSAL_CODES.len() - 1);

        for code in &visible {
            let fixed = refusal_json(code);
            let domain: WorkOrderRefusal =
                serde_json::from_value(fixed.clone()).expect("the service's refusal reads");
            assert_eq!(domain.code(), *code);
            let wire = WireWorkOrderRefusal::try_from(domain).expect("a caller may see it");
            assert_eq!(wire.code(), *code);
            assert_eq!(
                serde_json::to_value(&wire).expect("writes"),
                fixed,
                "{code}: the wire form is the service's form"
            );
            let data: WorkOrderErrorData = assert_round_trip(&json!({"work_order_refusal": fixed}));
            assert_eq!(data.work_order_refusal, wire);
        }
        assert!(visible.contains(&"authority_not_live"));
    }

    /// The reason that is the host's alone has no wire form: it converts to
    /// nothing, the wire type does not read its code, and what stands in
    /// for it names neither the code nor the reason.
    #[test]
    fn the_host_only_refusal_has_no_wire_form() {
        assert!(WORK_ORDER_REFUSAL_CODES.contains(&HOST_ONLY_CODE));
        let domain: WorkOrderRefusal =
            serde_json::from_value(json!({"code": HOST_ONLY_CODE})).expect("the service's type");
        let hidden = WireWorkOrderRefusal::try_from(domain).expect_err("no caller sees it");
        let shown = hidden.to_string();
        assert!(!shown.contains("authority"), "{shown}");
        assert!(!shown.contains("installed"), "{shown}");

        for unreadable in [
            json!({"code": HOST_ONLY_CODE}),
            json!({"code": "invented_code"}),
            json!({"code": 7}),
            json!({}),
        ] {
            assert!(
                serde_json::from_value::<WireWorkOrderRefusal>(unreadable.clone()).is_err(),
                "{unreadable}"
            );
            assert!(
                serde_json::from_value::<WorkOrderErrorData>(
                    json!({"work_order_refusal": unreadable})
                )
                .is_err()
            );
        }
    }

    /// The ledger entry's kind is the one order vocabulary the SDKs read
    /// tolerantly; on the wire it is the plain kind name.
    #[test]
    fn the_order_event_kind_is_a_plain_name() {
        assert_eq!(
            serde_json::to_value(WorkOrderEventKind::Accepted).expect("writes"),
            json!("accepted")
        );
    }

    #[test]
    fn register_input_params_are_keyed_and_only_accept_participant_steps() {
        let target = json!({"kind":"local", "key":{"kind":"principal", "id":"editor"}});
        for mut input in [
            json!({"step":"open", "work_id":"work_1"}),
            json!({"step":"delegate", "child_work_id":"work_2", "to":target}),
            json!({"step":"name", "participant":target, "role":"consulted"}),
            json!({"step":"bind_decider", "decider":target, "scope":["release"]}),
            json!({"step":"propose", "question":"Ship?", "scope":["release"]}),
            json!({"step":"answer", "proposal_id":"proposal_1", "text":"Ready"}),
            json!({"step":"rule", "proposal_id":"proposal_1", "verdict":"approved", "statement":"Ship"}),
            json!({"step":"revoke", "ruling_id":"ruling_1", "reason":"Revision changed"}),
            json!({"step":"delete", "ruling_id":"ruling_1", "reason":"Duplicate"}),
            json!({"step":"spend", "ruling_id":"ruling_1", "action_id":"publish_1"}),
            json!({"step":"take_over", "work_id":"work_1"}),
        ] {
            if input["step"] != "open" {
                if input["step"] != "take_over" {
                    input["responsibility_id"] = json!("resp_1");
                }
                let missing = json!({"input_key":"test", "input": input});
                assert!(serde_json::from_value::<WorkRegisterInputParams>(missing).is_err());
                input["expected_version"] = json!(1);
            }
            let request = json!({"input_key":"test", "input": input});
            let _: WorkRegisterInputParams = assert_round_trip(&request);
            for field in ["actor", "grant", "realm_id", "namespace", "seat", "source"] {
                let mut forged = request.clone();
                forged["input"][field] = json!("host");
                assert!(serde_json::from_value::<WorkRegisterInputParams>(forged).is_err());
            }
        }
        let open = json!({"step":"open", "work_id":"work_1"});
        for invalid in [
            json!({"input": open}),
            json!({"input_key":"", "input": open}),
            json!({"input_key":"one", "actor":"host", "input":open}),
            json!({"input_key":"one", "input":{"step":"grant"}}),
            json!({"input_key":"one", "input":{"step":"declare_succession"}}),
        ] {
            assert!(serde_json::from_value::<WorkRegisterInputParams>(invalid).is_err());
        }
    }

    /// `workgraph/register/read` takes the responsibility's id or its work
    /// item and nothing else: no field names a party, a scope or a role.
    #[test]
    fn register_read_params_round_trip_and_refuse_another_field() {
        let by_id: WorkRegisterReadParams =
            assert_round_trip(&json!({"responsibility_id": "resp_0001"}));
        assert_eq!(
            by_id,
            WorkRegisterReadParams::by_responsibility(
                WorkResponsibilityId::new("resp_0001").expect("id")
            )
        );
        let for_work: WorkRegisterReadParams = assert_round_trip(&json!({"work_id": "work_0001"}));
        assert_eq!(
            for_work,
            WorkRegisterReadParams::for_work(WorkItemId::new("work_0001").expect("work id"))
        );

        for refused in [
            json!({"responsibility_id": ""}),
            json!({"responsibility_id": " resp_0001"}),
            json!({"work_id": 7}),
            json!({"work_id": "work_0001", "actor": member("liaison", 3)}),
            json!({"work_id": "work_0001", "reader_role": "decider"}),
            json!({"responsibility_id": "resp_0001", "realm_id": "mob.alpha"}),
            json!({"responsibility_id": "resp_0001", "namespace": "register"}),
        ] {
            assert!(
                serde_json::from_value::<WorkRegisterReadParams>(refused.clone()).is_err(),
                "{refused}"
            );
        }
    }

    /// A stale version as the register service itself refuses it: its
    /// variant cannot be written outside the service's crate.
    async fn stale_register_version() -> WorkRegisterRefusal {
        use meerkat_workgraph::{
            MemoryWorkRegisterStore, WorkOwner, WorkRegisterError, WorkRegisterInput,
            WorkRegisterOutcome, WorkRegisterRequest, WorkRegisterService,
        };

        let graph_store = Arc::new(MemoryWorkGraphStore::new());
        let register = Arc::new(MemoryWorkRegisterStore::beside(graph_store.clone()));
        let key = WorkOwnerKey::principal("liaison").expect("owner key");
        let graph = WorkGraphService::new(graph_store)
            .bound_to(WorkActor::host_principal(key.clone()).expect("actor"));
        let open = graph
            .create(meerkat_workgraph::CreateWorkItemRequest {
                title: "Ship the release".to_string(),
                ..Default::default()
            })
            .await
            .expect("create the item");
        let held = graph
            .claim(meerkat_workgraph::ClaimWorkItemRequest {
                id: open.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: open.revision,
                owner: WorkOwner::new(key.clone()),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .expect("claim the item");
        let service = WorkRegisterService::new(graph, register)
            .bound_to(WorkActor::host_principal(key).expect("actor"));
        let request = |name: &str, input| {
            WorkRegisterRequest::new(WorkAdmissionKey::new(name).expect("key"), input)
        };
        let opened = match service
            .input(request("open", WorkRegisterInput::open(held.id)))
            .await
        {
            Ok(WorkRegisterOutcome::Committed { receipt, .. }) => receipt,
            other => panic!("the open commits: {other:?}"),
        };
        let stale = service
            .input(request(
                "propose-on-a-stale-version",
                WorkRegisterInput::propose(
                    opened.responsibility_id,
                    opened.responsibility_version + 8,
                    meerkat_workgraph::WorkDecisionScope::new([
                        meerkat_workgraph::WorkDecisionTopic::new("release").expect("topic"),
                    ])
                    .expect("scope"),
                    "Ship on Friday?",
                ),
            ))
            .await;
        match stale {
            Err(WorkRegisterError::Refused(refusal)) => refusal,
            other => panic!("an input on another version is refused: {other:?}"),
        }
    }

    /// Every register refusal has the wire form the register tools give
    /// it, code for code: the code alone, and the two versions beside it
    /// for a stale version. The wire vocabulary is the service's, whole.
    #[tokio::test]
    async fn the_register_wire_refusal_mirrors_every_refusal() {
        let stale = stale_register_version().await;
        assert_eq!(stale.code(), "stale_register_version");
        let refusals = [
            WorkRegisterRefusal::ActorRequired,
            WorkRegisterRefusal::ResponsibilityNotFound,
            WorkRegisterRefusal::ResponsibilityExists,
            WorkRegisterRefusal::WorkNotHeld,
            WorkRegisterRefusal::NotAChild,
            WorkRegisterRefusal::NotResponsible,
            WorkRegisterRefusal::ParticipantNotSeated,
            WorkRegisterRefusal::ParticipantExists,
            WorkRegisterRefusal::ProposalNotFound,
            WorkRegisterRefusal::ProposalNotOpen,
            WorkRegisterRefusal::NotTheDecider,
            WorkRegisterRefusal::OutsideDeciderScope,
            WorkRegisterRefusal::WorkNotUnderResponsibility,
            WorkRegisterRefusal::RulingNotOperative,
            stale,
            WorkRegisterRefusal::NotTheSuccessor,
            WorkRegisterRefusal::AuthorityNotLive,
            WorkRegisterRefusal::AuthorityNotKnown,
            WorkRegisterRefusal::ReplacementTooNarrow,
        ];
        let mut mirrored = Vec::new();
        for domain in refusals {
            let code = domain.code();
            let wire = WireWorkRegisterRefusal::try_from(domain).expect("a caller may see it");
            assert_eq!(wire.code(), code);
            let written = serde_json::to_value(&wire).expect("writes");
            if code == "stale_register_version" {
                assert_eq!(written["code"], json!(code));
                assert_eq!(
                    written
                        .as_object()
                        .expect("an object")
                        .keys()
                        .collect::<Vec<_>>(),
                    ["code", "current", "expected"],
                    "{written}"
                );
                assert_eq!(
                    written["expected"].as_u64(),
                    written["current"].as_u64().map(|current| current + 8),
                    "{written}"
                );
            } else {
                assert_eq!(written, json!({"code": code}));
            }
            let data: WorkRegisterErrorData =
                assert_round_trip(&json!({"work_register_refusal": written}));
            assert_eq!(data, WorkRegisterErrorData::new(wire));
            mirrored.push(code);
        }
        assert_eq!(
            mirrored, WORK_REGISTER_REFUSAL_CODES,
            "the mirror names the service's vocabulary, whole and in its order"
        );

        // The code set is closed on the wire: a code the mirror does not
        // name does not read.
        for unreadable in [
            json!({"code": "invented_code"}),
            json!({"code": "authority_not_installed"}),
            json!({"code": 7}),
            json!({}),
        ] {
            assert!(
                serde_json::from_value::<WireWorkRegisterRefusal>(unreadable.clone()).is_err(),
                "{unreadable}"
            );
            assert!(
                serde_json::from_value::<WorkRegisterErrorData>(
                    json!({"work_register_refusal": unreadable})
                )
                .is_err()
            );
        }
    }
}
