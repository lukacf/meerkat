#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    unused_imports
)]

use std::collections::BTreeMap;

use meerkat_machine_schema::catalog::dsl::{
    dsl_meerkat_machine as meerkat_machine, dsl_mob_machine as mob_machine,
    dsl_occurrence_lifecycle_machine as occurrence_lifecycle_machine,
    dsl_schedule_lifecycle_machine as schedule_lifecycle_machine,
    dsl_workgraph_lifecycle_machine as workgraph_lifecycle_machine,
};
use meerkat_machine_schema::identity::{
    ActorId, CompositionDriverId, CompositionId, EffectVariantId, EnumTypeId, EnumVariantId,
    FieldId, InputVariantId, MachineId, MachineInstanceId, NamedTypeId, PhaseId, ProtocolId,
    RouteId, TransitionId,
};
use meerkat_machine_schema::{
    ActorKind, ActorSchema, CommsTrustAuthoritySourceKind, CompositionDriver,
    CompositionDriverRustBinding, CompositionSchema, CompositionSchemaError,
    CompositionStateLimits, CompositionWitness, CompositionWitnessField, CompositionWitnessInput,
    CompositionWitnessState, DriverDispatchRoute, DriverRefusalFieldSource, Expr, MachineInstance,
    Route, RouteBindingSource, RouteDelivery, RouteFieldBinding, RouteTarget, RouteTargetKind,
    RouteVariantId, RustTypeAtom, TypePathStructField, TypeRef, WatchedEffect,
    canonical_composition_coverage_manifests, canonical_composition_schemas,
    canonical_machine_coverage_manifests, canonical_machine_schemas, meerkat_mob_seam_composition,
};

#[test]
fn canonical_machine_registry_contains_kernel_and_perimeter_entries() {
    let names = canonical_machine_schemas()
        .into_iter()
        .map(|schema| schema.machine.as_str().to_owned())
        .collect::<Vec<_>>();

    assert_eq!(
        names,
        vec![
            "MeerkatMachine",
            "MobMachine",
            "ScheduleLifecycleMachine",
            "OccurrenceLifecycleMachine",
            // AuthMachine: per-binding auth lease lifecycle. Added
            // after Phase 1.5-rev was refactored from "absorbed into
            // MeerkatMachine" to "standalone perimeter machine"
            // — auth lifecycle is orthogonal to MeerkatMachine's
            // lifecycle and gets its own canonical machine per
            // dogma §1 "one semantic fact, one owner".
            "AuthMachine",
            "GrantAuthorityMachine",
            // Approval lifecycle owns approval status/result truth.
            "ApprovalLifecycleMachine",
            // Durable decision owns ONE held decision: the hold and its sealed
            // binding, the attested decision bound to the subject digest, the
            // execution permit and the executed fact, expiry, withdrawal and
            // the owed requester notice. Record-scoped and clock-free, so the
            // store persists one machine state per decision.
            "DurableDecisionMachine",
            // Detached jobs own fenced attempt, lease, retry/loss,
            // terminality, and delivery-acknowledgement truth.
            "DetachedJobMachine",
            // Runtime delivery owns stable inbox identity, monotonic feed
            // sequence, and ordered application cursor truth.
            "RuntimeDeliveryMachine",
            // SessionDocument owns per-session session-document lifecycle
            // truth (currently the first-turn region) in its own per-session
            // `Map` registry. Folds the former non-canonical
            // SessionDeferredTurnAuthorityMachine, whose stateless-classifier
            // shape (current_phase passed as input) is replaced by registry
            // state that the machine reads and mutates itself. It also owns the
            // pending-continuation disposition folded from the retired
            // non-canonical PendingContinuationAdmissionMachine.
            "SessionDocumentMachine",
            // SessionTurnAdmission owns the live ephemeral turn-admission
            // lifecycle (Idle/Admitted/Running/Completing/ShuttingDown with a
            // ShuttingDown terminal). Promoted to canonical under LUC-524
            // (P0 Dogma Invariant 1): it is a real multi-phase admission
            // machine, no longer an inline `machine!` without a TLA model.
            "SessionTurnAdmissionMachine",
            // WorkGraph: realm-scoped commitment graph lifecycle,
            // readiness, claim state, and topology validation.
            "WorkGraphLifecycleMachine",
            // An upload owns its reservation, verification, publication and cleanup.
            "FileUploadLifecycleMachine",
            // Work item admission owns one item's exact keyed admission
            // identity and the replay-versus-conflict verdict.
            "WorkItemAdmissionMachine",
            // Work attention owns goal/attention queue lifecycle.
            "WorkAttentionLifecycleMachine",
            // Work execution owns durable Mob Flow realization lifecycle.
            "WorkExecutionLifecycleMachine",
            // Forked participant owns ONE source-owned cross-context fork
            // capability record (issue #159): reservation identity, durable
            // fork activation identity, bounded single-holder attachment
            // admission, revocation, expiry, and cleanup debt. Record-scoped,
            // so the store persists one machine state per capability.
            "ForkedParticipantLifecycleMachine",
            // Temporary council owns ONE cross-context council record (issue
            // #159): request-identity binding, discussion/merge advance,
            // immutable result sealing (executed vs coordinator-interrupted),
            // cleanup settlement versus retained debt, and the recovery-sweep
            // verdict. Record-scoped, so the store persists one machine state
            // per council.
            "TemporaryCouncilLifecycleMachine",
            // Tool grant owns ONE scoped tool grant: issuance against a
            // maximum lifetime, expiry at a supplied clock, revocation before
            // the deadline, and use admission. Record-scoped and clock-free,
            // so the store persists one machine state per grant.
            "ToolGrantLifecycleMachine",
            // Mob store restore owns ONE quarantined persisted mob store:
            // its class, the single re-attempt in flight, and whether a
            // re-attempt released the store. Record-scoped and volatile: the
            // mob-set state holds one machine state per quarantined store in
            // memory, and every restore pass derives them again.
            "MobStoreRestoreLifecycleMachine",
            // The hosted mob set owns the facts about a host's mob set as a
            // whole, which no store's record can hold: how far the pass
            // over the stores from before came, whether a census is owed
            // and complete, whether a host inserts its own handles, and
            // whether every mob is known. Set-scoped and volatile: one
            // machine state per mob set, in memory.
            "MobHostedSetLifecycleMachine",
            // Host store writer fence owns the writer fence of ONE realm:
            // the writer's phase, the token it commits with, the grant it
            // has not installed, the acquires it gave up on, the holder it
            // waits out, and why it stopped or lost the realm. Realm-scoped
            // and volatile, and clock-free: the realm reports time as
            // inputs.
            "HostStoreWriterFenceMachine",
            // Work wait owns ONE wait on a work item: its deadline, its one
            // ending, and the wakes it owes. Record-scoped and clock-free.
            "WorkWaitLifecycleMachine",
            // The continuity witness owns the life of the host's witness of
            // one attention weighing ledger: seated, unseated, what a
            // reading settles and what each bracket changes. Store-scoped;
            // the file witness persists exactly its state.
            "WorkAttentionContinuityWitnessMachine",
            // Work order owns ONE order's lifecycle: who may offer, decide,
            // withdraw, replace, close and sever it, at which version, and
            // on which facts an offer runs out, a holder lapses and a
            // holder whose seat ended is severed. Record-scoped, clock-free
            // and host-free: every input carries the clock reading and the
            // host's answers as raw facts.
            "WorkOrderLifecycleMachine",
            // Work ruling owns ONE proposal of the responsibility register
            // and the ruling on it: who may propose, answer and rule, at
            // which version of the responsibility, on which facts a ruling
            // is made, and that a replaced ruling is kept as superseded.
            // Record-scoped, host-free and store-free: every input carries
            // what the shell read as raw facts.
            "WorkRulingLifecycleMachine",
            // Work responsibility owns ONE responsibility of the register:
            // who opens it, that delegating, naming and recording the
            // decider are the responsible party's alone, on which host
            // answers a party is pinned, a decider recorded and a
            // take-over admitted, and the record's version. Record-scoped,
            // host-free and store-free.
            "WorkResponsibilityLifecycleMachine",
            // Work exchange owns the applied work order exchange declaration
            // of ONE host realm: which rows are in force and at which
            // generation, which are withdrawn or settled, the phases of an
            // apply from its mark to the end of its record's write, what
            // became of the launch's declaration, and the seats an apply
            // marked. Realm-scoped, host-free and store-free: every input
            // carries what the shell read as raw facts.
            "WorkExchangeLifecycleMachine",
            // Work declared rows owns a host's record of declared register
            // rows (decision grants and successions) of ONE host realm:
            // which rows it holds and at which generation, the three ends
            // of a write of it, the rows a write of no known outcome left
            // open, and the image of the record the loads of the host's
            // mobs answer from. Realm-scoped, host-free and store-free:
            // every input carries what the shell read as raw facts.
            "WorkDeclaredRowsLifecycleMachine",
        ]
    );

    for absorbed in [
        "SessionToolVisibilityMachine",
        "PeerDirectoryReachabilityMachine",
        // Pending-continuation was a stateless boundary classifier (single
        // `Ready` phase, `terminal []`, all self-loops). Its
        // `has_effective_pending_boundary` disposition is now a transition in
        // the canonical SessionDocumentMachine (pending-continuation region);
        // the former standalone PendingContinuationAdmissionMachine is deleted
        // and must NOT be canonical.
        "PendingContinuationAdmissionMachine",
        // System-context append/apply/discard decisions and the runtime-steer
        // marker are folded into SessionDocumentMachine's system-context
        // region (LUC-524, P0 Dogma Invariant 1). The former standalone
        // SessionSystemContextAuthorityMachine — a stateless classifier whose
        // real reducer logic was hand-coded in the xtask emitter — is deleted.
        "SessionSystemContextAuthorityMachine",
    ] {
        assert!(
            !names.iter().any(|name| name == absorbed),
            "{absorbed} should be absorbed into canonical kernels, not published separately"
        );
    }
}

/// Anti-regression ratchet (LUC-524, P0 Dogma Invariant 1): a stateless
/// classifier must never be registered as a canonical machine. A classifier
/// has a single phase, an empty `terminal []` set, every transition self-loops
/// back to that phase, and NO per-entity `Map` state field — it owns no
/// lifecycle and no durable registry, it only reduces inputs to a disposition.
/// This is exactly the shape `PendingContinuationAdmissionMachine` had when it
/// was wrongly promoted to canonical; promoting such a reducer makes its
/// conclusion an unproved trusted base relative to the canonical TLA proof.
///
/// Stateful registries are NOT classifiers and remain allowed: e.g.
/// `ApprovalLifecycleMachine` keeps an `approval_statuses: Map<..>` (its
/// per-approval lifecycle lives in the map values), so it has registry state.
#[test]
fn no_canonical_machine_is_a_stateless_classifier() {
    fn contains_map(ty: &TypeRef) -> bool {
        match ty {
            TypeRef::Map(_, _) => true,
            TypeRef::Option(inner) | TypeRef::Set(inner) | TypeRef::Seq(inner) => {
                contains_map(inner)
            }
            _ => false,
        }
    }

    for schema in canonical_machine_schemas() {
        let single_phase = schema.state.phase.variants.len() == 1;
        let no_terminal = schema.state.terminal_phases.is_empty();
        let all_self_loop = schema
            .transitions
            .iter()
            .all(|transition| transition.from.iter().all(|from| *from == transition.to));
        let has_registry_state = schema
            .state
            .fields
            .iter()
            .any(|field| contains_map(&field.ty));

        let is_stateless_classifier =
            single_phase && no_terminal && all_self_loop && !has_registry_state;

        assert!(
            !is_stateless_classifier,
            "{} is a stateless classifier (single phase, empty terminal set, all \
             transitions self-loop, no Map registry state) and must NOT be canonical — \
             fold its decision into the owning canonical machine, or keep it as a \
             non-canonical generated helper revalidated by one",
            schema.machine.as_str()
        );
    }
}

