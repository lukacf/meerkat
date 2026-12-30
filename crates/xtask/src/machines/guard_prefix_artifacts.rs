//! Generated digest expectations and dispatch-time verification for tool-private
//! exhaustive-safety companions. Unsupported admission and integrity failure are
//! deliberately separate: callers may fall back only before `verify` succeeds.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use meerkat_machine_codegen::MachineVerificationArtifacts;
#[cfg(test)]
use meerkat_machine_codegen::{
    render_machine_verification_artifacts, render_typed_machine_artifacts,
};
#[cfg(test)]
use meerkat_machine_schema::MachineSchema;
use meerkat_machine_schema::TypedMachineSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::VerifyProfile;
use crate::private_machine_codegen::{CanonicalGuardPrefixInputs, MachineGuardPrefixAdmission};

#[cfg(test)]
use crate::private_machine_codegen::render_machine_guard_prefix_admission;

pub(super) const MANIFEST_NAME: &str = "exclusivity-optimized.sha256.json";
const RECEIPT_NAME: &str = "guard-prefix-admission.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RequestedProfile {
    Ci,
    Deep,
}

impl From<VerifyProfile> for RequestedProfile {
    fn from(value: VerifyProfile) -> Self {
        match value {
            VerifyProfile::Ci => Self::Ci,
            VerifyProfile::Deep => Self::Deep,
        }
    }
}

