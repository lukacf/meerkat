//! Explicit typed-record projection of a machine schema.
//!
//! The validated wrapper deliberately offers no raw schema accessor or conversion.
//! Reassembling a legacy schema from a view does not preserve typed qualification.

use crate::identity::{
    FieldId, InputVariantId, MachineId, NamedTypeBinding, NamedTypeId, RustTypeAtom,
};
use crate::machine::{
    CommandPlanSchema, EffectDispositionRule, EnumSchema, HelperSchema, InputFieldDomain,
    InvariantSchema, MachineSchema, MachineSchemaError, RustBinding, StateSchema, TransitionSchema,
    TypeRef,
};
use crate::{CompositionSchema, CompositionSchemaError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// One ordered field of an opt-in record binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypedRecordField {
    pub name: FieldId,
    pub ty: TypeRef,
}

impl TypedRecordField {
    /// Construct a field from a trusted catalog identifier.
    ///
    /// # Panics
    /// Panics if `name` is not a valid field identifier. Untrusted identifiers
    /// should be parsed with `FieldId::parse` before constructing a field.
    #[allow(clippy::panic)]
    pub fn new(name: &str, ty: TypeRef) -> Self {
        let name = match FieldId::parse(name) {
            Ok(name) => name,
            Err(error) => panic!("invalid typed-record field: {error}"),
        };
        Self { name, ty }
    }
}

/// Rust record path and ordered recursive field shapes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypedRecordBinding {
    pub path: String,
    pub fields: Vec<TypedRecordField>,
}

impl TypedRecordBinding {
    pub fn new(path: impl Into<String>, fields: Vec<TypedRecordField>) -> Self {
        Self {
            path: path.into(),
            fields,
        }
    }
}

/// Named record overlays in deterministic key order.
pub type TypedRecordMetadata = BTreeMap<NamedTypeId, TypedRecordBinding>;

/// The only binding alternatives exposed by a typed schema view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedNamedTypeBinding<'a> {
    Legacy(&'a NamedTypeBinding),
    Record {
        name: &'a NamedTypeId,
        binding: &'a TypedRecordBinding,
    },
}

/// Borrowed schema components with every named binding already resolved.
#[derive(Debug)]
pub struct TypedMachineView<'a> {
    pub machine: &'a MachineId,
    pub version: u32,
    pub rust: &'a RustBinding,
    pub state: &'a StateSchema,
    pub inputs: &'a EnumSchema,
    pub surface_only_inputs: &'a Vec<InputVariantId>,
    pub runtime_internal_inputs: &'a Vec<InputVariantId>,
    pub tlc_representative_inputs: &'a Vec<InputVariantId>,
    pub signals: &'a EnumSchema,
    pub effects: &'a EnumSchema,
    pub helpers: &'a Vec<HelperSchema>,
    pub derived: &'a Vec<HelperSchema>,
    pub command_plans: &'a Vec<CommandPlanSchema>,
    pub invariants: &'a Vec<InvariantSchema>,
    pub transitions: &'a Vec<TransitionSchema>,
    pub effect_dispositions: &'a Vec<EffectDispositionRule>,
    pub named_types: Vec<ResolvedNamedTypeBinding<'a>>,
    pub ci_step_limit: Option<u32>,
    pub tlc_model: &'a Option<crate::MachineTlcModel>,
    pub deep_domain_overrides: &'a std::collections::BTreeMap<String, usize>,
    pub input_field_domains: &'a Vec<InputFieldDomain>,
}

/// A schema and its explicitly supplied record metadata, owned together.
///
/// An empty overlay is valid for a legacy schema. Validation establishes the
/// supplied descriptor's consistency, not identity with the canonical catalog.
/// Choose `canonical_typed_machine_catalog` or `dsl_typed_meerkat_machine` for
/// the canonical complete-record projection; renderers check that identity
/// separately. No accessor silently discards this descriptor's metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedMachineSchema {
    schema: MachineSchema,
    records: TypedRecordMetadata,
}

