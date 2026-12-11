use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Args;
use serde::{Deserialize, Serialize};
use syn::{ImplItem, Item, ItemFn, ItemImpl, Type};

use crate::public_contracts::repo_root;

const DOC_PATH: &str =
    "docs/internal/archive/public-docs-removed-2026-05-11/architecture/finite-ownership-ledger.md";
const BASELINE_PATH: &str = "crates/xtask/ownership-baseline.toml";

#[derive(Debug, Clone, Args, Default)]
pub struct OwnershipLedgerArgs {
    #[arg(long)]
    pub json: bool,
    #[arg(long)]
    pub check_drift: bool,
    #[arg(long)]
    pub update_baseline: bool,
    #[arg(long)]
    pub write_doc: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subsystem {
    Runtime,
    Mcp,
    Mob,
    /// Per-binding auth-lease lifecycle (dogma #44 resolved). The AuthMachine
    /// kernel in `crates/meerkat-runtime/src/auth_machine/` owns the semantics of
    /// auth-lease phase transitions; the `AuthLeaseHandle` impl in
    /// `crates/meerkat-runtime/src/handles/auth_lease.rs` is the only boundary into
    /// it. Tracking as its own subsystem keeps the state cells, semantic
    /// operations, and coupling invariants orthogonal to the runtime core.
    Auth,
}

impl fmt::Display for Subsystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Runtime => write!(f, "runtime"),
            Self::Mcp => write!(f, "mcp"),
            Self::Mob => write!(f, "mob"),
            Self::Auth => write!(f, "auth"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryStatus {
    Open,
    Closed,
}

impl fmt::Display for EntryStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open => write!(f, "open"),
            Self::Closed => write!(f, "closed"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StateClass {
    MachineOwned,
    DerivedProjection,
    CapabilityHandle,
    CapabilityIndex,
    TransportBuffer,
    UnownedSemantic,
}

impl fmt::Display for StateClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MachineOwned => write!(f, "machine-owned"),
            Self::DerivedProjection => write!(f, "derived-projection"),
            Self::CapabilityHandle => write!(f, "capability-handle"),
            Self::CapabilityIndex => write!(f, "capability-index"),
            Self::TransportBuffer => write!(f, "transport-buffer"),
            Self::UnownedSemantic => write!(f, "unowned-semantic"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StalenessPolicy {
    Forbidden,
    ObservabilityOnly,
    BoundedReadOnly,
}

impl fmt::Display for StalenessPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Forbidden => write!(f, "forbidden"),
            Self::ObservabilityOnly => write!(f, "observability_only"),
            Self::BoundedReadOnly => write!(f, "bounded_read_only"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectionContract {
    /// Documentation-only prose: names the canonical source a projection is
    /// rebuilt from. Checked for non-emptiness, never resolved against code.
    pub rebuild_source: String,
    /// Documentation-only prose: names the rebuild trigger. Checked for
    /// non-emptiness, never resolved against code.
    pub rebuild_trigger: String,
    /// Mechanically enforced: `DerivedProjection`/`CapabilityIndex` cells
    /// must declare `Forbidden`.
    pub staleness_policy: StalenessPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateCellEntry {
    /// Mechanically resolved: repo-relative file that must parse and declare
    /// the `symbol` struct field.
    pub path: String,
    /// Mechanically resolved: `TypeName.field_name`, checked against the
    /// parsed file's struct declarations.
    pub symbol: String,
    pub subsystem: Subsystem,
    pub class: StateClass,
    /// Anchor prose naming the canonical authority. Every `CamelCase` token
    /// is mechanically resolved against the workspace type index (it must be
    /// a live type/trait declaration or typed machine-catalog fact) and at
    /// least one such token must be present; the surrounding lowercase prose
    /// is documentation-only.
    pub canonical_anchor: String,
    pub projection: Option<ProjectionContract>,
    pub status: EntryStatus,
    /// Documentation-only prose: describes the closure action taken or
    /// required. Checked for non-emptiness, never resolved against code.
    pub closure_action: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BoundaryKind {
    TraitImpl,
    PublicInherent,
    EnumDispatch,
    ManualCallback,
}

impl fmt::Display for BoundaryKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TraitImpl => write!(f, "trait-impl"),
            Self::PublicInherent => write!(f, "public-inherent"),
            Self::EnumDispatch => write!(f, "enum-dispatch"),
            Self::ManualCallback => write!(f, "manual-callback"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticOperationEntry {
    /// Mechanically resolved: must match a discovered boundary path.
    pub path: String,
    /// Mechanically resolved: must match a discovered boundary symbol.
    pub symbol: String,
    /// Mechanically resolved: must match the discovered boundary kind.
    pub boundary_kind: BoundaryKind,
    /// Mechanically resolved: must name a type that owns a live discovered
    /// boundary at `path` (per the boundary manifest, whose families are
    /// proven live by `discover_boundaries`).
    pub owner_shell: String,
    /// Mechanically resolved: each element must name a live named struct
    /// field (`field` on `owner_shell`, or explicit `OwnerStruct.field`).
    pub writeset: Vec<String>,
    /// Anchor prose naming the canonical authority. Every `CamelCase` token
    /// is mechanically resolved against the workspace type index (it must be
    /// a live type/trait declaration or typed machine-catalog fact) and at
    /// least one such token must be present; the surrounding lowercase prose
    /// is documentation-only.
    pub anchor: String,
    /// Documentation-only prose: postcondition claims rendered into the
    /// ledger document. Checked for presence/non-emptiness, never resolved
    /// against code.
    pub required_postconditions: Vec<String>,
    /// Documentation-only prose: invariant-preservation claims rendered into
    /// the ledger document. Checked for presence/non-emptiness, never
    /// resolved against code.
    pub preserved_invariants: Vec<String>,
    pub status: EntryStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CouplingInvariantEntry {
    pub name: String,
    pub subsystem: Subsystem,
    /// Documentation-only semantic store labels (mixed `Type.field` paths,
    /// surface labels, and prose). Checked for presence/non-emptiness and
    /// duplicates, never resolved against code.
    pub stores: Vec<String>,
    /// Documentation-only prose: the invariant statement itself. Checked for
    /// non-emptiness, never resolved against code.
    pub invariant: String,
    /// Anchor prose naming the canonical authority. Every `CamelCase` token
    /// is mechanically resolved against the workspace type index (it must be
    /// a live type/trait declaration or typed machine-catalog fact) and at
    /// least one such token must be present; the surrounding lowercase prose
    /// is documentation-only.
    pub anchor: String,
    /// Documentation-only prose: names the enforcement mechanism. Checked
    /// for non-emptiness, never resolved against code.
    pub enforcement_mode: String,
    pub status: EntryStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraitImplBoundary {
    pub family_name: String,
    pub path_suffix: String,
    pub type_name: String,
    pub trait_name: String,
    pub method_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicInherentBoundary {
    pub family_name: String,
    pub path_suffix: String,
    pub type_name: String,
    pub method_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumDispatchBoundary {
    pub family_name: String,
    pub path_suffix: String,
    pub owner_type_name: String,
    pub enum_name: String,
    pub handler_methods: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallbackBoundary {
    pub path_suffix: String,
    pub owner_type_name: Option<String>,
    pub method_name: String,
    /// Mechanically resolved: must name a known manifest family.
    pub compensating_family: String,
    /// Documentation-only prose justification. Checked for non-emptiness,
    /// never resolved against code.
    pub why_manual: String,
    /// Documentation-only prose sunset condition. Checked for non-emptiness,
    /// never resolved against code.
    pub sunset_condition: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportContractBoundary {
    pub family_name: String,
    pub path_suffix: String,
    pub symbol: String,
    pub scope: ExportContractScope,
    pub exports_raw_operation_id: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExportContractScope {
    AppFacing,
    InfraCanonicalOp,
}

impl fmt::Display for ExportContractScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AppFacing => write!(f, "app-facing"),
            Self::InfraCanonicalOp => write!(f, "infra-canonical-op"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryDiscoveryManifest {
    pub trait_impls: Vec<TraitImplBoundary>,
    pub public_inherent: Vec<PublicInherentBoundary>,
    pub enum_dispatch: Vec<EnumDispatchBoundary>,
    pub callbacks: Vec<CallbackBoundary>,
    pub export_contracts: Vec<ExportContractBoundary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnershipRegistry {
    pub manifest: BoundaryDiscoveryManifest,
    pub state_cells: Vec<StateCellEntry>,
    pub semantic_operations: Vec<SemanticOperationEntry>,
    pub coupling_invariants: Vec<CouplingInvariantEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct OwnershipFindingKey {
    pub rule: String,
    pub path: String,
    pub symbol: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnershipFinding {
    pub key: OwnershipFindingKey,
    pub severity: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OwnershipBaseline {
    #[serde(default)]
    pub finding: Vec<OwnershipFindingKey>,
}

#[derive(Debug, Clone)]
pub struct OwnershipBaselineStatus {
    pub findings: Vec<OwnershipFinding>,
    pub new_findings: Vec<OwnershipFinding>,
    pub stale_baseline: Vec<OwnershipFindingKey>,
}

#[derive(Debug, Clone, Serialize)]
struct SubsystemSummary {
    subsystem: Subsystem,
    state_cells: usize,
    semantic_operations: usize,
    coupling_invariants: usize,
    open_state_cells: usize,
    open_semantic_operations: usize,
    open_coupling_invariants: usize,
}

#[derive(Debug, Clone, Serialize)]
struct OwnershipReport {
    manifest: BoundaryDiscoveryManifest,
    state_cells: Vec<StateCellEntry>,
    semantic_operations: Vec<SemanticOperationEntry>,
    coupling_invariants: Vec<CouplingInvariantEntry>,
    findings: Vec<OwnershipFinding>,
    summaries: Vec<SubsystemSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredBoundary {
    pub family: String,
    pub path: String,
    pub symbol: String,
    pub boundary_kind: BoundaryKind,
}

pub fn run_ownership_ledger(args: OwnershipLedgerArgs) -> Result<()> {
    let root = repo_root()?;
    let registry = ownership_registry();
    let findings = collect_ownership_findings(&root, &registry)?;
    let report = build_report(&registry, findings.clone());

    let markdown = render_markdown(&report);
    let doc_path = root.join(DOC_PATH);
    let baseline_path = root.join(BASELINE_PATH);

    if args.check_drift {
        let current = fs::read_to_string(&doc_path)
            .with_context(|| format!("read {}", doc_path.display()))?;
        if current != markdown {
            bail!(
                "ownership ledger doc is stale: regenerate {} from typed registry",
                doc_path.display()
            );
        }
    }

    if args.write_doc {
        fs::write(&doc_path, &markdown).with_context(|| format!("write {}", doc_path.display()))?;
    }

    if args.update_baseline {
        write_baseline(&baseline_path, &findings)?;
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_summary(&report);
    }

    let baseline_status = ownership_baseline_status(&root)?;
    let new_findings = &baseline_status.new_findings;
    let stale_baseline = &baseline_status.stale_baseline;

    if !new_findings.is_empty() || !stale_baseline.is_empty() {
        let mut messages = Vec::new();
        if !new_findings.is_empty() {
            messages.push(format!(
                "new ownership findings:\n{}",
                new_findings
                    .iter()
                    .map(format_ownership_finding)
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        if !stale_baseline.is_empty() {
            messages.push(format!(
                "stale ownership baseline entries:\n{}",
                stale_baseline
                    .iter()
                    .map(|finding| format!(
                        "- {} {} {}",
                        finding.rule, finding.path, finding.symbol
                    ))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        bail!("{}", messages.join("\n\n"));
    }

    Ok(())
}

pub fn ownership_baseline_path(root: &Path) -> PathBuf {
    root.join(BASELINE_PATH)
}

pub fn ownership_baseline_status(root: &Path) -> Result<OwnershipBaselineStatus> {
    let registry = ownership_registry();
    let findings = collect_ownership_findings(root, &registry)?;
    let baseline = read_baseline(&ownership_baseline_path(root))?;
    let baseline_set: BTreeSet<_> = baseline.finding.into_iter().collect();
    let new_findings = findings
        .iter()
        .filter(|finding| !baseline_set.contains(&finding.key))
        .cloned()
        .collect();
    let stale_baseline = baseline_set
        .into_iter()
        .filter(|key| !findings.iter().any(|finding| finding.key == *key))
        .collect();
    Ok(OwnershipBaselineStatus {
        findings,
        new_findings,
        stale_baseline,
    })
}

/// Whether the generated ownership ledger document is the one the typed
/// registry and `findings` render. The findings are the caller's
/// (`collect_current_findings`): collecting them parses the sources of every
/// workspace member, so a caller that already holds them hands them over
/// instead of having this check collect them a second time. The check itself
/// reads one file, the document.
pub fn ownership_doc_is_in_sync(root: &Path, findings: &[OwnershipFinding]) -> Result<bool> {
    let registry = ownership_registry();
    let report = build_report(&registry, findings.to_vec());
    let expected = render_markdown(&report);
    let current = fs::read_to_string(root.join(DOC_PATH))
        .with_context(|| format!("read {}", root.join(DOC_PATH).display()))?;
    Ok(current == expected)
}

pub fn collect_ownership_findings(
    root: &Path,
    registry: &OwnershipRegistry,
) -> Result<Vec<OwnershipFinding>> {
    let discovered = discover_boundaries(root, &registry.manifest)?;
    // Workspace-wide declared-type index for anchor symbol resolution: every
    // `CamelCase` token an anchor names must be a live type/trait declaration
    // (or typed machine-catalog fact) somewhere in the workspace, so anchors
    // are file/symbol facts rather than free prose.
    let type_index = workspace_type_index(root)?;
    let mut findings = Vec::new();

    let mut seen_state_keys = BTreeSet::new();
    for state in &registry.state_cells {
        let key = (state.path.clone(), state.symbol.clone());
        if !seen_state_keys.insert(key.clone()) {
            findings.push(error_finding(
                "OwnershipDuplicateStateEntry",
                key.0,
                key.1,
                "duplicate StateCellEntry key",
            ));
        }
    }

    // Per-crate struct→named-field index for strict write-set resolution,
    // built lazily so the gate only parses crates the ledger references.
    let mut struct_field_index_by_crate: BTreeMap<String, BTreeMap<String, BTreeSet<String>>> =
        BTreeMap::new();

    let mut seen_operation_keys = BTreeSet::new();
    for operation in &registry.semantic_operations {
        let key = (operation.path.clone(), operation.symbol.clone());
        if !seen_operation_keys.insert(key.clone()) {
            findings.push(error_finding(
                "OwnershipDuplicateOperationEntry",
                key.0,
                key.1,
                "duplicate SemanticOperationEntry key",
            ));
        }
    }

    let mut seen_invariant_names = BTreeSet::new();
    for invariant in &registry.coupling_invariants {
        if !seen_invariant_names.insert((invariant.subsystem, invariant.name.clone())) {
            findings.push(error_finding(
                "OwnershipDuplicateInvariantEntry",
                format!("<{}>", invariant.subsystem),
                invariant.name.clone(),
                "duplicate CouplingInvariantEntry name within subsystem",
            ));
        }
    }

    let discovered_keys = discovered
        .iter()
        .map(|boundary| (boundary.path.clone(), boundary.symbol.clone()))
        .collect::<BTreeSet<_>>();
    let discovered_kind_by_key = discovered
        .iter()
        .map(|boundary| {
            (
                (boundary.path.clone(), boundary.symbol.clone()),
                boundary.boundary_kind,
            )
        })
        .collect::<BTreeMap<_, _>>();
    let entry_keys = registry
        .semantic_operations
        .iter()
        .map(|entry| (entry.path.clone(), entry.symbol.clone()))
        .collect::<BTreeSet<_>>();

    // Map each boundary path to the set of owner type-names (shells) the
    // manifest declares for it. `discover_boundaries` has already proven every
    // manifest family resolves to live symbols (it bails otherwise), so these
    // are the live owner shells. A Closed SemanticOperationEntry whose
    // `owner_shell` does not appear for its path no longer points at a live
    // boundary owner — its closure claim is stale.
    let mut owner_shells_by_path: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for family in &registry.manifest.trait_impls {
        owner_shells_by_path
            .entry(family.path_suffix.clone())
            .or_default()
            .insert(family.type_name.clone());
    }
    for family in &registry.manifest.public_inherent {
        owner_shells_by_path
            .entry(family.path_suffix.clone())
            .or_default()
            .insert(family.type_name.clone());
    }
    for family in &registry.manifest.enum_dispatch {
        owner_shells_by_path
            .entry(family.path_suffix.clone())
            .or_default()
            .insert(family.owner_type_name.clone());
    }
    for callback in &registry.manifest.callbacks {
        owner_shells_by_path
            .entry(callback.path_suffix.clone())
            .or_default()
            .insert(
                callback
                    .owner_type_name
                    .clone()
                    .unwrap_or_else(|| "<free fn>".to_string()),
            );
    }

    for boundary in &discovered {
        if !entry_keys.contains(&(boundary.path.clone(), boundary.symbol.clone())) {
            findings.push(error_finding(
                "OwnershipMissingOperationEntry",
                &boundary.path,
                &boundary.symbol,
                format!(
                    "discovered {} boundary `{}` in family `{}` has no SemanticOperationEntry",
                    boundary.boundary_kind, boundary.symbol, boundary.family
                ),
            ));
        }
    }

    for entry in &registry.semantic_operations {
        if entry.owner_shell.trim().is_empty() {
            findings.push(error_finding(
                "OwnershipOperationOwnerMissing",
                &entry.path,
                &entry.symbol,
                "semantic operation entry must declare a non-empty owner_shell",
            ));
        }
        if entry.anchor.trim().is_empty() {
            findings.push(error_finding(
                "OwnershipOperationAnchorMissing",
                &entry.path,
                &entry.symbol,
                "semantic operation entry must declare a non-empty anchor",
            ));
        }
        if entry.writeset.is_empty() {
            findings.push(error_finding(
                "OwnershipOperationWritesetMissing",
                &entry.path,
                &entry.symbol,
                "semantic operation entry must declare at least one writeset item",
            ));
        }
        if entry.writeset.iter().any(|item| item.trim().is_empty()) {
            findings.push(error_finding(
                "OwnershipOperationWritesetInvalid",
                &entry.path,
                &entry.symbol,
                "semantic operation writeset entries must be non-empty strings",
            ));
        }
        let mut writeset_symbols = BTreeSet::new();
        for writeset_item in &entry.writeset {
            if !writeset_symbols.insert(writeset_item) {
                findings.push(error_finding(
                    "OwnershipOperationWritesetDuplicate",
                    &entry.path,
                    &entry.symbol,
                    format!(
                        "semantic operation writeset contains duplicate symbol `{writeset_item}`",
                    ),
                ));
            }
            // Strict write-set resolution (fail-closed): every write-set
            // element must resolve to a real named struct field — either a
            // bare `field` on the entry's `owner_shell` struct, or an
            // explicit typed sub-owner path `OwnerStruct.field`. A semantic
            // cell name that matches no live field is a stale ownership
            // claim and goes red instead of false-closing.
            let (claimed_type, claimed_field) = match writeset_item.split_once('.') {
                Some((type_name, field_name)) => (type_name.to_string(), field_name),
                None => (entry.owner_shell.clone(), writeset_item.as_str()),
            };
            // Ledger paths are repo-relative (`crates/<crate>/src/...`); the
            // owning crate directory is everything before the `src/` tree.
            let crate_dir = entry
                .path
                .split_once("/src/")
                .map(|(dir, _)| dir.to_string())
                .unwrap_or_else(|| entry.path.split('/').next().unwrap_or_default().to_string());
            let index = match struct_field_index_by_crate.entry(crate_dir.clone()) {
                Entry::Vacant(slot) => slot.insert(crate_struct_field_index(root, &crate_dir)?),
                Entry::Occupied(slot) => slot.into_mut(),
            };
            let resolved = index
                .get(&claimed_type)
                .is_some_and(|fields| fields.contains(claimed_field));
            if !resolved {
                findings.push(error_finding(
                    "OwnershipOperationWritesetUnresolved",
                    &entry.path,
                    // The write-set element is part of the finding key so
                    // multiple unresolved elements on one entry stay
                    // distinct findings instead of deduping into one.
                    format!("{}::{writeset_item}", entry.symbol),
                    format!(
                        "writeset element `{writeset_item}` does not resolve to a named field `{claimed_field}` on struct `{claimed_type}` in crate `{crate_dir}`",
                    ),
                ));
            }
        }
        if entry.required_postconditions.is_empty() {
            findings.push(error_finding(
                "OwnershipOperationPostconditionsMissing",
                &entry.path,
                &entry.symbol,
                "semantic operation entry must declare at least one required_postcondition",
            ));
        }
        if entry.preserved_invariants.is_empty() {
            findings.push(error_finding(
                "OwnershipOperationInvariantsMissing",
                &entry.path,
                &entry.symbol,
                "semantic operation entry must declare at least one preserved_invariant",
            ));
        }
        if entry
            .required_postconditions
            .iter()
            .any(|item| item.trim().is_empty())
        {
            findings.push(error_finding(
                "OwnershipOperationPostconditionsInvalid",
                &entry.path,
                &entry.symbol,
                "required_postconditions entries must be non-empty strings",
            ));
        }
        if entry
            .preserved_invariants
            .iter()
            .any(|item| item.trim().is_empty())
        {
            findings.push(error_finding(
                "OwnershipOperationInvariantsInvalid",
                &entry.path,
                &entry.symbol,
                "preserved_invariants entries must be non-empty strings",
            ));
        }
        if !discovered_keys.contains(&(entry.path.clone(), entry.symbol.clone())) {
            findings.push(error_finding(
                "OwnershipExtraOperationEntry",
                &entry.path,
                &entry.symbol,
                format!(
                    "semantic operation entry `{}` is not backed by any discovered boundary",
                    entry.symbol
                ),
            ));
        }
        if let Some(discovered_kind) =
            discovered_kind_by_key.get(&(entry.path.clone(), entry.symbol.clone()))
            && *discovered_kind != entry.boundary_kind
        {
            findings.push(error_finding(
                "OwnershipBoundaryKindMismatch",
                &entry.path,
                &entry.symbol,
                format!(
                    "semantic operation `{}` declares boundary kind `{}` but manifest discovery is `{}`",
                    entry.symbol, entry.boundary_kind, discovered_kind
                ),
            ));
        }
        if entry.status == EntryStatus::Open {
            findings.push(error_finding(
                "OwnershipOperationOpen",
                &entry.path,
                &entry.symbol,
                format!(
                    "semantic operation `{}` remains open against anchor `{}`",
                    entry.symbol, entry.anchor
                ),
            ));
        }

        // Every entry asserts a named owner shell. Resolve that owner_shell
        // against the live boundary owners the manifest declares for this
        // path (the manifest families are proven live by
        // `discover_boundaries`, which bails otherwise); if the type-name
        // owns no live boundary here, the ownership claim is stale —
        // regardless of status — and the finite-ownership ledger's
        // authoritative/zero-findings claim must not stand. Emptiness is
        // separately flagged as `OwnershipOperationOwnerMissing` above.
        if !entry.owner_shell.trim().is_empty() {
            let owner_resolves = owner_shells_by_path
                .get(&entry.path)
                .is_some_and(|owners| owners.contains(&entry.owner_shell));
            if !owner_resolves {
                findings.push(error_finding(
                    "OwnershipOperationOwnerUnresolved",
                    &entry.path,
                    &entry.symbol,
                    format!(
                        "semantic operation `{}` names owner_shell `{}` that owns no live discovered boundary at `{}`; the ownership claim is stale",
                        entry.symbol, entry.owner_shell, entry.path
                    ),
                ));
            }
        }

        push_anchor_symbol_findings(
            &mut findings,
            &type_index,
            "OwnershipOperationAnchor",
            &entry.path,
            &entry.symbol,
            &entry.anchor,
        );
    }

    let mut parsed_files = BTreeMap::new();
    for state in &registry.state_cells {
        if state.canonical_anchor.trim().is_empty() {
            findings.push(error_finding(
                "OwnershipStateAnchorMissing",
                &state.path,
                &state.symbol,
                "state cell entry must declare a non-empty canonical_anchor",
            ));
        }
        if state.closure_action.trim().is_empty() {
            findings.push(error_finding(
                "OwnershipStateClosureActionMissing",
                &state.path,
                &state.symbol,
                "state cell entry must declare a non-empty closure_action",
            ));
        }
        push_anchor_symbol_findings(
            &mut findings,
            &type_index,
            "OwnershipStateAnchor",
            &state.path,
            &state.symbol,
            &state.canonical_anchor,
        );
        let symbol = state.symbol.as_str();
        let Some((type_name, field_name)) = parse_struct_field_symbol(symbol) else {
            findings.push(error_finding(
                "OwnershipStateSymbolInvalid",
                &state.path,
                &state.symbol,
                "state symbol must be `TypeName.field_name`",
            ));
            continue;
        };
        let parsed = match parsed_files.entry(state.path.clone()) {
            Entry::Vacant(entry) => entry.insert(parse_repo_file(root, &state.path)?),
            Entry::Occupied(entry) => entry.into_mut(),
        };
        if !struct_has_named_field(parsed, type_name, field_name) {
            findings.push(error_finding(
                "OwnershipStateSymbolMissing",
                &state.path,
                &state.symbol,
                format!(
                    "state symbol `{}` does not match a named field on struct `{}` in `{}`",
                    state.symbol, type_name, state.path
                ),
            ));
        }

        match state.class {
            StateClass::UnownedSemantic => {
                findings.push(error_finding(
                    "OwnershipStateUnowned",
                    &state.path,
                    &state.symbol,
                    format!(
                        "state cell `{}` remains unowned semantic truth; closure action: {}",
                        state.symbol, state.closure_action
                    ),
                ));
            }
            StateClass::DerivedProjection | StateClass::CapabilityIndex => {
                if state.projection.is_none() {
                    findings.push(error_finding(
                        "OwnershipProjectionContractMissing",
                        &state.path,
                        &state.symbol,
                        format!(
                            "state cell `{}` is `{}` but has no rebuild/freshness contract",
                            state.symbol, state.class
                        ),
                    ));
                } else if state.projection.as_ref().is_some_and(|projection| {
                    projection.staleness_policy != StalenessPolicy::Forbidden
                }) {
                    findings.push(error_finding(
                        "OwnershipProjectionStalenessPolicyWeak",
                        &state.path,
                        &state.symbol,
                        format!(
                            "state cell `{}` is `{}` but staleness policy is `{}` (expected `forbidden`)",
                            state.symbol,
                            state.class,
                            state
                                .projection
                                .as_ref()
                                .map(|projection| projection.staleness_policy.to_string())
                                .unwrap_or_default()
                        ),
                    ));
                } else if state.projection.as_ref().is_some_and(|projection| {
                    projection.rebuild_source.trim().is_empty()
                        || projection.rebuild_trigger.trim().is_empty()
                }) {
                    findings.push(error_finding(
                        "OwnershipProjectionContractInvalid",
                        &state.path,
                        &state.symbol,
                        format!(
                            "state cell `{}` has an incomplete projection contract (missing rebuild_source and/or rebuild_trigger)",
                            state.symbol
                        ),
                    ));
                }
            }
            _ => {}
        }
        if state.status == EntryStatus::Open && state.class != StateClass::UnownedSemantic {
            findings.push(error_finding(
                "OwnershipStateOpen",
                &state.path,
                &state.symbol,
                format!(
                    "state cell `{}` is still open against anchor `{}`",
                    state.symbol, state.canonical_anchor
                ),
            ));
        }
    }

    for invariant in &registry.coupling_invariants {
        if invariant.stores.is_empty() {
            findings.push(error_finding(
                "OwnershipInvariantStoresMissing",
                format!("<{}>", invariant.subsystem),
                &invariant.name,
                "coupling invariant entry must declare at least one store",
            ));
        }
        if invariant.stores.iter().any(|store| store.trim().is_empty()) {
            findings.push(error_finding(
                "OwnershipInvariantStoreInvalid",
                format!("<{}>", invariant.subsystem),
                &invariant.name,
                "coupling invariant stores must be non-empty strings",
            ));
        }
        let mut store_symbols = BTreeSet::new();
        for store in &invariant.stores {
            if !store_symbols.insert(store) {
                findings.push(error_finding(
                    "OwnershipInvariantStoreDuplicate",
                    format!("<{}>", invariant.subsystem),
                    &invariant.name,
                    format!("coupling invariant store list contains duplicate symbol `{store}`"),
                ));
            }
        }
        if invariant.invariant.trim().is_empty()
            || invariant.anchor.trim().is_empty()
            || invariant.enforcement_mode.trim().is_empty()
        {
            findings.push(error_finding(
                "OwnershipInvariantMetadataMissing",
                format!("<{}>", invariant.subsystem),
                &invariant.name,
                "coupling invariant must declare non-empty invariant text, anchor, and enforcement_mode",
            ));
        }
        if invariant.status == EntryStatus::Open {
            findings.push(error_finding(
                "OwnershipInvariantOpen",
                format!("<{}>", invariant.subsystem),
                &invariant.name,
                format!(
                    "coupling invariant `{}` remains open against anchor `{}`",
                    invariant.name, invariant.anchor
                ),
            ));
        }
        push_anchor_symbol_findings(
            &mut findings,
            &type_index,
            "OwnershipInvariantAnchor",
            format!("<{}>", invariant.subsystem),
            &invariant.name,
            &invariant.anchor,
        );
    }

    let known_manifest_families = registry
        .manifest
        .trait_impls
        .iter()
        .map(|family| family.family_name.clone())
        .chain(
            registry
                .manifest
                .public_inherent
                .iter()
                .map(|family| family.family_name.clone()),
        )
        .chain(
            registry
                .manifest
                .enum_dispatch
                .iter()
                .map(|family| family.family_name.clone()),
        )
        .chain(
            registry
                .manifest
                .export_contracts
                .iter()
                .map(|family| family.family_name.clone()),
        )
        .collect::<BTreeSet<_>>();
    for family in &registry.manifest.trait_impls {
        let mut seen = BTreeSet::new();
        for method in &family.method_names {
            if !seen.insert(method) {
                findings.push(error_finding(
                    "OwnershipManifestMethodDuplicate",
                    &family.path_suffix,
                    method,
                    format!(
                        "trait-impl family `{}` declares duplicate method `{}`",
                        family.family_name, method
                    ),
                ));
            }
        }
    }
    for family in &registry.manifest.public_inherent {
        let mut seen = BTreeSet::new();
        for method in &family.method_names {
            if !seen.insert(method) {
                findings.push(error_finding(
                    "OwnershipManifestMethodDuplicate",
                    &family.path_suffix,
                    method,
                    format!(
                        "public-inherent family `{}` declares duplicate method `{}`",
                        family.family_name, method
                    ),
                ));
            }
        }
    }
    for family in &registry.manifest.enum_dispatch {
        let mut seen = BTreeSet::new();
        for handler in &family.handler_methods {
            if !seen.insert(handler) {
                findings.push(error_finding(
                    "OwnershipManifestMethodDuplicate",
                    &family.path_suffix,
                    handler,
                    format!(
                        "enum-dispatch family `{}` declares duplicate handler `{}`",
                        family.family_name, handler
                    ),
                ));
            }
        }
    }
    for callback in &registry.manifest.callbacks {
        if callback.compensating_family.trim().is_empty()
            || callback.why_manual.trim().is_empty()
            || callback.sunset_condition.trim().is_empty()
        {
            findings.push(error_finding(
                "OwnershipManualCallbackJustificationMissing",
                &callback.path_suffix,
                &callback.method_name,
                format!(
                    "manual callback `{}` must declare compensating_family, why_manual, and sunset_condition",
                    callback.method_name
                ),
            ));
        }
        if !callback.compensating_family.trim().is_empty()
            && !known_manifest_families.contains(&callback.compensating_family)
        {
            findings.push(error_finding(
                "OwnershipManualCallbackUnknownFamily",
                &callback.path_suffix,
                &callback.method_name,
                format!(
                    "manual callback `{}` references unknown compensating family `{}`",
                    callback.method_name, callback.compensating_family
                ),
            ));
        }
    }
    let mut seen_export_contracts = BTreeSet::new();
    for contract in &registry.manifest.export_contracts {
        if !seen_export_contracts.insert((contract.path_suffix.clone(), contract.symbol.clone())) {
            findings.push(error_finding(
                "OwnershipExportContractDuplicate",
                &contract.path_suffix,
                &contract.symbol,
                format!(
                    "export contract `{}` in `{}` is declared more than once",
                    contract.symbol, contract.path_suffix
                ),
            ));
        }
        let parsed = match parsed_files.entry(contract.path_suffix.clone()) {
            Entry::Vacant(entry) => entry.insert(parse_repo_file(root, &contract.path_suffix)?),
            Entry::Occupied(entry) => entry.into_mut(),
        };
        let has_raw_op_field =
            type_has_named_field(parsed, &contract.symbol, "operation_id").unwrap_or(false);
        if contract.exports_raw_operation_id
            && contract.scope != ExportContractScope::InfraCanonicalOp
        {
            findings.push(error_finding(
                "OwnershipExportContractScopeInvalid",
                &contract.path_suffix,
                &contract.symbol,
                format!(
                    "export contract `{}` exports raw operation_id and must be scoped as infra-canonical-op",
                    contract.symbol
                ),
            ));
        }
        if !contract.exports_raw_operation_id && contract.scope != ExportContractScope::AppFacing {
            findings.push(error_finding(
                "OwnershipExportContractScopeInvalid",
                &contract.path_suffix,
                &contract.symbol,
                format!(
                    "export contract `{}` does not export raw operation_id and must be scoped as app-facing",
                    contract.symbol
                ),
            ));
        }
        if contract.exports_raw_operation_id && !has_raw_op_field {
            findings.push(error_finding(
                "OwnershipExportContractMissingRawOperationId",
                &contract.path_suffix,
                &contract.symbol,
                format!(
                    "export contract `{}` is marked exports_raw_operation_id=true but has no `operation_id` field",
                    contract.symbol
                ),
            ));
        }
        if !contract.exports_raw_operation_id && has_raw_op_field {
            findings.push(error_finding(
                "OwnershipExportContractLeaksRawOperationId",
                &contract.path_suffix,
                &contract.symbol,
                format!(
                    "app-facing export contract `{}` still exposes raw `operation_id`",
                    contract.symbol
                ),
            ));
        }
    }

    findings.sort_by(|a, b| a.key.cmp(&b.key));
    findings.dedup_by(|a, b| a.key == b.key);
    Ok(findings)
}

pub fn read_baseline(path: &Path) -> Result<OwnershipBaseline> {
    if !path.exists() {
        return Ok(OwnershipBaseline::default());
    }
    let contents = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    toml::from_str(&contents).with_context(|| format!("parse {}", path.display()))
}

pub fn write_baseline(path: &Path, findings: &[OwnershipFinding]) -> Result<()> {
    let baseline = OwnershipBaseline {
        finding: findings.iter().map(|finding| finding.key.clone()).collect(),
    };
    let toml = toml::to_string_pretty(&baseline)?;
    fs::write(path, toml).with_context(|| format!("write {}", path.display()))
}

fn error_finding(
    rule: impl Into<String>,
    path: impl Into<String>,
    symbol: impl Into<String>,
    message: impl Into<String>,
) -> OwnershipFinding {
    OwnershipFinding {
        key: OwnershipFindingKey {
            rule: rule.into(),
            path: path.into(),
            symbol: symbol.into(),
        },
        severity: "error".into(),
        message: message.into(),
    }
}

pub fn format_ownership_finding(finding: &OwnershipFinding) -> String {
    format!(
        "- [{}] {} {} :: {}",
        finding.severity, finding.key.rule, finding.key.path, finding.message
    )
}

fn build_report(registry: &OwnershipRegistry, findings: Vec<OwnershipFinding>) -> OwnershipReport {
    let mut summaries = Vec::new();
    for subsystem in [
        Subsystem::Runtime,
        Subsystem::Mcp,
        Subsystem::Mob,
        Subsystem::Auth,
    ] {
        summaries.push(SubsystemSummary {
            subsystem,
            state_cells: registry
                .state_cells
                .iter()
                .filter(|entry| entry.subsystem == subsystem)
                .count(),
            semantic_operations: registry
                .semantic_operations
                .iter()
                .filter(|entry| subsystem_of_path(&entry.path) == subsystem)
                .count(),
            coupling_invariants: registry
                .coupling_invariants
                .iter()
                .filter(|entry| entry.subsystem == subsystem)
                .count(),
            open_state_cells: registry
                .state_cells
                .iter()
                .filter(|entry| entry.subsystem == subsystem && entry.status == EntryStatus::Open)
                .count(),
            open_semantic_operations: registry
                .semantic_operations
                .iter()
                .filter(|entry| {
                    subsystem_of_path(&entry.path) == subsystem && entry.status == EntryStatus::Open
                })
                .count(),
            open_coupling_invariants: registry
                .coupling_invariants
                .iter()
                .filter(|entry| entry.subsystem == subsystem && entry.status == EntryStatus::Open)
                .count(),
        });
    }
    OwnershipReport {
        manifest: registry.manifest.clone(),
        state_cells: registry.state_cells.clone(),
        semantic_operations: registry.semantic_operations.clone(),
        coupling_invariants: registry.coupling_invariants.clone(),
        findings,
        summaries,
    }
}

fn render_markdown(report: &OwnershipReport) -> String {
    let mut out = String::new();
    out.push_str("---\n");
    out.push_str("title: Finite Ownership Ledger\n");
    out.push_str("description: Generated inventory of Meerkat semantic ownership boundaries.\n");
    out.push_str("icon: diagram-project\n");
    out.push_str("---\n\n");
    out.push_str("# Finite Ownership Ledger\n\n");
    out.push_str("**Status**: Generated\n");
    out.push_str("**Source**: `xtask ownership-ledger`\n\n");
    out.push_str("This document is generated from the typed ownership registry in `xtask`.\n");
    out.push_str("It is the authoritative inventory of semantic state, semantic-operation boundaries, and keyed-store invariants for the current closure program.\n\n");
    out.push_str("Verification contract: paths, symbols, boundary kinds, owner shells, write-sets, and the `CamelCase` authority symbols named by anchors are mechanically resolved against parsed source by `xtask ownership-ledger`. Postconditions, preserved invariants, closure actions, store labels, enforcement modes, and the lowercase anchor prose are documentation-only claims — they are checked for presence, not verified against code.\n\n");
    out.push_str("## Summary\n\n");
    out.push_str("| Subsystem | State Cells | Semantic Operations | Coupling Invariants | Open State Cells | Open Operations | Open Invariants |\n");
    out.push_str("| --- | ---: | ---: | ---: | ---: | ---: | ---: |\n");
    for summary in &report.summaries {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} |\n",
            summary.subsystem,
            summary.state_cells,
            summary.semantic_operations,
            summary.coupling_invariants,
            summary.open_state_cells,
            summary.open_semantic_operations,
            summary.open_coupling_invariants
        ));
    }
    out.push_str("\n## Boundary Manifest\n\n");
    out.push_str("| Family | Kind | Path | Type / Trait | Methods |\n");
    out.push_str("| --- | --- | --- | --- | --- |\n");
    for family in &report.manifest.trait_impls {
        out.push_str(&format!(
            "| {} | trait-impl | `{}` | `{}` / `{}` | `{}` |\n",
            family.family_name,
            family.path_suffix,
            family.type_name,
            family.trait_name,
            family.method_names.join("`, `")
        ));
    }
    for family in &report.manifest.public_inherent {
        out.push_str(&format!(
            "| {} | public-inherent | `{}` | `{}` | `{}` |\n",
            family.family_name,
            family.path_suffix,
            family.type_name,
            family.method_names.join("`, `")
        ));
    }
    for family in &report.manifest.enum_dispatch {
        out.push_str(&format!(
            "| {} | enum-dispatch | `{}` | `{}` / `{}` | `{}` |\n",
            family.family_name,
            family.path_suffix,
            family.owner_type_name,
            family.enum_name,
            family.handler_methods.join("`, `")
        ));
    }
    for callback in &report.manifest.callbacks {
        out.push_str(&format!(
            "| manual-callback | manual-callback | `{}` | `{}` | `{}` |\n",
            callback.path_suffix,
            callback.owner_type_name.as_deref().unwrap_or("<free fn>"),
            callback.method_name
        ));
    }
    for contract in &report.manifest.export_contracts {
        out.push_str(&format!(
            "| {} | export-contract ({}) | `{}` | `{}` | `exports_raw_operation_id={}` |\n",
            contract.family_name,
            contract.scope,
            contract.path_suffix,
            contract.symbol,
            contract.exports_raw_operation_id
        ));
    }

    for subsystem in [
        Subsystem::Runtime,
        Subsystem::Mcp,
        Subsystem::Mob,
        Subsystem::Auth,
    ] {
        out.push_str(&format!(
            "\n## {} State Cells\n\n",
            title_case_subsystem(subsystem)
        ));
        out.push_str("| Path | Symbol | Class | Status | Anchor | Contract |\n");
        out.push_str("| --- | --- | --- | --- | --- | --- |\n");
        for entry in report
            .state_cells
            .iter()
            .filter(|entry| entry.subsystem == subsystem)
        {
            let contract = entry.projection.as_ref().map_or_else(
                || "-".to_string(),
                |projection| {
                    format!(
                        "src: `{}`; trigger: `{}`; stale: `{}`",
                        projection.rebuild_source,
                        projection.rebuild_trigger,
                        projection.staleness_policy
                    )
                },
            );
            out.push_str(&format!(
                "| `{}` | `{}` | `{}` | `{}` | `{}` | {} |\n",
                entry.path,
                entry.symbol,
                entry.class,
                entry.status,
                entry.canonical_anchor,
                contract
            ));
        }

        out.push_str(&format!(
            "\n## {} Semantic Operations\n\n",
            title_case_subsystem(subsystem)
        ));
        out.push_str("| Path | Symbol | Boundary | Status | Writes | Anchor |\n");
        out.push_str("| --- | --- | --- | --- | --- | --- |\n");
        for entry in report
            .semantic_operations
            .iter()
            .filter(|entry| subsystem_of_path(&entry.path) == subsystem)
        {
            out.push_str(&format!(
                "| `{}` | `{}` | `{}` | `{}` | `{}` | `{}` |\n",
                entry.path,
                entry.symbol,
                entry.boundary_kind,
                entry.status,
                entry.writeset.join("`, `"),
                entry.anchor
            ));
        }

        out.push_str(&format!(
            "\n## {} Coupling Invariants\n\n",
            title_case_subsystem(subsystem)
        ));
        out.push_str("| Name | Stores | Status | Anchor |\n");
        out.push_str("| --- | --- | --- | --- |\n");
        for entry in report
            .coupling_invariants
            .iter()
            .filter(|entry| entry.subsystem == subsystem)
        {
            out.push_str(&format!(
                "| `{}` | `{}` | `{}` | `{}` |\n",
                entry.name,
                entry.stores.join("`, `"),
                entry.status,
                entry.anchor
            ));
        }
    }

    out.push_str("\n## Open Findings\n\n");
    if report.findings.is_empty() {
        out.push_str("No ownership findings.\n");
    } else {
        for finding in &report.findings {
            out.push_str(&format!("{}\n", format_ownership_finding(finding)));
        }
    }

    out
}

fn print_summary(report: &OwnershipReport) {
    println!("# Ownership Ledger");
    println!("# Generated by `xtask ownership-ledger`");
    println!();
    println!("## Summary");
    for summary in &report.summaries {
        println!(
            "  {:7} state={} ops={} invariants={} open_state={} open_ops={} open_invariants={}",
            summary.subsystem,
            summary.state_cells,
            summary.semantic_operations,
            summary.coupling_invariants,
            summary.open_state_cells,
            summary.open_semantic_operations,
            summary.open_coupling_invariants
        );
    }
    println!();
    println!("## Findings");
    if report.findings.is_empty() {
        println!("  none");
    } else {
        for finding in &report.findings {
            println!("  {}", format_ownership_finding(finding));
        }
    }
}

fn title_case_subsystem(subsystem: Subsystem) -> &'static str {
    match subsystem {
        Subsystem::Runtime => "Runtime",
        Subsystem::Mcp => "MCP",
        Subsystem::Mob => "Mob",
        Subsystem::Auth => "Auth",
    }
}

fn subsystem_of_path(path: &str) -> Subsystem {
    if path.starts_with("crates/meerkat-runtime/src/handles/auth_lease.rs")
        || path.starts_with("crates/meerkat-runtime/src/auth_machine/")
    {
        Subsystem::Auth
    } else if path.starts_with("crates/meerkat-runtime/") {
        Subsystem::Runtime
    } else if path.starts_with("crates/meerkat-mcp/") {
        Subsystem::Mcp
    } else {
        Subsystem::Mob
    }
}

fn discover_boundaries(
    root: &Path,
    manifest: &BoundaryDiscoveryManifest,
) -> Result<Vec<DiscoveredBoundary>> {
    let mut boundaries = Vec::new();
    for family in &manifest.trait_impls {
        let parsed = parse_repo_file(root, &family.path_suffix)?;
        let methods = discover_trait_impl_methods(&parsed, &family.type_name, &family.trait_name);
        for method_name in &family.method_names {
            if !methods.contains(method_name) {
                bail!(
                    "boundary manifest family `{}` expected trait method `{}` in `{}`",
                    family.family_name,
                    method_name,
                    family.path_suffix
                );
            }
            boundaries.push(DiscoveredBoundary {
                family: family.family_name.clone(),
                path: family.path_suffix.clone(),
                symbol: method_name.clone(),
                boundary_kind: BoundaryKind::TraitImpl,
            });
        }
    }
    for family in &manifest.public_inherent {
        let parsed = parse_repo_file(root, &family.path_suffix)?;
        let methods = discover_public_inherent_methods(&parsed, &family.type_name);
        for method_name in &family.method_names {
            if !methods.contains(method_name) {
                bail!(
                    "boundary manifest family `{}` expected public method `{}` in `{}`",
                    family.family_name,
                    method_name,
                    family.path_suffix
                );
            }
            boundaries.push(DiscoveredBoundary {
                family: family.family_name.clone(),
                path: family.path_suffix.clone(),
                symbol: method_name.clone(),
                boundary_kind: BoundaryKind::PublicInherent,
            });
        }
    }
    for family in &manifest.enum_dispatch {
        let parsed = parse_repo_file(root, &family.path_suffix)?;
        let methods = discover_inherent_methods(&parsed, &family.owner_type_name);
        for handler_name in &family.handler_methods {
            if !methods.contains(handler_name) {
                bail!(
                    "boundary manifest family `{}` expected enum-dispatch handler `{}` in `{}`",
                    family.family_name,
                    handler_name,
                    family.path_suffix
                );
            }
            boundaries.push(DiscoveredBoundary {
                family: family.family_name.clone(),
                path: family.path_suffix.clone(),
                symbol: handler_name.clone(),
                boundary_kind: BoundaryKind::EnumDispatch,
            });
        }
    }
    for callback in &manifest.callbacks {
        let parsed = parse_repo_file(root, &callback.path_suffix)?;
        let methods = callback
            .owner_type_name
            .as_ref()
            .map(|type_name| discover_inherent_methods(&parsed, type_name))
            .unwrap_or_else(|| discover_free_functions(&parsed));
        if !methods.contains(&callback.method_name) {
            bail!(
                "boundary manifest expected manual callback `{}` in `{}`",
                callback.method_name,
                callback.path_suffix
            );
        }
        boundaries.push(DiscoveredBoundary {
            family: callback.compensating_family.clone(),
            path: callback.path_suffix.clone(),
            symbol: callback.method_name.clone(),
            boundary_kind: BoundaryKind::ManualCallback,
        });
    }
    boundaries.sort_by(|a, b| {
        (&a.path, &a.symbol, &a.family, &a.boundary_kind).cmp(&(
            &b.path,
            &b.symbol,
            &b.family,
            &b.boundary_kind,
        ))
    });
    Ok(boundaries)
}

fn type_has_named_field(parsed: &syn::File, type_name: &str, field_name: &str) -> Option<bool> {
    for item in &parsed.items {
        match item {
            Item::Struct(item_struct) if item_struct.ident == type_name => {
                let syn::Fields::Named(fields) = &item_struct.fields else {
                    return Some(false);
                };
                return Some(fields.named.iter().any(|field| {
                    field
                        .ident
                        .as_ref()
                        .is_some_and(|ident| ident == field_name)
                }));
            }
            Item::Enum(item_enum) if item_enum.ident == type_name => {
                return Some(
                    item_enum
                        .variants
                        .iter()
                        .any(|variant| match &variant.fields {
                            syn::Fields::Named(fields) => fields.named.iter().any(|field| {
                                field
                                    .ident
                                    .as_ref()
                                    .is_some_and(|ident| ident == field_name)
                            }),
                            _ => false,
                        }),
                );
            }
            _ => {}
        }
    }
    None
}

fn parse_repo_file(root: &Path, rel: &str) -> Result<syn::File> {
    let path = root.join(rel);
    let source = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    syn::parse_file(&source).with_context(|| format!("parse {}", path.display()))
}

fn discover_trait_impl_methods(
    parsed: &syn::File,
    type_name: &str,
    trait_name: &str,
) -> BTreeSet<String> {
    let mut methods = BTreeSet::new();
    for item in &parsed.items {
        let Item::Impl(item_impl) = item else {
            continue;
        };
        if self_type_name(item_impl).as_deref() != Some(type_name) {
            continue;
        }
        let Some((_, path, _)) = &item_impl.trait_ else {
            continue;
        };
        let Some(last_segment) = path.segments.last() else {
            continue;
        };
        if last_segment.ident != trait_name {
            continue;
        }
        for impl_item in &item_impl.items {
            if let ImplItem::Fn(method) = impl_item {
                methods.insert(method.sig.ident.to_string());
            }
        }
    }
    methods
}

fn discover_public_inherent_methods(parsed: &syn::File, type_name: &str) -> BTreeSet<String> {
    let mut methods = BTreeSet::new();
    for item in &parsed.items {
        let Item::Impl(item_impl) = item else {
            continue;
        };
        if item_impl.trait_.is_some() || self_type_name(item_impl).as_deref() != Some(type_name) {
            continue;
        }
        for impl_item in &item_impl.items {
            if let ImplItem::Fn(method) = impl_item
                && matches!(method.vis, syn::Visibility::Public(_))
            {
                methods.insert(method.sig.ident.to_string());
            }
        }
    }
    methods
}

fn discover_inherent_methods(parsed: &syn::File, type_name: &str) -> BTreeSet<String> {
    let mut methods = BTreeSet::new();
    for item in &parsed.items {
        let Item::Impl(item_impl) = item else {
            continue;
        };
        if item_impl.trait_.is_some() || self_type_name(item_impl).as_deref() != Some(type_name) {
            continue;
        }
        for impl_item in &item_impl.items {
            if let ImplItem::Fn(method) = impl_item {
                methods.insert(method.sig.ident.to_string());
            }
        }
    }
    methods
}

fn discover_free_functions(parsed: &syn::File) -> BTreeSet<String> {
    parsed
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(ItemFn { sig, .. }) => Some(sig.ident.to_string()),
            _ => None,
        })
        .collect()
}

fn self_type_name(item_impl: &ItemImpl) -> Option<String> {
    type_name(item_impl.self_ty.as_ref())
}

fn type_name(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) => path
            .path
            .segments
            .last()
            .map(|segment| segment.ident.to_string()),
        Type::Reference(reference) => type_name(reference.elem.as_ref()),
        _ => None,
    }
}

fn parse_struct_field_symbol(symbol: &str) -> Option<(&str, &str)> {
    let (type_name, field_name) = symbol.split_once('.')?;
    if type_name.is_empty() || field_name.is_empty() {
        return None;
    }
    Some((type_name, field_name))
}

/// Symbol-like tokens an anchor names. Anchors are short prose strings whose
/// `CamelCase` words are *claims about live declarations* (authority types,
/// machines, projection structs, catalog facts); the lowercase remainder is
/// documentation. A token is symbol-like when it starts with an ASCII
/// uppercase letter and contains at least one lowercase letter (so
/// `MeerkatMachine` and `RosterAuthority` are claims while acronym prose
/// like `DSL` or `TLC` is not). This is data-format parsing of registry
/// strings, not source scanning — resolution itself is against the parsed
/// workspace type index.
fn anchor_symbol_tokens(anchor: &str) -> BTreeSet<String> {
    let mut tokens = BTreeSet::new();
    let mut current = String::new();
    for ch in anchor.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            current.push(ch);
        } else {
            push_symbol_like(&mut tokens, &current);
            current.clear();
        }
    }
    push_symbol_like(&mut tokens, &current);
    tokens
}

fn push_symbol_like(tokens: &mut BTreeSet<String>, candidate: &str) {
    let mut chars = candidate.chars();
    let leading_upper = chars.next().is_some_and(|ch| ch.is_ascii_uppercase());
    if leading_upper && candidate.chars().any(|ch| ch.is_ascii_lowercase()) {
        tokens.insert(candidate.to_string());
    }
}

/// Fail-closed anchor resolution: an anchor must name at least one
/// symbol-like authority token, and every symbol-like token it names must
/// resolve to a live type/trait declaration or typed machine-catalog fact
/// in the workspace type index. A token that resolves to nothing is a stale
/// authority claim and goes red instead of standing as unverified prose.
fn push_anchor_symbol_findings(
    findings: &mut Vec<OwnershipFinding>,
    type_index: &BTreeSet<String>,
    rule_prefix: &str,
    path: impl Into<String>,
    symbol: &str,
    anchor: &str,
) {
    if anchor.trim().is_empty() {
        // Emptiness is flagged by the dedicated *AnchorMissing rules.
        return;
    }
    let path = path.into();
    let tokens = anchor_symbol_tokens(anchor);
    if tokens.is_empty() {
        findings.push(error_finding(
            format!("{rule_prefix}SymbolMissing"),
            path,
            symbol,
            format!(
                "anchor `{anchor}` names no resolvable authority symbol; anchors must name at least one live type"
            ),
        ));
        return;
    }
    for token in tokens {
        if !type_index.contains(&token) {
            findings.push(error_finding(
                format!("{rule_prefix}SymbolUnresolved"),
                path.clone(),
                format!("{symbol}::{token}"),
                format!(
                    "anchor `{anchor}` names `{token}`, which is not a live type/trait declaration in any workspace crate; the anchor claim is stale"
                ),
            ));
        }
    }
}

/// Workspace member directories from the root `Cargo.toml` manifest.
fn workspace_member_dirs(root: &Path) -> Result<Vec<String>> {
    let manifest_path = root.join("Cargo.toml");
    if !manifest_path.exists() {
        return Ok(Vec::new());
    }
    let contents = fs::read_to_string(&manifest_path)
        .with_context(|| format!("read {}", manifest_path.display()))?;
    let manifest: toml::Value =
        toml::from_str(&contents).with_context(|| format!("parse {}", manifest_path.display()))?;
    let members = manifest
        .get("workspace")
        .and_then(|workspace| workspace.get("members"))
        .and_then(|members| members.as_array())
        .map(|members| {
            members
                .iter()
                .filter_map(|member| member.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut dirs = Vec::new();
    for member in members {
        // Cargo allows `<dir>/*` member globs (the workspace uses `crates/*`);
        // expand them to the concrete crate directories so the source walk
        // below sees every member crate.
        if let Some(parent) = member.strip_suffix("/*") {
            let parent_dir = root.join(parent);
            if !parent_dir.is_dir() {
                continue;
            }
            let mut expanded = Vec::new();
            for entry in fs::read_dir(&parent_dir)
                .with_context(|| format!("read {}", parent_dir.display()))?
            {
                let entry = entry.with_context(|| format!("iterate {}", parent_dir.display()))?;
                if entry.path().join("Cargo.toml").is_file() {
                    expanded.push(format!("{parent}/{}", entry.file_name().to_string_lossy()));
                }
            }
            expanded.sort();
            dirs.extend(expanded);
        } else {
            dirs.push(member);
        }
    }
    Ok(dirs)
}

/// Names of every type-like declaration (struct / enum / trait / trait
/// alias / type alias / union) across all workspace member crate sources,
/// including items inside inline modules, plus the typed machine-catalog
/// facts (canonical machine identities, alphabet variants, transition ids,
/// and named-type domains) — anchors legitimately name those schema facts,
/// which exist as catalog data rather than handwritten declarations.
/// Fail-closed: a member file that cannot be read or parsed aborts the run
/// instead of silently shrinking the resolution domain.
fn workspace_type_index(root: &Path) -> Result<BTreeSet<String>> {
    let mut index = BTreeSet::new();
    // Canonical machines PLUS the non-canonical scoped authorities that own
    // ledgered state (plan §21.5 requires ownership entries for
    // MobHostBindingAuthority, whose generated types are macro expansions
    // invisible to the source walk below — the catalog schema is their
    // typed-fact source).
    let mut machine_schemas = meerkat_machine_schema::canonical_machine_schemas();
    machine_schemas
        .push(meerkat_machine_schema::catalog::dsl::dsl_mob_host_binding_authority_machine());
    for schema in machine_schemas {
        index.insert(schema.machine.as_str().to_string());
        for variants in [
            &schema.state.phase.variants,
            &schema.inputs.variants,
            &schema.signals.variants,
            &schema.effects.variants,
        ] {
            for variant in variants {
                index.insert(variant.name.as_str().to_string());
            }
        }
        for transition in &schema.transitions {
            index.insert(transition.name.as_str().to_string());
        }
        for binding in &schema.named_types {
            index.insert(binding.name.as_str().to_string());
            if let meerkat_machine_schema::RustTypeAtom::StringEnum { variants } = &binding.rust {
                for variant in variants {
                    index.insert(variant.as_str().to_string());
                }
            }
        }
    }
    for member in workspace_member_dirs(root)? {
        let src = root.join(&member).join("src");
        if !src.exists() {
            continue;
        }
        let mut stack = vec![src];
        while let Some(dir) = stack.pop() {
            let entries =
                fs::read_dir(&dir).with_context(|| format!("read dir {}", dir.display()))?;
            for entry in entries {
                let path = entry
                    .with_context(|| format!("read dir entry in {}", dir.display()))?
                    .path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                    let source = fs::read_to_string(&path)
                        .with_context(|| format!("read {}", path.display()))?;
                    let parsed = syn::parse_file(&source)
                        .with_context(|| format!("parse {}", path.display()))?;
                    collect_type_names(&parsed.items, &mut index);
                }
            }
        }
    }
    Ok(index)
}

fn attr_is_cfg_test(attr: &syn::Attribute) -> bool {
    if !attr.path().is_ident("cfg") {
        return false;
    }
    // Token-level scan instead of parse_nested_meta: the meta closure does
    // not recurse into `any(...)`/`all(...)` groups, so
    // `#[cfg(any(test, feature = "test-support"))]` (and the test-support
    // feature itself) would silently count as live. Any `test` predicate or
    // `feature = "test-support"` anywhere in the cfg expression marks the
    // item as absent from production builds.
    fn tokens_contain_test_predicate(tokens: proc_macro2::TokenStream) -> bool {
        let mut previous_idents: Vec<String> = Vec::new();
        for token in tokens {
            match token {
                proc_macro2::TokenTree::Group(group) => {
                    if tokens_contain_test_predicate(group.stream()) {
                        return true;
                    }
                }
                proc_macro2::TokenTree::Ident(ident) => {
                    if ident == "test" {
                        return true;
                    }
                    previous_idents.push(ident.to_string());
                }
                proc_macro2::TokenTree::Literal(literal) => {
                    if previous_idents.last().map(String::as_str) == Some("feature")
                        && literal.to_string() == "\"test-support\""
                    {
                        return true;
                    }
                }
                proc_macro2::TokenTree::Punct(_) => {}
            }
        }
        false
    }
    match &attr.meta {
        syn::Meta::List(list) => tokens_contain_test_predicate(list.tokens.clone()),
        _ => false,
    }
}

fn item_is_cfg_test(item: &Item) -> bool {
    let attrs: &[syn::Attribute] = match item {
        Item::Const(item) => &item.attrs,
        Item::Enum(item) => &item.attrs,
        Item::Fn(item) => &item.attrs,
        Item::Impl(item) => &item.attrs,
        Item::Mod(item) => &item.attrs,
        Item::Static(item) => &item.attrs,
        Item::Struct(item) => &item.attrs,
        Item::Trait(item) => &item.attrs,
        Item::TraitAlias(item) => &item.attrs,
        Item::Type(item) => &item.attrs,
        Item::Union(item) => &item.attrs,
        Item::Use(item) => &item.attrs,
        Item::Macro(item) => &item.attrs,
        _ => return false,
    };
    attrs.iter().any(attr_is_cfg_test)
}

fn collect_type_names(items: &[Item], index: &mut BTreeSet<String>) {
    for item in items {
        if item_is_cfg_test(item) {
            continue;
        }
        match item {
            Item::Struct(item_struct) => {
                index.insert(item_struct.ident.to_string());
            }
            Item::Enum(item_enum) => {
                index.insert(item_enum.ident.to_string());
            }
            Item::Trait(item_trait) => {
                index.insert(item_trait.ident.to_string());
            }
            Item::TraitAlias(item_alias) => {
                index.insert(item_alias.ident.to_string());
            }
            Item::Type(item_type) => {
                index.insert(item_type.ident.to_string());
            }
            Item::Union(item_union) => {
                index.insert(item_union.ident.to_string());
            }
            Item::Mod(module) => {
                if let Some((_, inner)) = &module.content {
                    collect_type_names(inner, index);
                }
            }
            _ => {}
        }
    }
}

/// Build the struct→named-field index for one crate directory (recursing
/// through `<crate>/src/**.rs`, including structs declared inside inline
/// modules). Fail-closed: a file the index cannot read or parse aborts the
/// run instead of silently shrinking the resolution domain.
fn crate_struct_field_index(
    root: &Path,
    crate_dir: &str,
) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let mut index = BTreeMap::new();
    let src = root.join(crate_dir).join("src");
    if !src.exists() {
        return Ok(index);
    }
    let mut stack = vec![src];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir).with_context(|| format!("read dir {}", dir.display()))?;
        for entry in entries {
            let path = entry
                .with_context(|| format!("read dir entry in {}", dir.display()))?
                .path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                let source = fs::read_to_string(&path)
                    .with_context(|| format!("read {}", path.display()))?;
                let parsed = syn::parse_file(&source)
                    .with_context(|| format!("parse {}", path.display()))?;
                collect_struct_fields(&parsed.items, &mut index);
            }
        }
    }
    Ok(index)
}

fn collect_struct_fields(items: &[Item], index: &mut BTreeMap<String, BTreeSet<String>>) {
    for item in items {
        match item {
            Item::Struct(item_struct) => {
                let fields = index.entry(item_struct.ident.to_string()).or_default();
                for field in &item_struct.fields {
                    if let Some(ident) = &field.ident {
                        fields.insert(ident.to_string());
                    }
                }
            }
            Item::Mod(module) => {
                if let Some((_, inner)) = &module.content {
                    collect_struct_fields(inner, index);
                }
            }
            _ => {}
        }
    }
}

fn struct_has_named_field(parsed: &syn::File, type_name: &str, field_name: &str) -> bool {
    parsed.items.iter().any(|item| {
        let Item::Struct(item_struct) = item else {
            return false;
        };
        if item_struct.ident != type_name {
            return false;
        }
        item_struct
            .fields
            .iter()
            .filter_map(|field| field.ident.as_ref())
            .any(|field_ident| field_ident == field_name)
    })
}

fn ownership_registry() -> OwnershipRegistry {
    OwnershipRegistry {
        manifest: boundary_manifest(),
        state_cells: state_cells(),
        semantic_operations: semantic_operations(),
        coupling_invariants: coupling_invariants(),
    }
}

pub fn collect_current_findings(root: &Path) -> Result<Vec<OwnershipFinding>> {
    let registry = ownership_registry();
    collect_ownership_findings(root, &registry)
}

pub fn diff_against_baseline(
    path: &Path,
    findings: &[OwnershipFinding],
) -> Result<(Vec<OwnershipFinding>, Vec<OwnershipFindingKey>)> {
    let baseline = read_baseline(path)?;
    let baseline_set: BTreeSet<_> = baseline.finding.into_iter().collect();
    let new_findings = findings
        .iter()
        .filter(|finding| !baseline_set.contains(&finding.key))
        .cloned()
        .collect();
    let stale_baseline = baseline_set
        .into_iter()
        .filter(|key| !findings.iter().any(|finding| finding.key == *key))
        .collect();
    Ok((new_findings, stale_baseline))
}

fn boundary_manifest() -> BoundaryDiscoveryManifest {
    BoundaryDiscoveryManifest {
        trait_impls: vec![
            TraitImplBoundary {
                family_name: "runtime-control-plane".into(),
                path_suffix: "crates/meerkat-runtime/src/meerkat_machine/traits.rs".into(),
                type_name: "MeerkatMachine".into(),
                trait_name: "RuntimeControlPlane".into(),
                method_names: vec![
                    "ingest",
                    "publish_event",
                    "retire",
                    "recycle",
                    "reset",
                    "recover",
                    "destroy",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
            },
            // dogma #43/#44: AuthMachine authority boundary. Every
            // AuthLeaseHandle trait method on `RuntimeAuthLeaseHandle` is a
            // public boundary into the per-binding AuthMachine kernel. Each
            // method must route through
            // `auth_machine::dsl::AuthMachineState::transition`; reducer-style
            // phase writes are a shell-authority bypass.
            TraitImplBoundary {
                family_name: "auth-lease-registry".into(),
                path_suffix: "crates/meerkat-runtime/src/handles/auth_lease.rs".into(),
                type_name: "RuntimeAuthLeaseHandle".into(),
                trait_name: "AuthLeaseHandle".into(),
                method_names: vec![
                    "acquire_lease",
                    "publish_source_credential",
                    "mark_expiring",
                    "begin_refresh",
                    "complete_refresh",
                    "refresh_failed",
                    "mark_reauth_required",
                    "mark_publication_refused",
                    "release_lease",
                    "snapshot",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
            },
        ],
        public_inherent: vec![
            PublicInherentBoundary {
                family_name: "runtime-session-adapter".into(),
                path_suffix: "crates/meerkat-runtime/src/meerkat_machine/mod.rs".into(),
                type_name: "MeerkatMachine".into(),
                method_names: vec!["register_session"]
                    .into_iter()
                    .map(str::to_string)
                    .collect(),
            },
            PublicInherentBoundary {
                family_name: "runtime-session-adapter".into(),
                path_suffix: "crates/meerkat-runtime/src/meerkat_machine/session_management.rs".into(),
                type_name: "MeerkatMachine".into(),
                method_names: vec![
                    "set_session_silent_intents",
                    "register_session_with_executor",
                    "ensure_session_with_executor",
                    "unregister_session",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
            },
            PublicInherentBoundary {
                family_name: "runtime-session-adapter".into(),
                path_suffix: "crates/meerkat-runtime/src/meerkat_machine/session_blob_store.rs"
                    .into(),
                type_name: "MeerkatMachine".into(),
                method_names: vec!["bind_session_blob_store"]
                    .into_iter()
                    .map(str::to_string)
                    .collect(),
            },
            PublicInherentBoundary {
                family_name: "runtime-session-adapter".into(),
                path_suffix: "crates/meerkat-runtime/src/user_interrupt.rs".into(),
                type_name: "MeerkatMachine".into(),
                method_names: vec!["hard_cancel_current_run"]
                    .into_iter()
                    .map(str::to_string)
                    .collect(),
            },
            PublicInherentBoundary {
                family_name: "runtime-session-adapter".into(),
                path_suffix: "crates/meerkat-runtime/src/meerkat_machine/runtime_control.rs".into(),
                type_name: "MeerkatMachine".into(),
                method_names: vec!["stop_runtime_executor", "accept_input_with_completion"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            },
            PublicInherentBoundary {
                family_name: "runtime-session-adapter".into(),
                path_suffix: "crates/meerkat-runtime/src/meerkat_machine/comms_drain.rs".into(),
                type_name: "MeerkatMachine".into(),
                method_names: vec![
                    "update_peer_ingress_context",
                    "abort_comms_drains",
                    "abort_comms_drain",
                    "wait_comms_drain",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
            },
            PublicInherentBoundary {
                family_name: "mcp-router".into(),
                path_suffix: "crates/meerkat-mcp/src/router.rs".into(),
                type_name: "McpRouter".into(),
                method_names: vec![
                    "set_removal_timeout",
                    "add_server",
                    "stage_add",
                    "stage_remove",
                    "stage_reload",
                    "apply_staged",
                    "take_lifecycle_actions",
                    "take_external_updates",
                    "progress_removals",
                    "call_tool",
                    "shutdown",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
            },
            PublicInherentBoundary {
                family_name: "mcp-router-adapter".into(),
                path_suffix: "crates/meerkat-mcp/src/adapter.rs".into(),
                type_name: "McpRouterAdapter".into(),
                method_names: vec![
                    "refresh_tools",
                    "stage_add",
                    "stage_remove",
                    "stage_reload",
                    "apply_staged",
                    "poll_lifecycle_actions",
                    "progress_removals",
                    "wait_until_ready",
                    "shutdown",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
            },
            PublicInherentBoundary {
                family_name: "mob-handle".into(),
                path_suffix: "crates/meerkat-mob/src/runtime/handle.rs".into(),
                type_name: "MobHandle".into(),
                method_names: vec![
                    "spawn_spec",
                    "spawn_many",
                    "retire",
                    "respawn",
                    "retire_all",
                    "wire",
                    "unwire",
                    "run_flow",
                    "run_flow_with_stream",
                    "cancel_flow",
                    "stop",
                    "resume",
                    "complete",
                    "reset",
                    "destroy",
                    "set_spawn_policy",
                    "shutdown",
                    "force_cancel_member",
                    "wait_one",
                    "wait_all",
                    "spawn_helper",
                    "fork_helper",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
            },
            PublicInherentBoundary {
                family_name: "mob-member-handle".into(),
                path_suffix: "crates/meerkat-mob/src/runtime/handle.rs".into(),
                type_name: "MemberHandle".into(),
                method_names: vec!["internal_turn"]
                    .into_iter()
                    .map(str::to_string)
                    .collect(),
            },
        ],
        enum_dispatch: vec![EnumDispatchBoundary {
            family_name: "mob-command-dispatch".into(),
            path_suffix: "crates/meerkat-mob/src/runtime/actor.rs".into(),
            owner_type_name: "MobActor".into(),
            enum_name: "MobCommand".into(),
            handler_methods: vec![
                "enqueue_spawn",
                "handle_force_cancel",
                "handle_respawn",
                "handle_submit_work",
                "handle_cancel_all_work",
                "handle_rotate_supervisor",
                "handle_run_flow",
                "handle_cancel_flow",
                "handle_flow_cleanup",
                "handle_complete",
                "handle_destroy",
                "handle_reset",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
        }, EnumDispatchBoundary {
            family_name: "mob-command-dispatch".into(),
            path_suffix: "crates/meerkat-mob/src/runtime/actor/retirement_io.rs".into(),
            owner_type_name: "MobActor".into(),
            enum_name: "MobCommand".into(),
            handler_methods: vec!["start_retirement".into(), "begin_retirement_batch".into()],
        }],
        callbacks: vec![
            CallbackBoundary {
                path_suffix: "crates/meerkat-runtime/src/meerkat_machine/comms_drain.rs".into(),
                owner_type_name: Some("MeerkatMachine".into()),
                method_name: "notify_comms_drain_exited".into(),
                compensating_family: "runtime-session-adapter".into(),
                why_manual: "drain exit is an async callback path, not a direct public boundary".into(),
                sunset_condition:
                    "remove once drain callback boundaries are auto-derived from protocol metadata"
                        .into(),
            },
            CallbackBoundary {
                path_suffix: "crates/meerkat-mcp/src/router.rs".into(),
                owner_type_name: Some("McpRouter".into()),
                method_name: "process_pending_result".into(),
                compensating_family: "mcp-router".into(),
                why_manual:
                    "pending result completion is an async shell callback outside public API discovery"
                        .into(),
                sunset_condition:
                    "remove once pending-task callbacks are auto-derived from boundary-machine protocol bindings"
                        .into(),
            },
            CallbackBoundary {
                path_suffix: "crates/meerkat-mob/src/runtime/actor.rs".into(),
                owner_type_name: Some("MobActor".into()),
                method_name: "handle_spawn_provisioned_batch".into(),
                compensating_family: "mob-command-dispatch".into(),
                why_manual:
                    "spawn completions arrive asynchronously from provisioner tasks outside direct command dispatch discovery"
                        .into(),
                sunset_condition:
                    "remove once spawn-provisioned callback boundaries are auto-derived from runtime bridge protocol metadata"
                        .into(),
            },
        ],
        export_contracts: vec![
            ExportContractBoundary {
                family_name: "shell-background-job-view".into(),
                path_suffix: "crates/meerkat-tools/src/builtin/shell/types.rs".into(),
                symbol: "BackgroundJob".into(),
                scope: ExportContractScope::AppFacing,
                exports_raw_operation_id: false,
            },
            ExportContractBoundary {
                family_name: "shell-job-summary-view".into(),
                path_suffix: "crates/meerkat-tools/src/builtin/shell/types.rs".into(),
                symbol: "JobSummary".into(),
                scope: ExportContractScope::AppFacing,
                exports_raw_operation_id: false,
            },
            ExportContractBoundary {
                family_name: "mob-member-ref".into(),
                path_suffix: "crates/meerkat-mob/src/event.rs".into(),
                symbol: "MemberRef".into(),
                scope: ExportContractScope::AppFacing,
                exports_raw_operation_id: false,
            },
            ExportContractBoundary {
                family_name: "mob-infra-member-spawn-receipt".into(),
                path_suffix: "crates/meerkat-mob/src/runtime/handle.rs".into(),
                symbol: "MemberSpawnReceipt".into(),
                scope: ExportContractScope::InfraCanonicalOp,
                exports_raw_operation_id: true,
            },
        ],
    }
}
struct StateEntryArgs<'a> {
    path: &'a str,
    symbol: &'a str,
    subsystem: Subsystem,
    class: StateClass,
    canonical_anchor: &'a str,
    projection: Option<ProjectionContract>,
    status: EntryStatus,
    closure_action: &'a str,
}

fn state(args: StateEntryArgs<'_>) -> StateCellEntry {
    StateCellEntry {
        path: args.path.into(),
        symbol: args.symbol.into(),
        subsystem: args.subsystem,
        class: args.class,
        canonical_anchor: args.canonical_anchor.into(),
        projection: args.projection,
        status: args.status,
        closure_action: args.closure_action.into(),
    }
}

macro_rules! state_entry {
    ($path:expr, $symbol:expr, $subsystem:expr, $class:expr, $canonical_anchor:expr, $projection:expr, $status:expr, $closure_action:expr $(,)?) => {
        state(StateEntryArgs {
            path: $path,
            symbol: $symbol,
            subsystem: $subsystem,
            class: $class,
            canonical_anchor: $canonical_anchor,
            projection: $projection,
            status: $status,
            closure_action: $closure_action,
        })
    };
}

struct SemanticOperationArgs<'a> {
    path: &'a str,
    symbol: &'a str,
    boundary_kind: BoundaryKind,
    owner_shell: &'a str,
    writeset: &'a [&'a str],
    anchor: &'a str,
    required_postconditions: &'a [&'a str],
    preserved_invariants: &'a [&'a str],
    status: EntryStatus,
}

fn op(args: SemanticOperationArgs<'_>) -> SemanticOperationEntry {
    SemanticOperationEntry {
        path: args.path.into(),
        symbol: args.symbol.into(),
        boundary_kind: args.boundary_kind,
        owner_shell: args.owner_shell.into(),
        writeset: args
            .writeset
            .iter()
            .map(|item| (*item).to_string())
            .collect(),
        anchor: args.anchor.into(),
        required_postconditions: args
            .required_postconditions
            .iter()
            .map(|item| (*item).to_string())
            .collect(),
        preserved_invariants: args
            .preserved_invariants
            .iter()
            .map(|item| (*item).to_string())
            .collect(),
        status: args.status,
    }
}

macro_rules! semantic_operation_entry {
    ($path:expr, $symbol:expr, $boundary_kind:expr, $owner_shell:expr, $writeset:expr, $anchor:expr, $required_postconditions:expr, $preserved_invariants:expr, $status:expr $(,)?) => {
        op(SemanticOperationArgs {
            path: $path,
            symbol: $symbol,
            boundary_kind: $boundary_kind,
            owner_shell: $owner_shell,
            writeset: $writeset,
            anchor: $anchor,
            required_postconditions: $required_postconditions,
            preserved_invariants: $preserved_invariants,
            status: $status,
        })
    };
}

fn state_cells() -> Vec<StateCellEntry> {
    vec![
        state_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/mod.rs",
            "MeerkatMachineShared.sessions",
            Subsystem::Runtime,
            StateClass::CapabilityIndex,
            "MeerkatMachine registered-session + attachment publication contract",
            Some(contract(
                "registered session entries with recovered driver/completion capabilities",
                "register/ensure/attach/detach/unregister/destroy transitions + dead-attachment normalization",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "session map is identity-to-runtime-capability reachability only; registration, stale attachment normalization, and teardown are enforced by adapter publication rules rather than ad hoc shell pre-checks",
        ),
        state_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/mod.rs",
            "RuntimeSessionEntry.drain_slot",
            Subsystem::Runtime,
            StateClass::CapabilityIndex,
            "MeerkatMachine registered-session contract + drain-control region",
            Some(contract(
                "per-session comms drain lifecycle slot co-owned by the registered-session entry",
                "register/unregister/destroy + drain lifecycle transitions + control installation",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "wave-c C-H2 collapse: drain slots now live on RuntimeSessionEntry so slot presence is structurally identical to session registration — the subset invariant with MeerkatMachineShared.sessions is vacuous by construction; unregister aborts the slot before removing the entry",
        ),
        state_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/mod.rs",
            "RuntimeSessionEntry.driver",
            Subsystem::Runtime,
            StateClass::CapabilityHandle,
            "MeerkatMachine control + admission + input-lifecycle regions",
            None,
            EntryStatus::Closed,
            "driver is an opaque capability handle; semantic state transitions are mediated through driver authorities and adapter publication rules rather than raw handle identity",
        ),
        state_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/mod.rs",
            "RuntimeSessionEntry.attachment_slot",
            Subsystem::Runtime,
            StateClass::CapabilityHandle,
            "MeerkatMachine attachment publication contract",
            None,
            EntryStatus::Closed,
            "attachment publication is liveness-gated by loop channels; stop paths do not pre-clear attachment ahead of canonical driver control transitions, and stale attached-driver states are repaired before re-publication",
        ),
        state_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/mod.rs",
            "RuntimeSessionEntry.completions",
            Subsystem::Runtime,
            StateClass::CapabilityHandle,
            "InputLifecycle terminal wait plumbing",
            None,
            EntryStatus::Closed,
            "completion registry is crate-private waiter plumbing; runtime surfaces expose only completion handles/outcomes and do not branch on waiter presence/count",
        ),
        state_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "McpRouter.servers",
            Subsystem::Mcp,
            StateClass::CapabilityIndex,
            "ExternalToolSurfaceHandle + RouterProjectionSnapshot publication contract",
            Some(contract(
                "canonical surface state + live server handles",
                "apply_staged completion, pending completion, removal finalization, shutdown",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "used strictly for identity-to-handle reachability after projection-based routing selection",
        ),
        state_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "McpRouter.projection",
            Subsystem::Mcp,
            StateClass::DerivedProjection,
            "RouterProjectionSnapshot",
            Some(contract(
                "ExternalToolSurfaceHandle visibility + server manifests",
                "snapshot rebuild at every visibility/routing invalidation",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "atomically publish projection snapshot after every authority-driven visibility mutation",
        ),
        state_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "RouterProjectionSnapshot.tool_routes",
            Subsystem::Mcp,
            StateClass::DerivedProjection,
            "RouterProjectionSnapshot",
            Some(contract(
                "ExternalToolSurfaceHandle visibility + server manifests",
                "snapshot rebuild at every visibility/routing invalidation",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "routing map is rebuilt from the same snapshot publication path used by tool visibility",
        ),
        state_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "RouterProjectionSnapshot.visible_tools",
            Subsystem::Mcp,
            StateClass::DerivedProjection,
            "RouterProjectionSnapshot",
            Some(contract(
                "ExternalToolSurfaceHandle visibility + server manifests",
                "snapshot rebuild at every visibility/routing invalidation",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "tool listing uses only atomically published snapshot-visible tool set",
        ),
        state_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "RouterProjectionSnapshot.epoch",
            Subsystem::Mcp,
            StateClass::DerivedProjection,
            "ExternalToolSurfaceHandle snapshot_epoch",
            Some(contract(
                "ExternalToolSurfaceHandle snapshot publication epoch",
                "projection snapshot rebuild/publication",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "projection epoch lineage is machine-derived directly from authority snapshot_epoch",
        ),
        state_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "McpRouter.pending_obligations",
            Subsystem::Mcp,
            StateClass::CapabilityIndex,
            "SurfaceCompletionObligation handoff protocol obligation identity",
            Some(contract(
                "generated SurfaceCompletionObligation tokens from authority effects",
                "schedule-surface-completion spawn + pending-result consumption",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "obligation tokens are capability handles consumed only through generated protocol feedback paths",
        ),
        state_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "McpRouter.pending_snapshot_alignment",
            Subsystem::Mcp,
            StateClass::CapabilityIndex,
            "SurfaceSnapshotAlignmentObligation handoff protocol obligation identity",
            Some(contract(
                "generated SurfaceSnapshotAlignmentObligation token from authority effects",
                "snapshot-alignment scheduling + alignment application",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "snapshot-alignment token is an opaque capability consumed only through generated bridge helpers",
        ),
        state_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "McpRouter.pending_tx",
            Subsystem::Mcp,
            StateClass::CapabilityHandle,
            "ExternalToolSurfaceHandle handoff protocol async completion transport",
            None,
            EntryStatus::Closed,
            "background pending-result sender is an opaque transport capability with no independent semantic truth",
        ),
        state_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "McpRouter.pending_rx",
            Subsystem::Mcp,
            StateClass::TransportBuffer,
            "ExternalToolSurfaceHandle handoff protocol async completion transport",
            None,
            EntryStatus::Closed,
            "pending-result receiver queue is transport-only buffering for obligation completion delivery",
        ),
        state_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "McpRouter.completed_updates",
            Subsystem::Mcp,
            StateClass::TransportBuffer,
            "ExternalToolSurfaceHandle lifecycle deltas",
            None,
            EntryStatus::Closed,
            "queued lifecycle actions are transport-only buffers sourced from authority transitions",
        ),
        state_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "McpRouter.staged_payloads",
            Subsystem::Mcp,
            StateClass::TransportBuffer,
            "ExternalToolSurfaceHandle staged intent sequence",
            None,
            EntryStatus::Closed,
            "treat staged config payloads as transport-only buffers keyed by machine-owned staged intent, not as authoritative staged-order truth",
        ),
        state_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "MobActor.roster",
            Subsystem::Mob,
            StateClass::DerivedProjection,
            "RosterAuthority + spawn/retire/wire event projection contract",
            Some(contract(
                "MeerkatSpawned/Retired + PeersWired/PeersUnwired event lineage + session-bridge assignment updates + the labels a roster declaration names for a member the declared apply leaves on its seat",
                "spawn finalization, disposal retirement, wire/unwire mutation, resume replay, the declared apply's label follow",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "sealed RosterAuthority is the sole roster projection mutator; runtime reads are mechanical materialization only, and public retire cancel-vs-preserve behavior comes from MobMachine's incarnation-scoped verdict rather than roster presence",
        ),
        state_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "MobActor.pending_spawns",
            Subsystem::Mob,
            StateClass::DerivedProjection,
            "PendingSpawnLineage + MobMachine pending_spawn_count tracking",
            Some(contract(
                "staged spawn receipts + reply obligations + provision task handles",
                "enqueue_spawn, spawn completion, respawn cancellation, lifecycle drain",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "PendingSpawnLineage now owns metadata/task coupling and all pending-spawn semantics go through its sealed helpers plus orchestrator-count alignment",
        ),
        state_entry!(
            "crates/meerkat-mob/src/runtime/pending_spawn_lineage.rs",
            "PendingSpawnLineage.tasks",
            Subsystem::Mob,
            StateClass::CapabilityIndex,
            "PendingSpawnLineage metadata + MobMachine pending_spawn_count tracking",
            Some(contract(
                "machine-owned pending spawn set",
                "spawn begin/complete/rollback transitions",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "ticket-to-task-handle reachability only; insertion/removal is coupled to pending spawn lineage helpers and never carries spawn semantics independently",
        ),
        state_entry!(
            "crates/meerkat-mob/src/runtime/provisioner.rs",
            "SessionBackend.runtime_sessions",
            Subsystem::Mob,
            StateClass::CapabilityIndex,
            "MeerkatMachine registered sessions",
            Some(contract(
                "runtime adapter registration truth + runtime bridge sidecar handles",
                "runtime session ensure/reattach + retire/unregister + interrupt stale-bridge cleanup",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "reduced to identity-to-bridge-sidecar reachability; runtime adapter remains canonical for registration lifecycle",
        ),
        state_entry!(
            "crates/meerkat-mob/src/runtime/provisioner.rs",
            "RuntimeSessionState.queued_turn_owner",
            Subsystem::Mob,
            StateClass::TransportBuffer,
            "InputLifecycle canonical input identity + runtime primitive contributing ids",
            Some(contract(
                "event transport handles keyed by canonical input ids",
                "accept/dedup rekey + primitive contributing-id consumption + retire/unregister clear",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "transport-only turn context buffering; no lifecycle truth or independent sequencing semantics",
        ),
        state_entry!(
            "crates/meerkat-mob/src/runtime/ops_adapter.rs",
            "MobOpsAdapter.member_bindings",
            Subsystem::Mob,
            StateClass::CapabilityHandle,
            "RuntimeOpsLifecycleRegistry",
            None,
            EntryStatus::Closed,
            "treat ops registry as opaque access to canonical operation lifecycle truth; spawn receipts carry canonical operation ids and live member-op lookups target non-terminal lifecycle state only",
        ),
        // Multi-host mobs: one cell, four machine regions (the
        // `MobActor.dsl_authority` posture) — the ledger dedups by
        // (path, symbol), so the supervisor-binding, materialized-member,
        // release-dedup, and turn-outcome-journal regions fold into this
        // single MachineOwned entry.
        state_entry!(
            "crates/meerkat-mob/src/runtime/host_actor.rs",
            "MobHostActor.binding_authority",
            Subsystem::Mob,
            StateClass::MachineOwned,
            "MobHostBindingAuthority mob-keyed regions: supervisor-binding tuple (peer, signing key, epoch, phase); materialized-member rows per (mob, identity) (generation, fence, session, spec digest — successes only, §14 R7); release-dedup rows (released generation, fence, typed disposal); turn-outcome journal per (mob, identity, generation, input_id) (terminal_seq pinned to StoredEvent.seq, §18 O2)",
            Some(contract(
                "per-mob binding tuple recorded by ResolveHostBind/ResolveHostRebind and cleared by RevokeHostBinding; materialize dedup replays at the recorded tuple+digest (StaleFence below, SpecDigestMismatch on digest divergence); release replay returns the recorded MemberSessionDisposal; turn-outcome rows are idempotent, generation-scoped, pruned at member release, and mob-cleared at revoke (DEC-5)",
                "bind accept/replay, strictly-monotonic rebind (+ idempotent rebind replay ack), revoke clear, host-command admission reads, ResolveMaterializeAdmission/Preflight arms, RecordMaterializedMember, ResolveReleaseAdmission/RecordMemberRelease, RecordTurnOutcome fresh/replay",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "binding/dedup/journal truth lives only in the generated DSL authority; the host shell observes envelope facts (sender match, address match, token validity) and feeds them typed — no shell pre-check decides admission, one idempotency key never names two builds, and disposal classes are machine facts never inferred by the shell",
        ),
        // Multi-host mobs: controlling-host upcall serving (§3.5). Machine
        // admission runs FIRST on every delivery; this durable protocol owns
        // effect/reply idempotency, never authorization.
        state_entry!(
            "crates/meerkat-mob/src/store/mod.rs",
            "MobMemberOperatorRequestRecord.state",
            Subsystem::Mob,
            StateClass::MachineOwned,
            "durable member-operator request/reply protocol after exact-generation/fence MobMachine admission",
            Some(contract(
                "Pending/Terminal rows keyed by (mob_id, agent_identity, requester_generation, requester_fence_token, request_id), carrying the typed-operation digest; Terminal is immutable and replayed verbatim, while a recovered Pending terminalizes indeterminate without re-execution",
                "atomic begin-if-absent before effect; exact Pending-to-Terminal compare-and-put; digest conflict leaves the original untouched; no capacity eviction; mob-destroy scrub with rollback restore",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "the ledger is never read before signed tuple + peer-key machine admission and carries no capability authority; completed success is emitted only after durable terminal persistence (or durable-winner reload), and post-effect persistence uncertainty can produce only a stable indeterminate/non-success outcome",
        ),
        // dogma #44 resolved: per-binding AuthMachine slot map is the only
        // shell-side container; the kernel state for each binding lives
        // inside the AuthMachineState wrapper and all writes flow through
        // `auth_machine::dsl::AuthMachineState::transition`.
        state_entry!(
            "crates/meerkat-runtime/src/handles/auth_lease.rs",
            "RuntimeAuthLeaseHandle.machines",
            Subsystem::Auth,
            StateClass::CapabilityIndex,
            "per-binding AuthMachine kernel state",
            Some(contract(
                "per-binding AuthMachineAuthority wrappers keyed by binding_key",
                "acquire/expire/refresh/complete/fail/reauth/release DSL transitions + release removals",
                StalenessPolicy::Forbidden,
            )),
            EntryStatus::Closed,
            "shell owns only the per-binding registry; every phase/expiry/refresh-attempt write is a DSL transition through AuthMachineState::transition",
        ),
    ]
}

fn semantic_operations() -> Vec<SemanticOperationEntry> {
    vec![
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/mod.rs",
            "register_session",
            BoundaryKind::PublicInherent,
            "MeerkatMachine",
            &[
                "MeerkatMachineShared.sessions",
                "RuntimeSessionEntry.driver",
                "RuntimeSessionEntry.ops_lifecycle",
                "RuntimeSessionEntry.completions"
            ],
            "MeerkatMachine registration + recovery publication contract",
            &[
                "registered session exists only after recovery succeeds, with stale attachment publication normalized before reuse",
            ],
            &[
                "session keys, recovered driver capability, and completion plumbing remain aligned across registration races",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/session_management.rs",
            "set_session_silent_intents",
            BoundaryKind::PublicInherent,
            "MeerkatMachine",
            &["RuntimeSessionEntry.driver"],
            "MeerkatMachine admission/control policy truth",
            &[
                "silent comms intent policy updates are applied only to the canonical driver runtime for that registered session",
            ],
            &["session-scoped policy overrides cannot outlive session registration truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/session_blob_store.rs",
            "bind_session_blob_store",
            BoundaryKind::PublicInherent,
            "MeerkatMachine",
            &["RuntimeSessionEntry.driver"],
            "MeerkatMachine admission/control policy truth",
            &[
                "the blob store a session's owner resolved from the session's member binding is the one the session's canonical driver keeps admitted input images in, for its current registration and every later one",
            ],
            &[
                "a session's blob store is a handle its owner resolves again at every build, never a recorded lifecycle fact; a session no owner gave one keeps the machine's own store",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/session_management.rs",
            "register_session_with_executor",
            BoundaryKind::PublicInherent,
            "MeerkatMachine",
            &[
                "MeerkatMachineShared.sessions",
                "RuntimeSessionEntry.attachment_slot",
                "RuntimeSessionEntry.driver"
            ],
            "MeerkatMachine registration + attachment publication contract",
            &[
                "session registration and executor attachment establish one canonical runtime identity",
            ],
            &["attachment publication and registered-session truth cannot drift"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/session_management.rs",
            "ensure_session_with_executor",
            BoundaryKind::PublicInherent,
            "MeerkatMachine",
            &[
                "MeerkatMachineShared.sessions",
                "RuntimeSessionEntry.attachment_slot",
                "RuntimeSessionEntry.driver"
            ],
            "MeerkatMachine attachment publication contract + RuntimeControlPlane transitions",
            &[
                "executor attachment is published only after driver attach succeeds, with stale attached-driver states repaired via detach/reattach before publication",
            ],
            &["attachment state and loop handle liveness do not drift across ensure/publish paths"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/session_management.rs",
            "unregister_session",
            BoundaryKind::PublicInherent,
            "MeerkatMachine",
            &[
                "MeerkatMachineShared.sessions",
                "RuntimeSessionEntry.drain_slot",
            ],
            "registered-session contract + MeerkatMachine drain-control region",
            &["session removed and no drain remains live or suppressing"],
            &["drain slot is owned by session entry (wave-c C-H2)"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/user_interrupt.rs",
            "hard_cancel_current_run",
            BoundaryKind::PublicInherent,
            "MeerkatMachine",
            &[
                "RuntimeSessionEntry.driver",
                "RuntimeSessionEntry.attachment_slot"
            ],
            "MeerkatMachine control region + runtime attachment publication contract",
            &[
                "interrupt requests target only the canonical attached runtime for the registered session",
            ],
            &[
                "attachment publication and control-plane reachability remain aligned with runtime state",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/runtime_control.rs",
            "stop_runtime_executor",
            BoundaryKind::PublicInherent,
            "MeerkatMachine",
            &[
                "RuntimeSessionEntry.driver",
                "RuntimeSessionEntry.completions",
                "RuntimeSessionEntry.attachment_slot"
            ],
            "MeerkatMachine control region + runtime attachment publication contract",
            &["runtime stop command and fallback path produce canonical stopped/reset semantics"],
            &["attachment and completion waiter surfaces remain aligned with runtime state"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/runtime_control.rs",
            "accept_input_with_completion",
            BoundaryKind::PublicInherent,
            "MeerkatMachine",
            &[
                "RuntimeSessionEntry.driver",
                "RuntimeSessionEntry.completions",
                "RuntimeSessionEntry.attachment_slot"
            ],
            "MeerkatMachine admission + input-lifecycle regions",
            &[
                "accept-with-completion registers waiters strictly from canonical input lifecycle non-terminal states",
            ],
            &[
                "completion handles and wake/process signals remain projection-only against canonical input truth",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/comms_drain.rs",
            "update_peer_ingress_context",
            BoundaryKind::PublicInherent,
            "MeerkatMachine",
            &["RuntimeSessionEntry.drain_slot"],
            "MeerkatMachine drain-control region",
            &["drain spawn follows handoff protocol and updates slot projection"],
            &["no live drain without registered session"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/comms_drain.rs",
            "notify_comms_drain_exited",
            BoundaryKind::ManualCallback,
            "MeerkatMachine",
            &["RuntimeSessionEntry.drain_slot"],
            "MeerkatMachine drain-control region",
            &["exit feedback closes drain lifecycle and updates slot projection"],
            &["drain protocol closure and liveness remain satisfied"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/comms_drain.rs",
            "abort_comms_drains",
            BoundaryKind::PublicInherent,
            "MeerkatMachine",
            &["RuntimeSessionEntry.drain_slot"],
            "MeerkatMachine drain-control region",
            &["abort requests transition all tracked drains through canonical abort protocol"],
            &["no slot remains in running state after abort completion"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/comms_drain.rs",
            "abort_comms_drain",
            BoundaryKind::PublicInherent,
            "MeerkatMachine",
            &["RuntimeSessionEntry.drain_slot"],
            "MeerkatMachine drain-control region",
            &["single-session abort request follows canonical drain abort protocol"],
            &["aborted drain slot cannot retain stale running state"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/comms_drain.rs",
            "wait_comms_drain",
            BoundaryKind::PublicInherent,
            "MeerkatMachine",
            &["RuntimeSessionEntry.drain_slot"],
            "MeerkatMachine drain-control region",
            &["wait path preserves canonical drain terminalization and safety-net exit reporting"],
            &["drain phase cannot remain Running after joined completion path"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/traits.rs",
            "publish_event",
            BoundaryKind::TraitImpl,
            "MeerkatMachine",
            &["RuntimeSessionEntry.driver", "InputLedger.states"],
            "MeerkatMachine control + input-lifecycle regions",
            &[
                "runtime event publication is applied against canonical runtime/input state machines",
            ],
            &["event publication cannot bypass authority-owned transition guards"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/traits.rs",
            "retire",
            BoundaryKind::TraitImpl,
            "MeerkatMachine",
            &[
                "RuntimeSessionEntry.driver",
                "RuntimeSessionEntry.completions",
                "RuntimeSessionEntry.attachment_slot"
            ],
            "MeerkatMachine control region",
            &["retire transitions preserve canonical pending-drain and abandonment semantics"],
            &["retire report and completion closure remain aligned with runtime truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/traits.rs",
            "recycle",
            BoundaryKind::TraitImpl,
            "MeerkatMachine",
            &[
                "RuntimeSessionEntry.driver",
                "RuntimeSessionEntry.completions",
                "RuntimeSessionEntry.attachment_slot"
            ],
            "MeerkatMachine control region",
            &["recoverable work preserved according to driver kind"],
            &["recycle contract matches pre-recycle truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/traits.rs",
            "reset",
            BoundaryKind::TraitImpl,
            "MeerkatMachine",
            &[
                "RuntimeSessionEntry.driver",
                "RuntimeSessionEntry.completions"
            ],
            "MeerkatMachine control region",
            &["queued work and waiters terminate according to canonical reset semantics"],
            &["completion registry remains waiter-only"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/traits.rs",
            "recover",
            BoundaryKind::TraitImpl,
            "MeerkatMachine",
            &[
                "RuntimeSessionEntry.driver",
                "RuntimeSessionEntry.attachment_slot"
            ],
            "MeerkatMachine control region",
            &["recovery transitions and wake semantics follow canonical runtime lifecycle truth"],
            &["recovered runtime state and attachment wake signaling remain aligned"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/traits.rs",
            "destroy",
            BoundaryKind::TraitImpl,
            "MeerkatMachine",
            &[
                "RuntimeSessionEntry.driver",
                "RuntimeSessionEntry.completions",
                "RuntimeSessionEntry.attachment_slot"
            ],
            "MeerkatMachine control region",
            &[
                "destroy terminalizes runtime and completion waiters according to canonical semantics",
            ],
            &["destroyed runtime cannot leak active input/completion truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/meerkat_machine/traits.rs",
            "ingest",
            BoundaryKind::TraitImpl,
            "MeerkatMachine",
            &["RuntimeSessionEntry.driver"],
            "MeerkatMachine admission + input-lifecycle regions",
            &["accepted work is reflected in canonical ingress/input lifecycle truth"],
            &["generated input lanes are the singular membership and ordering authority"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "set_removal_timeout",
            BoundaryKind::PublicInherent,
            "McpRouter",
            &["surface_owner"],
            "ExternalToolSurfaceHandle",
            &[
                "removal-timeout policy mutation is applied only through canonical authority mutator with operating-phase guard",
            ],
            &[
                "shell config surface cannot mutate removal policy after shutdown or invent independent removing-timeout semantics",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "add_server",
            BoundaryKind::PublicInherent,
            "McpRouter",
            &["servers", "projection", "pending_obligations"],
            "ExternalToolSurfaceHandle + RouterProjectionSnapshot publication contract",
            &["compatibility add path still drives authority and publishes projection snapshot"],
            &["compatibility surface cannot diverge from canonical staged/boundary semantics"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "stage_add",
            BoundaryKind::PublicInherent,
            "McpRouter",
            &["staged_payloads", "surface_owner"],
            "ExternalToolSurfaceHandle staged intent sequence",
            &[
                "stage-add intent and payload binding remain consistent with canonical staged intent truth",
            ],
            &["staged payload bookkeeping cannot invent staged operation order"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "stage_remove",
            BoundaryKind::PublicInherent,
            "McpRouter",
            &["staged_payloads", "surface_owner"],
            "ExternalToolSurfaceHandle staged intent sequence",
            &["stage-remove intent is machine-owned and shell payload cache is kept consistent"],
            &["remove staging cannot bypass authority ordering semantics"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "stage_reload",
            BoundaryKind::PublicInherent,
            "McpRouter",
            &["staged_payloads", "surface_owner"],
            "ExternalToolSurfaceHandle staged intent sequence",
            &[
                "stage-reload intent and payload replacement remain coupled to machine-owned staged truth",
            ],
            &["reload staging cannot create lineage drift against authority staged sequences"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "apply_staged",
            BoundaryKind::PublicInherent,
            "McpRouter",
            &[
                "staged_payloads",
                "pending_obligations",
                "servers",
                "projection",
            ],
            "ExternalToolSurfaceHandle + surface_completion/snapshot_alignment handoff protocols + RouterProjectionSnapshot publication contract",
            &[
                "snapshot and boundary truth reflect applied staged intent through canonical staged ordering, obligation lineage, and published projection snapshots",
            ],
            &["routing/listing come only from published snapshot"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "process_pending_result",
            BoundaryKind::ManualCallback,
            "McpRouter",
            &[
                "pending_obligations",
                "servers",
                "projection",
                "completed_updates",
            ],
            "ExternalToolSurfaceHandle + surface_completion/snapshot_alignment handoff protocols + RouterProjectionSnapshot publication contract",
            &["stale results are rejected and snapshot is atomically rebuilt"],
            &["pending lineage and snapshot freshness remain canonical"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "take_lifecycle_actions",
            BoundaryKind::PublicInherent,
            "McpRouter",
            &["completed_updates"],
            "ExternalToolSurfaceHandle + RouterProjectionSnapshot publication contract",
            &["lifecycle action draining surfaces only canonical authority-derived deltas"],
            &["drained updates do not mutate canonical lifecycle truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "take_external_updates",
            BoundaryKind::PublicInherent,
            "McpRouter",
            &["completed_updates", "projection", "servers"],
            "ExternalToolSurfaceHandle + surface_completion/snapshot_alignment handoff protocols + RouterProjectionSnapshot publication contract",
            &[
                "external update surface returns notices/pending strictly from canonical snapshot and pending lineage",
            ],
            &["external update draining cannot read semantic routing state from raw server table"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "progress_removals",
            BoundaryKind::PublicInherent,
            "McpRouter",
            &["servers", "projection"],
            "ExternalToolSurfaceHandle + surface_snapshot_alignment handoff protocol + RouterProjectionSnapshot publication contract",
            &[
                "removal finalization uses authority-owned timing/inflight truth and publishes canonical snapshot updates before read return",
            ],
            &["no semantic read from raw servers"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "call_tool",
            BoundaryKind::PublicInherent,
            "McpRouter",
            &["servers", "projection", "ServerEntry.active_calls"],
            "ExternalToolSurfaceHandle",
            &["routing uses published snapshot and inflight truth remains canonical"],
            &["visibility/routing do not read raw servers directly"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/router.rs",
            "shutdown",
            BoundaryKind::PublicInherent,
            "McpRouter",
            &[
                "servers",
                "pending_tx",
                "pending_obligations",
                "completed_updates",
            ],
            "ExternalToolSurfaceHandle + surface_completion/snapshot_alignment handoff protocols + RouterProjectionSnapshot publication contract",
            &["shutdown closes canonical surface lifecycle and drains shell transport resources"],
            &["no pending completion obligations survive terminal shutdown"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/adapter.rs",
            "refresh_tools",
            BoundaryKind::PublicInherent,
            "McpRouterAdapter",
            &["router", "has_pending"],
            "RouterProjectionSnapshot",
            &[
                "compatibility refresh surface preserves canonical snapshot-based routing without introducing side caches",
            ],
            &["refresh path cannot invent independent adapter tool visibility truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/adapter.rs",
            "stage_add",
            BoundaryKind::PublicInherent,
            "McpRouterAdapter",
            &["router", "has_pending"],
            "ExternalToolSurfaceHandle staged intent sequence",
            &[
                "adapter stage-add forwards to canonical router boundary without introducing side truth",
            ],
            &["adapter state remains projection-only"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/adapter.rs",
            "stage_remove",
            BoundaryKind::PublicInherent,
            "McpRouterAdapter",
            &["router", "has_pending"],
            "ExternalToolSurfaceHandle staged intent sequence",
            &[
                "adapter stage-remove forwards to canonical router boundary without introducing side truth",
            ],
            &["adapter state remains projection-only"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/adapter.rs",
            "stage_reload",
            BoundaryKind::PublicInherent,
            "McpRouterAdapter",
            &["router", "has_pending"],
            "ExternalToolSurfaceHandle staged intent sequence",
            &[
                "adapter stage-reload forwards to canonical router boundary without introducing side truth",
            ],
            &["adapter state remains projection-only"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/adapter.rs",
            "apply_staged",
            BoundaryKind::PublicInherent,
            "McpRouterAdapter",
            &["has_pending"],
            "RouterProjectionSnapshot",
            &["adapter projections mirror router snapshot only"],
            &["adapter carries no independent lifecycle truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/adapter.rs",
            "poll_lifecycle_actions",
            BoundaryKind::PublicInherent,
            "McpRouterAdapter",
            &["router", "has_pending"],
            "ExternalToolSurfaceHandle + RouterProjectionSnapshot publication contract",
            &["adapter lifecycle polling drains canonical router completion notices only"],
            &["adapter pending flag must mirror router pending/notices truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/adapter.rs",
            "progress_removals",
            BoundaryKind::PublicInherent,
            "McpRouterAdapter",
            &["router", "has_pending"],
            "ExternalToolSurfaceHandle + surface_snapshot_alignment handoff protocol + RouterProjectionSnapshot publication contract",
            &[
                "adapter forwards removal progression to canonical router and refreshes pending projection",
            ],
            &["adapter pending flag must mirror router pending/notices truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/adapter.rs",
            "wait_until_ready",
            BoundaryKind::PublicInherent,
            "McpRouterAdapter",
            &["router", "has_pending"],
            "ExternalToolSurfaceHandle + surface_completion/snapshot_alignment handoff protocols + RouterProjectionSnapshot publication contract",
            &["wait loop reports readiness from canonical pending/notices state only"],
            &[
                "timeout and readiness signaling cannot classify availability from non-canonical side state",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mcp/src/adapter.rs",
            "shutdown",
            BoundaryKind::PublicInherent,
            "McpRouterAdapter",
            &["router", "has_pending"],
            "ExternalToolSurfaceHandle + surface_completion/snapshot_alignment handoff protocols + RouterProjectionSnapshot publication contract",
            &["adapter shutdown drains router and clears pending projection state"],
            &["adapter cannot report pending work after router shutdown"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "spawn_spec",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["MobActor.pending_spawns"],
            "PendingSpawnLineage + RosterAuthority",
            &[
                "spawn_spec delegates to canonical spawn receipt path without introducing helper-owned lifecycle truth",
            ],
            &["spawn_spec convenience surface cannot diverge from canonical spawn lineage"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "spawn_many",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["MobActor.pending_spawns"],
            "PendingSpawnLineage + RosterAuthority",
            &[
                "batch spawn wrapper preserves per-spec canonical spawn lineage and ordering contract",
            ],
            &["batch convenience path cannot classify spawn success outside canonical receipts"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "retire",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &[
                "MobActor.dsl_authority",
                "MobActor.pending_spawns",
                "roster",
                "MobActor.retired_event_index"
            ],
            "MobMachine incarnation-scoped retire disposition + PendingSpawnLineage + RosterAuthority projection + disposal pipeline",
            &[
                "retire surface reflects canonical member lifecycle truth",
                "MobMachine alone classifies whether the exact pending spawn session may be canceled or a later incarnation must be preserved",
            ],
            &[
                "member/session removal follows lifecycle invariants",
                "roster projection presence cannot select pending-spawn cancellation",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "respawn",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &[
                "roster",
                "MobActor.pending_spawns",
                "MobActor.dsl_authority"
            ],
            "respawn helper contract + PendingSpawnLineage + RosterAuthority",
            &["respawn helper follows documented composed contract"],
            &["helper does not invent lifecycle truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "retire_all",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["roster", "MobActor.pending_spawns"],
            "PendingSpawnLineage + RosterAuthority + disposal pipeline",
            &["bulk retire path preserves canonical member lifecycle transitions for each member"],
            &["bulk retire cannot leave member lifecycle truth partially applied"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "wire",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["roster", "MobActor.dsl_authority", "MobActor.edge_locks"],
            "RosterAuthority wiring projection contract + trust-edge mutation + edge-lock discipline",
            &["wire mutation reflects canonical peer-graph lifecycle and trust mutation rules"],
            &["wiring projection and trust edge mutation remain aligned"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "unwire",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["roster", "MobActor.dsl_authority", "MobActor.edge_locks"],
            "RosterAuthority wiring projection contract + trust-edge mutation + edge-lock discipline",
            &["unwire mutation reflects canonical peer-graph lifecycle and trust mutation rules"],
            &["wiring projection and trust edge mutation remain aligned"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "internal_turn",
            BoundaryKind::PublicInherent,
            "MemberHandle",
            &["MobActor.runtime_adapter", "mob"],
            "SessionBackend runtime bridge + InputLifecycle truth",
            &[
                "internal-turn member surface submits work only through canonical member runtime bridge path",
            ],
            &["internal-turn convenience surface cannot invent session routing truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "run_flow",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["MobActor.dsl_authority", "flow_streams", "run_store"],
            "MobMachine orchestration + member lifecycle authority",
            &[
                "flow run submission aligns with canonical orchestrator and lifecycle transition truth",
            ],
            &["flow wrapper cannot fabricate run lifecycle state outside canonical tracker"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "run_flow_with_stream",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["MobActor.dsl_authority", "flow_streams", "run_store"],
            "MobMachine orchestration + member lifecycle authority",
            &["streaming flow run submission aligns with canonical orchestrator/run-store truth"],
            &[
                "streaming flow wrapper cannot fork lifecycle classification from canonical run state",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "cancel_flow",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &[
                "MobActor.run_cancel_tokens",
                "MobActor.dsl_authority",
                "run_store"
            ],
            "MobMachine orchestration + member lifecycle authority",
            &["flow cancellation surface targets canonical in-flight run truth"],
            &["cancel surface cannot mark runs canceled outside canonical cleanup path"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "stop",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &[
                "MobActor.dsl_authority",
                "MobActor.pending_spawns",
                "MobActor.runtime_adapter"
            ],
            "MobMachine member lifecycle + RosterAuthority",
            &[
                "stop command transitions lifecycle through canonical authority and drains pending spawn/runtime work",
            ],
            &["stop convenience surface cannot leave helper-owned lifecycle truth behind"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "resume",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["MobActor.dsl_authority", "MobActor.runtime_adapter"],
            "MobMachine member lifecycle + RosterAuthority",
            &["resume command transitions lifecycle through canonical authority"],
            &["resume convenience surface cannot bypass canonical lifecycle guards"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "complete",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &[
                "MobActor.dsl_authority",
                "roster",
                "MobActor.runtime_adapter"
            ],
            "MobMachine member lifecycle + RosterAuthority",
            &[
                "complete command transitions lifecycle and retirement semantics through canonical authority paths",
            ],
            &[
                "complete convenience surface cannot classify completion outside canonical lifecycle state",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "reset",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &[
                "MobActor.dsl_authority",
                "roster",
                "MobActor.runtime_adapter",
                "MobActor.pending_spawns"
            ],
            "MobMachine member lifecycle + RosterAuthority + SessionBackend runtime bridge",
            &["reset command clears runtime/member state through canonical authority transitions"],
            &["reset convenience surface cannot preserve stale helper-owned member/runtime truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "destroy",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &[
                "MobActor.dsl_authority",
                "roster",
                "MobActor.runtime_adapter",
                "MobActor.pending_spawns"
            ],
            "MobMachine member lifecycle + RosterAuthority + SessionBackend runtime bridge",
            &[
                "destroy command terminalizes runtime/member state through canonical authority transitions",
            ],
            &["destroy convenience surface cannot leak active member/runtime truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "set_spawn_policy",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["MobActor.spawn_policy"],
            "SpawnPolicyService spawn-policy surface",
            &["spawn-policy updates route through canonical actor command path"],
            &["spawn policy convenience surface cannot create side-owned auto-spawn semantics"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "shutdown",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &[
                "MobActor.dsl_authority",
                "MobActor.runtime_adapter",
                "MobActor.pending_spawns",
                "run_store"
            ],
            "MobMachine member lifecycle + SessionBackend runtime bridge",
            &[
                "shutdown command drains runtime/flow resources through canonical actor shutdown path",
            ],
            &[
                "shutdown convenience surface cannot leave live semantic resources without canonical closure",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "force_cancel_member",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["roster", "MobActor.runtime_adapter"],
            "SessionBackend runtime bridge + InputLifecycle truth",
            &["force-cancel requests target canonical in-flight member run truth"],
            &["cancel path cannot retire or rewire members implicitly"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "spawn_helper",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["roster", "MobActor.pending_spawns"],
            "MobMachine member lifecycle + MobMemberLifecycleProjection",
            &["helper result class is machine-derived"],
            &["helper does not classify from snapshots"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "fork_helper",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["roster", "MobActor.pending_spawns"],
            "MobMachine member lifecycle + MobMemberLifecycleProjection",
            &["helper result class is machine-derived"],
            &["helper does not classify from snapshots"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "wait_one",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["roster"],
            "MobMachine member lifecycle + MobMemberLifecycleProjection",
            &["wait helper observes canonical terminal truth only"],
            &["wait helper does not infer completion from side maps"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/handle.rs",
            "wait_all",
            BoundaryKind::PublicInherent,
            "MobHandle",
            &["roster"],
            "MobMachine member lifecycle + MobMemberLifecycleProjection",
            &["wait helper observes canonical terminal truth only"],
            &["wait helper does not infer completion from side maps"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "handle_spawn_provisioned_batch",
            BoundaryKind::ManualCallback,
            "MobActor",
            &["pending_spawns", "roster"],
            "PendingSpawnLineage + RosterAuthority + PendingProvision rollback contract",
            &[
                "spawn completion callback finalizes or rolls back pending spawn lineage against canonical roster/runtime truth",
            ],
            &[
                "pending spawn lineage remains aligned with orchestrator counts and committed roster state",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "enqueue_spawn",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &["pending_spawns", "roster"],
            "PendingSpawnLineage + MobMachine orchestration + RosterAuthority",
            &[
                "spawn admission allocates canonical pending-spawn lineage before async provisioning and rejects duplicate member identities against pending+committed roster truth",
            ],
            &[
                "pending spawn lineage stays aligned with orchestrator counts and cannot diverge from committed roster membership",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "handle_force_cancel",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &["runtime_adapter", "roster"],
            "MobMachine member-lifecycle active-member gate + SessionBackend::interrupt_member runtime-adapter ownership contract + InputLifecycle cancellation semantics",
            &[
                "force-cancel command resolves target membership in roster and routes runtime-backed cancellation through MeerkatMachine when adapter registration exists",
            ],
            &["force-cancel cannot mutate member lifecycle or wiring truth"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor/retirement_io.rs",
            "start_retirement",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &["roster", "dsl_authority", "runtime_adapter"],
            "MobMachine + RetirementState + SessionBackend retire contract",
            &[
                "retire command tears down wiring/runtime state and removes the member from the canonical roster projection through disposal sequencing",
            ],
            &["member removal, wiring cleanup, archive, and bridge teardown remain aligned"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor/retirement_io.rs",
            "begin_retirement_batch",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &["roster", "dsl_authority", "retirement_batch", "retirements"],
            "MobMachine lifecycle admission + RetirementBatch member settlement",
            &["batch lifecycle completion follows the exact admitted member retirement results"],
            &["a batch cannot certify completion while an admitted member retains cleanup custody"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "handle_respawn",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &["roster", "pending_spawns"],
            "respawn helper contract + PendingSpawnLineage + RosterAuthority",
            &[
                "respawn snapshots canonical member inputs, retires through canonical teardown, stages replacement lineage, and restores peer wiring only through canonical roster/wiring truth",
            ],
            &[
                "respawn does not invent atomic rollback semantics beyond the documented composed contract",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "handle_submit_work",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &["runtime_adapter", "pending_spawns", "roster"],
            "MobMachine DSL work-origin legality + RosterAuthority + SessionBackend runtime bridge + PendingSpawnLineage",
            &[
                "work-lane submission routes external/internal origin legality through MobMachine DSL guards; the shell forwards WorkOrigin verbatim and observes RequestRuntimeIngress before dispatching the turn; auto-spawn remains an external-only policy seam",
            ],
            &[
                "shell cannot re-decide External vs Internal addressability after the MobMachine decides, cannot branch on shell-only side maps, and cannot bypass staged pending-spawn lineage",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "handle_cancel_all_work",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &["runtime_adapter", "roster"],
            "MobMachine DSL CancelAllWork legality + SessionBackend runtime bridge",
            &[
                "work-lane cancel routes through MobMachine DSL guards (live-runtime membership + phase) before the shell issues interrupt_member; fence-token freshness stays a shell-level concurrency invariant"
            ],
            &[
                "shell cannot dispatch interrupt_member without a MobMachine authorization nor skip fence-token freshness"
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "handle_rotate_supervisor",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &["roster", "runtime_adapter"],
            "Supervisor-bridge rotation protocol + fail-closed incomplete rotation on partial remote failure",
            &[
                "rotation defers durable current-authority advance until remote acceptance and local supervisor activation are confirmed",
            ],
            &[
                "partial remote or local activation failure returns a typed incomplete outcome with rollback and retry/pending state instead of committing current local authority",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "handle_run_flow",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &[
                "dsl_authority",
                "run_tasks",
                "run_cancel_tokens",
                "run_store",
            ],
            "MobMachine orchestration + member lifecycle authority",
            &["run-flow command starts canonical run lifecycle and orchestrator accounting"],
            &[
                "run-flow command cannot fabricate lifecycle/tracker truth outside canonical authorities",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "handle_cancel_flow",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &["run_tasks", "run_cancel_tokens", "run_store"],
            "MobMachine orchestration + member lifecycle authority",
            &["cancel-flow command updates canonical run lifecycle and orchestrator accounting"],
            &[
                "cancel-flow command cannot classify run terminal state outside canonical authorities",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "handle_flow_cleanup",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &["run_tasks", "run_cancel_tokens", "flow_streams"],
            "MobMachine orchestration + member lifecycle authority",
            &["flow cleanup command closes run trackers and applies canonical completion inputs"],
            &[
                "cleanup commands cannot complete run lifecycle outside canonical authority transitions",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "handle_complete",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &["dsl_authority", "roster", "runtime_adapter"],
            "MobMachine member lifecycle + retire_all_members + PendingSpawnLineage",
            &[
                "complete command cancels flow work, drains pending spawn lineage, retires canonical roster members, and only then publishes lifecycle completion",
            ],
            &[
                "completed lifecycle cannot be published while canonical member/runtime teardown remains open",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "handle_destroy",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &[
                "dsl_authority",
                "roster",
                "runtime_adapter",
                "pending_spawns"
            ],
            "MobMachine member lifecycle + retire_all_members + PendingSpawnLineage",
            &[
                "destroy command drains pending lineage, retires canonical members, and only then publishes lifecycle destroy semantics",
            ],
            &["destroy command cannot leak active member/runtime truth after terminalization"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-mob/src/runtime/actor.rs",
            "handle_reset",
            BoundaryKind::EnumDispatch,
            "MobActor",
            &[
                "dsl_authority",
                "roster",
                "runtime_adapter",
                "pending_spawns"
            ],
            "MobMachine member lifecycle + retire_all_members + PendingSpawnLineage",
            &[
                "reset command drains pending lineage, retires canonical members, and only then returns lifecycle to the reset-prepared state",
            ],
            &["reset command cannot preserve stale pending/member/runtime truth"],
            EntryStatus::Closed,
        ),
        // dogma #43/#44 resolved: AuthMachine per-binding lease lifecycle.
        // Every method fires exactly one DSL input through
        // `auth_machine::dsl::AuthMachineState::transition`; the registry
        // owns only the binding-keyed slot map.
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/handles/auth_lease.rs",
            "acquire_lease",
            BoundaryKind::TraitImpl,
            "RuntimeAuthLeaseHandle",
            &["machines"],
            "AuthMachine Acquire transition — per-binding lease lifecycle",
            &[
                "binding appears in auth_valid_leases with the supplied expiry and refresh_attempt reset to 0",
            ],
            &["every phase/expiry write goes through AuthMachineState::transition"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/handles/auth_lease.rs",
            "publish_source_credential",
            BoundaryKind::TraitImpl,
            "RuntimeAuthLeaseHandle",
            &["machines"],
            "AuthMachine ResolveSourceCredentialPublication verdict, then the Acquire transition it asks for",
            &[
                "a credential value read from a source is acquired, with its fingerprint recorded on the lease, only when the machine's classifier answers publish; a refused or logged-out value is never acquired again",
            ],
            &[
                "the verdict and the acquire it asks for run under one registry lock; every write goes through AuthMachineState::transition",
            ],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/handles/auth_lease.rs",
            "mark_expiring",
            BoundaryKind::TraitImpl,
            "RuntimeAuthLeaseHandle",
            &["machines"],
            "AuthMachine MarkExpiring transition",
            &["phase advances to Expiring only from Valid"],
            &["every phase write goes through AuthMachineState::transition"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/handles/auth_lease.rs",
            "begin_refresh",
            BoundaryKind::TraitImpl,
            "RuntimeAuthLeaseHandle",
            &["machines"],
            "AuthMachine BeginRefresh transition — refresh dedup",
            &[
                "phase advances to Refreshing only from Valid or Expiring; concurrent BeginRefresh rejected",
            ],
            &["every phase write goes through AuthMachineState::transition"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/handles/auth_lease.rs",
            "complete_refresh",
            BoundaryKind::TraitImpl,
            "RuntimeAuthLeaseHandle",
            &["machines"],
            "AuthMachine CompleteRefresh transition",
            &["phase returns to Valid with updated expires_at/last_refresh only from Refreshing",],
            &["every phase/expiry write goes through AuthMachineState::transition"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/handles/auth_lease.rs",
            "refresh_failed",
            BoundaryKind::TraitImpl,
            "RuntimeAuthLeaseHandle",
            &["machines"],
            "AuthMachine RefreshFailedTransient / RefreshFailedPermanent transitions",
            &[
                "transient failure bounces back to Expiring; permanent failure routes to ReauthRequired",
            ],
            &["every phase write goes through AuthMachineState::transition"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/handles/auth_lease.rs",
            "mark_reauth_required",
            BoundaryKind::TraitImpl,
            "RuntimeAuthLeaseHandle",
            &["machines"],
            "AuthMachine MarkReauthRequired transition",
            &["any known phase transitions to ReauthRequired"],
            &["every phase write goes through AuthMachineState::transition"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/handles/auth_lease.rs",
            "mark_publication_refused",
            BoundaryKind::TraitImpl,
            "RuntimeAuthLeaseHandle",
            &["machines"],
            "AuthMachine MarkPublicationRefused transitions",
            &[
                "a refusal withdraws the lease to ReauthRequired only while it carries the publication the refusal names (credential generation and recorded fingerprint); any other refusal changes nothing",
            ],
            &["every phase write goes through AuthMachineState::transition"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/handles/auth_lease.rs",
            "release_lease",
            BoundaryKind::TraitImpl,
            "RuntimeAuthLeaseHandle",
            &["machines"],
            "AuthMachine Release transition — terminal",
            &["binding is removed from the registry after the DSL terminal transition"],
            &["every removal follows a DSL terminal transition — no shell-side bypass"],
            EntryStatus::Closed,
        ),
        semantic_operation_entry!(
            "crates/meerkat-runtime/src/handles/auth_lease.rs",
            "snapshot",
            BoundaryKind::TraitImpl,
            "RuntimeAuthLeaseHandle",
            &["machines"],
            "AuthMachine observable snapshot — read boundary",
            &["snapshot reflects the current DSL state of the binding, never a stale projection"],
            &["read seam exposes AuthMachine truth directly without shell interpretation"],
            EntryStatus::Closed,
        ),
    ]
}

fn coupling_invariants() -> Vec<CouplingInvariantEntry> {
    vec![
        // Wave-c C-H2: the historical `runtime_session_drain_subset`
        // invariant (`keys(comms_drain_slots) subset keys(sessions)`) was
        // collapsed by moving `CommsDrainSlot` into `RuntimeSessionEntry`.
        // The drain slot is now a field of the entry, so the subset
        // relationship is structural and the invariant is vacuous — it
        // has been deleted rather than restated.
        invariant(
            "runtime_attachment_alignment",
            Subsystem::Runtime,
            &[
                "RuntimeSessionEntry.attachment_slot",
                "RuntimeSessionEntry.driver",
            ],
            "live attachment publication is aligned with driver attachment/control transitions on stop/ensure paths",
            "MeerkatMachine attachment publication contract + RuntimeControlPlane transitions",
            "driver attachment semantics + ownership-ledger",
            EntryStatus::Closed,
        ),
        invariant(
            "runtime_comms_bridge_projection_alignment",
            Subsystem::Runtime,
            &[
                "MeerkatMachine.peer_ingress.classified_interactions",
                "RuntimeCommsBridge.runtime_input_projection",
            ],
            "runtime comms bridge consumes classified peer ingress truth, preserves rendered peer body and multimodal blocks, and routes ExternalEvent only from PeerInputClass::PlainEvent",
            "MeerkatMachine peer-ingress classification + PeerInputClass-routed comms-drain projection contract",
            "classified interaction routing + rendered_text/body projection + multimodal block preservation + ownership-ledger",
            EntryStatus::Closed,
        ),
        invariant(
            "runtime_external_event_projection_alignment",
            Subsystem::Runtime,
            &[
                "CLI.stdin_external_event_projection",
                "MeerkatMachine.peer_ingress.plain_events",
                "Runtime.ExternalEventInput",
                "RuntimeLoop.external_event_rendering",
            ],
            "runtime external-event producers preserve literal text-mode stdin bodies, plain-event multimodal blocks, and block-aware external-event rendering without re-parsing or flattening canonical content",
            "ExternalEventInput projection contract + runtime external-event render contract",
            "stdin literal text boundary + classified plain-event bridge + external-event block preservation + runtime-loop block rendering + ownership-ledger",
            EntryStatus::Closed,
        ),
        invariant(
            "mcp_snapshot_alignment",
            Subsystem::Mcp,
            &["McpRouter.servers", "RouterProjectionSnapshot"],
            "routing and visible tools derive only from the atomically published snapshot",
            "ExternalToolSurfaceHandle + surface_snapshot_alignment handoff protocol + RouterProjectionSnapshot publication contract",
            "machine + ownership-ledger + router snapshot publication path",
            EntryStatus::Closed,
        ),
        invariant(
            "mcp_pending_lineage_alignment",
            Subsystem::Mcp,
            &[
                "McpRouter.pending_obligations",
                "ExternalToolSurfaceHandle pending lineage + surface_completion obligations",
            ],
            "pending result lineage and stale-result rejection are machine-owned",
            "ExternalToolSurfaceHandle pending lineage + surface_completion handoff protocol obligations",
            "machine + handoff protocols + ownership-ledger + generated pending-result checks",
            EntryStatus::Closed,
        ),
        invariant(
            "mob_pending_spawn_alignment",
            Subsystem::Mob,
            &[
                "MobActor.pending_spawns",
                "PendingSpawnLineage.tasks",
                "MobMachine pending_spawn_count tracking",
            ],
            "pending spawn tables and orchestrator counts must describe the same spawn lineage",
            "pending spawn lineage helpers + MobMachine pending_spawn_count tracking",
            "actor-side alignment enforcement + orchestrator authority + ownership-ledger",
            EntryStatus::Closed,
        ),
        invariant(
            "mob_runtime_bridge_alignment",
            Subsystem::Mob,
            &[
                "SessionBackend.runtime_sessions",
                "RuntimeSessionState.queued_turn_owner",
                "MobOpsAdapter.member_bindings",
            ],
            "runtime-backed bridge tables must agree on member/session/runtime association",
            "SessionBackend runtime session sidecar contract + MeerkatMachine registration truth + RuntimeOpsLifecycleRegistry",
            "runtime sidecar repair/clear paths + canonical input-id keyed queued-turn transport + fail-closed ops adapter bridge checks",
            EntryStatus::Closed,
        ),
        invariant(
            "mob_wiring_alignment",
            Subsystem::Mob,
            &["Roster.wired_to", "trust edges", "edge locks"],
            "roster wiring projection, trust-edge mutation, and lock discipline must describe one canonical peer graph",
            "Roster wiring projection contract + do_wire/handle_unwire edge-lock discipline",
            "roster projection helpers + lifecycle rollback + ownership-ledger",
            EntryStatus::Closed,
        ),
        // Recorded debt, expiring at the 0.9.6 MobMachine revision: flow target
        // selection (the role-wide selection included) and role-targets
        // admission are handwritten predicates over machine-owned member
        // facts. Target shape: the run's role targets and step roles enter the
        // RunFlow machine input, machine guards admit them, and the machine
        // emits each step's available bound subset or a typed refusal.
        invariant(
            "mob_flow_target_selection_alignment",
            Subsystem::Mob,
            &[
                "MobRun.role_targets",
                "MobMachine member_profile_names",
                "MobMachine member lifecycle",
            ],
            "a flow step dispatches only to Active holders of its role, and a role-targeted run only to the members admitted for that role; admission (one actor predicate, inside the run-flow command, before any durable write) and per-step selection (the flow engine re-check over list_runnable_members) are handwritten predicates over machine-owned member facts, recorded debt that expires at the 0.9.6 MobMachine revision, when bound-target admission and selection become MobMachine inputs",
            "FlowRoleTargets admitted run input + MobMachine member_profile_names and member lifecycle",
            "one shared actor predicate for admission + list_runnable_members re-check at every step execution + typed InsufficientTargets terminal + ownership-ledger debt expiring at 0.9.6",
            EntryStatus::Closed,
        ),
        invariant(
            "mob_member_materialization_authority",
            Subsystem::Mob,
            &[
                "MobMachine member_materialization",
                "MobMachine member_wake_attempts",
                "MobMachine member_materialization_epoch",
            ],
            "member residency (Dormant, Waking, Live) is MobMachine state that only generated transitions change: WakeMember, the attempt-fenced wake resolutions and ReleaseMemberMaterialization; no shell field mirrors it, and every other reader reads the machine state projection",
            "MobMachine member_materialization through WakeMember, ReleaseMemberMaterialization and MemberMaterializationPhase",
            "generated MobMachine transitions and invariants + member lifecycle TLC audits over populated domains + rmat-audit live-session observation and release-seam discard rules",
            EntryStatus::Closed,
        ),
        invariant(
            "mob_inproc_wake_route_projection",
            Subsystem::Mob,
            &[
                "InprocRegistry wake routes",
                "MobMachine member_peer_endpoints",
                "MobMachine member_session_bindings",
            ],
            "the inproc wake-route table is a projection with two publishers. A mob owner's routes: their source is MobMachine membership of local session-bound members plus member_peer_endpoints, and only the PublishWakeRoute, RetractWakeRoute and RebuildWakeRoutes machine effects rebuild them. A host forwarder's routes: they stand in the local namespace for durably linked members of another namespace hosted by the same process, their source is the host's durable links, and a forwarder never publishes over an owner's route and never retracts one. A live route always wins; a stale owner route only reaches the mob actor, which answers from the machine, and a forwarder route only reaches the forwarder, which asks the linked member's own owner; the table is used only for inproc resolution of a pubkey with no live route",
            "InprocRegistry wake routes rebuilt from MobMachine PublishWakeRoute, RetractWakeRoute and RebuildWakeRoutes, and a host forwarder's routes rebuilt from the host's durable links",
            "effect-driven rebuild in the mob actor + WakeMember verdict on every use + rmat-audit PeerNotFound construction rule",
            EntryStatus::Closed,
        ),
        invariant(
            "mob_session_owner_wake_registry_projection",
            Subsystem::Mob,
            &[
                "session-owner wake registry",
                "MobMachine member_session_bindings",
            ],
            "the session-owner wake registry is a projection keyed by session id, rebuilt from the same PublishWakeRoute, RetractWakeRoute and RebuildWakeRoutes effects, so a successor repoint republishes it; a session-keyed live operation on a dormant member's session applies WakeMember with a host-delivery cause, and an interrupt or cancel answers from the machine without waking",
            "MobMachine PublishWakeRoute rebuilds and WakeMember decides",
            "effect-driven rebuild + WakeMember verdict on every use",
            EntryStatus::Closed,
        ),
        invariant(
            "mob_inproc_live_route_mechanics",
            Subsystem::Mob,
            &["InprocRegistry live routes"],
            "the inproc live route is mechanics: it carries a delivery to a materialized inbox and decides neither membership nor residency; a miss or a closed route for a pubkey that has a wake route is a raw observation the MobMachine answers through WakeMember",
            "InprocRegistry live routes, answered by MobMachine WakeMember on a miss",
            "PeerNotFound constructed only at registered sites (rmat-audit) + the wake path on a miss or a closed route",
            EntryStatus::Closed,
        ),
    ]
}

fn contract(
    rebuild_source: &str,
    rebuild_trigger: &str,
    staleness_policy: StalenessPolicy,
) -> ProjectionContract {
    ProjectionContract {
        rebuild_source: rebuild_source.into(),
        rebuild_trigger: rebuild_trigger.into(),
        staleness_policy,
    }
}

fn invariant(
    name: &str,
    subsystem: Subsystem,
    stores: &[&str],
    invariant_text: &str,
    anchor: &str,
    enforcement_mode: &str,
    status: EntryStatus,
) -> CouplingInvariantEntry {
    CouplingInvariantEntry {
        name: name.into(),
        subsystem,
        stores: stores.iter().map(|item| (*item).to_string()).collect(),
        invariant: invariant_text.into(),
        anchor: anchor.into(),
        enforcement_mode: enforcement_mode.into(),
        status,
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::public_contracts::repo_root;

    #[test]
    fn capability_index_requires_contract_when_keyed() {
        let registry = ownership_registry();
        assert!(registry.state_cells.iter().any(|entry| {
            entry.class == StateClass::CapabilityIndex && entry.projection.is_some()
        }));
    }

    #[test]
    #[allow(clippy::panic)]
    fn workspace_type_index_excludes_cfg_test_declarations() {
        let root = match repo_root() {
            Ok(root) => root,
            Err(err) => panic!("repo root: {err}"),
        };
        let index = match workspace_type_index(&root) {
            Ok(index) => index,
            Err(err) => panic!("workspace type index: {err}"),
        };

        assert!(
            index.contains("ExternalToolSurfaceHandle"),
            "production surface owner trait should resolve as a live anchor"
        );
        assert!(
            !index.contains("ExternalToolSurfaceAuthority"),
            "test-only compatibility authority must not satisfy live ownership anchors"
        );
    }

    #[test]
    fn manifest_callback_entries_are_justified() {
        let manifest = boundary_manifest();
        assert!(manifest.callbacks.iter().all(|callback| {
            !callback.compensating_family.is_empty()
                && !callback.why_manual.is_empty()
                && !callback.sunset_condition.is_empty()
        }));
    }

    #[test]
    #[allow(clippy::panic)]
    fn manifest_boundaries_match_operation_entries() {
        let root = match repo_root() {
            Ok(root) => root,
            Err(err) => panic!("repo root: {err}"),
        };
        let findings = match collect_current_findings(&root) {
            Ok(findings) => findings,
            Err(err) => panic!("ownership findings: {err}"),
        };
        let structural = findings
            .iter()
            .filter(|finding| {
                matches!(
                    finding.key.rule.as_str(),
                    "OwnershipMissingOperationEntry" | "OwnershipExtraOperationEntry"
                )
            })
            .collect::<Vec<_>>();
        assert!(
            structural.is_empty(),
            "manifest/operation drift: {structural:#?}"
        );
    }

    #[test]
    fn runtime_comms_bridge_projection_invariant_is_closed() {
        let registry = ownership_registry();
        let invariant = registry
            .coupling_invariants
            .iter()
            .find(|entry| entry.name == "runtime_comms_bridge_projection_alignment")
            .expect("runtime comms bridge projection invariant must exist");
        assert_eq!(invariant.subsystem, Subsystem::Runtime);
        assert_eq!(invariant.status, EntryStatus::Closed);
    }

    #[test]
    fn runtime_external_event_projection_invariant_is_closed() {
        let registry = ownership_registry();
        let invariant = registry
            .coupling_invariants
            .iter()
            .find(|entry| entry.name == "runtime_external_event_projection_alignment")
            .expect("runtime external event projection invariant must exist");
        assert_eq!(invariant.subsystem, Subsystem::Runtime);
        assert_eq!(invariant.status, EntryStatus::Closed);
    }

    /// Member residency is owned by `MobMachine`; the wake-route table and the
    /// session-owner wake registry are its declared projections and the inproc
    /// live route is mechanics.
    #[test]
    fn member_materialization_ownership_rows_are_closed_mob_invariants() {
        let registry = ownership_registry();
        for name in [
            "mob_member_materialization_authority",
            "mob_inproc_wake_route_projection",
            "mob_session_owner_wake_registry_projection",
            "mob_inproc_live_route_mechanics",
        ] {
            let invariant = registry
                .coupling_invariants
                .iter()
                .find(|entry| entry.name == name)
                .unwrap_or_else(|| panic!("ownership row {name} must exist"));
            assert_eq!(invariant.subsystem, Subsystem::Mob, "{name}");
            assert_eq!(invariant.status, EntryStatus::Closed, "{name}");
        }
    }

    #[test]
    #[allow(clippy::panic)]
    fn live_ledger_has_no_unresolved_closed_owner_shells() {
        let root = match repo_root() {
            Ok(root) => root,
            Err(err) => panic!("repo root: {err}"),
        };
        let findings = match collect_current_findings(&root) {
            Ok(findings) => findings,
            Err(err) => panic!("ownership findings: {err}"),
        };
        let stale = findings
            .iter()
            .filter(|f| f.key.rule == "OwnershipOperationOwnerUnresolved")
            .collect::<Vec<_>>();
        assert!(
            stale.is_empty(),
            "live ledger Closed entries must all resolve to a live owner shell: {stale:#?}"
        );
    }

    #[test]
    #[allow(clippy::panic)]
    fn stale_closed_owner_shell_fails_closed() {
        let root = match repo_root() {
            Ok(root) => root,
            Err(err) => panic!("repo root: {err}"),
        };
        let mut registry = ownership_registry();
        // Point the first Closed entry at an owner shell that owns no live
        // boundary; the resolution must flag it instead of trusting the
        // closure claim.
        let target = registry
            .semantic_operations
            .iter_mut()
            .find(|entry| entry.status == EntryStatus::Closed)
            .expect("at least one closed semantic operation");
        let target_path = target.path.clone();
        let target_symbol = target.symbol.clone();
        target.owner_shell = "PhantomOwnerShellThatOwnsNothing".to_string();

        let findings =
            collect_ownership_findings(&root, &registry).expect("collect ownership findings");
        assert!(
            findings.iter().any(|f| {
                f.key.rule == "OwnershipOperationOwnerUnresolved"
                    && f.key.path == target_path
                    && f.key.symbol == target_symbol
            }),
            "stale Closed owner_shell must be flagged: {findings:#?}"
        );
    }

    /// The document check answers from the findings it is given and reads
    /// one file, the document. The root here holds that file and nothing
    /// else (no manifest, no source), so a check that collected the findings
    /// itself would fail on the first source it looked for. The strict audit
    /// relies on this: it collects the findings once and hands them over.
    #[test]
    fn doc_sync_check_answers_from_the_given_findings_and_the_document_alone() {
        let root = tempfile::tempdir().expect("tempdir");
        let doc = root.path().join(DOC_PATH);
        fs::create_dir_all(doc.parent().expect("the document has a parent directory"))
            .expect("create the document's directory");
        let registry = ownership_registry();
        let none: Vec<OwnershipFinding> = Vec::new();
        let one = vec![error_finding(
            "OwnershipMissingOperationEntry",
            "crates/example/src/lib.rs",
            "Example::operation",
            "a finding only this test holds",
        )];
        let rendered = render_markdown(&build_report(&registry, none.clone()));
        let rendered_with_one = render_markdown(&build_report(&registry, one.clone()));
        assert_ne!(rendered, rendered_with_one);

        // No document: an error that names it, not an answer.
        let missing = ownership_doc_is_in_sync(root.path(), &none).expect_err("no document");
        assert!(format!("{missing:#}").contains(DOC_PATH), "{missing:#}");

        fs::write(&doc, &rendered).expect("write the document");
        assert!(ownership_doc_is_in_sync(root.path(), &none).expect("in sync"));
        // The findings are part of the document: the same file is stale for
        // another set of findings.
        assert!(!ownership_doc_is_in_sync(root.path(), &one).expect("other findings"));

        fs::write(&doc, &rendered_with_one).expect("write the document");
        assert!(ownership_doc_is_in_sync(root.path(), &one).expect("in sync with the finding"));
        assert!(!ownership_doc_is_in_sync(root.path(), &none).expect("stale without it"));

        // One more byte is a stale document.
        fs::write(&doc, format!("{rendered_with_one}\n")).expect("write the document");
        assert!(!ownership_doc_is_in_sync(root.path(), &one).expect("stale"));
    }
}
