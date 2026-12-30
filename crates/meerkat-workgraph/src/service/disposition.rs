//! An authenticated operator's bounded, explicit disposition of existing items.
//! Neither the actor nor an audience grant can be supplied by the request.
use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::store::AttentionItemWriteMark;
use crate::store::disposition::WorkDispositionOperation;
use crate::{
    WorkAdmissionKey, WorkGraphCommitOrigin, WorkGraphError, WorkGraphService, WorkItemId,
    WorkNamespace, WorkOwnerKey,
};

/// A disposition changes exactly the listed sources. A retained item is pinned,
/// never edited. No action reassigns a dependency, claim or confirmation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkDispositionAction {
    /// Relate the retained item to each source, leaving every status intact.
    Consolidate,
    /// Record that the retained item supersedes each source and cancel the sources.
    Supersede,
    /// Cancel the sources with no replacement.
    Cancel,
}

/// One observed version in a disposition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkDispositionPin {
    pub id: WorkItemId,
    pub expected_revision: u64,
}

impl WorkDispositionPin {
    pub fn new(id: WorkItemId, expected_revision: u64) -> Self {
        Self {
            id,
            expected_revision,
        }
    }
}

/// All inputs to one operator action. The key is local to the operator and
/// namespace. Retrying must repeat the exact ordered selection and reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkDispositionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<WorkNamespace>,
    pub key: WorkAdmissionKey,
    pub action: WorkDispositionAction,
    pub items: Vec<WorkDispositionPin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained: Option<WorkDispositionPin>,
    pub reason: String,
}

impl WorkDispositionRequest {
    pub fn new(
        key: WorkAdmissionKey,
        action: WorkDispositionAction,
        items: Vec<WorkDispositionPin>,
        retained: Option<WorkDispositionPin>,
        reason: String,
    ) -> Self {
        Self {
            namespace: None,
            key,
            action,
            items,
            retained,
            reason,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), WorkGraphError> {
        if !(1..=32).contains(&self.items.len())
            || self.reason.trim().is_empty()
            || self.reason.len() > 512
            || self
                .reason
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        {
            return Err(WorkGraphError::InvalidInput(
                "select 1 to 32 items and give a single-line reason of at most 512 bytes".into(),
            ));
        }
        if self.retained.is_some() == (self.action == WorkDispositionAction::Cancel) {
            return Err(WorkGraphError::InvalidInput(
                "select a retained item only for consolidation or supersession".into(),
            ));
        }
        let mut seen = BTreeSet::new();
        for pin in self.items.iter().chain(&self.retained) {
            if pin.expected_revision == 0
                || WorkItemId::new(pin.id.as_str())? != pin.id
                || !seen.insert(&pin.id)
            {
                return Err(WorkGraphError::InvalidInput(
                    "each item must be distinct and name its observed revision".into(),
                ));
            }
        }
        Ok(())
    }
}

/// Both revisions of a source item. A link alone leaves its revision unchanged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkDispositionResult {
    pub id: WorkItemId,
    pub expected_revision: u64,
    pub revision: u64,
}

/// The first committed result. This is historical evidence, never a grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WorkDispositionReceipt {
    pub realm_id: String,
    pub namespace: WorkNamespace,
    pub actor: WorkOwnerKey,
    pub key: WorkAdmissionKey,
    pub action: WorkDispositionAction,
    pub items: Vec<WorkDispositionResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained: Option<WorkDispositionPin>,
    pub reason: String,
    pub at: DateTime<Utc>,
}

impl WorkGraphService {
    fn disposition_actor(&self) -> Result<WorkOwnerKey, WorkGraphError> {
        if let WorkGraphCommitOrigin::Operator { principal } = &self.commit_origin {
            let actor = WorkOwnerKey::principal(principal)?;
            if actor.id == *principal
                && (self.caller() == Some(&actor)
                    || (self.caller().is_none() && !self.audiences_are_judged_per_caller()))
            {
                return Ok(actor);
            }
        }
        Err(WorkGraphError::InvalidInput(
            "group disposition requires an authenticated operator".into(),
        ))
    }

    /// Commit a group or replay its first receipt. The host authorizes every
    /// selected item and action before entering this service.
    pub async fn dispose_group(
        &self,
        request: WorkDispositionRequest,
    ) -> Result<WorkDispositionReceipt, WorkGraphError> {
        let actor = self.disposition_actor()?;
        request.validate()?;
        let (realm, namespace) = self.scope(None, request.namespace.clone())?;
        let now = self.store.get_store_time_utc().await?;
        let mut op = WorkDispositionOperation::new(
            realm.clone(),
            namespace.clone(),
            actor,
            Some(request.key.clone()),
            self.reader_grant().clone(),
        );
        if request.action != WorkDispositionAction::Consolidate {
            // A disposition is one operator's write. An operator cannot be
            // the mob member returned by the session resolver. Never inspect
            // bindings of unjudged items to ask it. Preserve the normal mark
            // for an explicit call session and the host opt-in when unbound.
            if self.caller().is_some() && self.call_session.is_none() {
                op.mark = AttentionItemWriteMark::new(super::writer_of(&self.commit_origin), now);
            } else if let Some(first) = request.items.first()
                && let Some(mark) = self
                    .item_write_mark(&realm, &namespace, &first.id, now)
                    .await
            {
                op.mark = mark;
            }
        }
        op.write = Some((request, now));
        self.unit(move |service| async move {
            let (receipt, changed) =
                service
                    .store
                    .work_disposition(op)
                    .await
                    .map_err(|error| match error {
                        WorkGraphError::AttentionMarkNotMade { .. } => {
                            WorkGraphError::AttentionMarkNotMade {
                                binding_id: None,
                                detail: super::ATTENTION_MARK_NOT_MADE_DETAIL.into(),
                            }
                        }
                        other => other,
                    })?;
            for item in &changed {
                service.notify_item(item);
            }
            let [receipt] = <[_; 1]>::try_from(receipt)
                .map_err(|_| WorkGraphError::Store("expected one disposition receipt".into()))?;
            Ok(receipt)
        })
        .await
    }

    /// Look up this operator's historical receipt if its items are still
    /// visible together. This never re-applies a change.
    pub async fn disposition_receipt(
        &self,
        namespace: Option<WorkNamespace>,
        key: WorkAdmissionKey,
    ) -> Result<Option<WorkDispositionReceipt>, WorkGraphError> {
        let actor = self.disposition_actor()?;
        let (realm, namespace) = self.scope(None, namespace)?;
        let op = WorkDispositionOperation::new(
            realm,
            namespace,
            actor,
            Some(key),
            self.reader_grant().clone(),
        );
        self.store
            .work_disposition(op)
            .await
            .map(|(receipts, _)| receipts.into_iter().next())
    }

    /// This authenticated operator's eight most recent committed groups in
    /// the namespace, newest first. Omit a group entirely if any source or
    /// its retained item is no longer readable. These are historical results,
    /// not evidence that current revisions or links are unchanged.
    pub async fn recent_dispositions(
        &self,
        namespace: Option<WorkNamespace>,
    ) -> Result<Vec<WorkDispositionReceipt>, WorkGraphError> {
        let actor = self.disposition_actor()?;
        let (realm, namespace) = self.scope(None, namespace)?;
        let op = WorkDispositionOperation::new(
            realm,
            namespace,
            actor,
            None,
            self.reader_grant().clone(),
        );
        self.store
            .work_disposition(op)
            .await
            .map(|(receipts, _)| receipts)
    }
}
