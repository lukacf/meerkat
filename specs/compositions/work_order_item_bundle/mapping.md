# work_order_item_bundle Mapping Note

<!-- GENERATED_COVERAGE_START -->
## Generated Coverage
This section is generated from the Rust composition catalog. Do not edit it by hand.

### Composition
- `work_order_item_bundle`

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

### Routes
- `work_order_assign_creates_item`
  - anchors: `work_order_accept_assign_commit`
  - scenarios: `order-accept-moves-the-subject-item`
- `work_order_item_create_binds_admission`
  - anchors: `work_order_accept_assign_commit`
  - scenarios: `order-accept-moves-the-subject-item`
- `work_order_accept_claims_item`
  - anchors: `work_order_accept_assign_commit`, `work_order_accept_transfer_commit`
  - scenarios: `order-accept-moves-the-subject-item`
- `work_order_releases_item`
  - anchors: `work_order_accept_transfer_commit`, `work_order_sever_commit`
  - scenarios: `order-accept-moves-the-subject-item`, `order-sever-releases-the-subject-item`
- `work_order_close_completes_item`
  - anchors: `work_order_close_commit`
  - scenarios: `order-close-closes-the-subject-item`
- `work_order_close_fails_item`
  - anchors: `work_order_close_commit`
  - scenarios: `order-close-closes-the-subject-item`
- `work_order_close_cancels_item`
  - anchors: `work_order_close_commit`
  - scenarios: `order-close-closes-the-subject-item`
- `work_order_item_close_stops_attention`
  - anchors: `work_order_close_commit`
  - scenarios: `order-close-closes-the-subject-item`
- `work_order_stops_attention`
  - anchors: `work_order_accept_transfer_commit`, `work_order_sever_commit`
  - scenarios: `order-accept-moves-the-subject-item`, `order-sever-releases-the-subject-item`

### Scheduler Rules
- `(none)`

### Invariants
- `work_order_assign_creates_item_route_present`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_assign_creates_item_originates_from_its_effect`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_item_create_binds_admission_route_present`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_item_create_binds_admission_originates_from_its_effect`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_accept_claims_item_route_present`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_accept_claims_item_originates_from_its_effect`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_releases_item_route_present`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_releases_item_originates_from_its_effect`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_close_completes_item_route_present`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_close_completes_item_originates_from_its_effect`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_close_fails_item_route_present`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_close_fails_item_originates_from_its_effect`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_close_cancels_item_route_present`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_close_cancels_item_originates_from_its_effect`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_item_close_stops_attention_route_present`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_item_close_stops_attention_originates_from_its_effect`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_stops_attention_route_present`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)
- `work_order_stops_attention_originates_from_its_effect`
  - anchors: (unclaimed)
  - scenarios: (unclaimed)


<!-- GENERATED_COVERAGE_END -->