/// Validation failure at an explicit typed schema/catalog boundary.
#[derive(Debug, thiserror::Error)]
pub enum TypedSchemaError {
    #[error(transparent)]
    Machine(Box<MachineSchemaError>),
    #[error(transparent)]
    Composition(Box<CompositionSchemaError>),
    #[error("invalid typed record {name}: {reason}")]
    InvalidRecord { name: NamedTypeId, reason: String },
    #[error("duplicate typed machine {machine}")]
    DuplicateMachine { machine: MachineId },
    #[error("record domain {name} differs between {first_machine} and {second_machine}")]
    ConflictingRecordDomain {
        name: NamedTypeId,
        first_machine: MachineId,
        second_machine: MachineId,
    },
    #[error("record path {path} has incompatible definitions for {first} and {second}")]
    ConflictingRecordPath {
        path: String,
        first: NamedTypeId,
        second: NamedTypeId,
    },
}

impl From<MachineSchemaError> for TypedSchemaError {
    fn from(error: MachineSchemaError) -> Self {
        Self::Machine(Box::new(error))
    }
}

impl From<CompositionSchemaError> for TypedSchemaError {
    fn from(error: CompositionSchemaError) -> Self {
        Self::Composition(Box::new(error))
    }
}

impl TypedMachineSchema {
    pub fn try_new(
        schema: MachineSchema,
        records: TypedRecordMetadata,
    ) -> Result<Self, TypedSchemaError> {
        let typed = Self { schema, records };
        typed.validate()?;
        Ok(typed)
    }

    pub fn validate(&self) -> Result<(), TypedSchemaError> {
        validate_record_metadata(&self.schema, &self.records)?;
        self.schema.validate_with_record_metadata(&self.records)?;
        Ok(())
    }

    pub fn record_metadata(&self) -> &TypedRecordMetadata {
        &self.records
    }

    /// Canonical versioned metadata bytes: sorted named keys, ordered fields.
    pub fn metadata_json(&self) -> Result<Vec<u8>, serde_json::Error> {
        #[derive(Serialize)]
        struct Metadata<'a> {
            format_version: u32,
            records: &'a TypedRecordMetadata,
        }
        serde_json::to_vec(&Metadata {
            format_version: 1,
            records: &self.records,
        })
    }

    /// SHA-256 of exactly the versioned bytes returned by `metadata_json`.
    ///
    /// This binds record metadata only. Complete generated-artifact or proof
    /// identity must also bind transition/model inputs and generated bytes.
    pub fn metadata_digest(&self) -> Result<String, serde_json::Error> {
        Ok(format!("{:x}", Sha256::digest(self.metadata_json()?)))
    }

    pub fn view(&self) -> TypedMachineView<'_> {
        TypedMachineView {
            machine: &self.schema.machine,
            version: self.schema.version,
            rust: &self.schema.rust,
            state: &self.schema.state,
            inputs: &self.schema.inputs,
            surface_only_inputs: &self.schema.surface_only_inputs,
            runtime_internal_inputs: &self.schema.runtime_internal_inputs,
            tlc_representative_inputs: &self.schema.tlc_representative_inputs,
            signals: &self.schema.signals,
            effects: &self.schema.effects,
            helpers: &self.schema.helpers,
            derived: &self.schema.derived,
            command_plans: &self.schema.command_plans,
            invariants: &self.schema.invariants,
            transitions: &self.schema.transitions,
            effect_dispositions: &self.schema.effect_dispositions,
            named_types: self
                .schema
                .named_types
                .iter()
                .map(|binding| match self.records.get(&binding.name) {
                    Some(record) => ResolvedNamedTypeBinding::Record {
                        name: &binding.name,
                        binding: record,
                    },
                    None => ResolvedNamedTypeBinding::Legacy(binding),
                })
                .collect(),
            ci_step_limit: self.schema.ci_step_limit,
            tlc_model: &self.schema.tlc_model,
            deep_domain_overrides: &self.schema.deep_domain_overrides,
            input_field_domains: &self.schema.input_field_domains,
        }
    }
}

/// An opaque catalog whose machine entries retain their validated metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedMachineCatalog {
    machines: Vec<TypedMachineSchema>,
}

impl TypedMachineCatalog {
    pub fn try_new(machines: Vec<TypedMachineSchema>) -> Result<Self, TypedSchemaError> {
        let catalog = Self { machines };
        catalog.validate()?;
        Ok(catalog)
    }

    pub fn machines(&self) -> &[TypedMachineSchema] {
        &self.machines
    }

