//! Test machine definitions for verifying DSL parsing and code generation.
//!
//! These are token streams that exercise every DSL feature. Tests parse them
//! into `MachineDef` ASTs and verify the structure, then (once generators are
//! built) expand them and verify the generated code compiles and behaves correctly.

/// Minimal stored-phase machine: traffic light with 2 phases, 1 input.
pub const TRAFFIC_LIGHT: &str = r#"
machine TrafficLight {
    version: 1,
    rust: "test" / "traffic_light",

    state {
        phase: TrafficPhase,
    }

    init(Green) {
        // phase field is set automatically for stored-phase machines
    }

    terminal []

    phase TrafficPhase {
        Green,
        Red,
    }

    input TrafficInput {
        Toggle,
    }

    effect TrafficEffect {
        Switched,
    }

    disposition Switched => local seam NoOwnerRealization,

    transition ToggleGreen {
        on input Toggle
        guard { self.phase == Phase::Green }
        update {}
        to Red
        emit Switched
    }

    transition ToggleRed {
        on input Toggle
        guard { self.phase == Phase::Red }
        update {}
        to Green
        emit Switched
    }
}
"#;

/// Convoluted stored-phase machine exercising the full DSL vocabulary:
/// - Stored phase (OrderPhase field)
/// - Multiple transitions per input variant with different guards
/// - Option fields with is_some/is_none guards
/// - u64 fields with increment/decrement/comparison
/// - Set fields with insert/remove/contains
/// - Map fields with insert/get
/// - Conditional updates
/// - Helper functions
/// - Invariants
/// - Multiple effect variants with payload fields
/// - Quantifier in invariant (for_all)
/// - String fields
pub const ORDER_LIFECYCLE: &str = r#"
machine OrderLifecycle {
    version: 1,
    rust: "test" / "order_lifecycle",

    state {
        lifecycle_phase: OrderPhase,
        order_id: String,
        item_count: u64,
        total_price: u64,
        assigned_to: Option<String>,
        paid_at: Option<u64>,
        tags: Set<String>,
        metadata: Map<String, String>,
        attempt_count: u64,
        failure_reason: Option<String>,
    }

    init(Draft) {
        order_id = "order-0",
        item_count = 0,
        total_price = 0,
        assigned_to = None,
        paid_at = None,
        tags = EmptySet,
        metadata = EmptyMap,
        attempt_count = 0,
        failure_reason = None,
    }

    terminal [Completed, Cancelled]

    phase OrderPhase {
        Draft,
        Submitted,
        Assigned,
        Paid,
        Completed,
        Cancelled,
    }

    input OrderInput {
        AddItem { price: u64 },
        RemoveItem { price: u64 },
        Submit,
        Assign { assignee: String },
        Pay { at_utc_ms: u64, receipt: String },
        Complete { note: String },
        Cancel { reason: String },
        Tag { tag: String },
        Untag { tag: String },
        Retry,
        SetMeta { key: String, value: String },
    }

    signal OrderSignal {
        ExternalValidation { valid: bool },
    }

    effect OrderEffect {
        OrderSubmitted { order_id: String },
        OrderAssigned { order_id: String, assignee: String },
        OrderPaid { order_id: String, amount: u64 },
        OrderCompleted { order_id: String },
        OrderCancelled { order_id: String, reason: String },
        RetryAttempted { attempt: u64 },
    }

    disposition OrderSubmitted => local seam NoOwnerRealization,
    disposition OrderAssigned => local seam NoOwnerRealization,
    disposition OrderPaid => local seam NoOwnerRealization,
    disposition OrderCompleted => external handoff order_completion seam OwnerRealizationOnly,
    disposition OrderCancelled => external seam OwnerRealizationOnly,
    disposition RetryAttempted => local seam NoOwnerRealization,

    helper is_active_phase(p: OrderPhase) -> bool {
        p == Phase::Draft || p == Phase::Submitted || p == Phase::Assigned || p == Phase::Paid
    }

    invariant assigned_requires_assignee {
        self.lifecycle_phase != Phase::Assigned || self.assigned_to.is_some()
    }

    invariant paid_requires_payment {
        self.lifecycle_phase != Phase::Paid || self.paid_at.is_some()
    }

    invariant cancelled_requires_reason {
        self.lifecycle_phase != Phase::Cancelled || self.failure_reason.is_some()
    }

    invariant active_tags_bounded {
        for_all(tag in self.tags, tag != "")
    }

    // --- Draft transitions ---

    transition AddItemDraft {
        on input AddItem { price }
        guard { self.lifecycle_phase == Phase::Draft }
        update {
            self.item_count += 1;
            self.total_price = self.total_price + price;
        }
        to Draft
    }

    transition RemoveItemDraft {
        on input RemoveItem { price }
        guard { self.lifecycle_phase == Phase::Draft && self.item_count > 0 }
        update {
            self.item_count -= 1;
            if self.total_price >= price {
                self.total_price = self.total_price - price;
            } else {
                self.total_price = 0;
            }
        }
        to Draft
    }

    transition SubmitDraft {
        on input Submit
        guard { self.lifecycle_phase == Phase::Draft && self.item_count > 0 }
        update {
            self.attempt_count += 1;
        }
        to Submitted
        emit OrderSubmitted { order_id: self.order_id }
    }

    // --- Submitted transitions ---

    transition AssignSubmitted {
        on input Assign { assignee }
        guard { self.lifecycle_phase == Phase::Submitted }
        update {
            self.assigned_to = Some(assignee);
        }
        to Assigned
        emit OrderAssigned { order_id: self.order_id, assignee: assignee }
    }

    // --- Assigned transitions ---

    transition PayAssigned {
        on input Pay { at_utc_ms, receipt }
        guard { self.lifecycle_phase == Phase::Assigned && self.assigned_to.is_some() }
        update {
            self.paid_at = Some(at_utc_ms);
            self.metadata.insert("receipt", receipt);
        }
        to Paid
        emit OrderPaid { order_id: self.order_id, amount: self.total_price }
    }

    // --- Paid transitions ---

    transition CompletePaid {
        on input Complete { note }
        guard { self.lifecycle_phase == Phase::Paid }
        update {
            self.metadata.insert("completion_note", note);
        }
        to Completed
        emit OrderCompleted { order_id: self.order_id }
    }

    // --- Cancel from any active phase ---

    transition CancelActive {
        on input Cancel { reason }
        guard { is_active_phase(self.lifecycle_phase) }
        update {
            self.failure_reason = Some(reason);
            self.assigned_to = None;
            self.paid_at = None;
        }
        to Cancelled
        emit OrderCancelled { order_id: self.order_id, reason: reason }
    }

    // --- Tagging (any active phase, self-loop) ---

    transition TagActive {
        on input Tag { tag }
        guard { is_active_phase(self.lifecycle_phase) && !self.tags.contains(tag) }
        update {
            self.tags.insert(tag);
        }
        to Draft
    }

    transition UntagActive {
        on input Untag { tag }
        guard { is_active_phase(self.lifecycle_phase) && self.tags.contains(tag) }
        update {
            self.tags.remove(tag);
        }
        to Draft
    }

    // --- Retry from submitted (self-loop with counter) ---

    transition RetrySubmitted {
        on input Retry
        guard { self.lifecycle_phase == Phase::Submitted && self.attempt_count < 3 }
        update {
            self.attempt_count += 1;
        }
        to Submitted
        emit RetryAttempted { attempt: self.attempt_count }
    }

    // --- Metadata (any active phase) ---

    transition SetMetaActive {
        on input SetMeta { key, value }
        guard { is_active_phase(self.lifecycle_phase) }
        update {
            self.metadata.insert(key, value);
        }
        to Draft
    }

    // --- Signal handling ---

    transition ValidationFailed {
        on signal ExternalValidation { valid }
        guard { self.lifecycle_phase == Phase::Submitted && !valid }
        update {
            self.failure_reason = Some("validation_failed");
        }
        to Cancelled
        emit OrderCancelled { order_id: self.order_id, reason: "validation_failed" }
    }
}
"#;

