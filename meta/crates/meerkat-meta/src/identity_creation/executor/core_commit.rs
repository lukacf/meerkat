//! The seam's calls into Core's change path: a create of 1 to 256 agents,
//! and the changes of one agent as a whole (its archive, its unarchive and
//! its removal). Each is one call of the mob's handle.

use meerkat_core::approval::decision::APPROVAL_BRANCH_LABEL;
use meerkat_mob::{
    CreatedIdentityObservation, CreatedIdentityRequest, CreatedIdentitySpec,
    IdentityAddressability, IdentityArchiveChange, IdentityChangeOutcome,
    IdentityChangeRequesterInput, IdentityGrantRequest, IdentityOperation, IdentityPreparationMode,
    IdentityRemoval, IdentitySourceEvidence, OwnedEdgeAdmission, OwnedIdentityEdge,
    StoreOwnedIdentityCreate,
};

use crate::identity_first::AgentAddressability;

use super::super::config::PreparationMode;
use super::super::digest::Sha256Digest;
use super::super::policy::PreparationRule;
use super::super::refusal::{IdentityRefusal, IdentityRefusalKind, RequestProblem};
use super::super::request::{CreatedSpec, EdgeBasis, core_member_name};
use super::{
    AgentAdmission, ChangeCommit, ChangeCommitted, ChangeRequester, CoreChangeExecutor,
    ExecutorError, committed_receipt, core_name, outcome_of_change, outcome_of_receipt,
    refusal_of_error,
};

/// A change of one agent as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EntryChange {
    Archive,
    Unarchive,
    Remove,
}

/// The spec `spec` in the form an agent's record holds it: field for field,
/// under the name Core's mob holds the agent by. `None` for a name the
/// encoding does not admit. Its digest is the one spec digest every surface
/// names, before and after the agent's adoption.
pub(crate) fn row_spec(
    spec: &crate::identity_first::DurableAgentSpec,
) -> Option<CreatedIdentitySpec> {
    let member = super::core_member_name(spec.identity.as_str())?;
    let mut row = CreatedIdentitySpec::new(member, spec.profile.clone())
        .with_labels(spec.labels.clone())
        .with_additional_instructions(spec.additional_instructions.clone());
    row.addressability = match spec.addressability {
        AgentAddressability::Addressable => IdentityAddressability::Addressable,
        AgentAddressability::InternalOnly => IdentityAddressability::InternalOnly,
    };
    row.display_name = spec
        .display_name
        .as_ref()
        .map(|name| name.as_str().to_owned());
    row.context = spec.context.clone();
    row.initial_message = spec.initial_message.clone();
    row.runtime_mode_override = spec.runtime_mode_override;
    row.backend = spec.backend;
    row.binding = spec.binding.clone();
    row.placement = spec.placement.clone();
    Some(row)
}

/// What a step of a commit answers: its value, or the typed refusal the
/// commit ends with.
type Step<T> = Result<Result<T, IdentityRefusal>, ExecutorError>;

/// The answer of a change Core committed as the commit's operation.
pub(super) fn committed(
    commit: &ChangeCommit<'_>,
    change: &IdentityChangeOutcome,
) -> Result<ChangeCommitted, ExecutorError> {
    outcome_of_change(commit.mob, commit.operation_id, change)
}