    pub fn machine_named(&self, name: impl AsRef<str>) -> Option<&TypedMachineSchema> {
        self.machines
            .iter()
            .find(|machine| machine.schema.machine.as_str() == name.as_ref())
    }

    pub fn validate(&self) -> Result<(), TypedSchemaError> {
        let mut names = BTreeSet::new();
        for machine in &self.machines {
            if !names.insert(&machine.schema.machine) {
                return Err(TypedSchemaError::DuplicateMachine {
                    machine: machine.schema.machine.clone(),
                });
            }
            machine.validate()?;
        }
        Ok(())
    }

    pub fn validate_composition(
        &self,
        composition: &CompositionSchema,
    ) -> Result<(), TypedSchemaError> {
        self.validate()?;
        validate_composition_record_domains(composition, &self.machines)?;
        let schemas: Vec<_> = self
            .machines
            .iter()
            .map(|machine| &machine.schema)
            .collect();
        let records = self
            .machines
            .iter()
            .map(|machine| (&machine.schema.machine, &machine.records))
            .collect();
        composition.validate_against_with_record_metadata(&schemas, &records)?;
        Ok(())
    }
}

fn invalid_record(name: &NamedTypeId, reason: impl Into<String>) -> TypedSchemaError {
    TypedSchemaError::InvalidRecord {
        name: name.clone(),
        reason: reason.into(),
    }
}

fn lexical_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && value != "_"
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn rust_identifier(value: &str) -> bool {
    lexical_identifier(value)
        && !matches!(
            value,
            "as" | "async"
                | "await"
                | "break"
                | "const"
                | "continue"
                | "crate"
                | "dyn"
                | "else"
                | "enum"
                | "extern"
                | "false"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "pub"
                | "ref"
                | "return"
                | "self"
                | "Self"
                | "static"
                | "struct"
                | "super"
                | "trait"
                | "true"
                | "type"
                | "unsafe"
                | "use"
                | "where"
                | "while"
                | "abstract"
                | "become"
                | "box"
                | "do"
                | "final"
                | "gen"
                | "macro"
                | "override"
                | "priv"
                | "typeof"
                | "unsized"
                | "virtual"
                | "yield"
                | "try"
        )
}

fn valid_record_path(path: &str) -> bool {
    let absolute = path.starts_with("::");
    let path = path.strip_prefix("::").unwrap_or(path);
    let parts: Vec<_> = path.split("::").collect();
    !path.is_empty()
        && parts.iter().enumerate().all(|(index, part)| {
            if let Some(raw) = part.strip_prefix("r#") {
                return lexical_identifier(raw)
                    && !matches!(raw, "self" | "Self" | "super" | "crate");
            }
            if matches!(*part, "crate" | "self" | "Self") {
                return !absolute && index == 0 && (parts.len() > 1 || *part == "Self");
            }
            if *part == "super" {
                return !absolute
                    && index + 1 < parts.len()
                    && parts[..index].iter().all(|part| *part == "super");
            }
            rust_identifier(part)
        })
}

fn validate_record_metadata(
    schema: &MachineSchema,
    records: &TypedRecordMetadata,
) -> Result<(), TypedSchemaError> {
    let mut paths: BTreeMap<&str, (&NamedTypeId, &[TypedRecordField])> = BTreeMap::new();
    for (name, record) in records {
        let Some(binding) = schema.named_type_binding(name) else {
            return Err(invalid_record(
                name,
                "metadata has no corresponding named binding",
            ));
        };
        if !matches!(
            binding.rust,
            RustTypeAtom::String | RustTypeAtom::TypePath(_) | RustTypeAtom::TypePathStruct { .. }
        ) {
            return Err(invalid_record(
                name,
                "a record cannot replace a scalar or enum domain",
            ));
        }
        if !valid_record_path(&record.path) {
            return Err(invalid_record(
                name,
                "path must be a nonempty Rust item path",
            ));
        }
        if let Some((first, fields)) = paths.insert(&record.path, (name, &record.fields))
            && fields != record.fields.as_slice()
        {
            return Err(TypedSchemaError::ConflictingRecordPath {
                path: record.path.clone(),
                first: first.clone(),
                second: name.clone(),
            });
        }
        let mut fields = BTreeSet::new();
        for field in &record.fields {
            if !rust_identifier(field.name.as_str()) || !fields.insert(&field.name) {
                return Err(invalid_record(
                    name,
                    format!("invalid or duplicate field {}", field.name),
                ));
            }
            validate_record_field_type(schema, records, name, &field.ty)?;
        }
    }
    validate_legacy_path_collisions(schema, records, &paths)?;
    let mut complete = BTreeSet::new();
    for name in records.keys() {
        validate_record_reference_graph(
            schema,
            records,
            name,
            name.as_str(),
            &mut BTreeSet::new(),
            &mut complete,
        )?;
    }
    Ok(())
}