/// Derived-phase machine: counter with phase computed from field values.
/// Exercises the phase_projection block.
pub const COUNTER: &str = r#"
machine Counter {
    version: 1,
    rust: "test" / "counter",

    state {
        value: u64,
        active: bool,
        limit: u64,
    }

    init(Idle) {
        value = 0,
        active = false,
        limit = 10,
    }

    terminal [Stopped]

    phase CounterPhase {
        Idle,
        Counting,
        AtLimit,
        Stopped,
    }

    phase_projection {
        Stopped     when !self.active,
        AtLimit     when self.value >= self.limit,
        Counting    when self.value > 0,
        Idle,
    }

    input CounterInput {
        Start,
        Increment { amount: u64 },
        Decrement { amount: u64 },
        Reset,
        Stop,
    }

    effect CounterEffect {
        Started,
        LimitReached { value: u64, limit: u64 },
        CounterStopped { final_value: u64 },
    }

    transition StartIdle {
        on input Start
        guard { !self.active }
        update {
            self.active = true;
        }
        to Idle
        emit Started
    }

    transition IncrementActive {
        on input Increment { amount }
        guard { self.active && self.value + amount < self.limit }
        update {
            self.value = self.value + amount;
        }
        to Counting
    }

    transition IncrementToLimit {
        on input Increment { amount }
        guard { self.active && self.value + amount >= self.limit }
        update {
            self.value = self.limit;
        }
        to AtLimit
        emit LimitReached { value: self.limit, limit: self.limit }
    }

    transition DecrementActive {
        on input Decrement { amount }
        guard { self.active && self.value >= amount }
        update {
            self.value = self.value - amount;
        }
        to Counting
    }

    transition ResetActive {
        on input Reset
        guard { self.active }
        update {
            self.value = 0;
        }
        to Idle
    }

    transition StopActive {
        on input Stop
        guard { self.active }
        update {
            self.active = false;
        }
        to Stopped
        emit CounterStopped { final_value: self.value }
    }
}
"#;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn parse(source: &str) -> crate::ast::MachineDef {
        let tokens: proc_macro2::TokenStream = source.parse().expect("tokenize");
        crate::parse::parse_machine(tokens).expect("parse")
    }

    const REDACTED_TOKEN_MACHINE: &str = r#"