impl CoreChangeExecutor {
    /// What a commit answers when Core's call of the change erred. The
    /// bodies of every change answer a Core error through here.
    ///
    /// Core's own refusal of the change says nothing of it was written: it
    /// is the typed refusal, with the request field it concerns. Any other
    /// error may follow Core's commit (Core commits a removal, an archive
    /// and an unarchive, then retires or seats the member, which can fail
    /// on its own), so Core's receipt is read first: a receipt of this
    /// request means the change committed, and it is answered as
    /// committed, with what the receipt says is still to end (`retiring`,
    /// `archiving`); the instruction step is told of a removal that
    /// committed this way. A receipt of another request or, for a decided
    /// change, another consent under the operation id is `operation_reused`,
    /// as at Core's commit. The step is told nothing. Without a receipt a
    /// member step in flight is the retryable
    /// `admission_unsettled`, Core's reservation of its approval branches
    /// is `reserved_key` at the labels of the request that carry Core's
    /// key (`agents[i].labels`, `set.labels`) and `invalid_name` at the
    /// name of a create's agent that takes their prefix
    /// (`agents[i].name`), and anything else is the error it was. A
    /// receipt that cannot be read leaves the commit with no outcome.
    pub async fn after_core_error(
        &self,
        commit: &ChangeCommit<'_>,
        error: meerkat_mob::MobError,
    ) -> Result<ChangeCommitted, ExecutorError> {
        // The name Core found taken, to name the agent of the request that
        // asked for it.
        let taken = match &error {
            meerkat_mob::MobError::IdentityChangeRefused {
                refusal: meerkat_mob::IdentityChangeRefusal::NameTaken { identity, .. },
            } => Some(identity.clone()),
            _ => None,
        };
        if matches!(error, meerkat_mob::MobError::IdentityChangeRefused { .. }) {
            let refusal = at_taken_name(commit, refusal_of_error(error)?, taken.as_ref());
            return Ok(ChangeCommitted::refused(at_request_field(commit, refusal)));
        }
        let Ok(receipt) = committed_receipt(commit.mob, commit.operation_id).await else {
            return Err(ExecutorError::Core(Box::new(error)));
        };
        let Some(receipt) = receipt else {
            // Core's reservation of its approval branches' label and of
            // the prefix of their names, about the member of the request
            // that takes it. Core decides it; nothing here does.
            if let meerkat_mob::MobError::ApprovalBranchReserved { identity } = &error
                && let Some(refusal) = approval_branch_refusal(commit, identity)
            {
                return Ok(ChangeCommitted::refused(refusal));
            }
            let refusal = refusal_of_error(error)?;
            return Ok(ChangeCommitted::refused(at_request_field(commit, refusal)));
        };
        let digest = commit
            .request
            .request_digest()
            .map_err(ExecutorError::Request)?;
        if receipt.request_digest != digest.as_str()
            || matches!(commit.consent, super::ChangeConsent::Decided(permit)
                if permit.operation_id().as_str() != commit.operation_id.as_str()
                    || permit.request_digest().as_str() != digest.as_str()
                    || !receipt.matches_decided_consent(permit.consent()))
        {
            return Ok(ChangeCommitted::refused(IdentityRefusal::new(
                IdentityRefusalKind::OperationReused,
            )));
        }
        let outcome = outcome_of_receipt(commit.mob, commit.operation_id, &receipt)?;
        if let super::RequestAction::Remove { identity, .. } = &commit.request.action {
            self.after_removal(commit.mob, identity).await;
        }
        Ok(ChangeCommitted::new(outcome, false))
    }
}

/// `refusal` of a create whose agent asked for the name `taken`, about
/// that agent's name in the request (`agents[i].name` of the first agent
/// that asked for it): whoever holds the name, a live agent, an archived
/// one or a removed agent's reserved name.
fn at_taken_name(
    commit: &ChangeCommit<'_>,
    refusal: IdentityRefusal,
    taken: Option<&meerkat_mob::AgentIdentity>,
) -> IdentityRefusal {
    let (super::RequestAction::Create { identities }, Some(taken)) =
        (&commit.request.action, taken)
    else {
        return refusal;
    };
    if refusal.field.is_some() {
        return refusal;
    }
    match identities.iter().position(|created| {
        super::core_member_name(created.spec.identity.as_str()).as_ref() == Some(taken)
    }) {
        Some(index) => refusal.at(format!("agents[{index}].name")),
        None => refusal,
    }
}

/// Core's refusal of its approval branches' reservation for one agent,
/// about what of that agent takes it: its labels carry Core's key
/// (`reserved_key` naming the key, at `labels_field`), or else its name
/// took the prefix (`invalid_name` at `name_field`). Core's rule reserves
/// the label and a prefix of names, nothing else, and Core decides it:
/// nothing here holds the prefix.
fn agent_reservation_refusal(
    labels: &std::collections::BTreeMap<String, String>,
    labels_field: String,
    name_field: String,
) -> IdentityRefusal {
    if labels.contains_key(APPROVAL_BRANCH_LABEL) {
        IdentityRefusal::new(IdentityRefusalKind::ReservedKey {
            key: APPROVAL_BRANCH_LABEL.to_owned(),
        })
        .at(labels_field)
    } else {
        IdentityRefusal::new(IdentityRefusalKind::InvalidName).at(name_field)
    }
}

