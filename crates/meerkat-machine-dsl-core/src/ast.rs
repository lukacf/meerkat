use proc_macro2::Span;
use syn::Ident;

/// Top-level machine definition parsed from the DSL.
#[derive(Debug)]
pub struct MachineDef {
    pub name: Ident,
    pub version: u32,
    pub rust_crate: String,
    pub rust_module: String,
    /// Share immutable authority versions until a guarded transition writes.
    pub shared_authority_state: bool,
    /// Optional runtime implementation of a guard's batch-local read index.
    /// (input variant, indexed helper name, index type).
    pub batch_guard: Option<(Ident, Ident, Ident)>,
    /// Optional runtime signal index, discarded on non-preserving events.
    pub signal_guard: Option<(Ident, Ident, Ident)>,
    pub undo_prefix: Option<UndoPrefix>,
    pub state_fields: Vec<FieldDef>,
    pub init_phase: Ident,
    pub init_fields: Vec<InitFieldDef>,
    pub terminal_phases: Vec<Ident>,
    pub phase_enum: PhaseEnumDef,
    pub phase_projection: Option<PhaseProjectionDef>,
    pub inputs: EnumDef,
    pub surface_only_inputs: Vec<Ident>,
    pub signals: EnumDef,
    pub effects: EnumDef,
    pub helpers: Vec<HelperDef>,
    pub invariants: Vec<InvariantDef>,
    pub transitions: Vec<TransitionDef>,
    pub dispositions: Vec<DispositionDef>,
}

/// One key's rollback footprint before the last input of a fixed sequence.
/// A prefix input may require an optional binding to be absent.
#[derive(Debug)]
pub struct UndoPrefix {
    pub marker: Ident,
    pub callback: Ident,
    pub key: Ident,
    pub phase: Ident,
    pub inputs: Vec<(Ident, Option<Ident>)>,
    pub sets: Vec<Ident>,
    pub maps: Vec<Ident>,
}

impl MachineDef {
    /// Returns the name of the phase field if this is a stored-phase machine.
    ///
    /// A stored-phase machine has a state field whose type name matches
    /// the phase enum name.
    pub fn phase_field_name(&self) -> Option<&Ident> {
        let phase_type_name = self.phase_enum.name.to_string();
        self.state_fields.iter().find_map(|f| {
            if f.ty.is_named(&phase_type_name) {
                Some(&f.name)
            } else {
                None
            }
        })
    }

    pub fn is_stored_phase(&self) -> bool {
        self.phase_field_name().is_some()
    }
}

// ---------------------------------------------------------------------------
// Field and type definitions
// ---------------------------------------------------------------------------

