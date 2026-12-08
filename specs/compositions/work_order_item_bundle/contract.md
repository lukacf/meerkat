# work_order_item_bundle

_Generated from the Rust composition catalog. Do not edit by hand._

## Machines
- `order`: `WorkOrderLifecycleMachine` @ actor `order_authority`
- `workgraph`: `WorkGraphLifecycleMachine` @ actor `workgraph_authority`
- `attention`: `WorkAttentionLifecycleMachine` @ actor `attention_authority`
- `admission`: `WorkItemAdmissionMachine` @ actor `admission_authority`

## Routes
- `work_order_assign_creates_item`: `order`.`CreateSubjectItem` -> `workgraph`.`CreateOpen` [Immediate]
- `work_order_item_create_binds_admission`: `workgraph`.`Created` -> `admission`.`Bind` [Immediate]
- `work_order_accept_claims_item`: `order`.`ClaimSubjectItem` -> `workgraph`.`Claim` [Immediate]
- `work_order_releases_item`: `order`.`ReleaseSubjectItem` -> `workgraph`.`Release` [Immediate]
- `work_order_close_completes_item`: `order`.`CloseSubjectItemCompleted` -> `workgraph`.`CloseCompleted` [Immediate]
- `work_order_close_fails_item`: `order`.`CloseSubjectItemFailed` -> `workgraph`.`CloseFailed` [Immediate]
- `work_order_close_cancels_item`: `order`.`CloseSubjectItemCancelled` -> `workgraph`.`CloseCancelled` [Immediate]
- `work_order_item_close_stops_attention`: `workgraph`.`Closed` -> `attention`.`Stop` [Immediate]
- `work_order_stops_attention`: `order`.`StopSubjectAttention` -> `attention`.`Stop` [Immediate]

## Target Selectors
- `(none)`

## Driver
- `(none)`

## Transaction Plans
- `transactional_order_accept_moves_item` via `accept_work_order` / `WorkGraphStore::commit_order_step` — an accepted order and what its accept does to the subject item commit together: the order's step, and for an assignment the new item claimed by the acceptor under the holder lease the order's terms state (its Created and Claimed events, its parent edge), for a transfer the item released and claimed at its pinned revision with every running attention binding of it stopped at the revision read; production fan-out applies the stop per binding
- `transactional_order_close_closes_item` via `close_work_order` / `WorkGraphStore::commit_order_step` — a holder's closure and the terminal close of its subject item commit together, with every running attention binding of the item stopped at the revision read; production fan-out applies the stop per binding
- `transactional_order_sever_releases_item` via `sever_work_order` / `WorkGraphStore::commit_order_step` — a sever at a seat end and the release of the gone holder's claim commit together, with every running attention binding of the item stopped at the revision read, while the host's answers are held (`commit_order_step_while` runs this same commit under the hold); production fan-out applies the stop per binding

## Scheduler Rules
- `(none)`

## Structural Requirements
- `work_order_assign_creates_item_route_present` — structural: an accepted assignment creates the item its offer proposed, in the order's own commit and under no admission key of its own (the admission identity is the accept's key)
- `work_order_item_create_binds_admission_route_present` — structural: the item an accepted assignment creates binds its admission identity as every created item does: unkeyed, since the accept's own key is the identity of that commit
- `work_order_accept_claims_item_route_present` — structural: an accepted assignment and an accepted transfer claim the subject item for the acceptor, at the item revision the order names: the created item's first revision, or the revision after the offerer's release
- `work_order_releases_item_route_present` — structural: an accepted transfer releases the offerer's claim and a sever at a seat end releases the gone holder's, at the item revision the order names
- `work_order_close_completes_item_route_present` — structural: a holder's closure that states the work done closes the subject item as completed, at the item revision read with the subject
- `work_order_close_fails_item_route_present` — structural: a holder's closure that states the work failed closes the subject item as failed, at the item revision read with the subject
- `work_order_close_cancels_item_route_present` — structural: a holder's closure that states the work cancelled closes the subject item as cancelled, at the item revision read with the subject
- `work_order_item_close_stops_attention_route_present` — structural: the item's terminal close that an order's closure makes stops the attention bound to the item, as the item service's own close does. An attention Stop has three declared origins across two compositions: (1) a terminal close of the work item (the WorkGraph Closed effect), declared in `workgraph_attention_bundle` as `work_item_close_stops_attention` for the item service's own close and here as `work_order_item_close_stops_attention` for the close an order's commit makes; (2) an order severed at its holder's seat end and (3) an accepted transfer, both declared here as `work_order_stops_attention` (the order's StopSubjectAttention effect). A lapse, an expiry, a decline, a withdrawal, a replacement and a hand-over stop nothing
- `work_order_stops_attention_route_present` — structural: a sever at a seat end and an accepted transfer stop the attention bound to the subject item: it goes with the holder that gave the item up. An attention Stop has three declared origins across two compositions: (1) a terminal close of the work item (the WorkGraph Closed effect), declared in `workgraph_attention_bundle` as `work_item_close_stops_attention` for the item service's own close and here as `work_order_item_close_stops_attention` for the close an order's commit makes; (2) an order severed at its holder's seat end and (3) an accepted transfer, both declared here as `work_order_stops_attention` (the order's StopSubjectAttention effect). A lapse, an expiry, a decline, a withdrawal, a replacement and a hand-over stop nothing