/// Core's refusal of its approval branches' reservation (their label, and
/// the prefix of their names) for the member `refused`, about the member
/// of the request that takes it. The agent of a create Core refused is
/// answered by [`agent_reservation_refusal`] at `agents[i].labels` or
/// `agents[i].name`; an update whose labels carry Core's key is
/// `reserved_key` naming it at `set.labels`. `None` for a request that
/// takes neither. An adoption names its agent alone, and is answered
/// where the agent's configured spec is in hand
/// ([`adoption_reservation_refusal`]).
fn approval_branch_refusal(
    commit: &ChangeCommit<'_>,
    refused: &meerkat_mob::AgentIdentity,
) -> Option<IdentityRefusal> {
    match &commit.request.action {
        super::RequestAction::Create { identities } => identities
            .iter()
            .enumerate()
            .find(|(_, created)| {
                core_member_name(created.spec.identity.as_str()).as_ref() == Some(refused)
            })
            .map(|(index, created)| {
                agent_reservation_refusal(
                    &created.spec.labels,
                    format!("agents[{index}].labels"),
                    format!("agents[{index}].name"),
                )
            }),
        super::RequestAction::Update(update) => {
            [&update.descriptive_labels, &update.authority_fields]
                .into_iter()
                .flatten()
                .any(|labels| labels.contains_key(APPROVAL_BRANCH_LABEL))
                .then(|| {
                    IdentityRefusal::new(IdentityRefusalKind::ReservedKey {
                        key: APPROVAL_BRANCH_LABEL.to_owned(),
                    })
                    .at("set.labels")
                })
        }
        _ => None,
    }
}

/// `error` of an adoption, when it is Core's refusal of its approval
/// branches' reservation: about the agent's name, the one member an
/// adoption names. `labels` are the labels of the spec the agent's host
/// configures, which the adoption would have recorded: `reserved_key`
/// naming Core's key when they carry it, `invalid_name` otherwise (the
/// agent's name took the prefix). `None` for any other error.
pub(super) fn adoption_reservation_refusal(
    error: &meerkat_mob::MobError,
    labels: &std::collections::BTreeMap<String, String>,
) -> Option<IdentityRefusal> {
    matches!(error, meerkat_mob::MobError::ApprovalBranchReserved { .. })
        .then(|| agent_reservation_refusal(labels, "name".to_owned(), "name".to_owned()))
}

/// `refusal`, about the request field it concerns when the request has one
/// for its kind: the spec digest the requester read for a stale spec.
fn at_request_field(commit: &ChangeCommit<'_>, refusal: IdentityRefusal) -> IdentityRefusal {
    if refusal.field.is_some() {
        return refusal;
    }
    let single = commit.request.action.identities().len() == 1
        && !matches!(commit.request.action, super::RequestAction::Create { .. });
    match refusal.kind {
        IdentityRefusalKind::StaleSpec { .. } if single => refusal.at("expected_spec_digest"),
        IdentityRefusalKind::IdentityUnknown | IdentityRefusalKind::NotArchived if single => {
            refusal.at("name")
        }
        _ => refusal,
    }
}

/// The requester as Core's commit takes it. An agent's change carries its
/// grant for `grant`, admitted by the session its tool call ran in or
/// rebuilt from its recorded identity; Core checks it again at the commit.
///
/// The policy judged the identity the surface attributed to the call, and
/// Core reads the grant of the session's member and records that member as
/// the requester, so the two are one agent: a call attributed to another
/// agent than its session's member is refused `invalid_request` before Core
/// is asked for a grant (a defect of the surface, which names no field). A
/// session no member of the mob holds is Core's to answer. The check is
/// [`ChangeRequester::refused_by_its_session`], which the family asks first,
/// when it admits the change; here it guards a caller that reaches the seam
/// another way.
pub(super) async fn requester_input(
    commit: &ChangeCommit<'_>,
    operation: &IdentityOperation,
    grant: Option<IdentityGrantRequest>,
) -> Step<IdentityChangeRequesterInput> {
    requester_input_in(commit.mob, commit.requester, operation, grant).await
}