#[derive(Debug)]
#[allow(dead_code)] // span used for future error reporting
pub struct FieldDef {
    pub name: Ident,
    pub ty: TypeDef,
    pub span: Span,
    /// `#[redacted]`: generated `Debug` must not print this field's value.
    pub redacted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeDef {
    Bool,
    U32,
    U64,
    String,
    Option(Box<TypeDef>),
    Seq(Box<TypeDef>),
    Set(Box<TypeDef>),
    Map(Box<TypeDef>, Box<TypeDef>),
    Named(Ident),
    /// Enum type reference (maps to TypeRef::Enum in schema)
    Enum(Ident),
}

impl TypeDef {
    pub fn is_named(&self, name: &str) -> bool {
        matches!(self, TypeDef::Named(ident) if ident == name)
            || matches!(self, TypeDef::Enum(ident) if ident == name)
    }
}

#[derive(Debug)]
pub struct InitFieldDef {
    pub name: Ident,
    pub value: ExprDef,
    pub span: Span,
}

// ---------------------------------------------------------------------------
// Phase definitions
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct PhaseEnumDef {
    pub name: Ident,
    pub variants: Vec<Ident>,
}

#[derive(Debug)]
pub struct PhaseProjectionDef {
    pub rules: Vec<PhaseProjectionRule>,
}

#[derive(Debug)]
pub struct PhaseProjectionRule {
    pub phase: Ident,
    /// `None` means this is the fallback (last rule, always matches).
    pub condition: Option<ExprDef>,
}

// ---------------------------------------------------------------------------
// Enum definitions (inputs, signals, effects)
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct EnumDef {
    pub name: Ident,
    pub variants: Vec<VariantDef>,
}

#[derive(Debug)]
pub struct VariantDef {
    pub name: Ident,
    pub fields: Vec<FieldDef>,
}

// ---------------------------------------------------------------------------
// Helpers and invariants
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct HelperDef {
    pub name: Ident,
    pub params: Vec<FieldDef>,
    pub return_ty: TypeDef,
    pub body: ExprDef,
}

#[derive(Debug)]
pub struct InvariantDef {
    pub name: Ident,
    pub expr: ExprDef,
}

// ---------------------------------------------------------------------------
// Transitions
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct TransitionDef {
    pub name: Ident,
    /// If set, this transition is expanded into one per listed phase, with
    /// phase-specific naming (e.g., `DoThingIdle`, `DoThingAttached`).
    /// Each expanded transition gets a `self.lifecycle_phase == Phase::X` guard
    /// prepended and a `to X` target.
    pub per_phase: Option<Vec<Ident>>,
    pub trigger: TriggerDef,
    /// Guard blocks. Multiple named guards are supported:
    /// ```text
    /// guard "name1" { expr1 }
    /// guard "name2" { expr2 }
    /// ```
    /// An unnamed guard (no string literal) gets an empty-string name.
    /// All guards are ANDed for dispatch; each emits a separate Guard in the schema.
    pub guards: Vec<GuardDef>,
    pub updates: Vec<UpdateDef>,
    pub to_phase: Ident,
    pub effects: Vec<EffectEmitDef>,
    pub span: Span,
}

impl TransitionDef {
    /// Returns the combined guard expression (all guards ANDed), or `None` if
    /// there are no guards. Used by schema `from`-derivation.
    pub fn combined_guard(&self) -> Option<ExprDef> {
        match self.guards.len() {
            0 => None,
            1 => Some(self.guards[0].expr.clone()),
            _ => Some(ExprDef::And(
                self.guards.iter().map(|g| g.expr.clone()).collect(),
            )),
        }
    }

