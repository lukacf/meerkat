#![allow(
    clippy::collapsible_if,
    clippy::double_ended_iterator_last,
    clippy::format_collect,
    clippy::if_not_else,
    clippy::manual_clamp,
    clippy::self_only_used_in_recursion,
    clippy::semicolon_if_nothing_returned,
    clippy::too_many_arguments,
    clippy::uninlined_format_args,
    clippy::useless_conversion,
    clippy::useless_format
)]
#![cfg_attr(test, allow(clippy::expect_used))]

#[cfg_attr(test, allow(dead_code))]
mod artifacts {
    include!("artifacts.rs");

    // Keep compiler tests in their owning crate when xtask includes the renderer.
    #[cfg(test)]
    include!("artifacts_tests.rs");
}
mod render;

#[cfg(not(test))]
pub use artifacts::{
    CanonicalNamedTypeMismatchKind, CompositionTlaError, MachineVerificationArtifacts,
    TypedCompositionArtifacts, UnchangedFrameCollision, composition_route_coverage_operator_name,
    composition_scheduler_coverage_operator_name, composition_witness_cfg_name,
    machine_exclusivity_transition_names, render_composition_ci_cfg,
    render_composition_ci_cfg_with_catalog, render_composition_contract_markdown,
    render_composition_driver, render_composition_driver_with_catalog,
    render_composition_semantic_model, render_composition_semantic_model_with_catalog,
    render_composition_witness_cfg, render_composition_witness_cfg_with_catalog,
    render_machine_ci_cfg, render_machine_contract_markdown, render_machine_exclusivity_cfg,
    render_machine_exclusivity_model, render_machine_semantic_model,
    render_machine_verification_artifacts, render_typed_composition_artifacts,
    render_typed_machine_exclusivity_transition_names,
};
pub use render::render_machine_module;
#[cfg(not(test))]
pub use render::{
    GENERATED_COVERAGE_END, GENERATED_COVERAGE_START, MachineKernelRenderError,
    merge_mapping_document, render_composition_mapping_coverage, render_composition_module,
    render_generated_kernel_mod, render_generated_kernel_mod_with_typed,
    render_machine_kernel_module, render_machine_mapping_coverage,
};

/// All machine outputs rendered with the same validated structural type context.
#[cfg(not(test))]
#[derive(Debug)]
pub struct TypedMachineArtifacts {
    pub verification: MachineVerificationArtifacts,
    pub kernel: String,
    pub module: String,
    pub ci_cfg: String,
    pub deep_cfg: String,
    pub metadata_sha256: String,
    pub transition_names: std::collections::BTreeMap<String, String>,
}

#[cfg(not(test))]
#[derive(Debug, thiserror::Error)]
pub enum TypedMachineRenderError {
    #[error(transparent)]
    Verification(#[from] CompositionTlaError),
    #[error(transparent)]
    Kernel(#[from] MachineKernelRenderError),
}

/// Render an explicitly typed descriptor. Reassembling a legacy schema from its
/// view and using a legacy renderer does not preserve this typed qualification.
#[cfg(not(test))]
pub fn render_typed_machine_artifacts(
    schema: &meerkat_machine_schema::TypedMachineSchema,
) -> Result<TypedMachineArtifacts, TypedMachineRenderError> {
    let context = artifacts::MachineRenderContext::from_typed(schema)?;
    let verification = artifacts::render_typed_verification_with_context(&context)?;
    let transition_names =
        artifacts::typed_transition_names_with_context(&context, &verification.model);
    let kernel = render::render_typed_machine_kernel_module(&context)?;
    let module = render::render_typed_machine_module(&context);
    let ci_cfg = artifacts::render_typed_cfg_with_context(&context, false)?;
    let deep_cfg = artifacts::render_typed_cfg_with_context(&context, true)?;
    Ok(TypedMachineArtifacts {
        verification,
        kernel,
        module,
        ci_cfg,
        deep_cfg,
        metadata_sha256: context.metadata_sha256,
        transition_names,
    })
}