impl RequestedProfile {
    fn config_name(self) -> &'static str {
        match self {
            Self::Ci => "exclusivity-ci.cfg",
            Self::Deep => "exclusivity-deep.cfg",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Disposition {
    Original,
    Optimized,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileDigest {
    requested_profile: RequestedProfile,
    admission_profile: Option<String>,
    disposition: Disposition,
    model_sha256: String,
    config_sha256: String,
    incoming_companion_sha256: String,
    output_companion_sha256: String,
    admitted_transitions: BTreeMap<String, Vec<String>>,
    domain_recipes: BTreeMap<String, String>,
    binding_orders: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    dead_bindings: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    schema: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    typed_metadata_sha256: Option<String>,
    ci: ProfileDigest,
    deep: ProfileDigest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    output: String,
    digest: ProfileDigest,
}

/// Projection identity is explicit and stays attached through preparation and
/// dispatch. A legacy schema is never upgraded through a machine-name lookup.
#[derive(Clone, Copy)]
enum Projection<'a> {
    #[cfg(test)]
    Legacy(&'a MachineSchema),
    Typed(&'a TypedMachineSchema),
}

impl<'a> Projection<'a> {
    fn machine(self) -> &'a str {
        match self {
            #[cfg(test)]
            Self::Legacy(schema) => schema.machine.as_str(),
            Self::Typed(schema) => schema.view().machine.as_str(),
        }
    }

    fn metadata_digest(self) -> Result<Option<String>> {
        match self {
            #[cfg(test)]
            Self::Legacy(_) => Ok(None),
            Self::Typed(schema) => Ok(Some(schema.metadata_digest()?)),
        }
    }

    fn version(self) -> u32 {
        match self {
            #[cfg(test)]
            Self::Legacy(_) => 1,
            Self::Typed(_) => 2,
        }
    }

    fn private(self) -> Result<CanonicalGuardPrefixInputs<'a>> {
        match self {
            #[cfg(test)]
            Self::Legacy(schema) => Ok(CanonicalGuardPrefixInputs::new(schema)?),
            Self::Typed(schema) => Ok(CanonicalGuardPrefixInputs::from_typed(schema)?),
        }
    }
}

fn sha256(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
fn candidate(
    schema: &MachineSchema,
    profile: RequestedProfile,
    model: &str,
    incoming: &str,
    config: &str,
) -> Result<Candidate> {
    let admission = render_machine_guard_prefix_admission(schema, model, incoming, config)?;
    Ok(candidate_from_admission(
        profile, model, incoming, config, admission,
    ))
}

fn projected_candidate(
    projection: Projection<'_>,
    profile: RequestedProfile,
    model: &str,
    incoming: &str,
    config: &str,
) -> Result<Candidate> {
    match projection {
        #[cfg(test)]
        Projection::Legacy(schema) => candidate(schema, profile, model, incoming, config),
        Projection::Typed(_) => Ok(candidate_from_admission(
            profile,
            model,
            incoming,
            config,
            projection.private()?.admit(model, incoming, config)?,
        )),
    }
}

fn candidate_from_admission(
    profile: RequestedProfile,
    model: &str,
    incoming: &str,
    config: &str,
    admission: Option<MachineGuardPrefixAdmission>,
) -> Candidate {
    let (
        output,
        admission_profile,
        disposition,
        admitted_transitions,
        domain_recipes,
        binding_orders,
        dead_bindings,
    ) = match admission {
        Some(admission) => (
            admission.model,
            Some(admission.profile.to_owned()),
            Disposition::Optimized,
            admission.transitions,
            admission.domain_recipes,
            admission.binding_orders,
            admission.dead_bindings,
        ),
        None => (
            incoming.to_owned(),
            None,
            Disposition::Original,
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
        ),
    };
    let digest = ProfileDigest {
        requested_profile: profile,
        admission_profile,
        disposition,
        model_sha256: sha256(model),
        config_sha256: sha256(config),
        incoming_companion_sha256: sha256(incoming),
        output_companion_sha256: sha256(&output),
        admitted_transitions,
        domain_recipes,
        binding_orders,
        dead_bindings,
    };
    Candidate { output, digest }
}

fn ensure_deterministic(first: &Candidate, second: &Candidate) -> Result<()> {
    // Compare the entire output and proof, not only a digest or transition count.
    ensure!(
        first == second,
        "guard-prefix regeneration is not byte/proof deterministic"
    );
    Ok(())
}

/// The ordinary generated companion is still the input. This small committed
/// manifest pins the exact optimized bytes without checking in another model.
/// Each entry is generated twice with fresh compiler/resolver state. The public
/// and private canonical renderings are compared once and shared only within
/// this call; optimized output and proof are independently computed each time.
#[cfg(test)]
pub(super) fn render_manifest(schema: &MachineSchema) -> Result<String> {
    render_projected_manifest(
        Projection::Legacy(schema),
        &render_machine_verification_artifacts(schema)?,
    )
}

pub(super) fn render_typed_manifest(
    schema: &TypedMachineSchema,
    canonical: &MachineVerificationArtifacts,
) -> Result<String> {
    render_projected_manifest(Projection::Typed(schema), canonical)
}

fn render_projected_manifest(
    projection: Projection<'_>,
    canonical: &MachineVerificationArtifacts,
) -> Result<String> {
    let private = projection.private()?;
    ensure!(
        private.matches(
            &canonical.model,
            &canonical.exclusivity_model,
            &canonical.exclusivity_ci_cfg,
            &canonical.exclusivity_deep_cfg,
        ),
        "private compiler host changed canonical verification artifacts"
    );
    let render = |profile, config: &str| -> Result<ProfileDigest> {
        let render_candidate = || -> Result<Candidate> {
            let admission =
                private.admit(&canonical.model, &canonical.exclusivity_model, config)?;
            Ok(candidate_from_admission(
                profile,
                &canonical.model,
                &canonical.exclusivity_model,
                config,
                admission,
            ))
        };
        let first = render_candidate()?;
        let second = render_candidate()?;
        ensure_deterministic(&first, &second)?;
        Ok(first.digest)
    };
    let manifest = Manifest {
        version: projection.version(),
        schema: projection.machine().to_owned(),
        typed_metadata_sha256: projection.metadata_digest()?,
        ci: render(RequestedProfile::Ci, &canonical.exclusivity_ci_cfg)?,
        deep: render(RequestedProfile::Deep, &canonical.exclusivity_deep_cfg)?,
    };
    Ok(format!("{}\n", serde_json::to_string_pretty(&manifest)?))
}

/// Carries the trusted first rendering separately from mutable staged files.
/// The digest/byte checks are deliberately invoked outside admission fallback.
pub(super) struct PreparedInputs<'a> {
    directory: tempfile::TempDir,
    original_dir: PathBuf,
    projection: Projection<'a>,
    profile: RequestedProfile,
    model: String,
    incoming: String,
    config: String,
    expected: Candidate,
    receipt: Vec<u8>,
}

impl PreparedInputs<'_> {
    pub(super) fn path(&self) -> &Path {
        self.directory.path()
    }

    pub(super) fn verify_before_dispatch(&self) -> Result<()> {
        let manifest: Manifest = serde_json::from_slice(
            &fs::read(self.original_dir.join(MANIFEST_NAME))
                .context("read committed guard-prefix digest manifest")?,
        )
        .context("decode committed guard-prefix digest manifest")?;
        ensure!(
            manifest.version == self.projection.version()
                && manifest.schema == self.projection.machine()
                && manifest.typed_metadata_sha256 == self.projection.metadata_digest()?,
            "guard-prefix manifest version/schema mismatch"
        );
        let expected = match self.profile {
            RequestedProfile::Ci => &manifest.ci,
            RequestedProfile::Deep => &manifest.deep,
        };
        ensure!(
            expected == &self.expected.digest,
            "guard-prefix output or input drift for requested {:?} profile",
            self.profile
        );
        let regenerated = projected_candidate(
            self.projection,
            self.profile,
            &self.model,
            &self.incoming,
            &self.config,
        )
        .context("regenerate admitted guard-prefix companion")?;
        ensure_deterministic(&self.expected, &regenerated)?;
        for (name, bytes) in [
            ("model.tla", self.model.as_bytes()),
            ("exclusivity.tla", self.expected.output.as_bytes()),
            ("original-exclusivity.tla", self.incoming.as_bytes()),
            (self.profile.config_name(), self.config.as_bytes()),
            (RECEIPT_NAME, self.receipt.as_slice()),
        ] {
            ensure!(
                fs::read(self.path().join(name))? == bytes,
                "guard-prefix staged byte mismatch: {name}"
            );
        }
        for (name, bytes) in [
            ("model.tla", self.model.as_bytes()),
            ("exclusivity.tla", self.incoming.as_bytes()),
            (self.profile.config_name(), self.config.as_bytes()),
        ] {
            ensure!(
                fs::read(self.original_dir.join(name))? == bytes,
                "guard-prefix original input changed after admission: {name}"
            );
        }
        Ok(())
    }
}

/// Invoke the child only after integrity checks. `None` is the established
/// unsupported-input path and dispatches the untouched original directory.
pub(super) fn dispatch_verified<T>(
    prepared: Option<&PreparedInputs<'_>>,
    dispatch: impl FnOnce() -> T,
) -> Result<T> {
    if let Some(prepared) = prepared {
        prepared.verify_before_dispatch()?;
    }
    Ok(dispatch())
}

/// Keep only a failed invocation's exact prepared input bundle. The existing
/// typed error/result is never replaced by a preservation result. Successful
/// bundles retain TempDir's normal cleanup behavior.
pub(super) fn finish(prepared: Option<PreparedInputs<'_>>, capture: &mut super::TlcCapture) {
    let Some(prepared) = prepared else {
        return;
    };
    let Err(error) = &capture.result else {
        return;
    };
    let status = match error.downcast_ref::<super::TlcRunError>() {
        Some(super::TlcRunError::Failed { status, .. }) => serde_json::json!({
            "kind": "checker_exit", "code": status.code(), "display": status.to_string(),
        }),
        Some(super::TlcRunError::Incomplete { cap_secs, .. }) => serde_json::json!({
            "kind": "incomplete", "cap_secs": cap_secs,
        }),
        None => serde_json::json!({"kind": "verification_error"}),
    };
    let receipt = serde_json::json!({
        "version": 1,
        "outcome": "failed",
        "scope": "machine verification, including coverage and supplemental checks",
        "error": format!("{error:#}"),
        "status": status,
    });
    // Retain first: even a diagnostic-write failure must not discard the inputs.
    let path = prepared.directory.keep();
    let preserve = || -> Result<()> {
        fs::write(
            path.join("failure.json"),
            serde_json::to_vec_pretty(&receipt)?,
        )?;
        fs::write(path.join("verification.log"), &capture.output)?;
        Ok(())
    };
    if let Err(error) = preserve() {
        capture.output.push_str(&format!(
            "warning: could not write failure diagnostics: {error:#}\n"
        ));
    }
    capture.output.push_str(&format!(
        "failed guard-prefix inputs retained at {}\n",
        path.display()
    ));
}

/// Input/read/render/staging refusal retains the existing admission fallback.
/// Once returned, committed drift, nondeterminism, and staged corruption MUST
/// be verified outside that fallback, before dispatching any TLC child.
#[cfg(test)]
pub(super) fn prepare<'a>(
    original_dir: &Path,
    schema: &'a MachineSchema,
    profile: VerifyProfile,
) -> Result<Option<PreparedInputs<'a>>> {
    let artifact_root = std::env::var_os("MEERKAT_GUARD_PREFIX_ARTIFACT_DIR").map(PathBuf::from);
    prepare_in(original_dir, schema, profile, artifact_root.as_deref())
}