fn validate_record_field_type(
    schema: &MachineSchema,
    records: &TypedRecordMetadata,
    owner: &NamedTypeId,
    ty: &TypeRef,
) -> Result<(), TypedSchemaError> {
    match ty {
        TypeRef::Named(name) => {
            if schema.named_type_binding(name).is_none() {
                return Err(invalid_record(
                    owner,
                    format!("unknown named reference {name}"),
                ));
            }
        }
        TypeRef::Enum(name) => {
            let binding = schema
                .named_types
                .iter()
                .find(|binding| binding.name.as_str() == name.as_str());
            if !binding.is_some_and(|binding| {
                matches!(binding.rust, RustTypeAtom::StringEnum { .. })
                    && !records.contains_key(&binding.name)
            }) {
                return Err(invalid_record(
                    owner,
                    format!("unknown or non-enum reference {name}"),
                ));
            }
        }
        TypeRef::Option(inner) | TypeRef::Set(inner) | TypeRef::Seq(inner) => {
            validate_record_field_type(schema, records, owner, inner)?;
        }
        TypeRef::Map(key, value) => {
            validate_record_field_type(schema, records, owner, key)?;
            validate_record_field_type(schema, records, owner, value)?;
        }
        TypeRef::Bool | TypeRef::U32 | TypeRef::U64 | TypeRef::String => {}
    }
    Ok(())
}

fn validate_composition_record_domains(
    composition: &CompositionSchema,
    machines: &[TypedMachineSchema],
) -> Result<(), TypedSchemaError> {
    let selected: BTreeSet<_> = composition
        .machines
        .iter()
        .map(|instance| &instance.machine_name)
        .collect();
    let mut names: BTreeMap<&NamedTypeId, (&MachineId, Option<&TypedRecordBinding>)> =
        BTreeMap::new();
    let mut paths: BTreeMap<&str, (&NamedTypeId, &[TypedRecordField])> = BTreeMap::new();
    for machine in machines {
        if !selected.contains(&machine.schema.machine) {
            continue;
        }
        for binding in &machine.schema.named_types {
            let record = machine.records.get(&binding.name);
            if let Some((first_machine, first)) = names.get(&binding.name) {
                let same = match (*first, record) {
                    (Some(left), Some(right)) => left.fields == right.fields,
                    (None, None) => true, // Legacy shape checking remains authoritative below.
                    _ => false,
                };
                if !same {
                    return Err(TypedSchemaError::ConflictingRecordDomain {
                        name: binding.name.clone(),
                        first_machine: (*first_machine).clone(),
                        second_machine: machine.schema.machine.clone(),
                    });
                }
            } else {
                names.insert(&binding.name, (&machine.schema.machine, record));
            }
            if let Some(record) = record
                && let Some((first, fields)) =
                    paths.insert(&record.path, (&binding.name, &record.fields))
                && fields != record.fields.as_slice()
            {
                return Err(TypedSchemaError::ConflictingRecordPath {
                    path: record.path.clone(),
                    first: first.clone(),
                    second: binding.name.clone(),
                });
            }
        }
    }
    for machine in machines {
        if selected.contains(&machine.schema.machine) {
            validate_legacy_path_collisions(&machine.schema, &machine.records, &paths)?;
        }
    }
    Ok(())
}