## Behavioral Invariants
- `work_order_assign_creates_item_originates_from_its_effect` — observed provenance: every workgraph CreateOpen that arrives over work_order_assign_creates_item originates from the order CreateSubjectItem effect with the same payload; the check is scoped to this route, so an input of the same kind that arrives over another declared route is judged by that route's own invariant
- `work_order_item_create_binds_admission_originates_from_its_effect` — observed provenance: every admission Bind that arrives over work_order_item_create_binds_admission originates from the workgraph Created effect with the same payload; the check is scoped to this route, so an input of the same kind that arrives over another declared route is judged by that route's own invariant
- `work_order_accept_claims_item_originates_from_its_effect` — observed provenance: every workgraph Claim that arrives over work_order_accept_claims_item originates from the order ClaimSubjectItem effect with the same payload; the check is scoped to this route, so an input of the same kind that arrives over another declared route is judged by that route's own invariant
- `work_order_releases_item_originates_from_its_effect` — observed provenance: every workgraph Release that arrives over work_order_releases_item originates from the order ReleaseSubjectItem effect with the same payload; the check is scoped to this route, so an input of the same kind that arrives over another declared route is judged by that route's own invariant
- `work_order_close_completes_item_originates_from_its_effect` — observed provenance: every workgraph CloseCompleted that arrives over work_order_close_completes_item originates from the order CloseSubjectItemCompleted effect with the same payload; the check is scoped to this route, so an input of the same kind that arrives over another declared route is judged by that route's own invariant
- `work_order_close_fails_item_originates_from_its_effect` — observed provenance: every workgraph CloseFailed that arrives over work_order_close_fails_item originates from the order CloseSubjectItemFailed effect with the same payload; the check is scoped to this route, so an input of the same kind that arrives over another declared route is judged by that route's own invariant
- `work_order_close_cancels_item_originates_from_its_effect` — observed provenance: every workgraph CloseCancelled that arrives over work_order_close_cancels_item originates from the order CloseSubjectItemCancelled effect with the same payload; the check is scoped to this route, so an input of the same kind that arrives over another declared route is judged by that route's own invariant
- `work_order_item_close_stops_attention_originates_from_its_effect` — observed provenance: every attention Stop that arrives over work_order_item_close_stops_attention originates from the workgraph Closed effect with the same payload; the check is scoped to this route, so an input of the same kind that arrives over another declared route is judged by that route's own invariant
- `work_order_stops_attention_originates_from_its_effect` — observed provenance: every attention Stop that arrives over work_order_stops_attention originates from the order StopSubjectAttention effect with the same payload; the check is scoped to this route, so an input of the same kind that arrives over another declared route is judged by that route's own invariant

## Coverage
### Code Anchors
- `work_order_accept_assign_commit` (route `work_order_assign_creates_item`): `crates/meerkat-workgraph/src/order_service.rs` — the order service's accept of an assignment builds the proposed item through the item machine and puts it into the order's one commit, beside the order's step and under the accept's own admission key
- `work_order_accept_transfer_commit` (route `work_order_accept_claims_item`): `crates/meerkat-workgraph/src/order_service.rs` — the order service's accept of a transfer releases the item and claims it for the acceptor through the item machine, at the pinned revision, and stops every running attention binding of the item in the order's one commit
- `work_order_close_commit` (route `work_order_item_close_stops_attention`): `crates/meerkat-workgraph/src/order_service.rs` — the order service's closure closes the subject item through the item machine with the outcome the closure states and stops every running attention binding of the item in the order's one commit
- `work_order_sever_commit` (route `work_order_stops_attention`): `crates/meerkat-workgraph/src/order_service.rs` — the order service's sever at a seat end releases the gone holder's claim through the item machine and stops every running attention binding of the item in the order's one commit, under the host's held answers
- `work_order_item_bundle_schema` (route `work_order_stops_attention`): `crates/meerkat-machine-schema/src/catalog/compositions.rs` — formal composition of one work order with its subject item and the attention bound to it

### Scenarios
- `order-accept-moves-the-subject-item` — an accepted assignment creates the proposed item, which binds its unkeyed admission identity, and claims it for the acceptor; an accepted transfer releases the item, claims it for the acceptor and stops the attention bound to it
- `order-close-closes-the-subject-item` — a holder's closure closes the subject item with the outcome it states, and the item's close stops the attention bound to it
- `order-sever-releases-the-subject-item` — a sever at a seat end releases the gone holder's claim and stops the attention bound to the item; a lapse stops nothing