pub(super) fn prepare_typed<'a>(
    original_dir: &Path,
    schema: &'a TypedMachineSchema,
    profile: VerifyProfile,
) -> Result<Option<PreparedInputs<'a>>> {
    let artifact_root = std::env::var_os("MEERKAT_GUARD_PREFIX_ARTIFACT_DIR").map(PathBuf::from);
    prepare_projection_in(
        original_dir,
        Projection::Typed(schema),
        profile,
        artifact_root.as_deref(),
    )
}

#[cfg(test)]
fn prepare_in<'a>(
    original_dir: &Path,
    schema: &'a MachineSchema,
    profile: VerifyProfile,
    artifact_root: Option<&Path>,
) -> Result<Option<PreparedInputs<'a>>> {
    prepare_projection_in(
        original_dir,
        Projection::Legacy(schema),
        profile,
        artifact_root,
    )
}

fn prepare_projection_in<'a>(
    original_dir: &Path,
    projection: Projection<'a>,
    profile: VerifyProfile,
    artifact_root: Option<&Path>,
) -> Result<Option<PreparedInputs<'a>>> {
    let profile = RequestedProfile::from(profile);
    let model = fs::read_to_string(original_dir.join("model.tla"))?;
    let incoming = fs::read_to_string(original_dir.join("exclusivity.tla"))?;
    let config = fs::read_to_string(original_dir.join(profile.config_name()))?;
    let expected = projected_candidate(projection, profile, &model, &incoming, &config)?;
    if expected.digest.disposition == Disposition::Original {
        // Custom imports remain in the original directory. No manifest is
        // required for inputs for which no optimized output will be dispatched.
        eprintln!(
            "guard-prefix admission: {} uses original directory (unmatched inputs or no proved beneficial transition)",
            projection.machine()
        );
        return Ok(None);
    }
    let decision = serde_json::json!({
        "version": 1,
        "schema": projection.machine(),
        "typed_metadata_sha256": projection.metadata_digest()?,
        "admission": "optimized",
        "reason": "canonical model, config and companion; total nonempty typed domain closure",
        "profile": expected.digest.admission_profile,
        "requested_profile": profile,
        "admitted_transitions": expected.digest.admitted_transitions,
        "domain_recipes": expected.digest.domain_recipes,
        "binding_orders": expected.digest.binding_orders,
        "dead_bindings": expected.digest.dead_bindings,
        "evaluation_scope": "exhaustive safety Next; guard and Checked argument order unchanged; certified dead_bindings select one in-domain representative and preserve the generated TLA state/Checked relation and error presence, not tuple multiplicity or runtime emitted-effect payload equivalence",
        "diagnostic_order": "when distinct parameter tuples are invalid, their first reported diagnostic may differ",
        "digests": expected.digest,
    });
    let receipt = serde_json::to_vec_pretty(&decision)?;
    let mut builder = tempfile::Builder::new();
    builder.prefix("meerkat-guard-prefix-");
    let directory = if let Some(root) = artifact_root {
        fs::create_dir_all(root).context("create guard-prefix artifact directory")?;
        builder.tempdir_in(root)?
    } else {
        builder.tempdir()?
    };
    for (name, bytes) in [
        ("model.tla", model.as_bytes()),
        ("exclusivity.tla", expected.output.as_bytes()),
        ("original-exclusivity.tla", incoming.as_bytes()),
        (profile.config_name(), config.as_bytes()),
        (RECEIPT_NAME, receipt.as_slice()),
    ] {
        fs::write(directory.path().join(name), bytes)?;
    }
    Ok(Some(PreparedInputs {
        directory,
        original_dir: original_dir.to_owned(),
        projection,
        profile,
        model,
        incoming,
        config,
        expected,
        receipt,
    }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use super::super::guard_prefix_controls::fixture as integrity_fixture;
    use super::*;

    // Mutation cases use the small admitted schema; the first test keeps the
    // real Meerkat Ci/Deep integration. Every case still renders and verifies
    // afresh because nextest starts a separate process for each test.
    fn write_fixture(schema: &MachineSchema) -> tempfile::TempDir {
        let directory = tempfile::tempdir().expect("fixture");
        let canonical = render_machine_verification_artifacts(schema).expect("canonical");
        for (name, value) in [
            ("model.tla", canonical.model),
            ("exclusivity.tla", canonical.exclusivity_model),
            ("exclusivity-ci.cfg", canonical.exclusivity_ci_cfg),
            ("exclusivity-deep.cfg", canonical.exclusivity_deep_cfg),
            (MANIFEST_NAME, render_manifest(schema).expect("manifest")),
        ] {
            fs::write(directory.path().join(name), value).expect("write fixture");
        }
        directory
    }

    fn write_typed_fixture(schema: &TypedMachineSchema) -> tempfile::TempDir {
        let directory = tempfile::tempdir().expect("typed fixture");
        let canonical = render_typed_machine_artifacts(schema).expect("typed canonical");
        let manifest =
            render_typed_manifest(schema, &canonical.verification).expect("typed manifest");
        for (name, value) in [
            ("model.tla", &canonical.verification.model),
            ("exclusivity.tla", &canonical.verification.exclusivity_model),
            (
                "exclusivity-ci.cfg",
                &canonical.verification.exclusivity_ci_cfg,
            ),
            (
                "exclusivity-deep.cfg",
                &canonical.verification.exclusivity_deep_cfg,
            ),
            (MANIFEST_NAME, &manifest),
        ] {
            fs::write(directory.path().join(name), value).expect("write typed fixture");
        }
        directory
    }

    #[test]
    fn typed_manifest_binds_metadata_even_when_formal_bytes_overlap_legacy() {
        let mut legacy = integrity_fixture();
        // This fixture has no effects; remove inherited disposition entries too.
        legacy.effect_dispositions.clear();
        let typed = TypedMachineSchema::try_new(legacy.clone(), BTreeMap::new())
            .expect("explicit metadata-empty typed projection");
        let original = write_fixture(&legacy);
        let legacy_manifest =
            fs::read(original.path().join(MANIFEST_NAME)).expect("legacy manifest");
        let canonical = render_typed_machine_artifacts(&typed).expect("typed artifacts");
        fs::write(
            original.path().join(MANIFEST_NAME),
            render_typed_manifest(&typed, &canonical.verification).expect("typed manifest"),
        )
        .expect("write typed provenance");
        let prepared = prepare_typed(original.path(), &typed, VerifyProfile::Ci)
            .expect("prepare typed overlap")
            .expect("admitted");
        prepared
            .verify_before_dispatch()
            .expect("matching typed provenance");

        let mut manifest: Manifest = serde_json::from_slice(
            &fs::read(original.path().join(MANIFEST_NAME)).expect("typed manifest"),
        )
        .expect("manifest");
        assert_eq!(manifest.version, 2);
        assert_eq!(
            manifest.typed_metadata_sha256,
            Some(typed.metadata_digest().expect("metadata"))
        );
        manifest.typed_metadata_sha256 = Some("stale metadata digest".to_owned());
        fs::write(
            original.path().join(MANIFEST_NAME),
            serde_json::to_vec(&manifest).expect("serialize"),
        )
        .expect("mutate only metadata");
        let calls = std::cell::Cell::new(0);
        assert!(dispatch_verified(Some(&prepared), || calls.set(calls.get() + 1)).is_err());
        assert_eq!(calls.get(), 0);

        // Identical model/config bytes cannot turn a legacy expectation into a
        // typed expectation merely by being stored under the same machine id.
        fs::write(original.path().join(MANIFEST_NAME), legacy_manifest)
            .expect("restore legacy manifest");
        assert!(dispatch_verified(Some(&prepared), || calls.set(calls.get() + 1)).is_err());
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn both_canonical_profiles_have_deterministic_checked_output() {
        let schema = meerkat_machine_schema::catalog::dsl::dsl_typed_meerkat_machine();
        let original = write_typed_fixture(&schema);
        let canonical = render_typed_machine_artifacts(&schema).expect("typed canonical again");
        assert_eq!(
            render_typed_manifest(&schema, &canonical.verification).expect("again"),
            fs::read_to_string(original.path().join(MANIFEST_NAME)).expect("manifest")
        );
        for profile in [VerifyProfile::Ci, VerifyProfile::Deep] {
            prepare_typed(original.path(), &schema, profile)
                .expect("prepare")
                .expect("admitted")
                .verify_before_dispatch()
                .expect("verified");
        }
    }

    #[test]
    fn every_staged_file_is_bound_to_trusted_bytes() {
        let schema = integrity_fixture();
        let original = write_fixture(&schema);
        for name in [
            "model.tla",
            "exclusivity.tla",
            "original-exclusivity.tla",
            "exclusivity-deep.cfg",
            RECEIPT_NAME,
        ] {
            let prepared = prepare(original.path(), &schema, VerifyProfile::Deep)
                .expect("prepare")
                .expect("admitted");
            fs::write(prepared.path().join(name), "corrupt staged bytes").expect("corrupt");
            let calls = std::cell::Cell::new(0);
            let error = dispatch_verified(Some(&prepared), || calls.set(calls.get() + 1))
                .expect_err("must refuse before invoking child");
            assert!(
                error.to_string().contains("staged byte mismatch"),
                "{error:#}"
            );
            assert_eq!(
                calls.get(),
                0,
                "corruption must not dispatch original or optimized TLC"
            );
        }
    }

    #[test]
    fn changing_output_and_adjacent_receipt_cannot_bless_new_bytes() {
        let schema = integrity_fixture();
        let original = write_fixture(&schema);
        let prepared = prepare(original.path(), &schema, VerifyProfile::Deep)
            .expect("prepare")
            .expect("admitted");
        fs::write(prepared.path().join("exclusivity.tla"), "corrupt").expect("output");
        let mut receipt: serde_json::Value =
            serde_json::from_slice(&prepared.receipt).expect("receipt");
        receipt["digests"]["output_companion_sha256"] = sha256("corrupt").into();
        fs::write(
            prepared.path().join(RECEIPT_NAME),
            serde_json::to_vec_pretty(&receipt).expect("JSON"),
        )
        .expect("receipt");
        assert!(prepared.verify_before_dispatch().is_err());
    }

    #[test]
    fn missing_malformed_or_changed_committed_expectations_are_hard_errors() {
        let schema = integrity_fixture();
        let original = write_fixture(&schema);
        let prepared = prepare(original.path(), &schema, VerifyProfile::Deep)
            .expect("prepare")
            .expect("admitted");
        let path = original.path().join(MANIFEST_NAME);
        fs::remove_file(&path).expect("remove");
        assert!(prepared.verify_before_dispatch().is_err());
        fs::write(&path, "{").expect("malformed");
        assert!(prepared.verify_before_dispatch().is_err());
        let manifest: serde_json::Value =
            serde_json::from_str(&render_manifest(&schema).expect("render")).expect("manifest");
        let mut missing_profile = manifest.clone();
        missing_profile
            .as_object_mut()
            .expect("object")
            .remove("deep");
        fs::write(
            &path,
            serde_json::to_vec_pretty(&missing_profile).expect("JSON"),
        )
        .expect("missing profile");
        assert!(prepared.verify_before_dispatch().is_err());
        for field in [
            "model_sha256",
            "config_sha256",
            "incoming_companion_sha256",
            "output_companion_sha256",
        ] {
            let mut changed = manifest.clone();
            changed["deep"][field] = sha256("different generated bytes").into();
            fs::write(&path, serde_json::to_vec_pretty(&changed).expect("JSON")).expect("drift");
            let error = prepared.verify_before_dispatch().expect_err("drift");
            assert!(
                error.to_string().contains("output or input drift"),
                "{error:#}"
            );
        }
    }

    #[test]
    fn requested_profile_is_bound_independently_of_config_bytes() {
        let schema = integrity_fixture();
        let original = write_fixture(&schema);
        let prepared = prepare(original.path(), &schema, VerifyProfile::Deep)
            .expect("prepare")
            .expect("admitted");
        let mut manifest: Manifest =
            serde_json::from_str(&render_manifest(&schema).expect("render")).expect("manifest");
        // All bytes and proof remain identical; only the declared requested
        // profile changes. Equality of Ci/Deep config bytes cannot bypass this.
        manifest.deep.requested_profile = RequestedProfile::Ci;
        fs::write(
            original.path().join(MANIFEST_NAME),
            serde_json::to_vec_pretty(&manifest).expect("JSON"),
        )
        .expect("manifest");
        assert!(prepared.verify_before_dispatch().is_err());
    }

    #[test]
    fn fresh_generation_compares_whole_output_and_proof() {
        let schema = integrity_fixture();
        let canonical = render_machine_verification_artifacts(&schema).expect("canonical");
        let first = candidate(
            &schema,
            RequestedProfile::Deep,
            &canonical.model,
            &canonical.exclusivity_model,
            &canonical.exclusivity_deep_cfg,
        )
        .expect("candidate");
        assert_eq!(first.digest.disposition, Disposition::Optimized);
        assert!(!first.digest.binding_orders.is_empty());
        let mut changed_output = first.clone();
        changed_output.output.push('\n');
        assert!(ensure_deterministic(&first, &changed_output).is_err());
        let mut changed_proof = first.clone();
        changed_proof
            .digest
            .binding_orders
            .insert("unjustified".into(), vec!["x".into()]);
        assert!(ensure_deterministic(&first, &changed_proof).is_err());
        let mut changed_dead_proof = first.clone();
        changed_dead_proof
            .digest
            .dead_bindings
            .insert("unjustified".into(), vec!["x".into()]);
        assert!(ensure_deterministic(&first, &changed_dead_proof).is_err());
    }

    #[test]
    fn original_input_mutation_after_admission_is_refused() {
        let schema = integrity_fixture();
        let original = write_fixture(&schema);
        for name in ["model.tla", "exclusivity.tla", "exclusivity-deep.cfg"] {
            let saved = fs::read(original.path().join(name)).expect("input");
            let prepared = prepare(original.path(), &schema, VerifyProfile::Deep)
                .expect("prepare")
                .expect("admitted");
            fs::write(original.path().join(name), "changed").expect("mutation");
            let error = prepared.verify_before_dispatch().expect_err("must refuse");
            assert!(
                error.to_string().contains("original input changed"),
                "{error:#}"
            );
            fs::write(original.path().join(name), saved).expect("restore");
        }
    }

    #[test]
    fn custom_input_fallback_needs_no_generated_manifest() {
        let schema = integrity_fixture();
        let original = write_fixture(&schema);
        let companion = fs::read_to_string(original.path().join("exclusivity.tla"))
            .expect("input")
            .replace("EXTENDS model", "EXTENDS model, LocalControl");
        fs::write(original.path().join("exclusivity.tla"), &companion).expect("custom");
        fs::write(
            original.path().join("LocalControl.tla"),
            "---- MODULE LocalControl ----\n====\n",
        )
        .expect("local import");
        fs::remove_file(original.path().join(MANIFEST_NAME)).expect("remove manifest");
        assert!(
            prepare(original.path(), &schema, VerifyProfile::Deep)
                .expect("fallback")
                .is_none()
        );
        assert_eq!(
            fs::read_to_string(original.path().join("exclusivity.tla")).expect("unchanged"),
            companion
        );
        assert!(original.path().join("LocalControl.tla").is_file());
    }

    #[test]
    fn successful_bundle_is_removed_without_retained_artifacts() {
        let schema = integrity_fixture();
        let original = write_fixture(&schema);
        let artifacts = tempfile::tempdir().expect("artifact root");
        let prepared = prepare_in(
            original.path(),
            &schema,
            VerifyProfile::Deep,
            Some(artifacts.path()),
        )
        .expect("prepare")
        .expect("admitted");
        let path = prepared.path().to_owned();
        let mut capture = super::super::TlcCapture {
            output: "checker success\n".into(),
            result: Ok(None),
        };
        finish(Some(prepared), &mut capture);
        assert!(!path.exists());
        assert_eq!(fs::read_dir(artifacts.path()).expect("root").count(), 0);
        assert!(capture.result.is_ok());
        assert_eq!(capture.output, "checker success\n");
    }

    #[test]
    #[cfg(unix)]
    fn failed_bundle_keeps_actual_bytes_and_original_checker_status() {
        use std::os::unix::process::ExitStatusExt;
        let schema = integrity_fixture();
        let original = write_fixture(&schema);
        let artifacts = tempfile::tempdir().expect("artifact root");
        let prepared = prepare_in(
            original.path(),
            &schema,
            VerifyProfile::Deep,
            Some(artifacts.path()),
        )
        .expect("prepare")
        .expect("admitted");
        let path = prepared.path().to_owned();
        let before = fs::read_dir(&path)
            .expect("inputs")
            .map(|entry| {
                let path = entry.expect("entry").path();
                let bytes = fs::read(&path).expect("bytes");
                (path, bytes)
            })
            .collect::<Vec<_>>();
        let mut capture = super::super::TlcCapture {
            output: "actual checker diagnostic\n".into(),
            result: Err(super::super::TlcRunError::Failed {
                slug: "control".into(),
                config: "exclusivity-deep.cfg".into(),
                status: std::process::ExitStatus::from_raw(12 << 8),
            }
            .into()),
        };
        finish(Some(prepared), &mut capture);
        let error = capture.result.expect_err("original failed result");
        assert!(matches!(error.downcast_ref::<super::super::TlcRunError>(),
            Some(super::super::TlcRunError::Failed { status, .. }) if status.code() == Some(12)));
        for (path, bytes) in before {
            assert_eq!(fs::read(path).expect("retained bytes"), bytes);
        }
        let receipt: serde_json::Value =
            serde_json::from_slice(&fs::read(path.join("failure.json")).expect("receipt"))
                .expect("JSON");
        assert_eq!(receipt["outcome"], "failed");
        assert_eq!(receipt["status"]["code"], 12);
        assert_eq!(
            fs::read_to_string(path.join("verification.log")).expect("log"),
            "actual checker diagnostic\n"
        );
        assert!(capture.output.contains(path.to_str().expect("path")));
    }

    #[test]
    fn failed_diagnostic_write_cannot_discard_inputs_or_mask_incomplete() {
        let schema = integrity_fixture();
        let original = write_fixture(&schema);
        let artifacts = tempfile::tempdir().expect("artifact root");
        let prepared = prepare_in(
            original.path(),
            &schema,
            VerifyProfile::Deep,
            Some(artifacts.path()),
        )
        .expect("prepare")
        .expect("admitted");
        let path = prepared.path().to_owned();
        let executed = fs::read(path.join("exclusivity.tla")).expect("input");
        fs::create_dir(path.join("failure.json")).expect("force diagnostic write error");
        let mut capture = super::super::TlcCapture {
            output: "capped diagnostic\n".into(),
            result: Err(super::super::TlcRunError::Incomplete {
                slug: "control".into(),
                config: "exclusivity-deep.cfg".into(),
                cap_secs: 1,
            }
            .into()),
        };
        finish(Some(prepared), &mut capture);
        assert_eq!(
            fs::read(path.join("exclusivity.tla")).expect("retained"),
            executed
        );
        assert!(matches!(
            capture
                .result
                .expect_err("incomplete")
                .downcast_ref::<super::super::TlcRunError>(),
            Some(super::super::TlcRunError::Incomplete { cap_secs: 1, .. })
        ));
        assert!(
            capture
                .output
                .contains("could not write failure diagnostics")
        );
        assert!(capture.output.contains(path.to_str().expect("path")));
    }
}