/// Witness-purity ratchet (LUC-524, P0 Dogma Invariant 1): the
/// `SessionPersistenceVersionAuthorityMachine` is a NON-canonical generated
/// WITNESS — a pure fail-closed version decoder. It accepts a persisted
/// version iff it equals the current constant (a pure equality), then returns
/// the current constant; everything else is rejected. There is no legacy
/// default and no stamp lane. It must never silently grow into session
/// lifecycle / per-session authority: that would smuggle a semantic reducer
/// behind a "witness" that no canonical TLA proof covers.
///
/// This ratchet pins the witness to its pure shape so any future edit that adds
/// a per-session `Map` registry, a second lifecycle phase, a non-self-loop
/// transition, or an effect beyond the single pure restore verdict fails loudly
/// and forces an explicit re-classification (fold into a canonical machine, or
/// keep as a witness with a justified ratchet update).
#[test]
fn session_persistence_version_witness_stays_a_pure_version_encoder() {
    use meerkat_machine_schema::catalog::dsl::dsl_session_persistence_version_authority_machine as persistence_version_machine;

    fn contains_map(ty: &TypeRef) -> bool {
        match ty {
            TypeRef::Map(_, _) => true,
            TypeRef::Option(inner) | TypeRef::Set(inner) | TypeRef::Seq(inner) => {
                contains_map(inner)
            }
            _ => false,
        }
    }

    let schema = persistence_version_machine();

    // (1) No per-entity registry state. A version decoder owns only the
    // scalar current version constants — never a per-session `Map`
    // lifecycle registry. This is the structural line between a witness and a
    // canonical per-session authority.
    assert!(
        !schema
            .state
            .fields
            .iter()
            .any(|field| contains_map(&field.ty)),
        "persistence-version witness must own no Map registry state; \
         a per-entity registry means it has grown into session authority and \
         must be folded into a canonical machine"
    );

    // (2) Single lifecycle phase with an empty terminal set and every
    // transition self-looping: no lifecycle progression, no terminality. A
    // pure decoder has no states to move between.
    assert_eq!(
        schema.state.phase.variants.len(),
        1,
        "persistence-version witness must stay single-phase (no lifecycle)"
    );
    assert!(
        schema.state.terminal_phases.is_empty(),
        "persistence-version witness must own no terminal phases (no lifecycle)"
    );
    assert!(
        schema
            .transitions
            .iter()
            .all(|transition| transition.from.iter().all(|from| *from == transition.to)),
        "persistence-version witness transitions must all self-loop (no lifecycle progression)"
    );

    // (3) The emitted decision set is EXACTLY the single pure version verdict:
    // an equality-checked, fail-closed restore. No stamp, admission, mint, or
    // lifecycle effect may appear — a re-grown stamp/legacy lane or any other
    // effect is a facts->conclusion reduction that belongs in a canonical
    // machine.
    let effect_names = schema
        .effects
        .variants
        .iter()
        .map(|variant| variant.name.as_str().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(
        effect_names,
        vec!["VersionRestoreAuthorized".to_string()],
        "persistence-version witness must emit only the single pure version verdict \
         (equality-checked fail-closed restore); any other effect is a \
         semantic reduction that must move to a canonical machine"
    );
}

/// Witness-purity ratchet (LUC-524, P0 Dogma Invariant 1): the
/// `auth_lease_durable_lifecycle_marker` relation
/// (`marker_relation_for_tokens_and_snapshot`) is a NON-canonical generated
/// WITNESS — a pure ordering/equality comparison between the durably-persisted
/// credential marker and the live AuthMachine `AuthLeaseSnapshot` projection. It
/// answers exactly one mechanical question: "is the persisted marker equal-to /
/// newer-than / staler-than / unrelated-to the live credential projection?"
/// (a tuple `Ord`/`Eq` over `(token_key, expires_at, generation,
/// credential_published_at_millis)`, with two more scalar inputs from the
/// snapshot: `adopted_marker_generation`, the generation the lease records for
/// its publication's marker, which the marker's generation is compared with
/// when present, and `released_publication_at_millis`, the publication time a
/// lease without a credential withdrew, which a record must be strictly later
/// than). The admission POLICY lives in the
/// resolver (`meerkat-auth-core::resolver`), which maps `Matches` → proceed and
/// `{TokenNewer, TokenStale, Invalid}` → stale-credential rejection. The witness
/// never mints a lease fact, never advances any lifecycle, and never decides
/// allow/reject itself.
///
/// This relation CANNOT be folded into the canonical `AuthMachine`: AuthMachine's
/// generated authority is emitted into `meerkat-runtime`
/// (`AUTH_MACHINE_PRODUCTION_RUST_CRATE`), but the sole consumer
/// `meerkat-auth-core` sits BELOW runtime (runtime depends on auth-core; auth-core
/// has runtime only as a dev-dependency). Folding would create the dependency
/// cycle `meerkat-auth-core -> meerkat-runtime -> meerkat-auth-core`. Because the
/// relation is genuinely pure, keeping it as a generated witness is the correct
/// resolution — this ratchet pins it to that pure shape.
///
/// Any future edit that adds a NON-pure relation variant (an admission/mint/
/// lifecycle verdict instead of a pure comparison), attaches owner feedback
/// inputs (turning publication into a closure-bearing lifecycle handoff), or
/// changes the closure policy off `PublicationOnly` fails loudly and forces an
/// explicit re-classification (fold into a canonical machine if layering ever
/// permits, or justify a ratchet update for a still-pure relation).
#[test]
fn auth_lease_durable_marker_witness_stays_a_pure_ordering_relation() {
    use meerkat_machine_schema::catalog::auth_lease_bundle_composition;
    use meerkat_machine_schema::{ClosurePolicy, DurableMarkerRelationProtocol};

    let composition = auth_lease_bundle_composition();

    // Exactly one durable-marker handoff protocol in this composition, matching
    // the single-protocol contract the codegen (`auth_lease_durable_marker_contract`)
    // enforces. If a second durable marker appears, the witness shape and the
    // generated emitter assumptions both need re-review.
    let markers: Vec<_> = composition
        .handoff_protocols
        .iter()
        .filter_map(|protocol| protocol.durable_marker.as_ref().map(|m| (protocol, m)))
        .collect();
    assert_eq!(
        markers.len(),
        1,
        "auth_lease_bundle must own exactly one durable-marker witness protocol"
    );
    let (protocol, marker) = markers[0];

    // (1) The relation is the single PURE-COMPARISON variant. The
    // `DurableMarkerRelationProtocol` enum must not grow an admission/mint/
    // lifecycle relation that would turn the witness into a facts->conclusion
    // reducer; and this protocol must select that pure-comparison variant.
    match marker.relation {
        DurableMarkerRelationProtocol::AuthLeaseCredentialPublication => {}
    }
    // Pin the enum to a single variant. A new variant is the smell of a
    // semantic relation being smuggled in; adding one must be a deliberate,
    // reviewed act that updates this ratchet.
    let relation_variants = [DurableMarkerRelationProtocol::AuthLeaseCredentialPublication];
    assert_eq!(
        relation_variants.len(),
        1,
        "DurableMarkerRelationProtocol must stay a single pure ordering/equality \
         relation; a new variant is a candidate semantic reducer that must be \
         re-classified, not silently emitted as a witness"
    );

    // (2) The witness compares EXACTLY the four pure scalar fields plus the
    // three opaque identity-key fields, and reads two more scalar inputs from
    // the lease snapshot: `adopted_marker_generation` (the generation compared
    // with the marker's when the lease records one) and
    // `released_publication_at_millis` (the bound a record's publication time
    // must exceed while the lease holds no credential). Nothing richer. Each
    // marker scalar binds to a real producer obligation field (the codegen
    // re-validates this too). A pure comparison witness owns no other inputs,
    // so it cannot grow into a reducer that folds additional facts into a
    // conclusion.
    for (label, binding) in [
        ("phase", &marker.phase),
        ("expires_at", &marker.expires_at),
        ("generation", &marker.generation),
        (
            "credential_published_at_millis",
            &marker.credential_published_at_millis,
        ),
    ] {
        assert!(
            protocol
                .obligation_fields
                .contains(&binding.obligation_field),
            "durable marker field `{label}` must bind to a real producer obligation \
             field carried by protocol `{}`",
            protocol.name.as_str()
        );
    }
    // Identity fields are opaque key components, never comparison inputs.
    assert!(
        !marker.realm_field.is_empty()
            && !marker.binding_field.is_empty()
            && !marker.profile_field.is_empty(),
        "durable marker must carry the three opaque identity-key fields (realm, \
         binding, profile) used only for token-key equality"
    );

    // (3) Publication-only closure with NO owner feedback inputs. A durable
    // marker that gained feedback inputs or a closure policy requiring
    // acknowledgement would be participating in a lifecycle handoff, not merely
    // stamping a comparable fact — i.e. it would have become a lifecycle
    // authority. Keep it a one-way pure publication.
    assert_eq!(
        protocol.closure_policy,
        ClosurePolicy::PublicationOnly,
        "durable-marker witness protocol must stay PublicationOnly; a closure \
         policy requiring acknowledgement means it drives lifecycle, not a pure \
         comparable fact"
    );
    assert!(
        protocol.allowed_feedback_inputs.is_empty(),
        "durable-marker witness protocol must carry no owner feedback inputs; \
         feedback inputs make it a lifecycle handoff rather than a pure \
         publication a consumer compares"
    );
}

#[test]
fn workgraph_machine_state_wire_retains_topology_projection_fields() {
    let value = serde_json::json!({
        "lifecycle_phase": "open",
        "revision": 1,
        "unresolved_blocker_count": 0,
        "topology_item_keys": [],
        "claim_owner_key": null,
        "claimed_at_utc_ms": null,
        "lease_expires_at_utc_ms": null,
        "due_at_utc_ms": null,
        "not_before_utc_ms": null,
        "snoozed_until_utc_ms": null,
        "terminal_at_utc_ms": null,
        "evidence_count": 0
    });

    let state = serde_json::from_value::<
        meerkat_machine_schema::catalog::dsl::workgraph_lifecycle::WorkGraphLifecycleMachineState,
    >(value)
    .expect("mainline WorkGraph topology projection fields must deserialize");

    assert_eq!(state.unresolved_blocker_count, 0);
    assert!(state.topology_item_keys.is_empty());
}

#[test]
fn workgraph_refresh_eligibility_input_uses_scalar_unresolved_blocker_count() {
    let schema = workgraph_lifecycle_machine();
    let refresh = schema
        .inputs
        .variants
        .iter()
        .find(|variant| variant.name.as_str() == "RefreshEligibility")
        .expect("RefreshEligibility input");

    let field_names = refresh
        .fields
        .iter()
        .map(|field| field.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(field_names, vec!["unresolved_blocker_count"]);

    assert_eq!(refresh.fields[0].ty, TypeRef::U64);
}

#[test]
fn external_tool_surface_failure_cause_fields_are_typed() {
    let schema = meerkat_machine();
    let cause_ty = TypeRef::Enum(
        EnumTypeId::parse("ExternalToolSurfaceFailureCause").expect("valid enum type"),
    );

    let pending_failed = schema
        .inputs
        .variants
        .iter()
        .find(|variant| variant.name.as_str() == "SurfaceMarkPendingFailed")
        .expect("SurfaceMarkPendingFailed input");
    assert_eq!(
        pending_failed
            .field_named("cause")
            .expect("typed failure cause field")
            .ty,
        cause_ty
    );
    assert!(
        pending_failed.field_named("reason").is_err(),
        "pending failure cause must not remain a string-shaped reason field"
    );

    let reject_surface_call = schema
        .effects
        .variants
        .iter()
        .find(|variant| variant.name.as_str() == "RejectSurfaceCall")
        .expect("RejectSurfaceCall effect");
    assert_eq!(
        reject_surface_call
            .field_named("cause")
            .expect("typed rejection cause field")
            .ty,
        cause_ty
    );
    assert!(
        reject_surface_call.field_named("reason").is_err(),
        "surface call rejection cause must not remain a string-shaped reason field"
    );

    let emit_external_tool_delta = schema
        .effects
        .variants
        .iter()
        .find(|variant| variant.name.as_str() == "EmitExternalToolDelta")
        .expect("EmitExternalToolDelta effect");
    assert_eq!(
        emit_external_tool_delta
            .field_named("cause")
            .expect("typed lifecycle failure cause field")
            .ty,
        TypeRef::Option(Box::new(cause_ty))
    );
    assert!(
        emit_external_tool_delta.field_named("reason").is_err(),
        "lifecycle failure cause must not remain a string-shaped reason field"
    );
}

#[test]
fn canonical_composition_registry_contains_kernel_seam_and_schedule_perimeter_entries() {
    let names = canonical_composition_schemas()
        .into_iter()
        .map(|schema| schema.name.as_str().to_owned())
        .collect::<Vec<_>>();

    assert_eq!(
        names,
        vec![
            "meerkat_mob_seam",
            "job_runtime_delivery",
            "schedule_bundle",
            "schedule_runtime_bundle",
            "schedule_mob_bundle",
            "adaptive_mob_bundle",
            "auth_lease_bundle",
            "workgraph_attention_bundle",
            "workgraph_flow_bundle",
            "work_order_item_bundle",
        ]
    );
}

#[test]
fn canonical_machine_registry_is_individually_valid() {
    for schema in canonical_machine_schemas() {
        assert_eq!(
            schema.validate(),
            Ok(()),
            "machine {} should validate",
            schema.machine
        );
    }
}

#[test]
fn peer_ingress_lifecycle_subject_signal_carries_candidate_not_selected_subject() {
    let schema = meerkat_machine();
    let signal = schema
        .signals
        .variant_named("ClassifyExternalEnvelope")
        .expect("ClassifyExternalEnvelope signal");
    let fields = signal
        .fields
        .iter()
        .map(|field| field.name.as_str())
        .collect::<Vec<_>>();

    assert!(
        fields.contains(&"from_peer"),
        "fallback peer identity should remain a typed input fact"
    );
    assert!(
        fields.contains(&"from_peer_id"),
        "canonical sender peer id must cross the machine signal seam as a typed fact"
    );
    assert!(
        fields.contains(&"lifecycle_peer_param"),
        "machine should receive the parsed lifecycle peer parameter candidate"
    );
    assert!(
        !fields.contains(&"lifecycle_peer"),
        "preselected lifecycle subjects must not cross the machine signal seam"
    );
}

#[test]
fn meerkat_deferred_tool_witness_named_type_is_structural_authority() {
    let schema = meerkat_machine();
    let witness_type = NamedTypeId::parse("ToolVisibilityWitness").expect("named type");
    let binding = schema
        .named_type_binding(&witness_type)
        .expect("ToolVisibilityWitness binding");

    assert_eq!(
        binding.rust,
        RustTypeAtom::TypePathFieldPresenceSet {
            path: "crate::catalog::dsl::meerkat_machine::ToolVisibilityWitness".to_string(),
            fields: vec![FieldId::parse("last_seen_provenance").expect("field")],
        },
        "deferred-tool authority must be bound to the typed provenance witness projection, not String and not a shadow owner key"
    );

    let provenance_type = NamedTypeId::parse("ToolProvenance").expect("named type");
    let provenance_binding = schema
        .named_type_binding(&provenance_type)
        .expect("ToolProvenance binding");

    assert_eq!(
        provenance_binding.rust,
        RustTypeAtom::TypePathStruct {
            path: "crate::catalog::dsl::meerkat_machine::ToolProvenance".to_string(),
            fields: vec![
                TypePathStructField::named("kind", "ToolSourceKind"),
                TypePathStructField::string("source_id"),
            ],
        },
        "nested provenance authority must be a typed structural binding, not a String fallback"
    );
}

#[test]
fn canonical_composition_registry_is_individually_valid() {
    let canonical_machines = canonical_machine_schemas();
    let canonical_machine_refs = canonical_machines.iter().collect::<Vec<_>>();

    for schema in canonical_composition_schemas() {
        assert_eq!(
            schema.validate_against(&canonical_machine_refs),
            Ok(()),
            "composition {} should validate against the canonical machine set",
            schema.name
        );
    }
}

#[test]
fn kernel_seam_rejects_type_mismatched_route_binding() {
    let meerkat = meerkat_machine();
    let mob = mob_machine();
    let mut composition = meerkat_mob_seam_composition();
    let route_idx = composition
        .routes
        .iter()
        .position(|route| route.name.as_str() == "binding_request_reaches_meerkat");
    assert!(route_idx.is_some(), "binding request route");
    let Some(route_idx) = route_idx else {
        return;
    };
    let route = &mut composition.routes[route_idx];
    let generation_binding_idx = route
        .bindings
        .iter()
        .position(|binding| binding.to_field.as_str() == "generation");
    assert!(generation_binding_idx.is_some(), "generation binding");
    let Some(generation_binding_idx) = generation_binding_idx else {
        return;
    };
    let generation_binding = &mut route.bindings[generation_binding_idx];
    generation_binding.source = meerkat_machine_schema::RouteBindingSource::Field {
        from_field: FieldId::parse("fence_token").expect("valid from_field"),
        allow_named_alias: false,
    };

    let result = composition.validate_against(&[&meerkat, &mob]);
    assert!(matches!(
        result,
        Err(CompositionSchemaError::RouteFieldTypeMismatch { .. }
            | CompositionSchemaError::MachineSchema(_))
    ));
}

#[test]
fn kernel_seam_rejects_zero_named_domain_override() {
    let mut composition = meerkat_mob_seam_composition();
    composition.deep_domain_overrides = BTreeMap::from([("WorkIdValues".into(), 0)]);

    let result = composition.validate();
    assert!(matches!(
        result,
        Err(CompositionSchemaError::InvalidNamedDomainCardinality { .. })
    ));
}

#[test]
fn composition_schema_rejects_divergent_named_type_bindings_across_machines() {
    let meerkat = meerkat_machine();
    let mut mob = mob_machine();
    let binding_name = NamedTypeId::parse("AgentRuntimeId").expect("named type");
    let binding = mob
        .named_types
        .iter_mut()
        .find(|binding| binding.name == binding_name)
        .expect("MobMachine AgentRuntimeId binding");
    binding.rust = RustTypeAtom::U64;

    let result = meerkat_mob_seam_composition().validate_against(&[&meerkat, &mob]);

    match result {
        Err(CompositionSchemaError::ConflictingNamedTypeBinding {
            name,
            first_machine,
            first_rust,
            second_machine,
            second_rust,
        }) => {
            assert_eq!(name, "AgentRuntimeId");
            assert_eq!(first_machine, "MeerkatMachine");
            assert_eq!(first_rust, RustTypeAtom::String);
            assert_eq!(second_machine, "MobMachine");
            assert_eq!(second_rust, RustTypeAtom::U64);
        }
        other => panic!(
            "composition validation must reject divergent machine-owned named-type bindings, got {other:?}"
        ),
    }
}

#[test]
fn mob_refusal_closure_fails_closed_without_stable_consumer_code() {
    let meerkat = meerkat_machine();
    let mob = mob_machine();
    let mut composition = meerkat_mob_seam_composition();
    let closure = composition
        .driver
        .as_mut()
        .expect("mob seam driver")
        .refusal_closures
        .iter_mut()
        .find(|closure| closure.dispatch_route.as_str() == "work_request_reaches_meerkat")
        .expect("ingress refusal closure");
    closure
        .field_bindings
        .retain(|binding| binding.source != DriverRefusalFieldSource::ConsumerErrorCode);

    let result = composition.validate_against(&[&meerkat, &mob]);
    assert!(
        matches!(
            result,
            Err(CompositionSchemaError::InvalidCompositionDriverBinding { ref detail, .. })
                if detail.contains("refusal_code")
        ),
        "missing stable refusal code must invalidate the composition, got {result:?}"
    );
}

#[test]
fn schedule_and_occurrence_machines_stay_in_canonical_coverage_manifests() {
    let machine_names = canonical_machine_schemas()
        .into_iter()
        .map(|schema| schema.machine.as_str().to_owned())
        .collect::<Vec<_>>();
    let coverage_names = canonical_machine_coverage_manifests()
        .into_iter()
        .map(|manifest| manifest.machine.as_str().to_owned())
        .collect::<Vec<_>>();

    for name in [
        schedule_lifecycle_machine().machine,
        occurrence_lifecycle_machine().machine,
    ] {
        assert!(
            machine_names
                .iter()
                .any(|machine| machine.as_str() == name.as_str()),
            "{name} should remain canonical"
        );
        assert!(
            coverage_names
                .iter()
                .any(|machine| machine.as_str() == name.as_str()),
            "{name} should retain coverage metadata"
        );
    }
}

#[test]
fn occurrence_lifecycle_schema_stays_on_the_v0_8_14_wire_version() {
    let schema = occurrence_lifecycle_machine();
    assert_eq!(
        schema.version, 9,
        "0.8.15 delivery-identity work must not change the persisted occurrence schema; any future version bump requires migrate-or-replan support first"
    );
}

#[test]
fn kernel_seam_retains_coverage_metadata() {
    let coverage_names = canonical_composition_coverage_manifests()
        .into_iter()
        .map(|manifest| manifest.composition.as_str().to_owned())
        .collect::<Vec<_>>();

    assert_eq!(
        coverage_names,
        vec![
            "meerkat_mob_seam",
            "job_runtime_delivery",
            "schedule_bundle",
            "schedule_runtime_bundle",
            "schedule_mob_bundle",
            "adaptive_mob_bundle",
            "auth_lease_bundle",
            "workgraph_attention_bundle",
            "workgraph_flow_bundle",
            "work_order_item_bundle",
        ]
    );
}

#[test]
fn meerkat_machine_absorbs_runtime_ingress_turn_tool_and_peer_domains() {
    let schema = meerkat_machine();
    let input_names = schema
        .inputs
        .variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect::<Vec<_>>();
    let signal_names = schema
        .signals
        .variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect::<Vec<_>>();
    let effect_names = schema
        .effects
        .variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect::<Vec<_>>();

    for required in [
        "EnsureSessionWithExecutor",
        "SetSilentIntents",
        "Ingest",
        "PublishEvent",
        "AcceptWithCompletion",
        "AcceptWithoutWake",
        "Prepare",
        "Commit",
        "Fail",
        "StartConversationRun",
        "InterruptCurrentRun",
        "CancelAfterBoundary",
        "ReconfigureSessionLlmIdentity",
        "ResolvePeerIngressReceive",
        "ResolvePeerIngressDequeue",
        "StagePersistentFilter",
        "RequestDeferredTools",
        "SurfaceStageAdd",
        "SurfaceStageRemove",
        "SurfaceStageReload",
        "SurfaceSetRemovalTimeout",
        "SurfaceMarkPendingSucceeded",
        "SurfaceMarkPendingFailed",
        "SurfaceSnapshotAligned",
    ] {
        assert!(
            input_names.iter().any(|name| name == &required),
            "MeerkatMachine should absorb input {required}"
        );
    }

    for required in [
        "EnsureDrainRunning",
        "ClassifyExternalEnvelope",
        "ClassifyPlainEvent",
    ] {
        assert!(
            signal_names.iter().any(|name| name == &required),
            "MeerkatMachine should absorb signal {required}"
        );
    }

    for required in [
        "ResolveAdmission",
        "SubmitAdmittedIngressEffect",
        "SubmitRunPrimitive",
        "PostAdmissionSignal",
        "SubmitOpEvent",
        "PeerIngressClassified",
        "PeerIngressReceiveResolved",
        "PeerIngressDequeueResolved",
        "SpawnDrainTask",
        "EmitExternalToolDelta",
        "CommittedVisibleSetPublished",
    ] {
        assert!(
            effect_names.iter().any(|name| name == &required),
            "MeerkatMachine should absorb effect {required}"
        );
    }
}

#[test]
fn meerkat_machine_merges_turn_admission_tool_visibility_and_peer_directory_state() {
    let schema = meerkat_machine();
    let field_names = schema
        .state
        .fields
        .iter()
        .map(|field| field.name.as_str())
        .collect::<Vec<_>>();
    let transition_names = schema
        .transitions
        .iter()
        .map(|transition| transition.name.as_str())
        .collect::<Vec<_>>();
    let effect_names = schema
        .effects
        .variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect::<Vec<_>>();

    for required in ["current_run_id", "silent_intent_overrides"] {
        assert!(
            field_names.iter().any(|name| name == &required),
            "MeerkatMachine state should retain absorbed field {required}"
        );
    }

    for required in [
        "InterruptCurrentRun",
        "CancelAfterBoundary",
        "SetPeerIngressContextAttached",
        "SetPeerIngressContextRunning",
        "NotifyDrainExitedAttached",
        "NotifyDrainExitedRunning",
        "EnsureDrainRunningAttached",
        "EnsureDrainRunningRunning",
        "AcceptWithCompletionIdleQueuedPassive",
        "AcceptWithCompletionIdleQueuedWakeIfIdle",
        "AcceptWithCompletionAttachedQueuedPassive",
        "AcceptWithCompletionAttachedQueuedWakeIfIdle",
        "AcceptWithCompletionAttachedImmediate",
        "AcceptWithCompletionRunningQueuedPassive",
        "AcceptWithCompletionRunningQueuedWakeIfIdle",
        "AcceptWithCompletionRunningInterruptYielding",
        "AcceptWithCompletionRunningImmediate",
        "AcceptWithoutWakeAttached",
        "AcceptWithoutWakeRunning",
        "ClassifyExternalEnvelopeRequestPeerAddedIdle",
        "ClassifyExternalEnvelopeRequestPeerRetiredIdle",
        "ClassifyExternalEnvelopeRequestPeerRetiredRetired",
        "ClassifyExternalEnvelopeRequestPeerRetiredStopped",
        "ClassifyExternalEnvelopeRequestPeerUnwiredIdle",
        "ClassifyExternalEnvelopeRequestPeerUnwiredRetired",
        "ClassifyExternalEnvelopeRequestPeerUnwiredStopped",
        "ClassifyExternalEnvelopeLifecycleAddedIdle",
        "ClassifyExternalEnvelopeLifecycleRetiredIdle",
        "ClassifyExternalEnvelopeLifecycleRetiredRetired",
        "ClassifyExternalEnvelopeLifecycleRetiredStopped",
        "ClassifyExternalEnvelopeLifecycleUnwiredIdle",
        "ClassifyExternalEnvelopeLifecycleUnwiredRetired",
        "ClassifyExternalEnvelopeLifecycleUnwiredStopped",
        "IngestAttached",
        "IngestRunning",
        "PublishEventAttached",
        "PublishEventRunning",
        "ReconfigureSessionLlmIdentityAttached",
        "ReconfigureSessionLlmIdentityRunning",
        "StagePersistentFilterAttached",
        "StagePersistentFilterRunning",
        "RequestDeferredToolsAttached",
        "RequestDeferredToolsRunning",
        "BoundaryAppliedPublish",
        "SurfaceStageAddIdle",
        "SurfaceStageAddAttached",
        "SurfaceStageAddRunning",
        "SurfaceStageRemoveIdle",
        "SurfaceStageRemoveAttached",
        "SurfaceStageRemoveRunning",
        "SurfaceSetRemovalTimeoutIdle",
        "SurfaceSetRemovalTimeoutAttached",
        "SurfaceSetRemovalTimeoutRunning",
        "SurfaceStageReloadIdle",
        "SurfaceStageReloadAttached",
        "SurfaceStageReloadRunning",
        "SurfaceApplyBoundaryAddIdle",
        "SurfaceApplyBoundaryAddAttached",
        "SurfaceApplyBoundaryAddRunning",
        "SurfaceApplyBoundaryReloadIdle",
        "SurfaceApplyBoundaryReloadAttached",
        "SurfaceApplyBoundaryReloadRunning",
        "SurfaceApplyBoundaryRemoveDrainingIdle",
        "SurfaceApplyBoundaryRemoveDrainingAttached",
        "SurfaceApplyBoundaryRemoveDrainingRunning",
        "SurfaceApplyBoundaryRemoveNoopIdle",
        "SurfaceApplyBoundaryRemoveNoopAttached",
        "SurfaceApplyBoundaryRemoveNoopRunning",
        "SurfaceMarkPendingSucceededAddIdle",
        "SurfaceMarkPendingSucceededAddAttached",
        "SurfaceMarkPendingSucceededAddRunning",
        "SurfaceMarkPendingSucceededReloadIdle",
        "SurfaceMarkPendingSucceededReloadAttached",
        "SurfaceMarkPendingSucceededReloadRunning",
        "SurfaceFinalizeRemovalCleanIdle",
        "SurfaceFinalizeRemovalCleanAttached",
        "SurfaceFinalizeRemovalCleanRunning",
        "PublishCommittedVisibleSetAttached",
        "PublishCommittedVisibleSetRunning",
    ] {
        assert!(
            transition_names.iter().any(|name| name == &required),
            "MeerkatMachine should expose absorbed transition {required}"
        );
    }

    for required in [
        "WakeInterrupt",
        "PostAdmissionSignal",
        "CommittedVisibleSetPublished",
    ] {
        assert!(
            effect_names.iter().any(|name| name == &required),
            "MeerkatMachine should retain absorbed effect {required}"
        );
    }
}

/// A queued admission plan's `wake_if_idle` fact remains authoritative when
/// the acceptance transition runs. Peer-response progress deliberately emits
/// `false`; collapsing Idle/Attached onto an unconditional wake makes the
/// runtime loop race later lifecycle commands despite the no-wake plan.
#[test]
fn queued_accept_with_completion_respects_wake_if_idle_in_quiescent_phases() {
    fn wake_guard(transition: &meerkat_machine_schema::TransitionSchema) -> Option<&Expr> {
        transition
            .guards
            .iter()
            .find(|guard| guard.name == "wake_if_idle")
            .map(|guard| &guard.expr)
    }

    let schema = meerkat_machine();

    for (phase, passive_name, waking_name) in [
        (
            "Idle",
            "AcceptWithCompletionIdleQueuedPassive",
            "AcceptWithCompletionIdleQueuedWakeIfIdle",
        ),
        (
            "Attached",
            "AcceptWithCompletionAttachedQueuedPassive",
            "AcceptWithCompletionAttachedQueuedWakeIfIdle",
        ),
    ] {
        let passive_guard = Expr::Eq(
            Box::new(Expr::Binding("wake_if_idle".to_string())),
            Box::new(Expr::Bool(false)),
        );
        let waking_guard = Expr::Eq(
            Box::new(Expr::Binding("wake_if_idle".to_string())),
            Box::new(Expr::Bool(true)),
        );
        let passive = schema
            .transitions
            .iter()
            .find(|transition| transition.name.as_str() == passive_name)
            .unwrap_or_else(|| panic!("missing {phase} passive queued acceptance"));
        let waking = schema
            .transitions
            .iter()
            .find(|transition| transition.name.as_str() == waking_name)
            .unwrap_or_else(|| panic!("missing {phase} waking queued acceptance"));

        assert_eq!(
            wake_guard(passive),
            Some(&passive_guard),
            "{phase} passive acceptance must require wake_if_idle=false"
        );
        assert_eq!(
            wake_guard(waking),
            Some(&waking_guard),
            "{phase} waking acceptance must require wake_if_idle=true"
        );
        assert!(
            passive
                .emit
                .iter()
                .all(|effect| effect.variant.as_str() != "PostAdmissionSignal"),
            "{phase} passive acceptance must not wake the runtime loop"
        );
        assert!(
            waking
                .emit
                .iter()
                .any(|effect| effect.variant.as_str() == "PostAdmissionSignal"),
            "{phase} waking acceptance must emit the runtime-loop signal"
        );
    }
}

#[test]
fn mob_machine_absorbs_flow_orchestrator_runtime_bridge_and_public_command_domains() {
    let schema = mob_machine();
    let input_names = schema
        .inputs
        .variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect::<Vec<_>>();
    let signal_names = schema
        .signals
        .variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect::<Vec<_>>();
    let effect_names = schema
        .effects
        .variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect::<Vec<_>>();

    for required in [
        "RunFlow",
        "CancelFlow",
        "CancelWork",
        "CancelAllWork",
        // D-wire-handler (#26): DSL inputs are pair-valued
        // (`WireMembers`/`UnwireMembers` taking a `WiringEdge`), not
        // per-member. The `MobMachineCommand::Wire`/`Unwire` shell
        // commands forward to these inputs after normalizing
        // `(local, target)` into an edge.
        "WireMembers",
        "UnwireMembers",
        "SubmitWork",
        "SubscribeMobEvents",
    ] {
        assert!(
            input_names.iter().any(|name| name == &required),
            "MobMachine should absorb input {required}"
        );
    }

    for required in ["StageSpawn", "CreateRun"] {
        assert!(
            signal_names.iter().any(|name| name == &required),
            "MobMachine should absorb signal {required}"
        );
    }

    for required in ["EmitFlowRunNotice", "NotifyCoordinator"] {
        assert!(
            effect_names.iter().any(|name| name == &required),
            "MobMachine should absorb effect {required}"
        );
    }
}

#[test]
fn mob_machine_merges_flow_wiring_and_runtime_bridge_state() {
    let schema = mob_machine();
    let field_names = schema
        .state
        .fields
        .iter()
        .map(|field| field.name.as_str())
        .collect::<Vec<_>>();
    let transition_names = schema
        .transitions
        .iter()
        .map(|transition| transition.name.as_str())
        .collect::<Vec<_>>();

    for required in ["pending_spawn_count", "coordinator_bound"] {
        assert!(
            field_names.iter().any(|name| name == &required),
            "MobMachine state should retain absorbed field {required}"
        );
    }

    for required in [
        // W3-H-1: RetireRunning is split into RetireRunningReleasing /
        // RetireRunningNoBinding; we anchor on the NoBinding variant to
        // keep this contract assertion aligned with the post-split
        // topology (the Releasing variant exists conditionally on
        // prior realtime binding state).
        "RetireRunningNoBinding",
        "RetireAllRunning",
        // Renamed in wave-a track-b `450464072` ("MobMachine
        // session-binding generalization + topology_epoch") to
        // disambiguate member-wiring from realtime-transport wiring;
        // the `Members` infix stayed through the absorption sweep.
        "WireMembersRunning",
        "UnwireMembersRunning",
        "StageSpawnRunning",
        "CompleteSpawnRunning",
        "BindCoordinatorRunning",
        "RunFlowRunning",
        "StartFlowRunning",
        "CreateRunRunning",
        "StartRunRunning",
        "CompleteFlowRunning",
        "FinishRunRunning",
        "ObserveRuntimeRetired",
        "DestroyMob",
        "ObserveRuntimeDestroyed",
        "SubscribeMobEventsRunning",
    ] {
        assert!(
            transition_names.iter().any(|name| name == &required),
            "MobMachine should expose absorbed transition {required}"
        );
    }
}

#[test]
fn meerkat_runtime_command_surface_is_fully_accounted_for_by_canonical_schema_inputs() {
    let schema = meerkat_machine();
    let input_names = schema
        .inputs
        .variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect::<Vec<_>>();

    for required in [
        "RegisterSession",
        "UnregisterSession",
        "EnsureSessionWithExecutor",
        "SetSilentIntents",
        "InterruptCurrentRun",
        "CancelAfterBoundary",
        "StopRuntimeExecutor",
        "ContainsSession",
        "SessionHasExecutor",
        "SessionHasComms",
        "OpsLifecycleRegistry",
        "ReconfigureSessionLlmIdentity",
        "PrepareBindings",
        "InputState",
        "ListActiveInputs",
        "PublishCommittedVisibleSet",
        "SetPeerIngressContext",
        "NotifyDrainExited",
        "AbortAll",
        "Abort",
        "Wait",
        "Ingest",
        "PublishEvent",
        "RuntimeState",
        "LoadBoundaryReceipt",
        "AcceptWithCompletion",
        "AcceptWithoutWake",
        "ReconfigureSessionLlmIdentity",
        "StagePersistentFilter",
        "RequestDeferredTools",
        "Prepare",
        "Commit",
        "Fail",
        "Retire",
        "Recycle",
        "Reset",
        "Recover",
        "Destroy",
    ] {
        assert!(
            input_names.iter().any(|name| name == &required),
            "MeerkatMachine canonical schema should account for runtime command/input {required}"
        );
    }
}

#[test]
fn mob_runtime_command_surface_is_fully_accounted_for_by_canonical_schema_inputs() {
    let schema = mob_machine();
    let input_names = schema
        .inputs
        .variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect::<Vec<_>>();

    for required in [
        "RunFlow",
        "CancelFlow",
        "FlowStatus",
        // `Spawn` was decomposed into the machine-driven spawn-exec ladder.
        "BeginSpawnExec",
        "CommitSpawnMembership",
        "CommitSpawnActivation",
        "AbortSpawnExec",
        "EnsureMember",
        "Reconcile",
        "Retire",
        "Respawn",
        "RetireAll",
        // D-wire-handler (#26): see note in `mob_machine_absorbs_flow_orchestrator...`.
        "WireMembers",
        "UnwireMembers",
        "SubmitWork",
        "CancelAllWork",
        "Stop",
        "Resume",
        "Complete",
        "Reset",
        "Destroy",
        "RosterSnapshot",
        "ListMembers",
        "ListMembersIncludingRetiring",
        "ListAllMembers",
        "MemberStatus",
        "SubscribeAgentEvents",
        "SubscribeAllAgentEvents",
        "SubscribeMobEvents",
        "PollEvents",
        "ReplayAllEvents",
        "RecordOperatorActionProvenance",
        "GetMember",
        "SetSpawnPolicy",
        "Shutdown",
        "ForceCancel",
    ] {
        assert!(
            input_names.iter().any(|name| name == &required),
            "MobMachine canonical schema should account for runtime command/input {required}"
        );
    }

    for intentionally_test_only in ["FlowTrackerCounts", "OrchestratorSnapshot"] {
        assert!(
            !input_names
                .iter()
                .any(|name| name == &intentionally_test_only),
            "MobMachine canonical schema should not publish test-only diagnostic input {intentionally_test_only}"
        );
    }
}

#[test]
fn every_mutating_meerkat_runtime_command_has_transition_coverage() {
    let schema = meerkat_machine();
    let transitioned_inputs = schema
        .transitions
        .iter()
        .map(|transition| transition.on.variant_str())
        .collect::<std::collections::BTreeSet<_>>();

    for required in [
        "RegisterSession",
        "UnregisterSession",
        "EnsureSessionWithExecutor",
        "SetSilentIntents",
        "InterruptCurrentRun",
        "CancelAfterBoundary",
        "StopRuntimeExecutor",
        "ReconfigureSessionLlmIdentity",
        "PrepareBindings",
        "PublishCommittedVisibleSet",
        "SetPeerIngressContext",
        "NotifyDrainExited",
        "StagePersistentFilter",
        "RequestDeferredTools",
        "AbortAll",
        "Abort",
        "Ingest",
        "PublishEvent",
        "Retire",
        "Recycle",
        "Reset",
        "Destroy",
        "AcceptWithCompletion",
        "AcceptWithoutWake",
        "Prepare",
        "Commit",
        "Fail",
    ] {
        assert!(
            transitioned_inputs.contains(required),
            "MeerkatMachine should model mutating runtime command {required} with at least one transition",
        );
    }
}

#[test]
fn every_mutating_mob_runtime_command_has_transition_coverage() {
    let schema = mob_machine();
    let transitioned_inputs = schema
        .transitions
        .iter()
        .map(|transition| transition.on.variant_str())
        .collect::<std::collections::BTreeSet<_>>();

    for required in [
        "RunFlow",
        "CancelFlow",
        // `Spawn` was decomposed into the machine-driven spawn-exec ladder;
        // each sub-step is modeled by its own transition(s).
        "BeginSpawnExec",
        "CommitSpawnMembership",
        "CommitSpawnActivation",
        "AbortSpawnExec",
        "EnsureMember",
        "Reconcile",
        "Retire",
        "Respawn",
        "RetireAll",
        // D-wire-handler (#26): DSL transitions cover `WireMembersRunning`
        // and `UnwireMembersRunning` keyed by `WiringEdge`.
        "WireMembers",
        "UnwireMembers",
        "SubmitWork",
        "CancelAllWork",
        "Stop",
        "Resume",
        "Complete",
        "Reset",
        "Destroy",
        "SubscribeAgentEvents",
        "SubscribeAllAgentEvents",
        "SubscribeMobEvents",
        "RecordOperatorActionProvenance",
        "SetSpawnPolicy",
        "Shutdown",
        "ForceCancel",
    ] {
        assert!(
            transitioned_inputs.contains(required),
            "MobMachine should model mutating runtime command {required} with at least one transition",
        );
    }
}

#[test]
fn every_query_runtime_command_has_expected_surface_coverage() {
    let meerkat = meerkat_machine();
    let meerkat_surface_only_inputs = meerkat
        .surface_only_inputs
        .iter()
        .map(AsRef::as_ref)
        .collect::<std::collections::BTreeSet<_>>();
    let meerkat_transitioned = meerkat
        .transitions
        .iter()
        .map(|transition| transition.on.variant_str())
        .collect::<std::collections::BTreeSet<_>>();
    for required in [
        "ContainsSession",
        "SessionHasExecutor",
        "SessionHasComms",
        "OpsLifecycleRegistry",
        "InputState",
        "ListActiveInputs",
        "RuntimeState",
        "LoadBoundaryReceipt",
    ] {
        assert!(
            meerkat_surface_only_inputs.contains(required),
            "MeerkatMachine query command {required} should stay surfaced even without transitions"
        );
        assert!(
            !meerkat_transitioned.contains(required),
            "MeerkatMachine query command {required} should no longer require transition coverage"
        );
    }
    let required = "Wait";
    assert!(
        meerkat_transitioned.contains(required),
        "MeerkatMachine helper command {required} should still have transition coverage"
    );

    let mob = mob_machine();
    let mob_surface_only_inputs = mob
        .surface_only_inputs
        .iter()
        .map(AsRef::as_ref)
        .collect::<std::collections::BTreeSet<_>>();
    let mob_transitioned = mob
        .transitions
        .iter()
        .map(|transition| transition.on.variant_str())
        .collect::<std::collections::BTreeSet<_>>();
    for required in [
        "FlowStatus",
        "RosterSnapshot",
        "ListMembers",
        "ListMembersIncludingRetiring",
        "ListAllMembers",
        "MemberStatus",
        "CancelWork",
        "PollEvents",
        "ReplayAllEvents",
        "GetMember",
    ] {
        assert!(
            mob_surface_only_inputs.contains(required),
            "MobMachine query command {required} should stay surfaced even without transitions"
        );
        assert!(
            !mob_transitioned.contains(required),
            "MobMachine query command {required} should no longer require transition coverage"
        );
    }
}

// --------------------------------------------------------------------------
// Composition driver execution framework (Track-B, R5).
//
// The declarative `CompositionDriver` descriptor replaces the hand-crafted
// `flow_frame_loop` template specialization. It is the schema-side seam that
// the runtime dispatcher (meerkat-runtime::composition_dispatch) consumes to
// know which effects to watch and where to route driver decisions.
//
// These tests pin the framework contract: the schema must accept a fully
// declared driver, must reject a driver that references unknown machines or
// variants, and must accept `driver: None` on compositions that do not need
// one.
// --------------------------------------------------------------------------

fn sample_driver_rust_binding() -> CompositionDriverRustBinding {
    CompositionDriverRustBinding {
        module_path: "crates/meerkat-runtime/src/generated/noop_driver.rs".into(),
        driver_type: "NoopDriver".into(),
        store_plan_type: "NoopStorePlan".into(),
        work_type: "NoopWork".into(),
        decision_type: "NoopDecision".into(),
        required_imports: vec![],
    }
}

fn noop_driver_on_meerkat_mob_seam() -> CompositionDriver {
    // Watch a single effect that already exists on MobMachine in the
    // canonical schema (`RuntimeBound` round-trip flow). This keeps the
    // test decoupled from the Track-B MobMachine extensions landing in
    // the next commit — the framework here only cares that the declared
    // watched variant exists on the producer machine.
    CompositionDriver {
        name: CompositionDriverId::parse("noop_driver").expect("valid driver name"),
        rust: sample_driver_rust_binding(),
        watched_effects: vec![WatchedEffect {
            producer_instance: MachineInstanceId::parse("mob").expect("valid producer_instance"),
            effect_variant: EffectVariantId::parse("RequestRuntimeBinding")
                .expect("valid effect_variant"),
        }],
        dispatch_routes: vec![DriverDispatchRoute {
            name: RouteId::parse("binding_request_reaches_meerkat").expect("valid route slug"),
            target_instance: MachineInstanceId::parse("meerkat").expect("valid MachineInstanceId"),
            target_kind: RouteTargetKind::Input,
            input_variant: RouteVariantId::Input(
                InputVariantId::parse("PrepareBindings").expect("valid input-variant slug"),
            ),
        }],
        refusal_closures: vec![],
    }
}

#[test]
fn composition_driver_with_declared_watches_and_routes_validates_against_canonical_machines() {
    let meerkat = meerkat_machine();
    let mob = mob_machine();
    let mut composition = meerkat_mob_seam_composition();
    composition.driver = Some(noop_driver_on_meerkat_mob_seam());

    assert_eq!(
        composition.validate_against(&[&meerkat, &mob]),
        Ok(()),
        "declarative composition driver should validate against canonical machines",
    );
}

#[test]
fn composition_driver_rejects_watched_effect_on_unknown_producer_instance() {
    let meerkat = meerkat_machine();
    let mob = mob_machine();
    let mut composition = meerkat_mob_seam_composition();
    let mut driver = noop_driver_on_meerkat_mob_seam();
    driver.watched_effects[0].producer_instance =
        MachineInstanceId::parse("ghost_machine").expect("valid MachineInstanceId");
    composition.driver = Some(driver);

    let result = composition.validate_against(&[&meerkat, &mob]);
    assert!(
        matches!(
            result,
            Err(CompositionSchemaError::UnknownCompositionDriverWatchedMachine { .. })
        ),
        "expected UnknownCompositionDriverWatchedMachine, got {result:?}",
    );
}

#[test]
fn composition_driver_rejects_watched_variant_missing_on_producer_effects() {
    let meerkat = meerkat_machine();
    let mob = mob_machine();
    let mut composition = meerkat_mob_seam_composition();
    let mut driver = noop_driver_on_meerkat_mob_seam();
    driver.watched_effects[0].effect_variant =
        EffectVariantId::parse("NoSuchEffect").expect("valid EffectVariantId");
    composition.driver = Some(driver);

    let result = composition.validate_against(&[&meerkat, &mob]);
    assert!(
        matches!(
            result,
            Err(CompositionSchemaError::UnknownCompositionDriverWatchedEffect { .. })
        ),
        "expected UnknownCompositionDriverWatchedEffect, got {result:?}",
    );
}

#[test]
fn composition_driver_rejects_dispatch_route_to_unknown_target_instance() {
    let meerkat = meerkat_machine();
    let mob = mob_machine();
    let mut composition = meerkat_mob_seam_composition();
    let mut driver = noop_driver_on_meerkat_mob_seam();
    driver.dispatch_routes[0].target_instance =
        MachineInstanceId::parse("ghost_target").expect("valid MachineInstanceId");
    composition.driver = Some(driver);

    let result = composition.validate_against(&[&meerkat, &mob]);
    assert!(
        matches!(
            result,
            Err(CompositionSchemaError::UnknownCompositionDriverDispatchMachine { .. })
        ),
        "expected UnknownCompositionDriverDispatchMachine, got {result:?}",
    );
}

#[test]
fn composition_driver_rejects_dispatch_route_input_variant_missing_on_target() {
    let meerkat = meerkat_machine();
    let mob = mob_machine();
    let mut composition = meerkat_mob_seam_composition();
    let mut driver = noop_driver_on_meerkat_mob_seam();
    driver.dispatch_routes[0].input_variant = RouteVariantId::Input(
        InputVariantId::parse("NoSuchInput").expect("valid input-variant slug"),
    );
    composition.driver = Some(driver);

    let result = composition.validate_against(&[&meerkat, &mob]);
    assert!(
        matches!(
            result,
            Err(CompositionSchemaError::UnknownCompositionDriverDispatchVariant { .. })
        ),
        "expected UnknownCompositionDriverDispatchVariant, got {result:?}",
    );
}

#[test]
fn composition_driver_rejects_dispatch_route_without_matching_declared_route() {
    let meerkat = meerkat_machine();
    let mob = mob_machine();
    let mut composition = meerkat_mob_seam_composition();
    let mut driver = noop_driver_on_meerkat_mob_seam();
    driver.dispatch_routes[0].name = RouteId::parse("ghost_dispatch").expect("valid route slug");
    composition.driver = Some(driver);

    let result = composition.validate_against(&[&meerkat, &mob]);
    assert!(
        matches!(
            result,
            Err(CompositionSchemaError::CompositionDriverDispatchRouteMissingRoute { .. })
        ),
        "expected CompositionDriverDispatchRouteMissingRoute, got {result:?}",
    );
}

#[test]
fn composition_driver_rejects_dispatch_route_sourced_by_unwatched_effect() {
    let meerkat = meerkat_machine();
    let mob = mob_machine();
    let mut composition = meerkat_mob_seam_composition();
    let mut driver = noop_driver_on_meerkat_mob_seam();
    driver.watched_effects[0].effect_variant =
        EffectVariantId::parse("RequestRuntimeIngress").expect("valid effect_variant");
    composition.driver = Some(driver);

    let result = composition.validate_against(&[&meerkat, &mob]);
    assert!(
        matches!(
            result,
            Err(CompositionSchemaError::CompositionDriverDispatchRouteUnwatchedEffect { .. })
        ),
        "expected CompositionDriverDispatchRouteUnwatchedEffect, got {result:?}",
    );
}

#[test]
fn composition_driver_rejects_duplicate_watched_effect_declarations() {
    let meerkat = meerkat_machine();
    let mob = mob_machine();
    let mut composition = meerkat_mob_seam_composition();
    let mut driver = noop_driver_on_meerkat_mob_seam();
    driver
        .watched_effects
        .push(driver.watched_effects[0].clone());
    composition.driver = Some(driver);

    let result = composition.validate_against(&[&meerkat, &mob]);
    assert!(
        matches!(result, Err(CompositionSchemaError::DuplicateName { .. })),
        "expected DuplicateName, got {result:?}",
    );
}

#[test]
fn composition_driver_rejects_duplicate_dispatch_route_names() {
    let meerkat = meerkat_machine();
    let mob = mob_machine();
    let mut composition = meerkat_mob_seam_composition();
    let mut driver = noop_driver_on_meerkat_mob_seam();
    driver
        .dispatch_routes
        .push(driver.dispatch_routes[0].clone());
    composition.driver = Some(driver);

    let result = composition.validate_against(&[&meerkat, &mob]);
    assert!(
        matches!(result, Err(CompositionSchemaError::DuplicateName { .. })),
        "expected DuplicateName, got {result:?}",
    );
}

#[test]
fn composition_with_driver_none_still_validates_as_before() {
    // Post-Commit-4 the `meerkat_mob_seam` composition itself
    // declares a `RecomputeMobPeerOverlay` driver — so this test
    // exercises a constructed driverless variant of the seam to pin
    // that `driver: None` is still a valid shape. The 3
    // `schedule_*_bundle` compositions continue to carry `driver:
    // None` and validate transitively via the
    // `canonical_composition_registry_is_individually_valid` test.
    let meerkat = meerkat_machine();
    let mob = mob_machine();
    let mut composition = meerkat_mob_seam_composition();
    composition.driver = None;

    assert_eq!(
        composition.validate_against(&[&meerkat, &mob]),
        Ok(()),
        "composition without a driver must validate",
    );
}

fn literal_probe_composition(
    routes: Vec<Route>,
    witnesses: Vec<CompositionWitness>,
) -> CompositionSchema {
    CompositionSchema {
        name: CompositionId::parse("literal_probe").expect("composition slug"),
        machines: vec![MachineInstance {
            instance_id: MachineInstanceId::parse("meerkat").expect("machine instance"),
            machine_name: MachineId::parse("MeerkatMachine").expect("machine slug"),
            actor: ActorId::parse("meerkat_actor").expect("actor slug"),
        }],
        actors: vec![ActorSchema {
            name: ActorId::parse("meerkat_actor").expect("actor slug"),
            kind: ActorKind::Machine,
        }],
        handoff_protocols: vec![],
        entry_inputs: vec![],
        routes,
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![],
        witnesses,
        deep_domain_cardinality: 2,
        deep_domain_overrides: BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(CompositionStateLimits::ci_defaults()),
        closed_world: true,
    }
}

fn literal_probe_witness(
    expected_routes: Vec<RouteId>,
    preload_inputs: Vec<CompositionWitnessInput>,
    expected_states: Vec<CompositionWitnessState>,
) -> CompositionWitness {
    CompositionWitness {
        name: meerkat_machine_schema::identity::CompositionWitnessId::parse("literal_probe")
            .expect("witness slug"),
        preload_inputs,
        expected_routes,
        expected_scheduler_rules: vec![],
        expected_states,
        expected_transitions: vec![],
        expected_transition_order: vec![],
        state_limits: CompositionStateLimits::ci_defaults(),
    }
}

fn route_literal_to_meerkat_input(
    route_name: &str,
    input_variant: &str,
    field: &str,
    expr: Expr,
) -> Route {
    Route {
        name: RouteId::parse(route_name).expect("route slug"),
        from_machine: MachineInstanceId::parse("meerkat").expect("machine instance"),
        effect_variant: EffectVariantId::parse("CommittedVisibleSetPublished")
            .expect("effect slug"),
        to: RouteTarget::new(
            MachineInstanceId::parse("meerkat").expect("machine instance"),
            RouteVariantId::Input(InputVariantId::parse(input_variant).expect("input slug")),
        ),
        bindings: vec![RouteFieldBinding {
            to_field: FieldId::parse(field).expect("field slug"),
            source: RouteBindingSource::Literal(expr),
        }],
        delivery: RouteDelivery::Immediate,
        teardown: None,
    }
}

#[test]
fn composition_route_literal_rejects_closed_tool_filter_placeholder_string() {
    let meerkat = meerkat_machine();
    let route = route_literal_to_meerkat_input(
        "bad_tool_filter_route",
        "StageVisibilityFilter",
        "filter",
        Expr::String("toolfilter_2".into()),
    );
    let composition = literal_probe_composition(
        vec![route],
        vec![literal_probe_witness(
            vec![RouteId::parse("bad_tool_filter_route").expect("route slug")],
            vec![],
            vec![],
        )],
    );

    let result = composition.validate_against(&[&meerkat]);
    assert!(
        matches!(
            &result,
            Err(CompositionSchemaError::RouteLiteralTypeMismatch { route, to_field, .. })
                if route == "bad_tool_filter_route" && to_field == "filter"
        ),
        "expected route literal type mismatch for closed ToolFilter domain, got {result:?}",
    );
}

#[test]
fn composition_witness_input_rejects_unknown_enum_named_variant_literal() {
    let meerkat = meerkat_machine();
    let composition = literal_probe_composition(
        vec![],
        vec![literal_probe_witness(
            vec![],
            vec![CompositionWitnessInput {
                machine: MachineInstanceId::parse("meerkat").expect("machine instance"),
                input_variant: InputVariantId::parse("RegisterOp").expect("input slug"),
                fields: vec![
                    CompositionWitnessField {
                        field: FieldId::parse("operation_id").expect("field slug"),
                        expr: Expr::String("op-1".into()),
                    },
                    CompositionWitnessField {
                        field: FieldId::parse("kind").expect("field slug"),
                        expr: Expr::NamedVariant {
                            enum_name: EnumTypeId::parse("OperationKind").expect("enum type"),
                            variant: EnumVariantId::parse("Bogus").expect("variant slug"),
                        },
                    },
                ],
            }],
            vec![],
        )],
    );

    let result = composition.validate_against(&[&meerkat]);
    assert!(
        matches!(
            &result,
            Err(CompositionSchemaError::WitnessLiteralTypeMismatch { field, .. })
                if field == "kind"
        ),
        "expected witness literal type mismatch for unknown OperationKind, got {result:?}",
    );
}

#[test]
fn composition_witness_state_rejects_closed_tool_filter_placeholder_string() {
    let meerkat = meerkat_machine();
    let composition = literal_probe_composition(
        vec![],
        vec![literal_probe_witness(
            vec![],
            vec![],
            vec![CompositionWitnessState {
                machine: MachineInstanceId::parse("meerkat").expect("machine instance"),
                phase: None,
                fields: vec![CompositionWitnessField {
                    field: FieldId::parse("active_filter").expect("field slug"),
                    expr: Expr::String("toolfilter_2".into()),
                }],
            }],
        )],
    );

    let result = composition.validate_against(&[&meerkat]);
    assert!(
        matches!(
            &result,
            Err(CompositionSchemaError::WitnessStateLiteralTypeMismatch { field, .. })
                if field == "active_filter"
        ),
        "expected witness state literal type mismatch for closed ToolFilter domain, got {result:?}",
    );
}

#[test]
fn every_canonical_input_variant_has_transition_coverage() {
    for schema in canonical_machine_schemas() {
        let surface_only_inputs = schema
            .surface_only_inputs
            .iter()
            .map(AsRef::as_ref)
            .collect::<std::collections::BTreeSet<_>>();
        let input_names = schema
            .inputs
            .variants
            .iter()
            .map(|variant| variant.name.as_str())
            .filter(|input| !surface_only_inputs.contains(input))
            .collect::<Vec<_>>();
        let transitioned_inputs = schema
            .transitions
            .iter()
            .map(|transition| transition.on.variant_str())
            .collect::<std::collections::BTreeSet<_>>();

        let missing = input_names
            .into_iter()
            .filter(|input| !transitioned_inputs.contains(input))
            .collect::<Vec<_>>();

        assert!(
            missing.is_empty(),
            "machine {} should model every input with at least one transition; missing: {:?}",
            schema.machine,
            missing
        );
    }
}

// ---------------------------------------------------------------------------
// Handoff protocol binding contracts — HandleBridge + additional_modes
// ---------------------------------------------------------------------------

#[allow(clippy::expect_used, clippy::panic)]
mod handoff_binding {
    use meerkat_machine_schema::identity::{
        ActorId, CompositionId, EffectVariantId, FieldId, InputVariantId, MachineId,
        MachineInstanceId, ProtocolId,
    };
    use meerkat_machine_schema::{
        ActorKind, ActorSchema, ClosurePolicy, CompositionSchema, CompositionSchemaError,
        CompositionStateLimits, EffectHandoffProtocol, FeedbackFieldBinding, FeedbackFieldSource,
        FeedbackInputRef, HandleBridgeFeedbackBinding, MachineInstance, ProtocolGenerationMode,
        ProtocolHelperReturnShape, ProtocolRustBinding, canonical_composition_schemas,
        canonical_machine_schemas,
    };

    fn ok_handle_binding() -> ProtocolRustBinding {
        ProtocolRustBinding {
            module_path: "crate-x/src/generated/proto.rs".into(),
            generation_mode: ProtocolGenerationMode::HandleBridge,
            required_imports: vec![],
            authority_type_path: None,
            mutator_trait_path: None,
            input_enum_path: None,
            effect_enum_path: None,
            transition_type_path: None,
            error_type_path: None,
            executor_trigger_input_variant: None,
            bridge_source_type_path: None,
            helper_return_shape: ProtocolHelperReturnShape::Effects,
            handle_trait_path: Some("crate::SomeHandle".into()),
            handle_feedback_bindings: vec![HandleBridgeFeedbackBinding {
                input_variant: InputVariantId::parse("Ack").expect("valid input_variant"),
                method_name: "acknowledge".into(),
                arg_accessors: Default::default(),
                forwarded_fields: None,
            }],
            input_payload_module_path: None,
            additional_modes: vec![],
        }
    }

    fn composition_with_protocol(protocol: EffectHandoffProtocol) -> CompositionSchema {
        CompositionSchema {
            name: CompositionId::parse("test_bundle").expect("valid composition slug"),
            machines: vec![MachineInstance {
                instance_id: MachineInstanceId::parse("meerkat").expect("valid instance_id"),
                machine_name: MachineId::parse("MeerkatMachine").expect("valid machine_name"),
                actor: ActorId::parse("meerkat_authority").expect("valid actor"),
            }],
            actors: vec![
                ActorSchema {
                    name: ActorId::parse("meerkat_authority").expect("valid actor slug"),
                    kind: ActorKind::Machine,
                },
                ActorSchema {
                    name: ActorId::parse("surface_owner").expect("valid actor slug"),
                    kind: ActorKind::Owner,
                },
            ],
            handoff_protocols: vec![protocol],
            entry_inputs: vec![],
            routes: vec![],
            route_target_selectors: vec![],
            driver: None,
            transaction_plans: vec![],
            actor_priorities: vec![],
            scheduler_rules: vec![],
            invariants: vec![],
            witnesses: vec![],
            deep_domain_cardinality: 2,
            deep_domain_overrides: std::collections::BTreeMap::new(),
            witness_domain_cardinality: 2,
            ci_limits: Some(CompositionStateLimits {
                step_limit: 4,
                pending_input_limit: 4,
                pending_route_limit: 4,
                delivered_route_limit: 0,
                emitted_effect_limit: 0,
                seq_limit: 0,
                set_limit: 0,
                map_limit: 0,
            }),
            closed_world: true,
        }
    }

    fn handle_bridge_protocol(rust: ProtocolRustBinding) -> EffectHandoffProtocol {
        EffectHandoffProtocol {
            name: ProtocolId::parse("test_handoff").expect("valid protocol slug"),
            producer_instance: MachineInstanceId::parse("meerkat")
                .expect("valid producer_instance"),
            effect_variant: EffectVariantId::parse("RefreshVisibleSurfaceSet")
                .expect("valid effect_variant"),
            realizing_actor: ActorId::parse("surface_owner").expect("valid realizing_actor"),
            correlation_fields: vec![],
            obligation_fields: vec![],
            allowed_feedback_inputs: vec![FeedbackInputRef {
                machine_instance: MachineInstanceId::parse("meerkat")
                    .expect("valid machine_instance"),
                input_variant: InputVariantId::parse("Ack").expect("valid input_variant"),
                field_bindings: vec![FeedbackFieldBinding {
                    input_field: FieldId::parse("epoch").expect("valid input_field"),
                    source: FeedbackFieldSource::OwnerContext("epoch".into()),
                }],
            }],
            closure_policy: ClosurePolicy::AckRequired,
            liveness_annotation: None,
            comms_trust_authority: None,
            durable_marker: None,
            teardown: None,
            rust,
        }
    }

    #[test]
    fn handle_bridge_requires_handle_trait_path() {
        let mut binding = ok_handle_binding();
        binding.handle_trait_path = None;
        let composition = composition_with_protocol(handle_bridge_protocol(binding));

        let err = composition
            .validate()
            .expect_err("must reject missing handle_trait_path");
        match err {
            CompositionSchemaError::InvalidHandoffRustBinding { protocol, detail } => {
                assert_eq!(protocol, "test_handoff");
                assert!(
                    detail.contains("handle_trait_path"),
                    "error detail should mention handle_trait_path, got {detail}"
                );
            }
            other => panic!("expected InvalidHandoffRustBinding, got {other:?}"),
        }
    }

    #[test]
    fn handle_bridge_requires_method_for_every_feedback_input() {
        let mut binding = ok_handle_binding();
        binding.handle_feedback_bindings = vec![];
        let composition = composition_with_protocol(handle_bridge_protocol(binding));

        let err = composition
            .validate()
            .expect_err("must reject missing method map");
        match err {
            CompositionSchemaError::InvalidHandoffRustBinding { protocol, detail } => {
                assert_eq!(protocol, "test_handoff");
                assert!(
                    detail.contains("handle_feedback_bindings"),
                    "error detail should mention handle_feedback_bindings, got {detail}"
                );
                assert!(
                    detail.contains("Ack"),
                    "error detail should name the missing feedback input, got {detail}"
                );
            }
            other => panic!("expected InvalidHandoffRustBinding, got {other:?}"),
        }
    }

    #[test]
    fn handle_bridge_minimum_binding_validates_clean() {
        let binding = ok_handle_binding();
        let composition = composition_with_protocol(handle_bridge_protocol(binding));
        composition
            .validate()
            .expect("minimum handle-bridge binding should validate");
    }

    #[test]
    fn ack_required_closure_requires_feedback_input() {
        let mut protocol = handle_bridge_protocol(ok_handle_binding());
        protocol.allowed_feedback_inputs = vec![];
        let composition = composition_with_protocol(protocol);

        let err = composition
            .validate()
            .expect_err("AckRequired without feedback must be rejected");
        match err {
            CompositionSchemaError::InvalidHandoffClosurePolicy { protocol, detail } => {
                assert_eq!(protocol, "test_handoff");
                assert!(
                    detail.contains("AckRequired"),
                    "error detail should name AckRequired, got {detail}"
                );
            }
            other => panic!("expected InvalidHandoffClosurePolicy, got {other:?}"),
        }
    }

    #[test]
    fn publication_only_closure_rejects_feedback_inputs() {
        let mut protocol = handle_bridge_protocol(ok_handle_binding());
        protocol.closure_policy = ClosurePolicy::PublicationOnly;
        let composition = composition_with_protocol(protocol);

        let err = composition
            .validate()
            .expect_err("PublicationOnly with feedback must be rejected");
        match err {
            CompositionSchemaError::InvalidHandoffClosurePolicy { protocol, detail } => {
                assert_eq!(protocol, "test_handoff");
                assert!(
                    detail.contains("PublicationOnly"),
                    "error detail should name PublicationOnly, got {detail}"
                );
            }
            other => panic!("expected InvalidHandoffClosurePolicy, got {other:?}"),
        }
    }

    #[test]
    fn validate_against_rejects_protocol_without_machine_owned_disposition() {
        let binding = ProtocolRustBinding {
            module_path: "crate-x/src/generated/proto.rs".into(),
            generation_mode: ProtocolGenerationMode::EffectExtractor,
            required_imports: vec![],
            authority_type_path: None,
            mutator_trait_path: None,
            input_enum_path: None,
            effect_enum_path: Some("crate::Effect".into()),
            transition_type_path: None,
            error_type_path: None,
            executor_trigger_input_variant: None,
            bridge_source_type_path: None,
            helper_return_shape: ProtocolHelperReturnShape::Obligations,
            handle_trait_path: None,
            handle_feedback_bindings: vec![],
            input_payload_module_path: None,
            additional_modes: vec![],
        };
        let protocol = EffectHandoffProtocol {
            name: ProtocolId::parse("floating_protocol").expect("valid protocol slug"),
            producer_instance: MachineInstanceId::parse("meerkat")
                .expect("valid producer_instance"),
            effect_variant: EffectVariantId::parse("RefreshVisibleSurfaceSet")
                .expect("valid effect_variant"),
            realizing_actor: ActorId::parse("surface_owner").expect("valid realizing_actor"),
            correlation_fields: vec![],
            obligation_fields: vec![],
            allowed_feedback_inputs: vec![],
            closure_policy: ClosurePolicy::PublicationOnly,
            liveness_annotation: None,
            comms_trust_authority: None,
            durable_marker: None,
            teardown: None,
            rust: binding,
        };
        let composition = composition_with_protocol(protocol);
        let machines = canonical_machine_schemas();
        let machine_refs: Vec<_> = machines.iter().collect();

        let err = composition
            .validate_against(&machine_refs)
            .expect_err("protocol must be owned by producer disposition");
        match err {
            CompositionSchemaError::HandoffProtocolMismatch {
                protocol,
                effect_variant,
                expected_protocol,
            } => {
                assert_eq!(protocol, "floating_protocol");
                assert_eq!(effect_variant, "RefreshVisibleSurfaceSet");
                assert_eq!(expected_protocol, "floating_protocol");
            }
            other => panic!("expected HandoffProtocolMismatch, got {other:?}"),
        }
    }

    #[test]
    fn additional_modes_rejects_duplicating_primary_mode() {
        let mut binding = ok_handle_binding();
        binding.additional_modes = vec![ProtocolGenerationMode::HandleBridge];
        let composition = composition_with_protocol(handle_bridge_protocol(binding));

        let err = composition
            .validate()
            .expect_err("must reject duplicate primary mode");
        match err {
            CompositionSchemaError::InvalidHandoffRustBinding { protocol, detail } => {
                assert_eq!(protocol, "test_handoff");
                assert!(
                    detail.contains("duplicates the primary"),
                    "error detail should mention duplication, got {detail}"
                );
            }
            other => panic!("expected InvalidHandoffRustBinding, got {other:?}"),
        }
    }

    #[test]
    fn additional_modes_rejects_repeat_within_list() {
        let mut binding = ok_handle_binding();
        // Switch primary to EffectExtractor so HandleBridge can appear in
        // additional_modes; then make it appear twice.
        binding.generation_mode = ProtocolGenerationMode::EffectExtractor;
        // Fill required EffectExtractor fields.
        binding.authority_type_path = Some("crate::A".into());
        binding.mutator_trait_path = Some("crate::AM".into());
        binding.input_enum_path = Some("crate::AI".into());
        binding.effect_enum_path = Some("crate::AE".into());
        binding.transition_type_path = Some("crate::AT".into());
        binding.error_type_path = Some("crate::AErr".into());
        binding.additional_modes = vec![
            ProtocolGenerationMode::HandleBridge,
            ProtocolGenerationMode::HandleBridge,
        ];
        let composition = composition_with_protocol(handle_bridge_protocol(binding));

        let err = composition
            .validate()
            .expect_err("must reject repeat within additional_modes");
        match err {
            CompositionSchemaError::InvalidHandoffRustBinding { protocol, detail } => {
                assert_eq!(protocol, "test_handoff");
                assert!(
                    detail.contains("more than once"),
                    "error detail should mention repetition, got {detail}"
                );
            }
            other => panic!("expected InvalidHandoffRustBinding, got {other:?}"),
        }
    }

    #[test]
    fn dual_mode_effect_extractor_plus_handle_bridge_validates() {
        // Minimum valid stacked binding: EffectExtractor primary +
        // HandleBridge secondary, with all required fields for both.
        let binding = ProtocolRustBinding {
            module_path: "crate-x/src/generated/proto.rs".into(),
            generation_mode: ProtocolGenerationMode::EffectExtractor,
            required_imports: vec![],
            authority_type_path: Some("crate::A".into()),
            mutator_trait_path: Some("crate::AM".into()),
            input_enum_path: Some("crate::AI".into()),
            effect_enum_path: Some("crate::AE".into()),
            transition_type_path: Some("crate::AT".into()),
            error_type_path: Some("crate::AErr".into()),
            executor_trigger_input_variant: None,
            bridge_source_type_path: None,
            helper_return_shape: ProtocolHelperReturnShape::Effects,
            handle_trait_path: Some("crate::SomeHandle".into()),
            handle_feedback_bindings: vec![HandleBridgeFeedbackBinding {
                input_variant: InputVariantId::parse("Ack").expect("valid input_variant"),
                method_name: "acknowledge".into(),
                arg_accessors: Default::default(),
                forwarded_fields: None,
            }],
            input_payload_module_path: None,
            additional_modes: vec![ProtocolGenerationMode::HandleBridge],
        };
        let composition = composition_with_protocol(handle_bridge_protocol(binding));
        composition
            .validate()
            .expect("dual-mode binding should validate");
    }

    /// Wave-d D-c: `auth_lease_bundle` composition validates in isolation
    /// and carries the structural seam closure for the AuthMachine
    /// lifecycle-event publication. Asserts:
    /// - the composition is registered in `canonical_composition_schemas()`;
    /// - it validates against the canonical machine registry alone;
    /// - the handoff protocol `auth_lease_lifecycle_publication` is
    ///   declared directly on `AuthMachine::EmitLifecycleEvent`.
    ///
    /// This is the red-test anchor for the orphan-closure contract: if
    /// any of the composition components are removed or renamed, this
    /// fails before the broader drift tests do, naming the specific
    /// structural loss.
    #[test]
    fn auth_lease_bundle_composition_closes_auth_machine_orphan() {
        let comp = canonical_composition_schemas()
            .into_iter()
            .find(|c| c.name.as_str() == "auth_lease_bundle")
            .expect("auth_lease_bundle must be registered as a canonical composition");

        let machines = canonical_machine_schemas();
        let refs: Vec<_> = machines.iter().collect();
        comp.validate_against(&refs).unwrap_or_else(|err| {
            panic!("auth_lease_bundle must validate against canonical machines: {err:?}")
        });

        assert!(
            comp.routes.is_empty(),
            "auth lifecycle publication must not pass through a bridge-only route"
        );

        let protocol = comp
            .handoff_protocols
            .iter()
            .find(|p| p.name.as_str() == "auth_lease_lifecycle_publication")
            .expect("handoff protocol auth_lease_lifecycle_publication must be present");
        assert_eq!(protocol.producer_instance.as_str(), "auth_machine");
        assert_eq!(protocol.effect_variant.as_str(), "EmitLifecycleEvent");
        assert_eq!(protocol.realizing_actor.as_str(), "auth_lease_owner");
    }

    /// Negative: EffectExtractor with no `authority_type_path` and no
    /// stacked `HandleBridge` must fail validation. The handoff binding
    /// contract relies on this gate to prevent accidental
    /// extract-obligations-only bindings whose feedback surface has
    /// no home.
    #[test]
    fn effect_extractor_without_authority_must_stack_handle_bridge() {
        use meerkat_machine_schema::{
            ActorKind, ActorSchema, ClosurePolicy, CompositionSchema, CompositionSchemaError,
            CompositionStateLimits, EffectHandoffProtocol, FeedbackFieldBinding,
            FeedbackFieldSource, FeedbackInputRef, MachineInstance, ProtocolGenerationMode,
            ProtocolHelperReturnShape, ProtocolRustBinding,
        };

        let composition = CompositionSchema {
            name: CompositionId::parse("test_effect_extractor_without_authority")
                .expect("valid composition slug"),
            machines: vec![MachineInstance {
                instance_id: MachineInstanceId::parse("meerkat").expect("valid instance_id"),
                machine_name: MachineId::parse("MeerkatMachine").expect("valid machine_name"),
                actor: ActorId::parse("meerkat_authority").expect("valid actor"),
            }],
            actors: vec![
                ActorSchema {
                    name: ActorId::parse("meerkat_authority").expect("valid actor slug"),
                    kind: ActorKind::Machine,
                },
                ActorSchema {
                    name: ActorId::parse("owner").expect("valid actor slug"),
                    kind: ActorKind::Owner,
                },
            ],
            handoff_protocols: vec![EffectHandoffProtocol {
                name: ProtocolId::parse("no_authority_no_handle").expect("valid protocol slug"),
                producer_instance: MachineInstanceId::parse("meerkat")
                    .expect("valid producer_instance"),
                effect_variant: EffectVariantId::parse("RefreshVisibleSurfaceSet")
                    .expect("valid effect_variant"),
                realizing_actor: ActorId::parse("owner").expect("valid realizing_actor"),
                correlation_fields: vec![
                    FieldId::parse("snapshot_epoch").expect("valid field slug"),
                ],
                obligation_fields: vec![
                    FieldId::parse("snapshot_epoch").expect("valid field slug"),
                ],
                allowed_feedback_inputs: vec![FeedbackInputRef {
                    machine_instance: MachineInstanceId::parse("meerkat")
                        .expect("valid machine_instance"),
                    input_variant: InputVariantId::parse("SurfaceSnapshotAligned")
                        .expect("valid input_variant"),
                    field_bindings: vec![FeedbackFieldBinding {
                        input_field: FieldId::parse("epoch").expect("valid input_field"),
                        source: FeedbackFieldSource::ObligationField(
                            FieldId::parse("snapshot_epoch").expect("valid field slug"),
                        ),
                    }],
                }],
                closure_policy: ClosurePolicy::AckRequired,
                liveness_annotation: None,
                comms_trust_authority: None,
                durable_marker: None,
                teardown: None,
                rust: ProtocolRustBinding {
                    module_path: "crates/meerkat-mcp/src/generated/test_protocol.rs".into(),
                    generation_mode: ProtocolGenerationMode::EffectExtractor,
                    required_imports: vec![],
                    authority_type_path: None,
                    mutator_trait_path: None,
                    input_enum_path: None,
                    effect_enum_path: Some(
                        "crate::external_tool_surface_authority::ExternalToolSurfaceEffect".into(),
                    ),
                    transition_type_path: None,
                    error_type_path: None,
                    executor_trigger_input_variant: None,
                    bridge_source_type_path: None,
                    helper_return_shape: ProtocolHelperReturnShape::Obligations,
                    handle_trait_path: None,
                    handle_feedback_bindings: vec![],
                    input_payload_module_path: None,
                    additional_modes: vec![],
                },
            }],
            entry_inputs: vec![],
            routes: vec![],
            route_target_selectors: vec![],
            driver: None,
            transaction_plans: vec![],
            actor_priorities: vec![],
            scheduler_rules: vec![],
            invariants: vec![],
            witnesses: vec![],
            deep_domain_cardinality: 2,
            deep_domain_overrides: std::collections::BTreeMap::new(),
            witness_domain_cardinality: 2,
            ci_limits: Some(CompositionStateLimits {
                step_limit: 4,
                pending_input_limit: 4,
                pending_route_limit: 4,
                delivered_route_limit: 0,
                emitted_effect_limit: 0,
                seq_limit: 0,
                set_limit: 0,
                map_limit: 0,
            }),
            closed_world: true,
        };

        let err = composition
            .validate()
            .expect_err("must reject EffectExtractor without authority or stacked HandleBridge");
        match err {
            CompositionSchemaError::InvalidHandoffRustBinding { protocol, detail } => {
                assert_eq!(protocol, "no_authority_no_handle");
                assert!(
                    detail.contains("HandleBridge"),
                    "error detail should mention HandleBridge requirement, got {detail}"
                );
            }
            other => panic!("expected InvalidHandoffRustBinding, got {other:?}"),
        }
    }
}

// ---------------------------------------------------------------------------
// Canonical handoff parity — guard against silent drift between the
// canonical producer effects and the runtime structs/enums they feed.
// ---------------------------------------------------------------------------

#[allow(clippy::expect_used, clippy::panic)]
mod canonical_handoff_parity {
    use meerkat_machine_schema::identity::NamedTypeId;
    use meerkat_machine_schema::{TypeRef, catalog::dsl::dsl_meerkat_machine};

    #[test]
    fn meerkat_wait_all_satisfied_mirrors_runtime_struct() {
        // The canonical `WaitAllSatisfied` effect must name the three
        // fields the runtime's hand-written `WaitAllSatisfied` struct
        // in `crates/meerkat-core/src/ops_lifecycle.rs` exposes:
        //   pub wait_request_id: WaitRequestId,
        //   pub run_id: RunId,
        //   pub operation_ids: Vec<OperationId>,
        // Drift in either direction silently desyncs the canonical
        // `ops_barrier_satisfaction` handoff obligation.
        let schema = dsl_meerkat_machine();
        let effect = schema
            .effects
            .variants
            .iter()
            .find(|v| v.name.as_str() == "WaitAllSatisfied")
            .expect("MeerkatMachine must declare WaitAllSatisfied effect");
        let field_names: std::collections::BTreeSet<&str> =
            effect.fields.iter().map(|f| f.name.as_str()).collect();
        assert!(
            field_names.contains("wait_request_id"),
            "canonical effect lost `wait_request_id` field — runtime struct has it"
        );
        assert!(
            field_names.contains("run_id"),
            "canonical effect lost `run_id` field — runtime struct has it"
        );
        assert!(
            field_names.contains("operation_ids"),
            "canonical effect lost `operation_ids` field — runtime struct has it"
        );
        assert_eq!(
            field_names.len(),
            3,
            "canonical effect gained extra fields not present on runtime struct — audit both"
        );
        // Type-shape parity: operation_ids must render as a sequence
        // of OperationId, wait_request_id and run_id as typed newtypes.
        let wait_request = effect.field_named("wait_request_id").expect("field");
        assert_eq!(
            wait_request.ty,
            TypeRef::Named(NamedTypeId::parse("WaitRequestId").expect("valid NamedTypeId")),
            "canonical wait_request_id must be `WaitRequestId` typed"
        );
        let run_id = effect.field_named("run_id").expect("field");
        assert_eq!(
            run_id.ty,
            TypeRef::Named(NamedTypeId::parse("RunId").expect("valid NamedTypeId")),
            "canonical run_id must be `RunId` typed"
        );
        let operation_ids = effect.field_named("operation_ids").expect("field");
        assert!(
            matches!(&operation_ids.ty, TypeRef::Set(inner) if matches!(inner.as_ref(), TypeRef::Named(name) if name.as_str() == "OperationId")),
            "canonical operation_ids must be Set<OperationId>, got {:?}",
            operation_ids.ty
        );
    }

    #[test]
    fn meerkat_refresh_visible_surface_set_mirrors_runtime_struct() {
        let schema = dsl_meerkat_machine();
        let effect = schema
            .effects
            .variants
            .iter()
            .find(|v| v.name.as_str() == "RefreshVisibleSurfaceSet")
            .expect("MeerkatMachine must declare RefreshVisibleSurfaceSet effect");
        assert_eq!(
            effect.fields.len(),
            1,
            "RefreshVisibleSurfaceSet has exactly `snapshot_epoch` — runtime parity"
        );
        assert_eq!(effect.fields[0].name.as_str(), "snapshot_epoch");
        assert_eq!(effect.fields[0].ty, TypeRef::U64);
    }

    #[test]
    fn meerkat_schedule_surface_completion_mirrors_runtime_struct() {
        let schema = dsl_meerkat_machine();
        let effect = schema
            .effects
            .variants
            .iter()
            .find(|v| v.name.as_str() == "ScheduleSurfaceCompletion")
            .expect("MeerkatMachine must declare ScheduleSurfaceCompletion effect");
        let field_names: std::collections::BTreeSet<&str> =
            effect.fields.iter().map(|f| f.name.as_str()).collect();
        // The runtime struct in `crates/meerkat-mcp/src/external_tool_surface_authority.rs`
        // exposes these five fields. Any deletion/addition on either
        // side must sync here or fail the parity gate.
        for required in [
            "surface_id",
            "operation",
            "pending_task_sequence",
            "staged_intent_sequence",
            "applied_at_turn",
        ] {
            assert!(
                field_names.contains(required),
                "canonical ScheduleSurfaceCompletion lost `{required}` — runtime parity violation"
            );
        }
        assert_eq!(
            field_names.len(),
            5,
            "canonical ScheduleSurfaceCompletion gained extra fields not on runtime — audit both"
        );
    }
}

// ---------------------------------------------------------------------------
// D-f: Schedule ↔ Occurrence supersede reciprocal ack route.
//
// The SupersedePendingOccurrences route is one-way (Schedule → Occurrence).
// Per wave-d d.0 #43, the occurrence side must emit a confirmation effect
// that flows back as a Schedule input so the schedule machine observes which
// occurrences it actually superseded.
//
// These tests pin the shape of the reciprocal round-trip:
//   1. OccurrenceLifecycleMachine defines `OccurrencesSuperseded` effect.
//   2. The Supersede transition emits it alongside `Superseded`.
//   3. ScheduleLifecycleMachine defines `ConfirmOccurrencesSuperseded` input.
//   4. A schedule transition consumes the ack and records the outcome.
//   5. `schedule_bundle_composition` registers the reciprocal route wiring
//      the occurrence effect to the schedule input.
// ---------------------------------------------------------------------------

#[test]
fn occurrence_lifecycle_machine_defines_occurrences_superseded_effect() {
    let schema = occurrence_lifecycle_machine();
    let effect_names = schema
        .effects
        .variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect::<Vec<_>>();
    assert!(
        effect_names.contains(&"OccurrencesSuperseded"),
        "OccurrenceLifecycleMachine must define reciprocal-ack effect OccurrencesSuperseded; found {effect_names:?}",
    );
}

#[test]
fn occurrence_supersede_transition_emits_occurrences_superseded() {
    let schema = occurrence_lifecycle_machine();
    let supersede_transitions = schema
        .transitions
        .iter()
        .filter(|transition| transition.on.variant_str() == "Supersede")
        .collect::<Vec<_>>();
    assert!(
        !supersede_transitions.is_empty(),
        "OccurrenceLifecycleMachine must retain at least one Supersede transition"
    );

    let mut saw_idempotent_noop = false;
    for transition in supersede_transitions {
        let emits = transition
            .emit
            .iter()
            .map(|emit| emit.variant.as_str())
            .collect::<Vec<_>>();
        let transition_name = &transition.name;
        if transition_name.as_str() == "SupersedeAlreadySuperseded" {
            // First supersession wins: the idempotent no-op in Superseded must
            // NOT re-emit the reciprocal ack (receipt dedup contract).
            saw_idempotent_noop = true;
            assert!(
                emits.is_empty(),
                "SupersedeAlreadySuperseded must be a zero-effect idempotent no-op (found emits: {emits:?})",
            );
            continue;
        }
        assert!(
            emits.contains(&"OccurrencesSuperseded"),
            "Supersede transition {transition_name} must emit OccurrencesSuperseded (found emits: {emits:?})",
        );
    }
    assert!(
        saw_idempotent_noop,
        "OccurrenceLifecycleMachine must keep the SupersedeAlreadySuperseded idempotent no-op"
    );
}

#[test]
fn schedule_lifecycle_machine_defines_confirm_occurrences_superseded_input() {
    let schema = schedule_lifecycle_machine();
    let input_names = schema
        .inputs
        .variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect::<Vec<_>>();
    assert!(
        input_names.contains(&"ConfirmOccurrencesSuperseded"),
        "ScheduleLifecycleMachine must define reciprocal-ack input ConfirmOccurrencesSuperseded; found {input_names:?}",
    );
}

#[test]
fn schedule_has_transition_consuming_confirm_occurrences_superseded() {
    let schema = schedule_lifecycle_machine();
    let transitioned = schema
        .transitions
        .iter()
        .map(|transition| transition.on.variant_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert!(
        transitioned.contains("ConfirmOccurrencesSuperseded"),
        "ScheduleLifecycleMachine must model ConfirmOccurrencesSuperseded with at least one transition"
    );
}

#[test]
fn schedule_bundle_registers_occurrences_superseded_reciprocal_route() {
    let composition = meerkat_machine_schema::catalog::schedule_bundle_composition();
    let reciprocal = composition
        .routes
        .iter()
        .find(|route| {
            route.from_machine.as_str() == "occurrence"
                && route.effect_variant.as_str() == "OccurrencesSuperseded"
        })
        .expect(
            "schedule_bundle must register a reciprocal route from occurrence.OccurrencesSuperseded",
        );

    assert_eq!(
        reciprocal.to.machine.as_str(),
        "schedule",
        "reciprocal ack must target the schedule instance"
    );
    match &reciprocal.to.input_variant {
        RouteVariantId::Input(input) => assert_eq!(
            input.as_str(),
            "ConfirmOccurrencesSuperseded",
            "reciprocal ack must target ConfirmOccurrencesSuperseded input"
        ),
        other => panic!("reciprocal ack route must target an Input variant, got {other:?}"),
    }
}

#[test]
fn schedule_bundle_validates_with_reciprocal_ack_route() {
    let composition = meerkat_machine_schema::catalog::schedule_bundle_composition();
    let canonical_machines = canonical_machine_schemas();
    let canonical_machine_refs = canonical_machines.iter().collect::<Vec<_>>();
    assert_eq!(
        composition.validate_against(&canonical_machine_refs),
        Ok(()),
        "schedule_bundle composition must validate after the reciprocal ack is wired"
    );
}

// ---------------------------------------------------------------------------
// Bounded retention of `superseded_ack_ids` (ScheduleLifecycleMachine).
//
// The set holds only the acknowledgements of the latest supersession, the one
// at the current `revision`. Read from the generated schema: every arm that
// bumps `revision` emits SupersedePendingOccurrences and empties the set
// before the new supersession's acknowledgements arrive; every
// ConfirmOccurrencesSuperseded arm records `occurrence_id` only when
// `superseding_revision` equals `revision`, so any other acknowledgement (a
// late one of an earlier supersession, or one of a revision never reached) is
// an idempotent no-op; no other arm writes the set. The mutants below (an arm
// that keeps the old ids, an unconditional record, an arm that drops the
// latest acknowledgements) must each be refused.
// ---------------------------------------------------------------------------

const SUPERSEDED_ACK_IDS: &str = "superseded_ack_ids";

/// Whether `update` writes `field`, through conditionals and loops.
fn update_writes(update: &meerkat_machine_schema::Update, field: &str) -> bool {
    use meerkat_machine_schema::Update;
    match update {
        Update::Assign { field: written, .. }
        | Update::Increment { field: written, .. }
        | Update::Decrement { field: written, .. }
        | Update::MapInsert { field: written, .. }
        | Update::MapIncrement { field: written, .. }
        | Update::MapDecrement { field: written, .. }
        | Update::MapRemove { field: written, .. }
        | Update::SetInsert { field: written, .. }
        | Update::SetRemove { field: written, .. }
        | Update::SeqAppend { field: written, .. }
        | Update::SeqPrepend { field: written, .. }
        | Update::SeqPopFront { field: written }
        | Update::SeqRemoveValue { field: written, .. }
        | Update::SeqRemoveAll { field: written, .. } => written.as_str() == field,
        Update::Conditional {
            then_updates,
            else_updates,
            ..
        } => then_updates
            .iter()
            .chain(else_updates)
            .any(|update| update_writes(update, field)),
        Update::ForEach { updates, .. } => {
            updates.iter().any(|update| update_writes(update, field))
        }
    }
}

fn superseded_ack_ids_field() -> FieldId {
    FieldId::parse(SUPERSEDED_ACK_IDS).expect("superseded_ack_ids field id")
}

/// The one update a ConfirmOccurrencesSuperseded arm may make: record the
/// acknowledged id when, and only when, it answers the current revision.
fn records_only_acks_of_the_current_revision(updates: &[meerkat_machine_schema::Update]) -> bool {
    use meerkat_machine_schema::Update;
    let superseding_revision = Expr::Binding("superseding_revision".into());
    let revision = Expr::Field(FieldId::parse("revision").expect("revision field id"));
    let record = Update::SetInsert {
        field: superseded_ack_ids_field(),
        value: Expr::Binding("occurrence_id".into()),
    };
    match updates {
        [
            Update::Conditional {
                condition: Expr::Eq(left, right),
                then_updates,
                else_updates,
            },
        ] => {
            let answers_current_revision = (**left == superseding_revision && **right == revision)
                || (**left == revision && **right == superseding_revision);
            answers_current_revision
                && then_updates.as_slice() == [record]
                && else_updates.is_empty()
        }
        _ => false,
    }
}

/// Every way the schedule machine's transitions break the bounded retention
/// of `superseded_ack_ids`, each prefixed by its transition's name.
fn superseded_ack_retention_violations(
    schema: &meerkat_machine_schema::MachineSchema,
) -> Vec<String> {
    use meerkat_machine_schema::Update;
    let mut violations = Vec::new();
    for transition in &schema.transitions {
        let name = transition.name.as_str();
        let writes_ack_set = transition
            .updates
            .iter()
            .filter(|update| update_writes(update, SUPERSEDED_ACK_IDS))
            .count();
        let bumps_revision = transition
            .updates
            .iter()
            .any(|update| update_writes(update, "revision"));
        let supersedes = transition
            .emit
            .iter()
            .any(|emit| emit.variant.as_str() == "SupersedePendingOccurrences");
        if bumps_revision != supersedes {
            violations.push(format!(
                "{name}: a revision bump and SupersedePendingOccurrences must come together"
            ));
        }
        if bumps_revision {
            let drops_earlier_acks = transition.updates.iter().any(|update| {
                matches!(
                    update,
                    Update::Assign { field, expr: Expr::EmptySet }
                        if field.as_str() == SUPERSEDED_ACK_IDS
                )
            });
            if !drops_earlier_acks || writes_ack_set != 1 {
                violations.push(format!(
                    "{name}: bumps the revision without dropping every earlier acknowledgement"
                ));
            }
        } else if transition.on.variant_str() == "ConfirmOccurrencesSuperseded" {
            if !records_only_acks_of_the_current_revision(&transition.updates) {
                violations.push(format!(
                    "{name}: records an acknowledgement that does not answer the current revision"
                ));
            }
        } else if writes_ack_set != 0 {
            violations.push(format!(
                "{name}: writes the acknowledgements outside a supersession or an acknowledgement"
            ));
        }
    }
    violations
}

fn transitions_named(
    schema: &meerkat_machine_schema::MachineSchema,
    pick: impl Fn(&meerkat_machine_schema::TransitionSchema) -> bool,
) -> std::collections::BTreeSet<String> {
    schema
        .transitions
        .iter()
        .filter(|transition| pick(transition))
        .map(|transition| transition.name.as_str().to_owned())
        .collect()
}

#[test]
fn schedule_lifecycle_keeps_only_the_latest_supersessions_acks() {
    let schema = schedule_lifecycle_machine();
    assert_eq!(
        transitions_named(&schema, |transition| transition
            .updates
            .iter()
            .any(|update| update_writes(update, "revision"))),
        std::collections::BTreeSet::from(
            [
                "DeleteActive",
                "DeletePaused",
                "ReviseActive",
                "RevisePaused"
            ]
            .map(String::from)
        ),
        "the supersessions whose acknowledgements the set answers"
    );
    assert_eq!(
        transitions_named(&schema, |transition| transition.on.variant_str()
            == "ConfirmOccurrencesSuperseded"),
        std::collections::BTreeSet::from(
            [
                "ConfirmOccurrencesSupersededActive",
                "ConfirmOccurrencesSupersededDeleted",
                "ConfirmOccurrencesSupersededPaused",
            ]
            .map(String::from)
        ),
        "an acknowledgement is accepted in every phase"
    );
    assert_eq!(
        superseded_ack_retention_violations(&schema),
        Vec::<String>::new(),
        "ScheduleLifecycleMachine must keep only the latest supersession's acknowledgements"
    );
}

#[test]
fn schedule_ack_retention_contract_refuses_its_mutants() {
    use meerkat_machine_schema::Update;
    let schema = schedule_lifecycle_machine();
    let mutant = |transition_name: &str, edit: &dyn Fn(&mut Vec<Update>)| {
        let mut mutant = schema.clone();
        let mut edited = 0;
        for transition in &mut mutant.transitions {
            if transition.name.as_str() == transition_name {
                edit(&mut transition.updates);
                edited += 1;
            }
        }
        assert_eq!(edited, 1, "mutant target {transition_name} must exist once");
        superseded_ack_retention_violations(&mutant)
    };
    // A revise or delete that keeps the old ids.
    let keep_old_ids: &dyn Fn(&mut Vec<Update>) = &|updates| {
        updates.retain(|update| !update_writes(update, SUPERSEDED_ACK_IDS));
    };
    // Every acknowledgement recorded, late ones included (the unbounded set).
    let record_every_ack: &dyn Fn(&mut Vec<Update>) = &|updates| {
        *updates = vec![Update::SetInsert {
            field: superseded_ack_ids_field(),
            value: Expr::Binding("occurrence_id".into()),
        }];
    };
    // An arm that drops the latest supersession's acknowledgements.
    let drop_every_ack: &dyn Fn(&mut Vec<Update>) = &|updates| {
        updates.push(Update::Assign {
            field: superseded_ack_ids_field(),
            expr: Expr::EmptySet,
        });
    };

    for (transition_name, edit) in [
        ("ReviseActive", keep_old_ids),
        ("RevisePaused", keep_old_ids),
        ("DeleteActive", keep_old_ids),
        ("DeletePaused", keep_old_ids),
        ("ConfirmOccurrencesSupersededActive", record_every_ack),
        ("ConfirmOccurrencesSupersededDeleted", record_every_ack),
        ("PauseActiveOrPaused", drop_every_ack),
        ("DeleteDeleted", drop_every_ack),
    ] {
        let violations = mutant(transition_name, edit);
        assert!(
            violations
                .iter()
                .any(|violation| violation.starts_with(&format!("{transition_name}:"))),
            "the retention contract must refuse the {transition_name} mutant, got {violations:?}"
        );
    }
}

/// P0 Dogma Invariant 1 (LUC-524): the recoverable-vs-fatal recovery FORK must
/// be a MeerkatMachine-owned conclusion, not a shell verdict the machine merely
/// records. This pins the `RecoverableFailure` transition to revalidate BOTH
/// the recoverability of the typed `failure_kind` (via the machine-owned
/// `llm_failure_kind_recoverable` helper) AND retry exhaustion
/// (`retry_attempt <= max_retries`). Any edit that drops either revalidation
/// reintroduces the shell-trust violation and trips this ratchet.
#[test]
fn recoverable_failure_transition_revalidates_recoverability_and_exhaustion() {
    let schema = meerkat_machine();

    // The recoverability classification is owned by the machine as a helper —
    // not pre-reduced to a bool fed by the shell.
    let helper = schema
        .helpers
        .iter()
        .find(|helper| helper.name == "llm_failure_kind_recoverable")
        .expect(
            "MeerkatMachine must own the LLM recoverability classification as a helper \
             (P0 Dogma Invariant 1)",
        );
    assert_eq!(
        helper.params.len(),
        1,
        "llm_failure_kind_recoverable must classify a single typed failure_kind"
    );

    let recoverable_failure = schema
        .transitions
        .iter()
        .find(|transition| transition.on.variant_str() == "RecoverableFailure")
        .expect("MeerkatMachine must define a RecoverableFailure transition");

    let guard_names = recoverable_failure
        .guards
        .iter()
        .map(|guard| guard.name.as_str())
        .collect::<std::collections::BTreeSet<_>>();

    assert!(
        guard_names.contains("failure_kind_recoverable"),
        "RecoverableFailure must guard on machine-owned recoverability of the typed \
         failure_kind; found guards: {guard_names:?}"
    );
    assert!(
        guard_names.contains("retries_remaining"),
        "RecoverableFailure must guard on retry exhaustion (retry_attempt <= max_retries); \
         found guards: {guard_names:?}"
    );
}

#[cfg(test)]
mod grant_candidate_wire {
    use meerkat_authorization_contracts::constraints::ExecutionRestrictions;
    use meerkat_authorization_contracts::evidence::EvidenceId;
    use meerkat_core::auth::{PrincipalKind, PrincipalRef, TrustDomainId};
    use meerkat_machine_schema::catalog::dsl::grant_authority::{
        GrantAuthorityMachineAuthority,
        types::{GrantPrincipal, GrantRecord},
    };
    use serde_json::json;

    // Compile-time negative controls: candidate decoding must not give the
    // generated live authority a serialization or reconstruction interface.
    const _: fn() = || {
        trait Ambiguous<A> {
            fn check() {}
        }
        impl<T: ?Sized> Ambiguous<()> for T {}
        struct Serializable;
        impl<T: ?Sized + serde::Serialize> Ambiguous<Serializable> for T {}
        let _ = <GrantAuthorityMachineAuthority as Ambiguous<_>>::check;
    };
    const _: fn() = || {
        trait Ambiguous<A> {
            fn check() {}
        }
        impl<T: ?Sized> Ambiguous<()> for T {}
        struct Deserializable;
        impl<T: for<'de> serde::Deserialize<'de>> Ambiguous<Deserializable> for T {}
        let _ = <GrantAuthorityMachineAuthority as Ambiguous<_>>::check;
    };

    fn principal() -> GrantPrincipal {
        GrantPrincipal::new(
            PrincipalRef::in_domain(
                PrincipalKind::ServiceAccount,
                "candidate-actor",
                TrustDomainId::new("candidate-domain").expect("domain"),
            )
            .expect("qualified principal"),
        )
        .expect("candidate principal")
    }

    #[test]
    fn qualified_candidate_uses_canonical_wire_and_protected_debug() {
        let candidate = principal();
        let wire = serde_json::to_value(&candidate).expect("candidate wire");
        assert_eq!(
            wire,
            serde_json::to_value(candidate.principal()).expect("canonical wire")
        );
        assert_eq!(
            serde_json::from_value::<GrantPrincipal>(wire).expect("decode qualified"),
            candidate
        );
        assert_eq!(format!("{candidate:?}"), "GrantPrincipal([protected])");
    }

    #[test]
    fn candidate_principal_refuses_unqualified_and_malformed_wire() {
        let valid = serde_json::to_value(principal()).expect("qualified wire");
        let mut malformed_id = valid.clone();
        malformed_id["id"] = json!("");
        let mut malformed_domain = valid.clone();
        malformed_domain["qualification"]["trust_domain_id"] = json!(" ");
        let mut unknown_qualification = valid;
        unknown_qualification["qualification"]["kind"] = json!("future");
        for wire in [
            json!({"kind":"service_account", "id":"legacy"}),
            json!({"kind":"service_account", "id":"legacy", "qualification":{"kind":"unqualified"}}),
            json!({"kind":"service_account", "id":"legacy", "qualification":{"kind":"unqualified", "trust_domain_id":null}}),
            malformed_id,
            malformed_domain,
            unknown_qualification,
        ] {
            assert!(serde_json::from_value::<GrantPrincipal>(wire).is_err());
        }
    }

    #[test]
    fn candidate_record_roundtrips_and_refuses_unknown_duplicate_or_bad_principal() {
        let record = GrantRecord {
            id: EvidenceId::new("candidate-record").expect("id"),
            authority_incarnation: serde_json::from_value(json!(
                "8ce78497-72c4-4f5e-8e28-4570e54d4b5b"
            ))
            .expect("incarnation"),
            parent: None,
            issuer: principal(),
            grantee: principal(),
            represented_subject: None,
            issued_revision: 1,
            restrictions: ExecutionRestrictions::unrestricted(),
            child_approval: None,
            approval: None,
        };
        let wire = serde_json::to_string(&record).expect("record wire");
        let mut missing_incarnation = serde_json::to_value(&record).expect("record value");
        missing_incarnation
            .as_object_mut()
            .expect("object")
            .remove("authority_incarnation");
        assert!(serde_json::from_value::<GrantRecord>(missing_incarnation).is_err());
        let mut malformed_incarnation = serde_json::to_value(&record).expect("record value");
        malformed_incarnation["authority_incarnation"] =
            json!("00000000-0000-0000-0000-000000000000");
        assert!(serde_json::from_value::<GrantRecord>(malformed_incarnation).is_err());
        assert_eq!(
            serde_json::from_str::<GrantRecord>(&wire).expect("record decode"),
            record
        );
        assert_eq!(format!("{record:?}"), "GrantRecord([protected])");
        let duplicate = wire.replacen(
            "\"issued_revision\":1",
            "\"issued_revision\":1,\"issued_revision\":2",
            1,
        );
        assert_ne!(duplicate, wire, "duplicate control must alter the wire");
        assert!(serde_json::from_str::<GrantRecord>(&duplicate).is_err());
        let mut unknown = serde_json::to_value(&record).expect("record value");
        unknown["authenticated"] = json!(true);
        assert!(serde_json::from_value::<GrantRecord>(unknown).is_err());
        let mut bad_principal = serde_json::to_value(&record).expect("record value");
        bad_principal["grantee"] = json!({"kind":"service_account", "id":"legacy"});
        assert!(serde_json::from_value::<GrantRecord>(bad_principal).is_err());
    }
}

#[test]
fn obligation_member_feedback_binding_must_name_a_set_obligation_field_of_the_input_type() {
    use meerkat_machine_schema::FeedbackFieldSource;
    use meerkat_machine_schema::catalog::auth_lease_bundle_composition;
    use meerkat_machine_schema::catalog::dsl::dsl_auth_machine;

    let auth = dsl_auth_machine();
    let shipped = auth_lease_bundle_composition();
    assert!(
        shipped.validate_against(&[&auth]).is_ok(),
        "the shipped ObligationMember drain bindings validate"
    );

    // The browser-flow expiry binding of the OAuth drain protocol.
    let with_browser_binding = |source: FeedbackFieldSource| {
        let mut composition = auth_lease_bundle_composition();
        let binding = composition
            .handoff_protocols
            .iter_mut()
            .find(|protocol| protocol.name.as_str() == "auth_release_oauth_flow_drain")
            .and_then(|protocol| {
                protocol
                    .allowed_feedback_inputs
                    .iter_mut()
                    .find(|feedback| feedback.input_variant.as_str() == "ExpireOAuthBrowserFlow")
            })
            .and_then(|feedback| feedback.field_bindings.first_mut())
            .expect("drain protocol browser-flow binding");
        binding.source = source;
        composition
    };

    // A member of a field the obligation does not carry is rejected.
    let unknown = with_browser_binding(FeedbackFieldSource::ObligationMember(
        FieldId::parse("not_an_obligation_field").expect("valid field slug"),
    ));
    assert!(matches!(
        unknown.validate_against(&[&auth]),
        Err(CompositionSchemaError::UnknownHandoffBindingObligationField { .. })
    ));

    // The set's element type must be the feedback input field's type: with
    // `flow_id` retyped to u64, a `Set<String>` obligation field no longer fits.
    let mut retyped = auth;
    let flow_id = retyped
        .inputs
        .variants
        .iter_mut()
        .find(|variant| variant.name.as_str() == "ExpireOAuthBrowserFlow")
        .and_then(|variant| {
            variant
                .fields
                .iter_mut()
                .find(|field| field.name.as_str() == "flow_id")
        })
        .expect("ExpireOAuthBrowserFlow.flow_id");
    flow_id.ty = TypeRef::U64;
    let result = auth_lease_bundle_composition().validate_against(&[&retyped]);
    assert!(
        matches!(
            &result,
            Err(CompositionSchemaError::HandoffFeedbackBindingTypeMismatch { target_ty, .. })
                if *target_ty == TypeRef::Set(Box::new(TypeRef::U64))
        ),
        "{result:?}"
    );
}
