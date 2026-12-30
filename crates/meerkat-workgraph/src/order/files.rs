//! Typed file terms are requests, never grants. The graph pins the exact
//! input and result as part of the party's existing keyed write. Its host
//! supplies current authorization under the same commit as the order step.

use super::{
    WORK_ORDER_EVIDENCE_TEXT_MAX_BYTES, WORK_ORDER_NOTE_MAX_BYTES, WorkActor, WorkGraphError,
    WorkOrder, WorkOrderCloseOutcome, WorkOrderError, WorkOrderEvidenceRef, WorkOrderRefusal,
    WorkOrderState, required_text,
};
use crate::WorkOrderHoldAnswer;
use meerkat_core::artifact::{ArtifactId, FileRevision, FileRight};
use meerkat_core::auth::{PrincipalKind, PrincipalQualification, PrincipalRef};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use uuid::Uuid;

const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Required input revisions for a local assignment. Their order is part
/// of the request. All must be readable to authorize the handoff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkOrderFiles {
    pub inputs: Vec<FileRevision>,
    /// Only read and, for a derived report, derive.
    pub rights: Vec<FileRight>,
    /// Independent of the offer deadline and the holder's claim.
    pub expires_at_ms: u64,
    /// Qualified return audience, verified by the host against the requester.
    pub return_to: PrincipalRef,
    pub purpose: String,
    pub result_required: bool,
    /// Explicitly request temporary, order-scoped access. By default
    /// the assignee must already have independent rights on every input.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub grant_temporary: bool,
}

/// A proposed link to a published result. Its identity is supplied by the
/// caller, but the file owner must witness that exact registration and the
/// return audience at completion. The evidence id names current evidence on
/// the subject item. Neither an evidence label nor a digest is proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkOrderFileResult {
    pub file: FileRevision,
    pub evidence_id: String,
    pub operation_id: String,
}

/// The file owner's part of the host's order authority. Shared by scoped
/// services in one realm. A service without this port admits no file work.
pub trait WorkOrderFileAuthority: Send + Sync {
    /// Run the supplied commit once while the proposed order's file
    /// authority stands. Follow the calling and outcome rules of
    /// [`crate::WorkOrderHostFacts::commit_while_current`]. Both the graph's
    /// store and the host's seat guards may already be held. Do not call
    /// back into the graph or issue grants here.
    ///
    /// For an offer and acceptance check pinned parties, access to all
    /// inputs, purpose, lifetime and return audience. A successful close
    /// additionally needs the committed result registration bound to the
    /// exact order, operation, inputs and output, and current return access
    /// independent of the holder's temporary rights.
    fn commit_while_authorized(
        &self,
        order: &WorkOrder,
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer;

    /// Current disclosure to this reader. The whole input set is withheld
    /// if any member is unavailable. Output disclosure is independent.
    fn may_disclose(&self, _reader: &WorkActor, _order: &WorkOrder, _file: &FileRevision) -> bool {
        false
    }
}

fn validate_revision(file: &FileRevision) -> Result<(), WorkGraphError> {
    let id = file.artifact_id.as_str();
    if file.revision.get() > MAX_SAFE_INTEGER
        || file.realm.as_str().len() > WORK_ORDER_EVIDENCE_TEXT_MAX_BYTES
        || id.len() > WORK_ORDER_EVIDENCE_TEXT_MAX_BYTES
        || !ArtifactId::new(id).is_ok_and(|checked| checked == file.artifact_id)
    {
        return Err(WorkGraphError::InvalidInput(
            "invalid work order file revision".into(),
        ));
    }
    Ok(())
}

fn revision_value(file: &FileRevision) -> Value {
    json!({"realm":file.realm.as_str(), "artifact_id":file.artifact_id.as_str(), "revision":file.revision.get()})
}

impl WorkOrderFiles {
    /// Bind a read-only input set, optionally requesting derivation of a
    /// report. The receiver is pinned separately as the order acceptor.
    pub fn new(
        inputs: Vec<FileRevision>,
        expires_at_ms: u64,
        return_to: PrincipalRef,
        purpose: impl Into<String>,
        result_required: bool,
    ) -> Result<Self, WorkGraphError> {
        let mut rights = vec![FileRight::Read];
        if result_required {
            rights.push(FileRight::Derive);
        }
        let files = Self {
            inputs,
            rights,
            expires_at_ms,
            return_to,
            purpose: purpose.into(),
            result_required,
            grant_temporary: false,
        };
        files.validate()?;
        Ok(files)
    }