machine TokenProbe {
    version: 1,
    rust: "test" / "token_probe",

    state {
        phase: TokenPhase,
        issued: u64,
        #[redacted]
        channel_by_token: Map<String, String>,
    }

    init(Open) {
        issued = 0,
        channel_by_token = EmptyMap,
    }

    terminal []

    phase TokenPhase {
        Open,
    }

    input TokenInput {
        Record { channel_id: String, #[redacted] token: String },
    }

    effect TokenEffect {
        Recorded { #[redacted] token: String },
    }

    disposition Recorded => local seam NoOwnerRealization,

    transition RecordToken {
        on input Record { channel_id, token }
        guard { self.phase == Phase::Open }
        update {
            self.issued += 1;
            self.channel_by_token.insert(token, channel_id);
        }
        to Open
        emit Recorded { token: token }
    }
}
"#;

    const STRICT_READ_MACHINE: &str = r#"
machine StrictReadProbe {
    version: 1,
    rust: "test" / "strict_read_probe",

    state {
        phase: ProbePhase,
        reasons: Map<String, String>,
        ids: Set<String>,
    }

    init(Open) {
        reasons = EmptyMap,
        ids = EmptySet,
    }

    terminal []

    phase ProbePhase {
        Open,
    }

    input ProbeInput {
        Observe { id: String, reason: String },
        Sweep {},
    }

    effect ProbeEffect {
        Observed,
    }

    disposition Observed => local seam NoOwnerRealization,

    transition ObserveReason {
        on input Observe { id, reason }
        guard {
            self.phase == Phase::Open
                && (self.reasons.get_cloned(id).get("value") == reason
                    || self.reasons.get_copied(id).get("value") != reason)
        }
        update {}
        to Open
        emit Observed
    }

    transition SweepAll {
        on input Sweep {}
        guard {
            self.phase == Phase::Open
                && for_all(id in self.ids, self.reasons.get_cloned(id).get("value") == "")
        }
        update {}
        to Open
        emit Observed
    }
}
"#;

    fn count_strict(expr: &crate::ast::ExprDef) -> usize {
        let rendered = format!("{expr:?}");
        rendered.matches("MapValue").count()
    }

    #[test]
    fn guard_value_reads_become_strict_reads_outside_quantifier_bodies() {
        let mut def = parse(STRICT_READ_MACHINE);
        crate::strict_reads::normalize_guard_value_reads(&mut def);
        let guard = |name: &str| {
            def.transitions
                .iter()
                .find(|t| t.name == name)
                .expect("transition")
                .guards[0]
                .expr
                .clone()
        };
        // Both projections under `||` become strict reads, with no hoisted
        // membership conjunct: a read is an error only where it is evaluated.
        let observe = guard("ObserveReason");
        assert_eq!(count_strict(&observe), 2, "{observe:?}");
        assert!(crate::strict_reads::contains_map_value(&observe));
        assert!(!format!("{observe:?}").contains("MapContainsKey"));
        // A read inside a quantifier body keeps its lenient form.
        let sweep = guard("SweepAll");
        assert_eq!(count_strict(&sweep), 0, "{sweep:?}");
        assert!(!crate::strict_reads::contains_map_value(&sweep));
    }

    #[test]
    fn definedness_is_lazy_through_or_and_if() {
        use crate::ast::ExprDef;
        let mut def = parse(STRICT_READ_MACHINE);
        crate::strict_reads::normalize_guard_value_reads(&mut def);
        let observe = def
            .transitions
            .iter()
            .find(|t| t.name == "ObserveReason")
            .expect("transition")
            .guards[0]
            .expr
            .clone();
        let defined = crate::strict_reads::definedness(&observe).expect("strict reads present");
        // phase == Open && (A || B): defined is
        // (!(phase == Open) || (contains(A) && (A || contains(B)))).
        let rendered = format!("{defined:?}");
        assert_eq!(rendered.matches("MapContainsKey").count(), 2, "{rendered}");
        assert!(
            matches!(&defined, ExprDef::Or(_)),
            "the phase conjunct guards the rest lazily: {rendered}"
        );
        let top: &[ExprDef] = match &defined {
            ExprDef::Or(top) => top,
            _ => &[],
        };
        assert_eq!(top.len(), 2, "{rendered}");
        assert!(matches!(&top[0], ExprDef::Not(_)), "{rendered}");
        // The second membership test is only required when A is false.
        assert!(
            format!("{:?}", top[1]).contains("Or(["),
            "B's membership sits under A || ...: {rendered}"
        );
        // A guard without strict reads is trivially defined.
        let sweep = &def
            .transitions
            .iter()
            .find(|t| t.name == "SweepAll")
            .expect("transition")
            .guards[0]
            .expr;
        assert!(crate::strict_reads::definedness(sweep).is_none());
    }

    #[test]
    fn strict_guard_reads_generate_an_absent_key_refusal() {
        let mut def = parse(STRICT_READ_MACHINE);
        crate::strict_reads::normalize_guard_value_reads(&mut def);
        let rendered = crate::gen_dispatch::generate(&def).to_string();
        assert!(rendered.contains("AbsentMapKey"), "error variant missing");
        assert!(
            rendered.contains("__absent_map_key"),
            "refusal closure missing"
        );
        assert!(
            !rendered.contains("unwrap_or_default"),
            "a guard read must never default"
        );
        let schema = crate::gen_schema::generate(&def).to_string();
        assert!(
            schema.contains("Expr :: MapValue"),
            "schema keeps the strict read"
        );
    }

    #[test]
    fn redacted_attribute_marks_fields_and_drives_generated_debug() {
        let def = parse(REDACTED_TOKEN_MACHINE);
        let state: Vec<_> = def
            .state_fields
            .iter()
            .map(|f| (f.name.to_string(), f.redacted))
            .collect();
        assert!(state.contains(&("channel_by_token".to_owned(), true)));
        assert!(state.contains(&("issued".to_owned(), false)));
        let record = &def.inputs.variants[0].fields;
        assert!(!record[0].redacted && record[1].redacted);
        assert!(def.effects.variants[0].fields[0].redacted);

        let tokens: proc_macro2::TokenStream = REDACTED_TOKEN_MACHINE.parse().expect("tokenize");
        let expanded = crate::expand_machine(tokens).expect("expand").to_string();
        assert!(expanded.contains("FieldDisclosure :: Redacted"));
        assert!(expanded.contains("impl std :: fmt :: Debug for TokenProbeState"));
        assert!(expanded.contains("impl std :: fmt :: Debug for TokenInput"));
        assert!(expanded.contains("impl std :: fmt :: Debug for TokenEffect"));
        assert!(expanded.contains("\"<redacted>\""));
    }

    #[test]
    fn unsupported_field_attribute_is_rejected() {
        let source = REDACTED_TOKEN_MACHINE.replace(
            "#[redacted]\n        channel_by_token",
            "#[secret]\n        channel_by_token",
        );
        let tokens: proc_macro2::TokenStream = source.parse().expect("tokenize");
        let error = crate::parse::parse_machine(tokens).expect_err("unknown attribute must fail");
        assert!(error.to_string().contains("only `#[redacted]` is allowed"));
    }

    #[test]
    fn schema_shares_only_the_body_of_adjacent_equivalent_transitions() {
        use crate::ast::{ExprDef, GuardDef, TriggerKindDef, UpdateDef};
        let mut def = parse(TRAFFIC_LIGHT);
        let render = |def: &crate::ast::MachineDef| crate::gen_schema::generate(def).to_string();
        let shared = render(&def);
        // Adding rows and a shared body must not add wildcard import scopes.
        let (helpers, _) = shared.split_once("fn schema_uncached").unwrap();
        assert_eq!(helpers.matches(":: identity :: *").count(), 1);
        assert_eq!(helpers.matches(":: *").count(), 2);
        let owner = helpers
            .find("type __SchemaOwner = TrafficLightState")
            .unwrap();
        assert!(owner < helpers.find("use ").unwrap());
        assert!(helpers.contains("impl __SchemaOwner"));
        assert_eq!(shared.matches("fn __schema_transition_body_").count(), 1);
        assert_eq!(
            shared.matches("Self :: __schema_transition_body_").count(),
            2
        );
        // Each row still derives its own source phase and target, in DSL order.
        let first = shared.split("fn __schema_transition_0 ").nth(1).unwrap();
        let (green, rest) = first.split_once("fn __schema_transition_1 ").unwrap();
        let (red, _) = rest.split_once("fn __schema_transition_body_").unwrap();
        for (row, name, from, to) in [
            (green, "ToggleGreen", "Green", "Red"),
            (red, "ToggleRed", "Red", "Green"),
        ] {
            assert!(row.contains(name));
            let (_, after_from) = row
                .split_once(&format!("PhaseId :: parse (\"{from}\")"))
                .unwrap();
            assert!(after_from.contains(&format!("PhaseId :: parse (\"{to}\")")));
        }

        let separate = |def: &crate::ast::MachineDef| {
            assert!(!render(def).contains("__schema_transition_body_"));
        };
        def.transitions[1].trigger.kind = TriggerKindDef::Signal;
        separate(&def);
        def.transitions[1].trigger.kind = TriggerKindDef::Input;
        def.transitions[1].updates.push(UpdateDef::Assign {
            field: def.state_fields[0].name.clone(),
            value: ExprDef::Bool(true),
        });
        separate(&def);
        def.transitions[1].updates.clear();
        for t in &mut def.transitions {
            t.guards.push(GuardDef {
                name: "gate".into(),
                expr: ExprDef::Bool(true),
            });
        }
        assert!(render(&def).contains("__schema_transition_body_"));
        def.transitions[1].guards[1].name = "other".into();
        separate(&def);
        def.transitions[1].guards[1].name = "gate".into();
        def.transitions[1].guards[1].expr = ExprDef::Bool(false);
        separate(&def);
        def.transitions[1].guards[1].expr = ExprDef::Bool(true);
        def.transitions[1].effects.clear();
        separate(&def);
    }

    #[test]
    fn parse_traffic_light() {
        let def = parse(TRAFFIC_LIGHT);
        assert_eq!(def.name, "TrafficLight");
        assert_eq!(def.phase_enum.variants.len(), 2);
        assert_eq!(def.transitions.len(), 2);
        assert!(def.is_stored_phase());
        assert_eq!(def.phase_field_name().unwrap(), "phase");
    }

    #[test]
    fn parse_order_lifecycle() {
        let def = parse(ORDER_LIFECYCLE);
        assert_eq!(def.name, "OrderLifecycle");
        assert_eq!(def.version, 1);
        assert_eq!(def.phase_enum.variants.len(), 6);
        assert_eq!(def.state_fields.len(), 10);
        assert_eq!(def.inputs.variants.len(), 11);
        assert_eq!(def.signals.variants.len(), 1);
        assert_eq!(def.effects.variants.len(), 6);
        assert_eq!(def.helpers.len(), 1);
        assert_eq!(def.invariants.len(), 4);
        assert_eq!(def.transitions.len(), 12);
        assert_eq!(def.dispositions.len(), 6);
        assert_eq!(
            def.dispositions
                .iter()
                .find(|d| d.effect == "OrderCompleted")
                .and_then(|d| d.handoff_protocol.as_ref())
                .map(ToString::to_string)
                .as_deref(),
            Some("order_completion")
        );
        assert!(def.is_stored_phase());
        assert_eq!(def.phase_field_name().unwrap(), "lifecycle_phase");
        assert_eq!(def.terminal_phases.len(), 2);
    }

    const FOR_EACH_MACHINE: &str = r#"
machine BatchProbe {
    version: 1,
    rust: "test" / "batch_probe",

    state {
        phase: BatchPhase,
        queued_by_cursor: Map<u64, String>,
        pending: Set<u64>,
    }

    init(Open) {
        queued_by_cursor = EmptyMap,
        pending = EmptySet,
    }

    terminal []

    phase BatchPhase {
        Open,
    }

    input BatchInput {
        Take { cursors: Set<u64> },
    }

    effect BatchEffect {
        Taken { count: u64 },
    }

    disposition Taken => local seam NoOwnerRealization,

    transition TakeBatch {
        on input Take { cursors }
        guard { for_all(cursor in cursors, self.queued_by_cursor.contains_key(cursor)) }
        update {
            for cursor in cursors {
                self.queued_by_cursor.remove(cursor);
                self.pending.remove(cursor);
            }
        }
        to Open
        emit Taken { count: cursors.len() }
    }
}
"#;

    /// `for binding in collection { updates }` in an update block parses to
    /// UpdateDef::ForEach (with the Set/Map remove fix applied inside the
    /// loop), lowers to the schema IR's Update::ForEach, and generates a loop
    /// in the dispatch code.
    #[test]
    fn for_each_update_parses_lowers_and_generates_a_loop() {
        let def = parse(FOR_EACH_MACHINE);
        let transition = def
            .transitions
            .iter()
            .find(|t| t.name == "TakeBatch")
            .expect("TakeBatch");
        let for_each = match &transition.updates[0] {
            crate::ast::UpdateDef::ForEach {
                binding, updates, ..
            } => Some((binding.to_string(), updates.len())),
            _ => None,
        };
        assert_eq!(
            for_each,
            Some(("cursor".to_owned(), 2)),
            "expected a ForEach update over `cursor` with two inner updates"
        );

        let tokens: proc_macro2::TokenStream = FOR_EACH_MACHINE.parse().expect("tokenize");
        let rendered = crate::expand_machine(tokens)
            .expect("expand machine")
            .to_string();
        assert!(
            rendered.contains("Update :: ForEach"),
            "schema lowering must emit Update::ForEach: {rendered}"
        );
        assert!(
            rendered.contains("for cursor in"),
            "dispatch must generate the loop"
        );
        assert!(
            rendered.contains("pending . remove (& cursor)"),
            "set removal borrows the loop binding"
        );
        assert!(rendered.contains("queued_by_cursor . remove (& cursor)"));
    }

    #[test]
    fn removal_borrows_a_string_binding_before_reinsertion() {
        let source = FOR_EACH_MACHINE
            .replace("Map<u64, String>", "Map<String, String>")
            .replace("Set<u64>", "Set<String>")
            .replace(
                "self.pending.remove(cursor);",
                "self.pending.remove(cursor); self.pending.insert(cursor);",
            );
        let rendered = crate::expand_machine(source.parse().expect("tokenize"))
            .expect("expand machine")
            .to_string();
        assert!(rendered.contains("queued_by_cursor . remove (& cursor)"));
        assert!(rendered.contains("pending . remove (& cursor)"));
        assert!(rendered.contains("pending . insert (cursor . clone ())"));
    }

    #[test]
    fn for_each_update_binding_is_scoped_to_its_body() {
        let leaked = FOR_EACH_MACHINE.replace(
            "                self.pending.remove(cursor);\n            }",
            "                self.pending.remove(cursor);\n            }\n            self.pending.insert(cursor);",
        );
        assert_ne!(
            leaked, FOR_EACH_MACHINE,
            "the probe must change the machine"
        );
        let tokens: proc_macro2::TokenStream = leaked.parse().expect("tokenize");
        assert!(
            crate::expand_machine(tokens).is_err(),
            "a loop binding used outside its body must be rejected"
        );
    }

    #[test]
    fn schema_lowering_preserves_handoff_annotation() {
        let tokens: proc_macro2::TokenStream = ORDER_LIFECYCLE.parse().expect("tokenize");
        let expanded = crate::expand_machine(tokens).expect("expand machine");
        let rendered = expanded.to_string();

        assert!(
            rendered.contains("handoff_protocol : Some"),
            "generated schema must carry handoff_protocol = Some(...)"
        );
        assert!(
            rendered.contains("order_completion"),
            "generated schema must include the declared protocol id"
        );
    }

    // Idle-CPU regression gate at the generator level: the expanded machine
    // must construct its schema at most once per process. `schema_static`
    // caches the construction behind a `LazyLock`, and the owned `schema()`
    // accessor clones that cached value instead of re-running the
    // constructor (which re-parses every identifier slug).
    #[test]
    fn schema_accessor_is_cached_behind_lazylock() {
        let tokens: proc_macro2::TokenStream = ORDER_LIFECYCLE.parse().expect("tokenize");
        let expanded = crate::expand_machine(tokens).expect("expand machine");
        let rendered = expanded.to_string();

        assert!(
            rendered.contains("fn schema_static"),
            "generated impl must expose the cached schema_static accessor"
        );
        assert!(
            rendered.contains("LazyLock"),
            "schema construction must be cached behind a LazyLock static"
        );
        assert!(
            rendered.contains("fn schema_uncached"),
            "the raw constructor must be split out so only the cache runs it"
        );
        assert!(
            rendered.contains("Clone :: clone"),
            "the owned schema() accessor must clone the cached construction"
        );
    }

    #[test]
    fn parse_counter() {
        let def = parse(COUNTER);
        assert_eq!(def.name, "Counter");
        assert_eq!(def.phase_enum.variants.len(), 4);
        assert!(!def.is_stored_phase());
        assert!(def.phase_projection.is_some());
        let proj = def.phase_projection.as_ref().unwrap();
        assert_eq!(proj.rules.len(), 4);
        // Last rule (Idle) should be the fallback — no condition
        assert!(proj.rules[3].condition.is_none());
        assert_eq!(def.transitions.len(), 6);
    }

    #[test]
    fn order_lifecycle_transition_structure() {
        let def = parse(ORDER_LIFECYCLE);

        // Find CancelActive — should have a helper call guard
        let cancel = def
            .transitions
            .iter()
            .find(|t| t.name == "CancelActive")
            .expect("CancelActive transition");
        assert!(!cancel.guards.is_empty());
        assert_eq!(cancel.effects.len(), 1);
        assert_eq!(cancel.effects[0].variant, "OrderCancelled");
        assert_eq!(cancel.updates.len(), 3); // failure_reason, assigned_to, paid_at

        // Find PayAssigned — should have map insert in updates
        let pay = def
            .transitions
            .iter()
            .find(|t| t.name == "PayAssigned")
            .expect("PayAssigned transition");
        assert_eq!(pay.updates.len(), 2); // paid_at assign + metadata insert

        // Find RemoveItemDraft — should have conditional update
        let remove = def
            .transitions
            .iter()
            .find(|t| t.name == "RemoveItemDraft")
            .expect("RemoveItemDraft transition");
        // item_count decrement + conditional total_price update
        assert_eq!(remove.updates.len(), 2);
    }

    #[test]
    fn counter_phase_projection_conditions() {
        let def = parse(COUNTER);
        let proj = def.phase_projection.as_ref().unwrap();

        assert_eq!(proj.rules[0].phase, "Stopped");
        assert!(proj.rules[0].condition.is_some()); // !self.active

        assert_eq!(proj.rules[1].phase, "AtLimit");
        assert!(proj.rules[1].condition.is_some()); // self.value >= self.limit

        assert_eq!(proj.rules[2].phase, "Counting");
        assert!(proj.rules[2].condition.is_some()); // self.value > 0

        assert_eq!(proj.rules[3].phase, "Idle");
        assert!(proj.rules[3].condition.is_none()); // fallback
    }

    /// Non-literal arithmetic amount must be rejected by `validate`
    /// rather than silently coerced to `1` in schema codegen.
    pub const COUNTER_NON_LITERAL_INCREMENT: &str = r#"
machine CounterBad {
    version: 1,
    rust: "test" / "counter_bad",

    state {
        lifecycle_phase: CounterBadPhase,
        value: u64,
    }

    init(Idle) {
    }

    terminal []

    phase CounterBadPhase {
        Idle,
    }

    input CounterBadInput {
        Bump { amount: u64 },
    }

    effect CounterBadEffect {
        Bumped,
    }

    transition BumpIdle {
        on input Bump { amount }
        guard { self.lifecycle_phase == Phase::Idle }
        update {
            self.value += amount;
        }
        to Idle
    }
}
"#;

    #[test]
    fn validate_rejects_non_literal_increment_amount() {
        let tokens: proc_macro2::TokenStream =
            COUNTER_NON_LITERAL_INCREMENT.parse().expect("tokenize");
        let def = crate::parse::parse_machine(tokens).expect("parse");
        let err = crate::validate::validate(&def).expect_err("should reject non-literal amount");
        let msg = err.to_string();
        assert!(
            msg.contains("must be a u64 literal"),
            "expected literal-only error, got: {msg}"
        );
    }

    /// Non-literal map-increment amount must likewise be rejected.
    pub const MAP_NON_LITERAL_INCREMENT: &str = r#"
machine MapBad {
    version: 1,
    rust: "test" / "map_bad",

    state {
        lifecycle_phase: MapBadPhase,
        counts: Map<String, u64>,
        step: u64,
    }

    init(Idle) {
        step = 1,
    }

    terminal []

    phase MapBadPhase {
        Idle,
    }

    input MapBadInput {
        Tick { key: String },
    }

    effect MapBadEffect {
        Ticked,
    }

    transition TickIdle {
        on input Tick { key }
        guard { self.lifecycle_phase == Phase::Idle }
        update {
            self.counts.increment(key, self.step);
        }
        to Idle
    }
}
"#;

    #[test]
    fn validate_rejects_non_literal_map_increment_amount() {
        let tokens: proc_macro2::TokenStream = MAP_NON_LITERAL_INCREMENT.parse().expect("tokenize");
        let def = crate::parse::parse_machine(tokens).expect("parse");
        let err = crate::validate::validate(&def).expect_err("should reject non-literal amount");
        let msg = err.to_string();
        assert!(
            msg.contains("must be a u64 literal"),
            "expected literal-only error, got: {msg}"
        );
    }

    /// Literal arithmetic amount must parse AND validate.
    pub const COUNTER_LITERAL_INCREMENT: &str = r#"
machine CounterOk {
    version: 1,
    rust: "test" / "counter_ok",

    state {
        lifecycle_phase: CounterOkPhase,
        value: u64,
    }

    init(Idle) {
    }

    terminal []

    phase CounterOkPhase {
        Idle,
    }

    input CounterOkInput {
        Bump,
    }

    effect CounterOkEffect {
        Bumped,
    }

    transition BumpIdle {
        on input Bump
        guard { self.lifecycle_phase == Phase::Idle }
        update {
            self.value += 5;
        }
        to Idle
    }
}
"#;

    #[test]
    fn validate_accepts_literal_increment_amount() {
        let tokens: proc_macro2::TokenStream = COUNTER_LITERAL_INCREMENT.parse().expect("tokenize");
        let def = crate::parse::parse_machine(tokens).expect("parse");
        crate::validate::validate(&def).expect("literal amount should validate");
    }

    /// `self.phase != Phase::X` must derive to `all_phases \ {X}`, not
    /// silently widen to `all_phases`.
    pub const NEQ_PHASE_GUARD: &str = r#"
machine NeqPhase {
    version: 1,
    rust: "test" / "neq_phase",

    state {
        lifecycle_phase: NeqPhasePhase,
    }

    init(A) {
    }

    terminal [C]

    phase NeqPhasePhase {
        A,
        B,
        C,
    }

    input NeqPhaseInput {
        Ping,
    }

    effect NeqPhaseEffect {
        Pinged,
    }

    transition PingAnywhereButC {
        on input Ping
        guard { self.lifecycle_phase != Phase::C }
        update {}
        to A
    }
}
"#;

    #[test]
    fn neq_phase_guard_narrows_from_set() {
        let tokens: proc_macro2::TokenStream = NEQ_PHASE_GUARD.parse().expect("tokenize");
        let def = crate::parse::parse_machine(tokens).expect("parse");
        crate::validate::validate(&def).expect("valid machine");
        let t = def
            .transitions
            .iter()
            .find(|t| t.name == "PingAnywhereButC")
            .expect("transition");
        let from = crate::gen_schema::derive_from_phases(&def, t).expect("phase set should derive");
        // Expected: {A, B}, i.e. all phases minus C.
        assert_eq!(from.len(), 2, "expected A and B, got {from:?}");
        assert!(from.contains(&"A".to_string()));
        assert!(from.contains(&"B".to_string()));
        assert!(!from.contains(&"C".to_string()));
    }

    /// Conjunction of two phase-narrowing guards should intersect, not
    /// union (the old behavior). `phase == A && phase == B` is
    /// unsatisfiable and must be flagged.
    pub const AND_PHASE_GUARD_UNSAT: &str = r#"
machine AndPhaseUnsat {
    version: 1,
    rust: "test" / "and_phase_unsat",

    state {
        lifecycle_phase: AndPhaseUnsatPhase,
    }

    init(A) {
    }

    terminal []

    phase AndPhaseUnsatPhase {
        A,
        B,
    }

    input AndPhaseUnsatInput {
        Ping,
    }

    effect AndPhaseUnsatEffect {
        Pinged,
    }

    transition Impossible {
        on input Ping
        guard "a" { self.lifecycle_phase == Phase::A }
        guard "b" { self.lifecycle_phase == Phase::B }
        update {}
        to A
    }
}
"#;

    #[test]
    fn and_phase_guard_unsat_is_flagged() {
        let tokens: proc_macro2::TokenStream = AND_PHASE_GUARD_UNSAT.parse().expect("tokenize");
        let def = crate::parse::parse_machine(tokens).expect("parse");
        let err = crate::validate::validate(&def).expect_err("unsat phase conjunction");
        let msg = err.to_string();
        assert!(
            msg.contains("empty phase set"),
            "expected empty-phase-set error, got: {msg}"
        );
    }

    /// A guard that references the phase field in a shape this compiler
    /// does not analyze must be flagged, not silently widened to all
    /// phases. Here we use a comparison between the phase field and a
    /// bound variant from another enum — nonsensical, but the compiler
    /// should reject it rather than shrug and emit `from = all_phases`.
    pub const UNANALYZABLE_PHASE_GUARD: &str = r#"
machine Unanalyzable {
    version: 1,
    rust: "test" / "unanalyzable",

    state {
        lifecycle_phase: UnanalyzablePhase,
        counter: u64,
    }

    init(A) {
    }

    terminal []

    phase UnanalyzablePhase {
        A,
        B,
    }

    input UnanalyzableInput {
        Ping,
    }

    effect UnanalyzableEffect {
        Pinged,
    }

    transition Weird {
        on input Ping
        guard { self.lifecycle_phase == self.lifecycle_phase }
        update {}
        to A
    }
}
"#;

    #[test]
    fn unanalyzable_phase_guard_is_flagged() {
        let tokens: proc_macro2::TokenStream = UNANALYZABLE_PHASE_GUARD.parse().expect("tokenize");
        let def = crate::parse::parse_machine(tokens).expect("parse");
        let err = crate::validate::validate(&def).expect_err("unanalyzable phase guard");
        let msg = err.to_string();
        assert!(
            msg.contains("Phase::Variant") || msg.contains("not yet supported"),
            "expected precise/unsupported-shape error, got: {msg}"
        );
    }

    /// Helper-call guard (`helper(self.lifecycle_phase)`) should still
    /// resolve to the union of phase literals in the helper body.
    pub const HELPER_PHASE_GUARD: &str = r#"
machine HelperPhase {
    version: 1,
    rust: "test" / "helper_phase",

    state {
        lifecycle_phase: HelperPhasePhase,
    }

    init(A) {
    }

    terminal [D]

    phase HelperPhasePhase {
        A,
        B,
        C,
        D,
    }

    input HelperPhaseInput {
        Ping,
    }

    effect HelperPhaseEffect {
        Pinged,
    }

    helper is_active(p: HelperPhasePhase) -> bool {
        p == Phase::A || p == Phase::B
    }

    transition PingActive {
        on input Ping
        guard { is_active(self.lifecycle_phase) }
        update {}
        to A
    }
}
"#;

    #[test]
    fn helper_phase_guard_resolves_via_body() {
        let tokens: proc_macro2::TokenStream = HELPER_PHASE_GUARD.parse().expect("tokenize");
        let def = crate::parse::parse_machine(tokens).expect("parse");
        crate::validate::validate(&def).expect("valid machine");
        let t = def
            .transitions
            .iter()
            .find(|t| t.name == "PingActive")
            .expect("transition");
        let from = crate::gen_schema::derive_from_phases(&def, t).expect("phase set should derive");
        assert_eq!(from.len(), 2, "expected A and B, got {from:?}");
        assert!(from.contains(&"A".to_string()));
        assert!(from.contains(&"B".to_string()));
    }

    const UNDO: &str = r#"
machine Probe {
    version: 1,
    rust: "probe" / "machine",
    shared_authority_state,
    batch_guard Finish.allowed: GuardIndex,
    undo_prefix SUPPORTED: checkpoint_maps {
        key: index,
        phase: phase,
        inputs: [First, Second(placement = None), Finish],
        sets: [marked],
        maps: [labels],
    }
    state { phase: ProbePhase, marked: Set<u64>, labels: Map<u64, Option<String>>, epoch: u64, }
    init(Open) { marked = EmptySet, labels = EmptyMap, epoch = 0, }
    terminal []
    phase ProbePhase { Open, Closed, }
    input ProbeInput {
        First { index: u64 },
        Second { index: u64, placement: Option<u64> },
        Finish { index: u64 },
    }
    effect ProbeEffect { Done, }
    helper allowed(value: u64) -> bool { value == 7 }
    transition FirstRow {
        per_phase [Open]
        on input First { index }
        update { self.labels.insert(index, None); }
        to Open
    }
    transition Local {
        on input Second { index, placement }
        guard { self.phase == Phase::Open }
        guard { placement == None }
        update { if index == 7 { self.marked.insert(index); } else { self.marked.remove(index); } }
        to Open
    }
    transition Remote {
        on input Second { index, placement }
        guard { self.phase == Phase::Open }
        guard { placement != None }
        update { self.epoch += 1; }
        to Open
    }
    transition Last {
        on input Finish { index }
        guard { self.phase == Phase::Open }
        guard { allowed(index) }
        update { self.epoch += 1; }
        to Open
    }
}
"#;

    #[test]
    fn undo_prefix_emits_checked_shape_and_map_types() {
        let expanded =
            crate::expand_machine(UNDO.parse().expect("tokenize")).expect("valid prefix");
        let text = expanded.to_string();
        assert!(text.contains("const SUPPORTED : bool = true"));
        assert!(text.contains("phase , [marked] , [First , Second (placement) , Finish] , index , labels : Option < String >"));
        assert!(text.contains("__batch_index . allowed (& index)"));
        assert!(text.contains("marked . remove (& index)"));
        // A successful terminal arm can touch the whole state. It must be
        // the final operation that can refuse, before any of its updates.
        let file = syn::parse2::<syn::File>(expanded).expect("generated Rust");
        let body = file
            .items
            .into_iter()
            .find_map(|item| {
                let syn::Item::Impl(item) = item else {
                    return None;
                };
                item.items.into_iter().find_map(|method| match method {
                    syn::ImplItem::Fn(f) if f.sig.ident == "apply_input_finish" => Some(f.block),
                    _ => None,
                })
            })
            .expect("terminal input");
        let [syn::Stmt::Expr(syn::Expr::If(branch), None), tail] = body.stmts.as_slice() else {
            unreachable!("review terminal dispatch changes")
        };
        assert_eq!(*tail, syn::Stmt::Expr(syn::parse_quote!(Ok(())), None));
        assert_eq!(
            branch.then_branch,
            syn::parse_quote!({
                let __machine_state = std::sync::Arc::make_mut(&mut self.state);
                __machine_state.epoch += 1u64;
                __machine_state.phase = ProbePhase::Open;
            })
        );
    }

    #[test]
    fn undo_prefix_rejects_unsupported_footprints() {
        for (from, to, why) in [
            ("shared_authority_state,", "", "shared state"),
            ("phase: phase,", "phase: epoch,", "stored phase"),
            ("key: index", "key: missing", "input key"),
            (
                "Second(placement = None)",
                "Unknown",
                "unknown undo_prefix input",
            ),
            (
                "Second(placement = None)",
                "Second(placement = Some)",
                "field = None",
            ),
            (
                "Second(placement = None)",
                "Second(typo = None)",
                "absent binding",
            ),
            (
                "First, Second",
                "First, First, Second",
                "invalid undo_prefix input",
            ),
            ("maps: [labels]", "maps: []", "uncovered undo_prefix write"),
            (
                "sets: [marked]",
                "sets: [marked,marked]",
                "duplicate undo_prefix field",
            ),
            (
                "sets: [marked],\n        maps: [labels]",
                "sets: [],\n        maps: [marked, labels]",
                "wrong undo_prefix collection",
            ),
            (
                "placement != None",
                "placement != None || index == 7",
                "unsupported undo_prefix write",
            ),
            (
                "self.marked.remove(index);",
                "self.marked.remove(index); self.epoch += 1;",
                "unsupported undo_prefix write",
            ),
            (
                "self.marked.insert(index)",
                "self.marked.insert(7)",
                "unsupported undo_prefix write",
            ),
            (
                "self.labels.insert(index, None)",
                "self.labels.insert(7, None)",
                "unsupported undo_prefix write",
            ),
            (
                "self.labels.insert(index, None);",
                "for other in self.marked { self.labels.insert(other, None); }",
                "unsupported undo_prefix write",
            ),
            (
                "guard { placement == None }",
                "guard { placement != None }",
                "missing eligible undo_prefix transition",
            ),
            (
                "to Open\n    }\n}",
                "to Closed\n    }\n}",
                "phase self-loop",
            ),
        ] {
            let source = UNDO.replacen(from, to, 1);
            assert_ne!(source, UNDO);
            let error = crate::expand_machine(source.parse().expect("tokenize"))
                .expect_err("unsupported prefix");
            assert!(error.to_string().contains(why), "{from}: {error}");
        }
    }

    const BATCH_GUARD: &str = r#"
machine GuardProbe {
    version: 1,
    rust: "test" / "guard_probe",
    batch_guard Check.allowed: GuardIndex,
    state { phase: ProbePhase, accepted: bool, }
    init(Open) { accepted = false, }
    terminal []
    phase ProbePhase { Open, }
    input ProbeInput { Check { index: u64 }, Record { index: u64 }, }
    effect ProbeEffect { Accepted, }
    helper allowed(value: u64) -> bool { value == 7 }
    transition CheckOpen {
        on input Check { index }
        guard { self.phase == Phase::Open && allowed(index) }
        update {}
        to Open
    }
    transition RecordOpen {
        on input Record { index }
        guard { self.phase == Phase::Open }
        update { self.accepted = allowed(index); }
        to Open
    }
}
"#;

    #[test]
    fn batch_guard_finds_nested_call_and_keeps_input_named_index() {
        let tokens = BATCH_GUARD.parse().expect("tokenize");
        let expanded = crate::expand_machine(tokens)
            .expect("valid batch guard")
            .to_string();
        assert!(expanded.contains("__batch_index . allowed (& index)"));
        assert!(expanded.contains("Self :: allowed (& index)"));
    }

    #[test]
    fn batch_guard_rejects_typos_and_calls_outside_the_target_guard() {
        for (target, diagnostic) in [
            ("Chek.allowed", "unknown batch_guard input variant `Chek`"),
            ("Check.allowd", "unknown batch_guard helper `allowd`"),
            ("Record.allowed", "not called in a guard on input `Record`"),
        ] {
            let source = BATCH_GUARD.replace("Check.allowed", target);
            let err = crate::expand_machine(source.parse().expect("tokenize"))
                .expect_err("unmatched batch guard must fail");
            assert!(err.to_string().contains(diagnostic), "{target}: {err}");
        }
    }

    /// Non-phase guards alone leave `from` as all phases (legitimate —
    /// the guard doesn't constrain the phase).
    pub const NONPHASE_GUARD: &str = r#"
machine NonPhase {
    version: 1,
    rust: "test" / "non_phase",

    state {
        lifecycle_phase: NonPhasePhase,
        counter: u64,
    }

    init(A) {
    }

    terminal []

    phase NonPhasePhase {
        A,
        B,
    }

    input NonPhaseInput {
        Ping,
    }

    effect NonPhaseEffect {
        Pinged,
    }

    transition PingIfPositive {
        on input Ping
        guard { self.counter > 0 }
        update {}
        to A
    }
}
"#;

    #[test]
    fn nonphase_guard_leaves_from_as_all_phases() {
        let tokens: proc_macro2::TokenStream = NONPHASE_GUARD.parse().expect("tokenize");
        let def = crate::parse::parse_machine(tokens).expect("parse");
        crate::validate::validate(&def).expect("valid machine");
        let t = def
            .transitions
            .iter()
            .find(|t| t.name == "PingIfPositive")
            .expect("transition");
        let from = crate::gen_schema::derive_from_phases(&def, t).expect("phase set should derive");
        assert_eq!(from, vec!["A".to_string(), "B".to_string()]);
    }

    /// Two helpers that call each other form a helper-call cycle, which has no
    /// topological order. `validate` must fail closed instead of letting
    /// codegen fall back to an arbitrary helper order.
    pub const HELPER_CYCLE: &str = r#"
machine HelperCycle {
    version: 1,
    rust: "test" / "helper_cycle",

    state {
        phase: HelperCyclePhase,
    }

    init(A) {
    }

    terminal []

    phase HelperCyclePhase {
        A,
        B,
    }

    input HelperCycleInput {
        Ping,
    }

    effect HelperCycleEffect {
        Pinged,
    }

    helper alpha(p: HelperCyclePhase) -> bool {
        beta(p)
    }

    helper beta(p: HelperCyclePhase) -> bool {
        alpha(p)
    }

    transition PingActive {
        on input Ping
        guard { alpha(self.phase) }
        update {}
        to A
    }
}
"#;

    #[test]
    fn helper_call_cycle_fails_closed() {
        let tokens: proc_macro2::TokenStream = HELPER_CYCLE.parse().expect("tokenize");
        let def = crate::parse::parse_machine(tokens).expect("parse");
        let result = crate::validate::validate(&def);
        let err = result.expect_err("helper-call cycle must fail validation");
        let msg = err.to_string();
        assert!(
            msg.contains("helper-call cycle detected"),
            "expected helper-call cycle error, got: {msg}"
        );
    }

    /// A guard that reads the phase only through a helper call is removed by
    /// schema lowering, and a phase call conjoined with another test keeps only
    /// the other conjunct: the lowered model admits the arm in every phase while
    /// production refuses some of them. Member-residency arms therefore split
    /// per phase and never pass the phase to a call (the machine-schema guard
    /// scan enforces that for them).
    #[test]
    fn schema_lowering_strips_a_guard_call_taking_the_phase() {
        let def = parse(ORDER_LIFECYCLE);
        let first_guard = |name: &str| {
            def.transitions
                .iter()
                .find(|t| t.name == name)
                .expect("transition")
                .guards[0]
                .expr
                .clone()
        };

        let cancel = first_guard("CancelActive");
        assert!(crate::gen_schema::guard_mentions_phase(&def, &cancel));
        assert!(!crate::gen_schema::is_source_phase_guard(&def, &cancel));
        assert!(
            crate::gen_schema::strip_phase_guards(&def, &cancel).is_none(),
            "a guard call taking the phase is removed from the lowered guards"
        );

        let tag = first_guard("TagActive");
        assert!(crate::gen_schema::guard_mentions_phase(&def, &tag));
        let lowered = crate::gen_schema::strip_phase_guards(&def, &tag)
            .expect("the conjunct that does not read the phase stays");
        assert!(!crate::gen_schema::guard_mentions_phase(&def, &lowered));
        assert!(format!("{lowered:?}").contains("Contains"), "{lowered:?}");

        let draft = first_guard("AddItemDraft");
        assert!(crate::gen_schema::is_source_phase_guard(&def, &draft));
        assert!(crate::gen_schema::strip_phase_guards(&def, &draft).is_none());
    }

    const NESTED_PHASE_CALL: &str = r#"
machine NestedPhaseProbe {
    version: 1,
    rust: "test" / "nested_phase_probe",

    state {
        lifecycle_phase: NestedPhase,
        ready: bool,
    }

    init(Open) {
        ready = false,
    }

    terminal []

    phase NestedPhase {
        Open,
        Closed,
    }

    input NestedInput {
        Poke,
    }

    effect NestedEffect {
        Poked,
    }

    disposition Poked => local seam NoOwnerRealization,

    helper is_open(p: NestedPhase) -> bool {
        p == Phase::Open
    }

    transition PokeMixed {
        on input Poke
        guard "mixed" { is_open(self.lifecycle_phase) == true || self.ready == true }
        update {}
        to Open
        emit Poked
    }

    transition PokeNested {
        on input Poke
        guard "nested" { is_open(self.lifecycle_phase) == true }
        update {}
        to Open
        emit Poked
    }
}
"#;

    /// A phase call inside a comparison or a disjunction is not a bare phase
    /// read, so lowering keeps it: the guard detector must still see it, or a
    /// mixed member-residency guard would pass the scan unnoticed.
    #[test]
    fn a_phase_call_inside_a_comparison_or_disjunction_is_still_a_phase_read() {
        let def = parse(NESTED_PHASE_CALL);
        let first_guard = |name: &str| {
            def.transitions
                .iter()
                .find(|t| t.name == name)
                .expect("transition")
                .guards[0]
                .expr
                .clone()
        };

        let mixed = first_guard("PokeMixed");
        assert!(crate::gen_schema::guard_mentions_phase(&def, &mixed));
        assert!(!crate::gen_schema::is_source_phase_guard(&def, &mixed));
        let lowered = crate::gen_schema::strip_phase_guards(&def, &mixed)
            .expect("a disjunct that is not a bare phase read stays");
        assert!(
            crate::gen_schema::guard_mentions_phase(&def, &lowered),
            "{lowered:?}"
        );

        let nested = first_guard("PokeNested");
        assert!(crate::gen_schema::guard_mentions_phase(&def, &nested));
        assert!(crate::gen_schema::strip_phase_guards(&def, &nested).is_some());
    }
}
