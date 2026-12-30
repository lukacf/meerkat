//! Explicitly paired legacy and typed projections of the same DSL source.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use meerkat_machine_schema::{
    MachineSchema, ResolvedNamedTypeBinding, RustTypeAtom, TypedMachineSchema,
};
use sha2::{Digest, Sha256};

use super::{CanonicalRegistry, Selection};

/// A coverage consumer must name its projection explicitly. The legacy impl
/// exists for legacy fixtures; canonical lanes construct one typed name map per
/// machine and reuse it across their main and supplemental checks.
pub(super) trait ExclusivityProjection {
    fn transition_names(&self) -> Result<BTreeMap<String, String>>;
    fn requires_ci_transition_coverage(&self) -> bool;
}

impl ExclusivityProjection for MachineSchema {
    fn transition_names(&self) -> Result<BTreeMap<String, String>> {
        Ok(meerkat_machine_codegen::machine_exclusivity_transition_names(self)?)
    }

    fn requires_ci_transition_coverage(&self) -> bool {
        self.tlc_model
            .as_ref()
            .is_some_and(|model| model.require_ci_transition_coverage)
    }
}

pub(super) struct TypedCoverage<'a> {
    schema: &'a TypedMachineSchema,
    names: BTreeMap<String, String>,
}

impl<'a> TypedCoverage<'a> {
    pub(super) fn new(schema: &'a TypedMachineSchema) -> Result<Self> {
        Ok(Self {
            schema,
            names: meerkat_machine_codegen::render_typed_machine_exclusivity_transition_names(
                schema,
            )?,
        })
    }

    /// Reuse a bundle rendered by the caller in this same invocation. The
    /// metadata digest and complete transition key set guard accidental pairing;
    /// this is not a substitute for the typed renderer's validation.
    #[cfg(test)]
    pub(super) fn from_rendered(
        schema: &'a TypedMachineSchema,
        rendered: &meerkat_machine_codegen::TypedMachineArtifacts,
    ) -> Result<Self> {
        ensure!(
            rendered.metadata_sha256 == schema.metadata_digest()?,
            "typed coverage metadata mismatch"
        );
        let expected = schema
            .view()
            .transitions
            .iter()
            .map(|transition| transition.name.to_string())
            .collect::<std::collections::BTreeSet<_>>();
        ensure!(
            rendered
                .transition_names
                .keys()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>()
                == expected,
            "typed coverage transition set mismatch",
        );
        Ok(Self {
            schema,
            names: rendered.transition_names.clone(),
        })
    }
}

impl ExclusivityProjection for TypedCoverage<'_> {
    fn transition_names(&self) -> Result<BTreeMap<String, String>> {
        Ok(self.names.clone())
    }

    fn requires_ci_transition_coverage(&self) -> bool {
        self.schema
            .view()
            .tlc_model
            .as_ref()
            .is_some_and(|model| model.require_ci_transition_coverage)
    }
}

pub(super) fn provenance_path(root: &Path) -> PathBuf {
    root.join("specs/machines/typed-catalog.sha256.json")
}

pub(super) fn is_full_catalog(selection: &Selection, registry: &CanonicalRegistry) -> bool {
    selection.machines.len() == registry.machines.len()
        && selection.compositions.len() == registry.compositions.len()
        && registry.machines.iter().all(|schema| {
            selection.machines.iter().any(|entry| {
                &entry.schema == schema
                    && registry
                        .typed_catalog
                        .machine_named(schema.machine.as_str())
                        == Some(&entry.typed_schema)
            })
        })
        && registry.compositions.iter().all(|schema| {
            selection
                .compositions
                .iter()
                .any(|entry| &entry.schema == schema)
        })
}