/// [`requester_input`], of `requester` in `mob`: what a commit is given, and
/// what the family asks before a commit exists
/// ([`whole_change_grant_refusal`]).
async fn requester_input_in(
    mob: &meerkat_mob::MobHandle,
    requester: &ChangeRequester,
    operation: &IdentityOperation,
    grant: Option<IdentityGrantRequest>,
) -> Step<IdentityChangeRequesterInput> {
    match requester {
        ChangeRequester::Host { surface, operator } => Ok(Ok(if *operator {
            IdentityChangeRequesterInput::host_operator(surface.as_str())
        } else {
            IdentityChangeRequesterInput::host(surface.as_str())
        })),
        ChangeRequester::Human { principal } => Ok(Ok(IdentityChangeRequesterInput::Human {
            principal: principal.clone(),
        })),
        ChangeRequester::Agent {
            identity,
            admission,
            ..
        } => {
            let Some(grant) = grant else {
                return Ok(Err(IdentityRefusal::new(
                    IdentityRefusalKind::IdentityUnknown,
                )
                .at("name")));
            };
            let admitted = match admission {
                AgentAdmission::Session(session) => {
                    if let Some(refusal) = requester.refused_by_its_session(mob).await {
                        return Ok(Err(refusal));
                    }
                    mob.admit_identity_change_grant(session, operation, &grant)
                        .await
                }
                AgentAdmission::Recorded => {
                    let Some(member) = core_member_name(identity) else {
                        return Ok(Err(IdentityRefusal::new(IdentityRefusalKind::InvalidName)));
                    };
                    mob.identity_change_grant_for(&member, operation, &grant)
                        .await
                }
            };
            match admitted {
                Ok(grant) => Ok(Ok(IdentityChangeRequesterInput::Agent { grant })),
                Err(error) => refusal_of_error(error).map(Err),
            }
        }
    }
}

/// The refusal an agent requester's grant answers a change of `member` as a
/// whole (its archive, its unarchive, its removal), asked as `operation`:
/// what [`entry_change`] answers before it asks anything else of the
/// change. `None` when the grant admits it, and for the host and a person,
/// who ask under no grant.
pub(super) async fn whole_change_grant_refusal(
    mob: &meerkat_mob::MobHandle,
    requester: &ChangeRequester,
    operation: &IdentityOperation,
    member: &meerkat_mob::AgentIdentity,
) -> Result<Option<IdentityRefusal>, ExecutorError> {
    if !matches!(requester, ChangeRequester::Agent { .. }) {
        return Ok(None);
    }
    let grant = match target_grant_in(mob, member).await? {
        Ok(grant) => grant,
        Err(refusal) => return Ok(Some(refusal)),
    };
    Ok(requester_input_in(mob, requester, operation, Some(grant))
        .await?
        .err())
}

/// One agent of a create as Core's commit takes it: its spec, field for
/// field, and its peers with the rule that admitted each. Placement, a
/// runtime binding and a backend are refused `unsupported`: an agent placed
/// on a member host or bound to an external process is not hosted through
/// this surface.
fn create_request(
    created: &CreatedSpec,
    index: usize,
    definition: &meerkat_mob::MobDefinition,
    memory_bound: bool,
) -> Result<CreatedIdentityRequest, IdentityRefusal> {
    let spec = &created.spec;
    let path = format!("agents[{index}]");
    for (set, feature) in [
        (
            spec.placement.is_some(),
            "placement of an agent on a member host",
        ),
        (spec.binding.is_some(), "a runtime binding of an agent"),
        (spec.backend.is_some(), "a backend of an agent"),
    ] {
        if set {
            return Err(IdentityRefusal::new(IdentityRefusalKind::Unsupported {
                feature: feature.to_owned(),
            })
            .at(path));
        }
    }
    let name = core_name(spec.identity.as_str(), &format!("{path}.name"))?;
    let mut core = CreatedIdentitySpec::new(name, spec.profile.clone())
        .with_addressability(match spec.addressability {
            AgentAddressability::Addressable => IdentityAddressability::Addressable,
            AgentAddressability::InternalOnly => IdentityAddressability::InternalOnly,
        })
        .with_labels(spec.labels.clone())
        .with_additional_instructions(spec.additional_instructions.clone());
    core.presentation_group
        .clone_from(&created.presentation_group);
    if let Some(display_name) = &spec.display_name {
        core = core.with_display_name(display_name.as_str());
    }
    if let Some(context) = &spec.context {
        core = core.with_context(context.clone());
    }
    if let Some(message) = &spec.initial_message {
        core = core.with_initial_message(message.clone());
    }
    if let Some(runtime_mode) = spec.runtime_mode_override {
        core = core.with_runtime_mode_override(runtime_mode);
    }
    // The agent's tool overrides ride beside its declared spec in the
    // request and inside its row in Core's store. The write judges them
    // of the mob as it is now.
    super::super::tool_overrides::set_row_tool_overrides(
        &mut core,
        &created.tool_overrides,
        definition,
        memory_bound,
        None,
        &format!("{path}.tool_overrides"),
    )?;
    let peers_path = format!("agents[{index}].peers");
    let mut peers = Vec::with_capacity(created.peers.len());
    for (peer, basis) in &created.peers {
        let EdgeBasis::Rule { id } = basis;
        let member = core_name(peer, &peers_path)
            .map_err(|_| IdentityRefusal::new(IdentityRefusalKind::PeerUnknown).at(&peers_path))?;
        let rule = OwnedEdgeAdmission::rule(id.as_str()).map_err(|_| {
            IdentityRefusal::new(IdentityRefusalKind::InvalidRequest {
                problem: RequestProblem::Malformed,
            })
            .at(&peers_path)
        })?;
        peers.push(OwnedIdentityEdge::new(member, rule));
    }
    Ok(CreatedIdentityRequest::new(core).with_peers(peers))
}