// A typed record must not assign a second incompatible shape to a Rust path
// already used by an unoverlaid legacy binding. Opaque paths and enum/set
// projections cannot establish the same record shape and are refused.
fn validate_legacy_path_collisions(
    schema: &MachineSchema,
    records: &TypedRecordMetadata,
    paths: &BTreeMap<&str, (&NamedTypeId, &[TypedRecordField])>,
) -> Result<(), TypedSchemaError> {
    for binding in &schema.named_types {
        if records.contains_key(&binding.name) {
            continue;
        }
        let path = match &binding.rust {
            RustTypeAtom::TypePath(path)
            | RustTypeAtom::TypePathStruct { path, .. }
            | RustTypeAtom::TypePathEnum { path, .. }
            | RustTypeAtom::TypePathFieldPresenceSet { path, .. } => path,
            _ => continue,
        };
        let Some((first, record_fields)) = paths.get(path.as_str()) else {
            continue;
        };
        let same_shape = match &binding.rust {
            RustTypeAtom::TypePathStruct { fields, .. } => {
                fields.len() == record_fields.len()
                    && fields.iter().zip(*record_fields).all(|(legacy, typed)| {
                        let ty = match &legacy.atom {
                            crate::TypePathStructFieldAtom::String => TypeRef::String,
                            crate::TypePathStructFieldAtom::Named(name) => {
                                TypeRef::Named(name.clone())
                            }
                            crate::TypePathStructFieldAtom::OptionalNamed(name) => {
                                TypeRef::Option(Box::new(TypeRef::Named(name.clone())))
                            }
                        };
                        legacy.name == typed.name && ty == typed.ty
                    })
            }
            _ => false,
        };
        if !same_shape {
            return Err(TypedSchemaError::ConflictingRecordPath {
                path: path.clone(),
                first: (*first).clone(),
                second: binding.name.clone(),
            });
        }
    }
    Ok(())
}

fn collect_record_references(ty: &TypeRef, out: &mut BTreeSet<String>) {
    match ty {
        TypeRef::Named(name) => {
            out.insert(name.as_str().to_owned());
        }
        TypeRef::Enum(name) => {
            out.insert(name.as_str().to_owned());
        }
        TypeRef::Option(inner) | TypeRef::Set(inner) | TypeRef::Seq(inner) => {
            collect_record_references(inner, out);
        }
        TypeRef::Map(key, value) => {
            collect_record_references(key, out);
            collect_record_references(value, out);
        }
        TypeRef::Bool | TypeRef::U32 | TypeRef::U64 | TypeRef::String => {}
    }
}

// The current engines materialize finite record domains. Refuse cycles through
// both overlays and legacy structural bindings instead of recursing in defaults
// or silently truncating a recursive domain. Recursive container shapes without
// a named-reference cycle remain supported.
fn validate_record_reference_graph(
    schema: &MachineSchema,
    records: &TypedRecordMetadata,
    owner: &NamedTypeId,
    name: &str,
    visiting: &mut BTreeSet<String>,
    complete: &mut BTreeSet<String>,
) -> Result<(), TypedSchemaError> {
    if complete.contains(name) {
        return Ok(());
    }
    if !visiting.insert(name.to_owned()) {
        return Err(invalid_record(
            owner,
            format!("unsupported recursive record reference through {name}"),
        ));
    }
    let mut references = BTreeSet::new();
    if let Some((_, record)) = records.iter().find(|(id, _)| id.as_str() == name) {
        for field in &record.fields {
            collect_record_references(&field.ty, &mut references);
        }
    } else if let Some(binding) = schema
        .named_types
        .iter()
        .find(|binding| binding.name.as_str() == name)
    {
        match &binding.rust {
            RustTypeAtom::TypePathStruct { fields, .. } => {
                for field in fields {
                    match &field.atom {
                        crate::TypePathStructFieldAtom::Named(name)
                        | crate::TypePathStructFieldAtom::OptionalNamed(name) => {
                            references.insert(name.as_str().to_owned());
                        }
                        crate::TypePathStructFieldAtom::String => {}
                    }
                }
            }
            RustTypeAtom::TypePathEnum {
                structural_variants,
                ..
            } => {
                for variant in structural_variants {
                    for field in &variant.fields {
                        if let crate::TypePathEnumPayloadAtom::Named(name)
                        | crate::TypePathEnumPayloadAtom::NamedSet(name) = &field.atom
                        {
                            references.insert(name.as_str().to_owned());
                        }
                    }
                }
            }
            _ => {}
        }
    } else {
        return Err(invalid_record(
            owner,
            format!("unknown nested named reference {name}"),
        ));
    }
    for referenced in references {
        validate_record_reference_graph(schema, records, owner, &referenced, visiting, complete)?;
    }
    visiting.remove(name);
    complete.insert(name.to_owned());
    Ok(())
}
