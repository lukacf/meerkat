//! Console decisions are a view over the request mob's native responsibility
//! register. The index supplies candidates only. The actor-bound service
//! decides whether even the existence of a responsibility can be disclosed.

mod list;
mod manage;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod tests;

use super::{
    ACTION_WORKGRAPH_MANAGE, ACTION_WORKGRAPH_VIEW, ConsoleApprovalDecider, JsonRpcError, MobId,
    MobRuntime, approver_unauthenticated_error, member_access_denied,
};
use crate::console_work_grants;
use crate::rpc::workgraph_methods::{console_trusted_principal, item_view_withheld};
use meerkat::{
    WorkActor, WorkAdmissionKey, WorkDecisionGrantAnswer, WorkGraphError, WorkGraphService,
    WorkItemId, WorkOrderHoldAnswer, WorkRegisterError, WorkRegisterHostFacts, WorkRegisterInput,
    WorkRegisterOutcome, WorkRegisterReadback, WorkRegisterRefusal, WorkRegisterRequest,
    WorkRegisterService, WorkRegisterStore, WorkResponsibilityId, WorkRulingId,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub(crate) const METHODS: &[&str] = &[
    "meta/workgraph/decisions/create",
    "meta/workgraph/decisions/delete",
    "meta/workgraph/decisions/list",
    "meta/workgraph/decisions/revoke",
    "meta/workgraph/decisions/spend",
    "meta/workgraph/decisions/update",
];
pub(super) const LIST: &str = "meta/workgraph/decisions/list";
const REVOKE: &str = "meta/workgraph/decisions/revoke";

pub(super) fn is_mutating(method: &str) -> bool {
    method != LIST && METHODS.contains(&method)
}

fn invalid(message: impl std::fmt::Display) -> JsonRpcError {
    JsonRpcError {
        code: -32602,
        message: format!("Invalid params: {message}"),
        data: None,
    }
}

fn denied() -> JsonRpcError {
    member_access_denied(ACTION_WORKGRAPH_MANAGE, None)
}

fn refused(kind: &str, message: impl Into<String>) -> JsonRpcError {
    JsonRpcError {
        code: -32064,
        message: message.into(),
        data: Some(json!({"kind": kind})),
    }
}

fn unavailable() -> JsonRpcError {
    refused(
        "register_unavailable",
        "The decision register is unavailable for this mob.",
    )
}

fn internal() -> JsonRpcError {
    JsonRpcError {
        code: -32603,
        message: "The decision register could not complete this operation.".into(),
        data: None,
    }
}

fn register_error(error: WorkRegisterError) -> JsonRpcError {
    match error {
        WorkRegisterError::Refused(reason) => refused(reason.code(), reason.to_string()),
        WorkRegisterError::Graph(WorkGraphError::InvalidInput(detail)) => invalid(detail),
        WorkRegisterError::Graph(WorkGraphError::Conflict(_)) => refused(
            "input_conflict",
            "The responsibility changed. Reload and try again.",
        ),
        _ => internal(),
    }
}

fn can_change(runtime: &MobRuntime, person: &ConsoleApprovalDecider, can_mutate: bool) -> bool {
    can_mutate
        && person
            .access
            .as_ref()
            .is_some_and(|view| view.allows(ACTION_WORKGRAPH_MANAGE))
        && console_work_grants::has_grant(runtime.handle().mob_id().as_str(), &person.human)
}

pub(super) fn advertise(
    runtime: &MobRuntime,
    person: &ConsoleApprovalDecider,
    can_mutate: bool,
    methods: &mut Vec<&'static str>,
) {
    if runtime.speaks_for_composition()
        && runtime.work_register_store().is_some()
        && person.decision_owner().is_ok()
        && person
            .access
            .as_ref()
            .is_some_and(|view| view.allows(ACTION_WORKGRAPH_VIEW))
    {
        let writes = can_change(runtime, person, can_mutate);
        methods.extend(
            METHODS
                .iter()
                .copied()
                .filter(|name| *name == LIST || writes),
        );
    }
}

/// Keep the person's policy and mob access current through each native
/// commit, including intermediate steps of a new proposal.
fn decision_fence(
    person: Arc<ConsoleApprovalDecider>,
    stored_mob: Option<MobId>,
) -> console_work_grants::DecisionFence {
    Arc::new(move |commit| {
        let Some(view) = person.access.as_ref() else {
            return WorkOrderHoldAnswer::NotCurrent;
        };
        let controller = view.controller();
        let fence = controller.decision_fence(Some(person.principal()), view.private_owner_key());
        if !person.still_current()
            || stored_mob
                .as_ref()
                .is_some_and(|mob| !fence.may_address_other_mob(mob))
            || !fence.allows_in(stored_mob.as_ref(), ACTION_WORKGRAPH_VIEW)
            || !fence.allows_in(stored_mob.as_ref(), ACTION_WORKGRAPH_MANAGE)
        {
            return WorkOrderHoldAnswer::NotCurrent;
        }
        commit();
        WorkOrderHoldAnswer::Held
    })
}

pub(super) fn require_register(runtime: &MobRuntime) -> Result<(), JsonRpcError> {
    if !runtime.speaks_for_composition() {
        return Err(refused(
            "candidate_launch",
            "A candidate launch cannot serve decisions.",
        ));
    }
    if runtime.work_register_store().is_none() || runtime.workgraph_service().is_none() {
        return Err(unavailable());
    }
    Ok(())
}

pub(super) async fn handle(
    runtime: &MobRuntime,
    stored_mob: Option<&MobId>,
    person: Option<ConsoleApprovalDecider>,
    can_mutate: bool,
    method: &str,
    params: &Value,
) -> Result<Value, JsonRpcError> {
    require_register(runtime)?;
    let person = Arc::new(person.ok_or_else(approver_unauthenticated_error)?);
    let mut params = match params {
        Value::Null => json!({}),
        Value::Object(_) => params.clone(),
        _ => return Err(invalid("expected an object")),
    };
    let graph = runtime.workgraph_service().ok_or_else(unavailable)?;
    let store = runtime.work_register_store().ok_or_else(unavailable)?;
    if let Some(namespace) = params
        .as_object_mut()
        .and_then(|object| object.remove("namespace"))
        && namespace.as_str() != Some(graph.default_namespace().as_str())
    {
        return Err(invalid(
            "namespace must name this mob's WorkGraph namespace",
        ));
    }
    let can_manage = can_change(runtime, &person, can_mutate);
    if is_mutating(method) && !can_manage {
        return Err(denied());
    }
    let expected_grant = if is_mutating(method) {
        params
            .as_object_mut()
            .and_then(|object| object.remove("expected_grant"))
            .map(|value| String::deserialize(value).map_err(invalid))
            .transpose()?
    } else {
        None
    };
    let actor = WorkActor::host_principal(person.decision_owner()?).map_err(|_| denied())?;
    let reader = console_trusted_principal(Some(person.principal())).ok_or_else(denied)?;
    let graph = graph.for_caller(reader).await.map_err(|_| internal())?;
    let handle = runtime.handle();
    let facts = console_work_grants::facts(
        Arc::new(handle.work_register_host_facts()),
        handle.mob_id().as_str(),
        &person.human,
        decision_fence(Arc::clone(&person), stored_mob.cloned()),
    );
    let register = WorkRegisterService::new(graph.clone(), Arc::clone(&store))
        .bound_to(actor.clone())
        .with_host_facts(facts.clone())
        .with_commit_fence();
    let ledger = Ledger {
        graph,
        store,
        facts,
        register,
        actor,
        person,
        can_manage,
        expected_grant,
        runtime: runtime.clone(),
        stored_mob: stored_mob.cloned(),
    };
    ledger.require_current()?;
    match method {
        LIST => ledger.list(&params).await,
        REVOKE => ledger.revoke(&params).await,
        _ => ledger.manage(method, &params).await,
    }
}

struct Ledger {
    graph: WorkGraphService,
    register: WorkRegisterService,
    store: Arc<dyn WorkRegisterStore>,
    actor: WorkActor,
    facts: Arc<console_work_grants::ConsoleFacts>,
    person: Arc<ConsoleApprovalDecider>,
    runtime: MobRuntime,
    stored_mob: Option<MobId>,
    can_manage: bool,
    expected_grant: Option<String>,
}

impl Ledger {
    fn require_current(&self) -> Result<(), JsonRpcError> {
        self.person.recheck(LIST, &Value::Null)?;
        let view = self.person.access.as_ref().ok_or_else(denied)?.refreshed();
        if !self.runtime.speaks_for_composition()
            || self
                .stored_mob
                .as_ref()
                .is_some_and(|mob| !view.may_address_other_mob(mob))
        {
            return Err(denied());
        }
        Ok(())
    }

    async fn input(
        &self,
        request: WorkRegisterRequest,
    ) -> Result<WorkRegisterOutcome, JsonRpcError> {
        self.require_current()?;
        if !self.can_manage {
            return Err(denied());
        }
        self.person.recheck(REVOKE, &Value::Null)?;
        let outcome = self.register.input(request).await.map_err(register_error)?;
        if outcome.receipt().is_none() {
            return Err(refused(
                "input_key_conflict",
                "This request key already identifies another input.",
            ));
        }
        Ok(outcome)
    }

    /// Console private-member filtering is additional to the native item
    /// audience. The ordinary WorkGraph write guard treats absent items as
    /// the service's concern, so also require a successful item read.
    async fn visible_work(&self, work: &WorkItemId) -> Result<bool, JsonRpcError> {
        Ok(self.visible_item(work).await?.is_some())
    }

    async fn visible_item(
        &self,
        work: &WorkItemId,
    ) -> Result<Option<meerkat::WorkItem>, JsonRpcError> {
        let item = match self.graph.get_view(None, None, work.clone()).await {
            Ok(item) => item,
            Err(WorkGraphError::NotFound { .. }) => return Ok(None),
            Err(_) => return Err(internal()),
        };
        let view = self.person.access.as_ref().ok_or_else(denied)?.refreshed();
        let admission = self.runtime.workgraph_admission();
        Ok((!item_view_withheld(&view, &admission, &item).await?).then_some(item.item))
    }

    async fn visible_readback(
        &self,
        id: &WorkResponsibilityId,
    ) -> Result<Option<WorkRegisterReadback>, JsonRpcError> {
        self.authorized_readback(self.register.readback(id).await)
            .await
    }

    async fn authorized_readback(
        &self,
        result: Result<WorkRegisterReadback, WorkRegisterError>,
    ) -> Result<Option<WorkRegisterReadback>, JsonRpcError> {
        let read = match result {
            Ok(read) => read,
            Err(WorkRegisterError::Refused(WorkRegisterRefusal::ResponsibilityNotFound)) => {
                return Ok(None);
            }
            Err(error) => return Err(register_error(error)),
        };
        if !self.visible_work(&read.responsibility.work).await? {
            return Ok(None);
        }
        for affected in read
            .proposals
            .iter()
            .flat_map(|p| &p.affects)
            .collect::<std::collections::BTreeSet<_>>()
        {
            if affected != &read.responsibility.work && !self.visible_work(affected).await? {
                return Ok(None);
            }
        }
        Ok(Some(read))
    }

    async fn readback(
        &self,
        id: &WorkResponsibilityId,
    ) -> Result<WorkRegisterReadback, JsonRpcError> {
        self.visible_readback(id)
            .await?
            .ok_or_else(|| register_error(WorkRegisterRefusal::ResponsibilityNotFound.into()))
    }

    async fn revoke(&self, params: &Value) -> Result<Value, JsonRpcError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Revoke {
            responsibility: WorkResponsibilityId,
            ruling: WorkRulingId,
            expected_version: u64,
            reason: String,
        }
        let request = Revoke::deserialize(params).map_err(invalid)?;
        let read = self.readback(&request.responsibility).await?;
        let entry = read.ruling_by_id(&request.ruling).ok_or_else(denied)?;
        self.require_grant_revision(&read.responsibility.work, &entry.ruling.scope)?;
        if entry.inherited_from.is_some()
            || !self
                .can_change_ruling(&read.responsibility, &entry.ruling)
                .await
        {
            return Err(denied());
        }
        // The version and target uniquely identify this transition. Reuse
        // the key for an exact retry after a lost response.
        let key = WorkAdmissionKey::new(format!(
            "console-revoke-{}-{}",
            request.ruling, request.expected_version
        ))
        .map_err(invalid)?;
        self.input(WorkRegisterRequest::new(
            key,
            WorkRegisterInput::revoke(
                request.responsibility,
                request.expected_version,
                request.ruling,
                request.reason,
            ),
        ))
        .await?;
        self.require_current()?;
        Ok(json!({"revoked": true}))
    }
}