/// Called only after the whole catalog's independent render/write or drift
/// checks. Partial selections must never bless unrelated old output bytes with
/// new metadata. This is a byte provenance index, not a replacement for drift.
pub(super) fn render_catalog_provenance(
    root: &Path,
    registry: &CanonicalRegistry,
) -> Result<String> {
    let metadata = registry
        .typed_catalog
        .machines()
        .iter()
        .map(|schema| Ok((schema.view().machine.to_string(), schema.metadata_digest()?)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut paths = Vec::new();
    paths.push(super::generated_kernel_mod_path(root));
    for schema in registry.typed_catalog.machines() {
        let view = schema.view();
        let slug = super::machine_slug(view.machine);
        let directory = super::machine_dir(root, &slug);
        for name in [
            "model.tla",
            "ci.cfg",
            "deep.cfg",
            "exclusivity.tla",
            "exclusivity-ci.cfg",
            "exclusivity-deep.cfg",
            super::guard_prefix_artifacts::MANIFEST_NAME,
        ] {
            paths.push(directory.join(name));
        }
        paths.push(super::generated_kernel_module_path(
            root,
            &super::generated_kernel_module_slug(view.machine),
        ));
        if let Some(slug) = kernel_module(schema) {
            paths.push(super::generated_kernel_module_path(root, slug));
        }
    }
    for schema in &registry.compositions {
        let slug = super::composition_slug(&schema.name);
        paths.extend([
            super::composition_model_path(root, &slug),
            super::composition_ci_path(root, &slug),
            super::composition_deep_path(root, &slug),
        ]);
        for witness in &schema.witnesses {
            paths.push(super::composition_witness_path(
                root,
                &slug,
                witness.name.as_str(),
            ));
        }
        if schema.driver.is_some() {
            paths.push(super::composition_driver_path(root, schema)?);
        }
    }
    let mut outputs = BTreeMap::new();
    for path in paths {
        let relative = path
            .strip_prefix(root)
            .context("catalog output outside repository")?;
        let bytes =
            fs::read(&path).with_context(|| format!("read catalog output {}", path.display()))?;
        outputs.insert(
            relative.to_string_lossy().into_owned(),
            format!("{:x}", Sha256::digest(bytes)),
        );
    }
    Ok(format!(
        "{}\n",
        serde_json::to_string_pretty(&serde_json::json!({
            "format_version": 1,
            "projection": "typed_records_v1",
            "machine_metadata_sha256": metadata,
            "output_sha256": outputs,
        }))?
    ))
}

/// Check the pair before rendering either output. This does not reconstruct a
/// raw typed schema: the descriptor and its metadata remain inseparable.
pub(super) fn ensure_same_source(legacy: &MachineSchema, typed: &TypedMachineSchema) -> Result<()> {
    let view = typed.view();
    macro_rules! same {
        ($($field:ident),+ $(,)?) => {
            $(ensure!(
                &legacy.$field == view.$field,
                "legacy/typed projection differs at {} for {}",
                stringify!($field), legacy.machine,
            );)+
        };
    }
    same!(
        machine,
        rust,
        state,
        inputs,
        surface_only_inputs,
        runtime_internal_inputs,
        tlc_representative_inputs,
        signals,
        effects,
        helpers,
        derived,
        command_plans,
        invariants,
        transitions,
        effect_dispositions,
        deep_domain_overrides,
        input_field_domains,
    );
    ensure!(
        legacy.version == view.version,
        "legacy/typed version mismatch"
    );
    ensure!(
        legacy.ci_step_limit == view.ci_step_limit,
        "legacy/typed CI limit mismatch"
    );
    // Only the canonical Meerkat pair deliberately differs in model input.
    // Compare the actual profile, not merely the presence of a typed wrapper.
    if &legacy.tlc_model != view.tlc_model {
        ensure!(
            legacy.machine.as_str() == "MeerkatMachine" && legacy.tlc_model.is_none(),
            "legacy/typed TLC profile mismatch for {}",
            legacy.machine,
        );
        let canonical = meerkat_machine_schema::catalog::dsl::dsl_typed_meerkat_machine();
        ensure!(
            view.tlc_model == canonical.view().tlc_model,
            "typed Meerkat profile differs from the explicit canonical handoff profile",
        );
    }
    ensure!(
        legacy.named_types.len() == view.named_types.len(),
        "legacy/typed binding count mismatch"
    );
    for (legacy, resolved) in legacy.named_types.iter().zip(&view.named_types) {
        match resolved {
            ResolvedNamedTypeBinding::Legacy(binding) => {
                ensure!(
                    legacy == *binding,
                    "legacy/typed binding mismatch: {}",
                    legacy.name
                );
            }
            ResolvedNamedTypeBinding::Record { name, .. } => {
                ensure!(
                    &legacy.name == *name && legacy.rust == RustTypeAtom::String,
                    "typed record must explicitly overlay its legacy opaque String: {}",
                    legacy.name,
                );
            }
        }
    }
    Ok(())
}

/// Only Meerkat has an additional generated record projection. Other canonical
/// machines keep one kernel file; formal rendering still uses their explicit
/// typed descriptors, including empty metadata.
pub(super) fn kernel_module(schema: &TypedMachineSchema) -> Option<&'static str> {
    (schema.view().machine.as_str() == "MeerkatMachine").then_some("meerkat_typed")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;
    use meerkat_machine_schema::catalog::dsl::{dsl_meerkat_machine, dsl_typed_meerkat_machine};

    #[test]
    fn legacy_and_typed_meerkat_share_transitions_and_carrier_shapes() {
        let legacy = dsl_meerkat_machine();
        let typed = dsl_typed_meerkat_machine();
        ensure_same_source(&legacy, &typed).expect("one DSL transition source");
        assert_eq!(typed.record_metadata().len(), 4);
        assert_eq!(kernel_module(&typed), Some("meerkat_typed"));
        assert_eq!(legacy.transitions.len(), typed.view().transitions.len());
        assert!(!legacy.transitions.is_empty());
        assert!(legacy.tlc_model.is_none());
        assert!(typed.view().tlc_model.is_some());
    }

    #[test]
    fn modified_transition_cannot_borrow_canonical_typed_qualification() {
        let mut legacy = dsl_meerkat_machine();
        let typed = dsl_typed_meerkat_machine();
        legacy.transitions.pop().expect("canonical transition");
        let error = ensure_same_source(&legacy, &typed).expect_err("different transition source");
        assert!(error.to_string().contains("transitions"));
    }

    #[test]
    fn modified_opaque_binding_cannot_borrow_record_metadata() {
        let mut legacy = dsl_meerkat_machine();
        let typed = dsl_typed_meerkat_machine();
        let binding = legacy
            .named_types
            .iter_mut()
            .find(|binding| typed.record_metadata().contains_key(&binding.name))
            .expect("overlaid binding");
        binding.rust = RustTypeAtom::Bool;
        let error = ensure_same_source(&legacy, &typed).expect_err("changed legacy domain");
        assert!(error.to_string().contains("opaque String"));
    }

    #[test]
    fn arbitrary_tlc_profile_difference_is_not_a_projection_exception() {
        let mut legacy = super::super::guard_prefix_controls::fixture();
        // This fixture has no effects; remove inherited disposition entries too.
        legacy.effect_dispositions.clear();
        let typed =
            TypedMachineSchema::try_new(legacy.clone(), BTreeMap::new()).expect("typed fixture");
        legacy.tlc_model = dsl_typed_meerkat_machine().view().tlc_model.clone();
        assert!(ensure_same_source(&legacy, &typed).is_err());
    }

    #[test]
    fn noncanonical_machine_cannot_borrow_meerkat_tlc_profile_exception() {
        let canonical = dsl_typed_meerkat_machine();
        let mut legacy = dsl_meerkat_machine();
        // This is a caller-constructible descriptor, not another catalog machine.
        legacy.machine = meerkat_machine_schema::identity::MachineId::parse("OtherMachine")
            .expect("valid noncanonical machine identity");
        assert!(legacy.tlc_model.is_none());
        let records = canonical.record_metadata().clone();
        let matching = TypedMachineSchema::try_new(legacy.clone(), records.clone())
            .expect("the renamed descriptor and retained records are valid");
        ensure_same_source(&legacy, &matching)
            .expect("matching noncanonical projections are valid");

        let mut with_profile = legacy.clone();
        with_profile.tlc_model = canonical.view().tlc_model.clone();
        let typed = TypedMachineSchema::try_new(with_profile, records)
            .expect("the exact canonical profile is valid for these retained named domains");
        assert_eq!(typed.view().machine, &legacy.machine);
        assert_ne!(typed.view().machine, canonical.view().machine);
        assert_eq!(typed.view().tlc_model, canonical.view().tlc_model);
        assert!(typed.view().tlc_model.is_some());
        let error = ensure_same_source(&legacy, &typed)
            .expect_err("only the canonical Meerkat pair may differ in TLC profile");
        assert_eq!(
            error.to_string(),
            "legacy/typed TLC profile mismatch for OtherMachine"
        );
    }

    #[test]
    fn partial_or_modified_selection_cannot_refresh_catalog_provenance() {
        let registry = CanonicalRegistry::load();
        let mut selection = registry
            .select(&super::super::SelectionArgs {
                all: true,
                machines: Vec::new(),
                compositions: Vec::new(),
            })
            .expect("whole catalog");
        assert!(is_full_catalog(&selection, &registry));
        let removed = selection.machines.pop().expect("machine");
        assert!(!is_full_catalog(&selection, &registry));
        selection.machines.push(removed);
        selection.machines[0]
            .schema
            .transitions
            .pop()
            .expect("transition");
        assert!(!is_full_catalog(&selection, &registry));
    }
}