/// How the host prepares an agent of `profile` before its first use, as
/// Core's create takes it: the mode the commit was given for the profile,
/// and none for a profile it names no mode for.
pub(super) fn preparation_of(commit: &ChangeCommit<'_>, profile: &str) -> IdentityPreparationMode {
    match commit
        .preparations
        .and_then(|rules| rules.get(profile))
        .map(PreparationRule::mode)
    {
        Some(PreparationMode::Required) => IdentityPreparationMode::Required,
        Some(PreparationMode::Constructed) => IdentityPreparationMode::Constructed,
        Some(PreparationMode::None) | None => IdentityPreparationMode::None,
    }
}

/// Commit a create of 1 to 256 agents, all or nothing: Core writes each
/// agent's record (revision 1, its spec, who asked and under what consent),
/// its seat and the receipt in one store transaction, and seats each agent
/// dormant. Nothing wakes but an agent whose spec gives it a first message.
/// An agent of a profile its host prepares is committed pending its
/// preparation instead: it has no member until the host settles it.
pub(super) async fn create(
    executor: &CoreChangeExecutor,
    commit: &ChangeCommit<'_>,
    operation: IdentityOperation,
    identities: &[CreatedSpec],
) -> Result<ChangeCommitted, ExecutorError> {
    let mut requests = Vec::with_capacity(identities.len());
    let mut models: std::collections::BTreeMap<_, _> = commit.request.selected_models().collect();
    if models.len() != commit.request.selected_models().count() {
        return Ok(ChangeCommitted::refused(
            super::super::model_choice::malformed(0),
        ));
    }
    for (index, created) in identities.iter().enumerate() {
        let memory_bound = executor.specs.as_ref().is_some_and(|specs| {
            specs.memory_bound(commit.mob.definition(), created.spec.profile.as_str())
        });
        match create_request(created, index, commit.mob.definition(), memory_bound) {
            Ok(mut request) => {
                if let Some(model) = models.remove(created.spec.identity.as_str()) {
                    request.spec = request.spec.with_model_override(model.as_str());
                }
                requests.push(
                    request.with_preparation(preparation_of(commit, created.spec.profile.as_str())),
                );
            }
            Err(refusal) => return Ok(ChangeCommitted::refused(refusal)),
        }
    }
    if !models.is_empty() {
        return Ok(ChangeCommitted::refused(
            super::super::model_choice::malformed(0),
        ));
    }
    let grant = matches!(commit.requester, ChangeRequester::Agent { .. })
        .then(|| IdentityGrantRequest::for_specs(requests.iter().map(|request| &request.spec)));
    let requester = match requester_input(commit, &operation, grant).await? {
        Ok(requester) => requester,
        Err(refusal) => return Ok(ChangeCommitted::refused(refusal)),
    };
    let tool_choice_gate = super::gate_for_created(
        executor.tool_choice_gate,
        requests.iter().map(|request| &request.spec.tool_overrides),
    );
    let mut create = StoreOwnedIdentityCreate::new(operation, requester, requests)
        .with_tool_choice_gate(tool_choice_gate);
    if let Some(proposer) = &commit.request.proposer {
        create = create.with_proposer(proposer.as_str());
    }
    if let Some(evidence) = &commit.request.source_evidence {
        create = create.with_source_evidence(IdentitySourceEvidence::new(
            evidence.attestor.as_str(),
            evidence.subject.as_str(),
            evidence.source_ref.as_str(),
            evidence.observed_at_ms,
        ));
    }
    match commit
        .mob
        .create_store_owned_identities(create, commit.consent)
        .await
    {
        Ok(created) => committed(commit, &created.change),
        Err(error) => executor.after_core_error(commit, error).await,
    }
}