    pub(super) fn validate(&self) -> Result<(), WorkGraphError> {
        let max = meerkat_core::comms::MAX_PEER_ATTACHMENTS;
        if self.inputs.is_empty() || self.inputs.len() > max {
            return Err(WorkGraphError::InvalidInput(format!(
                "file assignment requires 1 to {max} revisions"
            )));
        }
        let mut seen = BTreeSet::new();
        for file in &self.inputs {
            validate_revision(file)?;
            if !seen.insert(file) || self.inputs[0].realm != file.realm {
                return Err(WorkGraphError::InvalidInput(
                    "file inputs must be distinct revisions in one realm".into(),
                ));
            }
        }
        if !matches!(
            (self.rights.as_slice(), self.result_required),
            ([FileRight::Read], false) | ([FileRight::Read, FileRight::Derive], true)
        ) {
            return Err(WorkGraphError::InvalidInput(
                "file assignment requires read and, only for a report, derive".into(),
            ));
        }
        if !(1..=MAX_SAFE_INTEGER).contains(&self.expires_at_ms) {
            return Err(WorkGraphError::InvalidInput(
                "file expiry must be a positive, exact millisecond".into(),
            ));
        }
        self.return_to.validate_qualified().map_err(|_| {
            WorkGraphError::InvalidInput(
                "file return audience requires a qualified principal".into(),
            )
        })?;
        required_text(
            "return principal",
            self.return_to.id.as_str(),
            WORK_ORDER_EVIDENCE_TEXT_MAX_BYTES,
        )?;
        if let PrincipalQualification::Qualified(domain) = &self.return_to.qualification {
            required_text(
                "return principal domain",
                domain.as_str(),
                WORK_ORDER_EVIDENCE_TEXT_MAX_BYTES,
            )?;
        }
        required_text("file purpose", &self.purpose, WORK_ORDER_NOTE_MAX_BYTES)
    }

    pub(super) fn digest_value(&self) -> Value {
        let kind = match self.return_to.kind {
            PrincipalKind::Human => "human",
            PrincipalKind::PersonalAgent => "personal_agent",
            PrincipalKind::SharedAgent => "shared_agent",
            PrincipalKind::RuntimeHost => "runtime_host",
            PrincipalKind::ServiceAccount => "service_account",
        };
        let domain = match &self.return_to.qualification {
            PrincipalQualification::Qualified(id) => id.as_str(),
            PrincipalQualification::Unqualified => "", // refused before hashing
        };
        let rights = self
            .rights
            .iter()
            .map(|right| match right {
                FileRight::Read => "read",
                FileRight::Derive => "derive",
                FileRight::Reshare => "reshare",
                FileRight::Deliver => "deliver",
            })
            .collect::<Vec<_>>();
        json!({
            "inputs": self.inputs.iter().map(revision_value).collect::<Vec<_>>(),
            "rights":rights, "expires_at_ms":self.expires_at_ms,
            "return_to":{"kind":kind,"id":self.return_to.id.as_str(),"trust_domain_id":domain},
            "purpose":self.purpose,"result_required":self.result_required,
            "grant_temporary":self.grant_temporary,
        })
    }
}

impl WorkOrderFileResult {
    pub fn new(file: FileRevision, evidence_id: impl Into<String>, operation_id: Uuid) -> Self {
        Self {
            file,
            evidence_id: evidence_id.into(),
            operation_id: operation_id.to_string(),
        }
    }

    pub(super) fn validate(
        &self,
        outcome: WorkOrderCloseOutcome,
        evidence: &[WorkOrderEvidenceRef],
    ) -> Result<(), WorkOrderError> {
        validate_revision(&self.file)?;
        required_text(
            "file result evidence",
            &self.evidence_id,
            WORK_ORDER_EVIDENCE_TEXT_MAX_BYTES,
        )?;
        if outcome != WorkOrderCloseOutcome::Completed
            || !Uuid::parse_str(&self.operation_id).is_ok_and(|id| {
                id.get_version_num() == 4
                    && id.get_variant() == uuid::Variant::RFC4122
                    && id.to_string() == self.operation_id
            })
        {
            return Err(WorkGraphError::InvalidInput(
                "a file result requires a completed closure and a canonical registration UUID v4"
                    .into(),
            )
            .into());
        }
        if !evidence.iter().any(|reference| {
            matches!(reference, WorkOrderEvidenceRef::Item { evidence_id } if evidence_id == &self.evidence_id)
        }) {
            return Err(WorkOrderRefusal::EvidenceRequired.into());
        }
        Ok(())
    }
    pub(super) fn digest_value(&self) -> Value {
        json!({"file": revision_value(&self.file), "evidence_id":self.evidence_id, "operation_id":self.operation_id})
    }
}

impl WorkOrder {
    /// Releases, including expiry and lapse, must always be possible
    /// even for a revoked share or a host that no longer serves files.
    pub(crate) fn requires_file_hold(&self) -> Result<bool, WorkOrderError> {
        let completed = self
            .closure
            .as_ref()
            .filter(|c| c.outcome == WorkOrderCloseOutcome::Completed);
        let result = completed.and_then(|c| c.file_result.as_ref());
        let Some(files) = self.terms.files.as_ref() else {
            if result.is_some() {
                return Err(WorkGraphError::InvalidInput(
                    "file result requires a file assignment".into(),
                )
                .into());
            }
            return Ok(false);
        };
        if completed.is_none()
            && !matches!(
                self.state,
                WorkOrderState::Offered | WorkOrderState::Accepted
            )
        {
            return Ok(false);
        }
        files.validate()?;
        if crate::order_lifecycle::whole_ms(self.updated_at) >= files.expires_at_ms {
            return Err(WorkOrderRefusal::AuthorityNotLive.into());
        }
        if completed.is_some() && files.result_required && result.is_none() {
            return Err(WorkOrderRefusal::EvidenceRequired.into());
        }
        if let Some(result) = result
            && (!files.result_required
                || result.file.realm != files.inputs[0].realm
                || files
                    .inputs
                    .iter()
                    .any(|source| source.artifact_id == result.file.artifact_id))
        {
            return Err(WorkGraphError::InvalidInput(
                "file result must be a distinct report requested for this realm".into(),
            )
            .into());
        }
        Ok(true)
    }
}
