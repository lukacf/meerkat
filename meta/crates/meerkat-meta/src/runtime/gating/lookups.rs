//! The module calls needed by admission are reads. Copy just their
//! configuration under the owner, then release it before touching MCP.
//! Local policy and the routing table are checked at the final write.
use super::*;
use crate::runtime::module_boundary::{
    ROUTER_RESOLVE_MCP_TOOL, decode_module_json, invoke_module_tool,
};

struct Lookup {
    module: ModuleConfig,
    pre: Option<PreSpawnData>,
    tool: &'static str,
    args: Value,
}

impl Lookup {
    fn capture(
        owner: &MetaRuntimeHandle,
        name: &str,
        tool: &'static str,
        args: Value,
    ) -> Option<Self> {
        let (module, pre) = owner.module_and_prespawn(name)?;
        module_uses_mcp(module, pre).then(|| Self {
            module: module.clone(),
            pre: pre.cloned(),
            tool,
            args,
        })
    }

    async fn read(self) -> Result<Value, RuntimeBoundaryError> {
        let mut entered = false;
        let text = invoke_module_tool(
            &self.module,
            self.pre.as_ref(),
            self.tool,
            &self.args,
            CORE_MODULE_MCP_TIMEOUT,
            &mut entered,
        )
        .await?;
        decode_module_json(&self.module, self.tool, text)
    }
}

pub(super) type Read = Result<Value, RuntimeBoundaryError>;

pub(super) struct Lookups {
    pub memory: Option<Result<Option<MemoryConflictSignal>, RuntimeBoundaryError>>,
    pub routing: Option<Read>,
}

/// Route and memory requests must be identical through both the
/// synchronous embedding and the asynchronous host.
pub(super) fn route_query(
    recipient: &str,
    channel: &str,
    origin: Option<&GatingOrigin>,
    mob: Option<&meerkat_mob::MobId>,
) -> RoutingResolveRequest {
    RoutingResolveRequest {
        mob_id: origin
            .and_then(|o| o.mob_id.clone())
            .or_else(|| mob.cloned()),
        recipient: recipient.to_owned(),
        channel: Some(channel.to_owned()),
        retry_max: None,
        backoff_ms: None,
        rate_limit_per_minute: None,
    }
}

fn clean(field: Option<&str>) -> Option<&str> {
    field.map(str::trim).filter(|s| !s.is_empty())
}

impl MetaRuntimeHandle {
    pub(crate) async fn prepare_gating_on(
        shared: &tokio::sync::Mutex<Self>,
        request: GatingEvaluateRequest,
        origin: Option<GatingOrigin>,
        mob: Option<&meerkat_mob::MobId>,
        promotion: bool,
    ) -> (GatingEvaluateResult, Option<ApprovalIntent>) {
        let draft = |reason: &str| {
            (
                GatingEvaluateResult {
                    action_id: String::new(),
                    action: request.action.trim().to_owned(),
                    actor_id: request.actor_id.trim().to_owned(),
                    risk_tier: request.risk_tier.clone(),
                    outcome: GatingOutcome::SafeDraft,
                    pending_id: None,
                    fallback_reason: Some(reason.into()),
                },
                None,
            )
        };
        let (memory, router, generation, _permit) = {
            let mut owner = shared.lock().await;
            let entity = clean(request.entity.as_deref());
            let topic = clean(request.topic.as_deref());
            // These paths make no external calls.
            if owner.gating_frozen
                || !matches!(request.risk_tier, GatingRiskTier::R2 | GatingRiskTier::R3)
                || origin.as_ref().is_some_and(|o| !valid_gating_origin(o))
                || (!owner.memory_conflicts.is_empty() && (entity.is_none() || topic.is_none()))
            {
                return owner.prepare_gating_action(request, origin, mob, promotion, None);
            }
            let memory = owner
                .is_module_loaded("memory")
                .then(|| {
                    Lookup::capture(
                        &owner,
                        "memory",
                        MEMORY_CONFLICT_READ_MCP_TOOL,
                        serde_json::json!({"entity":entity,"topic":topic}),
                    )
                })
                .flatten();
            let router = match (
                clean(request.approval_recipient.as_deref()),
                clean(request.approval_channel.as_deref()),
            ) {
                (Some(to), Some(channel))
                    if request.risk_tier == GatingRiskTier::R3
                        && owner.is_module_loaded("router")
                        && owner.is_module_loaded("delivery")
                        && (memory.is_some()
                            || owner.memory_conflict_for_reference(entity, topic).is_none()) =>
                {
                    Lookup::capture(
                        &owner,
                        "router",
                        ROUTER_RESOLVE_MCP_TOOL,
                        serde_json::json!(route_query(to, channel, origin.as_ref(), mob)),
                    )
                }
                _ => None,
            };
            if memory.is_none() && router.is_none() {
                return owner.prepare_gating_action(request, origin, mob, promotion, None);
            }
            let Ok(permit) = Arc::clone(&owner.gating_lookups).try_acquire_owned() else {
                return draft("gating_lookups_busy");
            };
            (memory, router, owner.gating_mob_generation, permit)
        };
        let memory = match memory {
            Some(query) => Some(
                query
                    .read()
                    .await
                    .and_then(Self::parse_memory_conflict_mcp_response),
            ),
            None => None,
        };
        let routing = match router {
            Some(query) if matches!(memory, None | Some(Ok(None))) => Some(query.read().await),
            _ => None,
        };
        let mut owner = shared.lock().await;
        if generation != owner.gating_mob_generation {
            return draft("gating_mob_changed");
        }
        owner.prepare_gating_action(
            request,
            origin,
            mob,
            promotion,
            Some(Lookups { memory, routing }),
        )
    }
}