/// What an agent requester's grant is asked for a change of `member` as a
/// whole: the agent's current profile, from its record. `identity_unknown`
/// when Core holds no readable record of it.
async fn target_grant(
    commit: &ChangeCommit<'_>,
    member: &meerkat_mob::AgentIdentity,
) -> Step<IdentityGrantRequest> {
    target_grant_in(commit.mob, member).await
}

/// [`target_grant`], of the agent `member` of `mob`.
async fn target_grant_in(
    mob: &meerkat_mob::MobHandle,
    member: &meerkat_mob::AgentIdentity,
) -> Step<IdentityGrantRequest> {
    let record = mob
        .identity_record(member)
        .await
        .map_err(|error| ExecutorError::Core(Box::new(error)))?;
    let profile = match record {
        Some(CreatedIdentityObservation::Created(record)) => record.spec.map(|spec| spec.profile),
        _ => None,
    };
    Ok(match profile {
        Some(profile) => Ok(IdentityGrantRequest::for_identity(profile)),
        None => Err(IdentityRefusal::new(IdentityRefusalKind::IdentityUnknown).at("name")),
    })
}

/// Commit a change of one agent as a whole, decided against the spec whose
/// digest the requester read: Core refuses it `stale_spec` when the
/// agent's spec moved since. An archive and a removal of an agent whose
/// session still owns mobs are refused `owns_mobs` before Core is called
/// ([`CoreChangeExecutor::refused_while_owning_mobs`]). After a committed
/// removal, and after its replay, the executor's instruction step is told
/// the agent was removed.
pub(super) async fn entry_change(
    executor: &CoreChangeExecutor,
    commit: &ChangeCommit<'_>,
    operation: IdentityOperation,
    change_kind: EntryChange,
    identity: &str,
    expected_spec_digest: &Sha256Digest,
) -> Result<ChangeCommitted, ExecutorError> {
    let member = match core_name(identity, "name") {
        Ok(member) => member,
        Err(refusal) => return Ok(ChangeCommitted::refused(refusal)),
    };
    let grant = if matches!(commit.requester, ChangeRequester::Agent { .. }) {
        match target_grant(commit, &member).await? {
            Ok(grant) => Some(grant),
            Err(refusal) => return Ok(ChangeCommitted::refused(refusal)),
        }
    } else {
        None
    };
    let requester = match requester_input(commit, &operation, grant).await? {
        Ok(requester) => requester,
        Err(refusal) => return Ok(ChangeCommitted::refused(refusal)),
    };
    // The last thing before Core's archive or removal: the agent's session
    // owns no mob that would end with its member's retirement. The grant
    // was judged above, here as where the family asks before a commit
    // exists: a requester whose grant does not admit the change is answered
    // by its grant, and is told nothing of the mobs.
    if matches!(change_kind, EntryChange::Archive | EntryChange::Remove)
        && let Some(refusal) = executor.refused_while_owning_mobs(commit, &member).await?
    {
        return Ok(ChangeCommitted::refused(refusal));
    }
    let expected = expected_spec_digest.as_str();
    let answered = match change_kind {
        EntryChange::Archive => {
            commit
                .mob
                .archive_identity(
                    IdentityArchiveChange::new(operation, requester, member)
                        .with_expected_spec_digest(expected),
                    commit.consent,
                )
                .await
        }
        EntryChange::Unarchive => {
            commit
                .mob
                .unarchive_identity(
                    IdentityArchiveChange::new(operation, requester, member)
                        .with_expected_spec_digest(expected),
                    commit.consent,
                )
                .await
        }
        EntryChange::Remove => {
            commit
                .mob
                .remove_identity(
                    IdentityRemoval::new(operation, requester, member)
                        .with_expected_spec_digest(expected),
                    commit.consent,
                )
                .await
        }
    };
    match answered {
        Ok(change) => {
            let committed = committed(commit, &change)?;
            if change_kind == EntryChange::Remove {
                executor.after_removal(commit.mob, identity).await;
            }
            Ok(committed)
        }
        Err(error) => executor.after_core_error(commit, error).await,
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tool_overrides_row_tests {
    //! The agent's row and its tool overrides: what a create lowers to.
    //!
    //! The overrides ride beside the declared spec in a create and inside
    //! the row in Core's store; `DurableAgentSpec` has no member for them.
    //! So parity is stated on the row: a create without overrides lowers to
    //! exactly the row, and the digest, it lowered to before a create could
    //! carry them (pinned by a fixed value), and a create with overrides
    //! lowers to a row that carries them, has another digest, and reads
    //! back equal.

    use std::collections::BTreeMap;

    use meerkat_core::ContentInput;
    use meerkat_mob::{MobRuntimeMode, ProfileName};
    use serde_json::json;

    use super::*;
    use crate::identity_creation::tool_overrides::row_tool_overrides;
    use crate::identity_creation::{AgentToolOverrides, Requester, ToolOverridesRequest};
    use crate::identity_first::{AgentIdentity, DisplayName, DurableAgentSpec};

    /// The digest of [`desk`]'s row with no tool overrides: SHA-256 over the
    /// row spec's JSON with its keys sorted, computed outside this tree by
    /// the rule Core states for a spec digest and checked there against
    /// Core's own pinned row (`the_v2_row_schema_is_pinned`).
    const DESK_ROW_DIGEST: &str =
        "sha256:87ec24d7e4aa66f056d9cfa2774ddedfb4dddcc212af694583d18f27c665c7b1";

    /// The create of the agent `desk`, every member of its declared spec
    /// set that a create through this surface may set, with the tool
    /// overrides `tool_overrides`.
    fn desk(tool_overrides: AgentToolOverrides) -> CreatedSpec {
        CreatedSpec {
            presentation_group: None,
            spec: DurableAgentSpec {
                identity: AgentIdentity::parse("desk").expect("an identity"),
                profile: ProfileName::from("worker"),
                addressability: AgentAddressability::InternalOnly,
                display_name: Some(DisplayName::parse("Desk").expect("a display name")),
                labels: BTreeMap::from([("team".to_owned(), "blue".to_owned())]),
                context: Some(json!({"desk": "north"})),
                additional_instructions: vec!["Be brief.".to_owned()],
                initial_message: Some(ContentInput::Text("Hello.".to_owned())),
                runtime_mode_override: Some(MobRuntimeMode::TurnDriven),
                backend: None,
                binding: None,
                placement: None,
            },
            peers: BTreeMap::new(),
            tool_overrides,
        }
    }

    /// The mob of the rows: a profile `worker` whose tool configuration
    /// holds `worker_tools` (lines of TOML, each ended) beside comms, and a
    /// profile `planner` that uses the shell where `shell` says so, which
    /// is what makes the mob's host compose it.
    fn mob(worker_tools: &str, shell: bool) -> meerkat_mob::MobDefinition {
        meerkat_mob::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"rows\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\n\
             [profiles.worker.tools]\ncomms = true\n{worker_tools}\n\
             [profiles.planner]\nmodel = \"gpt-5.5\"\n\n\
             [profiles.planner.tools]\ncomms = true\nshell = {shell}\n"
        ))
        .expect("a definition")
    }

    fn memory_on() -> AgentToolOverrides {
        ToolOverridesRequest::of([("memory", "enable")])
            .normalized(
                &Requester::Host {
                    surface: "rpc".to_owned(),
                },
                "agents[0].tool_overrides",
            )
            .expect("a storable override")
    }

    /// A create without tool overrides lowers to the row it lowered to
    /// before a create could carry them: the same members, no member for
    /// overrides, and exactly the digest it had.
    #[test]
    fn a_create_without_tool_overrides_lowers_to_the_row_and_the_digest_it_had() {
        let row = create_request(
            &desk(AgentToolOverrides::default()),
            0,
            &mob("", false),
            false,
        )
        .expect("the row")
        .spec;
        assert_eq!(row.identity.as_str(), "desk");
        assert_eq!(
            serde_json::to_value(&row).expect("the row's form"),
            json!({
                "identity": "desk",
                "profile": "worker",
                "addressability": "internal_only",
                "display_name": "Desk",
                "labels": {"team": "blue"},
                "context": {"desk": "north"},
                "additional_instructions": ["Be brief."],
                "initial_message": "Hello.",
                "runtime_mode_override": "turn_driven",
                "backend": null,
                "binding": null,
                "placement": null
            })
        );
        assert_eq!(row.spec_digest().expect("a digest"), DESK_ROW_DIGEST);
        assert!(row_tool_overrides(&row).is_inherit());
    }

    /// A create with tool overrides lowers to a row that carries them: the
    /// row reads them back, its digest is another than the same agent's
    /// without them, and the row survives its own stored form unchanged.
    /// The stored spelling is the request's: the member `tool_overrides`,
    /// last in the row, with the families by name.
    #[test]
    fn a_create_with_tool_overrides_lowers_to_a_row_that_carries_them_and_reads_back_equal() {
        let held = memory_on();
        let row = create_request(&desk(held.clone()), 0, &mob("", false), false)
            .expect("a row that carries the overrides")
            .spec;
        assert_eq!(row_tool_overrides(&row), held);
        assert_ne!(row.spec_digest().expect("a digest"), DESK_ROW_DIGEST);
        let written = serde_json::to_string(&row).expect("the row's bytes");
        assert!(
            written.ends_with(r#","tool_overrides":{"families":{"memory":"enable"}}}"#),
            "{written}"
        );
        let stored = serde_json::to_value(&row).expect("the row's form");
        let read: CreatedIdentitySpec = serde_json::from_value(stored).expect("the row reads back");
        assert_eq!(read, row);
        assert_eq!(row_tool_overrides(&read), held);
        assert_eq!(
            read.spec_digest().expect("a digest"),
            row.spec_digest().expect("a digest")
        );
    }

    /// The create of a row judges the tool overrides it writes, of the mob
    /// as it is when the row is made, whatever was judged when the create
    /// was asked for: a create a person held earlier reaches this write
    /// with the overrides its stored request holds. An enable of a family
    /// the mob's host does not compose, an enable of a family the
    /// profile's tool grant gate names, and a switch no record may hold (a
    /// disable of any family among them, as a request an earlier build held
    /// could carry it) are refused at the family's field, and no row is
    /// made.
    #[test]
    fn the_create_of_a_row_judges_its_tool_overrides_of_the_mob_as_it_is() {
        let held = |families: serde_json::Value| -> AgentToolOverrides {
            serde_json::from_value(json!({"families": families}))
                .expect("overrides as a held request stores them")
        };
        let refused = |feature: &str, family: &str| {
            json!({
                "kind": "unsupported", "feature": feature,
                "field": format!("agents[0].tool_overrides.families.{family}"),
            })
        };
        let asked = |families: serde_json::Value, definition: &meerkat_mob::MobDefinition| {
            create_request(&desk(held(families)), 0, definition, false)
                .map(|request| {
                    serde_json::to_value(row_tool_overrides(&request.spec)).expect("the families")
                })
                .map_err(|refusal| refusal.to_data())
        };
        let gated = "grant_gated = { families = [\"schedule\"] }\n";

        // The shell: only where the mob's host composes it.
        assert_eq!(
            asked(json!({"shell": "enable"}), &mob("", false)),
            Err(refused("tool_family_not_offered_by_host", "shell"))
        );
        assert_eq!(
            asked(json!({"shell": "enable"}), &mob("", true)),
            Ok(json!({"families": {"shell": "enable"}}))
        );
        // A family behind the profile's tool grant gate: no enable.
        assert_eq!(
            asked(json!({"schedule": "enable"}), &mob(gated, false)),
            Err(refused("tool_family_grant_required", "schedule"))
        );
        assert_eq!(
            asked(json!({"schedule": "enable"}), &mob("", false)),
            Ok(json!({"families": {"schedule": "enable"}}))
        );
        // A switch no record may hold, as a stored request could carry it.
        assert_eq!(
            asked(json!({"mob": "enable"}), &mob("", false)),
            Err(refused("tool_family_grants_authority", "mob"))
        );
        assert_eq!(
            asked(json!({"comms": "enable"}), &mob("", false)),
            Err(refused("tool_family_always_on", "comms"))
        );
        // A disable, of any family, whatever the profile and the mob: the
        // row has no value for it, and no row is made.
        for (family, definition) in [
            ("memory", mob("", false)),
            ("memory", mob("memory = true\n", false)),
            ("shell", mob("shell = true\n", true)),
            ("schedule", mob(gated, false)),
            ("comms", mob("", false)),
            ("mob", mob("", false)),
            ("workgraph", mob("", false)),
        ] {
            assert_eq!(
                asked(json!({ family: "disable" }), &definition),
                Err(refused("tool_family_not_removed_per_agent", family)),
                "{family}"
            );
            assert_eq!(
                asked(
                    json!({ family: "disable", "builtins": "enable" }),
                    &definition
                ),
                Err(refused("tool_family_not_removed_per_agent", family)),
                "{family}, beside an enable"
            );
        }
        // No overrides: nothing to judge.
        assert_eq!(asked(json!({}), &mob(gated, false)), Ok(json!({})));
    }
}