    /// Whether this transition has any guards at all.
    pub fn has_guards(&self) -> bool {
        !self.guards.is_empty()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum TriggerKindDef {
    Input,
    Signal,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TriggerDef {
    pub kind: TriggerKindDef,
    pub variant: Ident,
    pub bindings: Vec<Ident>,
}

/// A single guard block: `guard ["name"] { expr }`.
#[derive(Debug, Clone)]
pub struct GuardDef {
    /// Guard name (empty string if unnamed).
    pub name: String,
    pub expr: ExprDef,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectEmitDef {
    pub variant: Ident,
    pub fields: Vec<(Ident, ExprDef)>,
}

// ---------------------------------------------------------------------------
// Expressions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprDef {
    // Literals
    Bool(bool),
    U64(u64),
    U64Max,
    StringLit(String),
    None,
    Some(Box<ExprDef>),
    EmptySeq,
    EmptySet,
    EmptyMap,

    // References
    Field(Ident),
    Binding(Ident),
    CurrentPhase,
    Phase(Ident),
    /// Typed enum variant literal: `EnumName::Variant`
    NamedVariant {
        enum_name: Ident,
        variant: Ident,
    },
    FieldAccess {
        base: Box<ExprDef>,
        field: Ident,
    },
    EnumVariantIs {
        value: Box<ExprDef>,
        enum_name: Ident,
        variant: Ident,
        data_variant: bool,
    },
    EnumStringSetPayload {
        value: Box<ExprDef>,
        enum_name: Ident,
        variant: Ident,
        field: String,
    },

    // Boolean operators
    Not(Box<ExprDef>),
    And(Vec<ExprDef>),
    Or(Vec<ExprDef>),

    // Comparisons
    Eq(Box<ExprDef>, Box<ExprDef>),
    Neq(Box<ExprDef>, Box<ExprDef>),
    Gt(Box<ExprDef>, Box<ExprDef>),
    Gte(Box<ExprDef>, Box<ExprDef>),
    Lt(Box<ExprDef>, Box<ExprDef>),
    Lte(Box<ExprDef>, Box<ExprDef>),

    // Arithmetic
    Add(Box<ExprDef>, Box<ExprDef>),
    Sub(Box<ExprDef>, Box<ExprDef>),

    // Collection operations
    Contains {
        collection: Box<ExprDef>,
        value: Box<ExprDef>,
    },
    /// Map key existence check — emits `.contains_key(&k)` (vs `Contains`
    /// which emits `.contains(&v)` for sets).
    MapContainsKey {
        map: Box<ExprDef>,
        key: Box<ExprDef>,
    },
    Len(Box<ExprDef>),
    Count {
        collection: Box<ExprDef>,
        value: Box<ExprDef>,
    },
    MapGet {
        map: Box<ExprDef>,
        key: Box<ExprDef>,
    },
    /// Map lookup returning `Option<V>` (not `Option<&V>`) — emits
    /// `.get(&k).copied()`. Required when the guard compares a map value
    /// against a typed enum literal like `Some(OperationStatus::Running)`:
    /// plain `MapGet` returns `Option<&V>` which has no `PartialEq` impl
    /// against `Option<V>`. `V` must be `Copy`.
    MapGetCopied {
        map: Box<ExprDef>,
        key: Box<ExprDef>,
    },
    /// Map lookup returning `Option<V>` via `.get(&k).cloned()`. Required
    /// when the guard compares a map value against a typed non-`Copy`
    /// value wrapped in `Some(...)` (e.g. `Option<SessionId>` where
    /// `SessionId` wraps `String`). `V: Clone` must hold.
    MapGetCloned {
        map: Box<ExprDef>,
        key: Box<ExprDef>,
    },
    MapKeys(Box<ExprDef>),
    /// Strict map read produced by normalization, never parsed: a guard's
    /// value-projected read (`m.get_cloned(k).get("value")` and friends)
    /// becomes this, so an absent key refuses the input in Rust and is a
    /// TLC error in TLA+ instead of a silent default (#1811).
    MapValue {
        map: Box<ExprDef>,
        key: Box<ExprDef>,
    },

    // Quantifiers
    ForAll {
        binding: Ident,
        over: Box<ExprDef>,
        body: Box<ExprDef>,
    },
    Exists {
        binding: Ident,
        over: Box<ExprDef>,
        body: Box<ExprDef>,
    },

    // Method-style calls
    IsSome(Box<ExprDef>),
    IsNone(Box<ExprDef>),

    // Helper call
    Call {
        helper: Ident,
        args: Vec<ExprDef>,
    },

    // Conditional
    IfElse {
        condition: Box<ExprDef>,
        then_expr: Box<ExprDef>,
        else_expr: Box<ExprDef>,
    },
}

// ---------------------------------------------------------------------------
// Updates
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // variants used by generated code, not all exercised in tests yet
pub enum UpdateDef {
    Assign {
        field: Ident,
        value: ExprDef,
    },
    Increment {
        field: Ident,
        amount: ExprDef,
    },
    Decrement {
        field: Ident,
        amount: ExprDef,
    },
    SetInsert {
        field: Ident,
        value: ExprDef,
    },
    SetRemove {
        field: Ident,
        value: ExprDef,
    },
    MapInsert {
        field: Ident,
        key: ExprDef,
        value: ExprDef,
    },
    MapIncrement {
        field: Ident,
        key: ExprDef,
        amount: ExprDef,
    },
    MapDecrement {
        field: Ident,
        key: ExprDef,
        amount: ExprDef,
    },
    MapRemove {
        field: Ident,
        key: ExprDef,
    },
    Conditional {
        condition: ExprDef,
        then_updates: Vec<UpdateDef>,
        else_updates: Vec<UpdateDef>,
    },
    /// `for binding in over { updates }`: apply `updates` once per element of
    /// the set or sequence `over`, with `binding` bound to the element.
    ForEach {
        binding: Ident,
        over: ExprDef,
        updates: Vec<UpdateDef>,
    },
}

// ---------------------------------------------------------------------------
// Effect dispositions
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum DispositionKind {
    Local,
    External,
    Routed(Vec<Ident>),
}

/// Schema-owned classification of an effect's ownership boundary, declared on
/// the disposition via the required `seam <Classification>` clause.
///
/// Mirrors `meerkat_machine_schema::SeamClassification`. Held as a dsl-core-local
/// enum (like [`DispositionKind`]) because dsl-core is a dependency *of* the
/// schema crate and cannot depend back on it; `gen_schema` emits the matching
/// `SeamClassification::<Variant>` tokens into the generated schema.
#[derive(Debug, Clone, Copy)]
pub enum SeamClass {
    NoOwnerRealization,
    OwnerRealizationOnly,
    OwnerRealizationPlusFeedback,
    SurfaceResultAlignment,
}

#[derive(Debug)]
pub struct DispositionDef {
    pub effect: Ident,
    pub kind: DispositionKind,
    pub handoff_protocol: Option<Ident>,
    pub seam_classification: SeamClass,
}
