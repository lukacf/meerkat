//! One scheduled occurrence follows one keyed Meta run, including on replay.
use crate::operator::Review;
use meerkat::{HostRunnable, HostRunnableError, HostRunnableInvocation, HostRunnableOutcome};
use meerkat_mob::{FlowId, MobRunStatus, RunId};
use meerkat_mobkit::{UnifiedRuntime, handle_unified_rpc_json_arc};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Weak},
    time::Duration,
};

pub(super) struct Runner {
    pub(super) runtime: Weak<UnifiedRuntime>,
    pub(super) flows: Arc<Review>,
}

fn failed(detail: &str) -> HostRunnableError {
    HostRunnableError::Failed {
        detail: detail.into(),
    }
}

async fn rpc(runtime: &Arc<UnifiedRuntime>, method: &str, params: &Value) -> Option<Value> {
    let request = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
    // run_flow resolves identities from the launch mob's own runtime.
    let reply = handle_unified_rpc_json_arc(
        runtime,
        &request.to_string(),
        Duration::from_secs(60),
        None,
        None,
    )
    .await;
    let reply: Value = serde_json::from_str(&reply).ok()?;
    (reply["id"] == 1 && reply["jsonrpc"] == "2.0").then_some(reply)
}

#[async_trait::async_trait]
impl HostRunnable for Runner {
    async fn run(
        &self,
        invocation: HostRunnableInvocation,
    ) -> Result<HostRunnableOutcome, HostRunnableError> {
        if invocation.runnable != super::name() {
            return Err(HostRunnableError::Unregistered {
                name: invocation.runnable,
            });
        }
        let runtime = self
            .runtime
            .upgrade()
            .filter(|rt| rt.speaks_for_composition() && rt.identity_runtime().is_some())
            .ok_or_else(|| failed("no active Meta host for this schedule"))?;
        let mut request = invocation
            .params
            .as_deref()
            .and_then(|params| super::request(&self.flows, params.get()))
            .ok_or_else(|| failed("unreviewed scheduled workflow"))?;
        let mob = runtime.mob_handle();
        let name = request["flow_id"]
            .as_str()
            .ok_or_else(|| failed("missing scheduled workflow"))?;
        let (name, flow) = self
            .flows
            .flows
            .reviewed
            .get_key_value(name)
            .filter(|(_, flow)| flow.matches_definition(mob.definition()))
            .ok_or_else(|| failed("scheduled workflow differs from the running team"))?;
        let key = invocation.delivery_idempotency_key;
        let id = RunId::for_work_execution(mob.mob_id(), &FlowId::from(name.as_str()), &key);
        request["idempotency_key"] = Value::String(key);
        #[cfg(any(unix, windows))]
        let report = |outcome| {
            if let Some(studio) = &self.flows.studio {
                studio.delivery(&self.flows.flows.binding, &id, name, outcome);
            }
        };
        #[cfg(any(unix, windows))]
        let delivery = {
            use super::studio::Delivery;
            use crate::studio::Outcome;
            let prepared = super::studio::prepare(&runtime, &self.flows, &id, &mut request).await;
            match prepared {
                Err(detail) => {
                    report(Outcome::Failed);
                    return Err(failed(detail));
                }
                Ok(Delivery::Skip) => {
                    report(Outcome::Skipped);
                    return Ok(HostRunnableOutcome::completed());
                }
                Ok(Delivery::Deploy(binding)) => {
                    report(Outcome::Running);
                    Some(binding)
                }
                Ok(Delivery::Ordinary) => None,
            }
        };
        let result = execute(&runtime, flow, &id, &request).await;
        #[cfg(any(unix, windows))]
        if let Some(binding) = delivery {
            let outcome = match result {
                Ok(()) => binding
                    .finish(&runtime, &self.flows, &id, &request)
                    .await
                    .map_err(failed),
                Err(error) => Err(error),
            };
            if outcome.is_err() {
                report(crate::studio::Outcome::Failed);
            }
            outcome?;
            return Ok(HostRunnableOutcome::completed());
        }
        result?;
        Ok(HostRunnableOutcome::completed())
    }
}

async fn execute(
    runtime: &Arc<UnifiedRuntime>,
    flow: &meerkat_connect::portable::workflow::ReviewedWorkflow,
    id: &RunId,
    request: &Value,
) -> Result<(), HostRunnableError> {
    let reply = rpc(runtime, "meta/run_flow", request).await;
    if let Some(reply) = &reply {
        // The Meta dispatcher rejects malformed run parameters before
        // entering the actor. Never poll for a run it cannot admit.
        if reply["error"]["code"] == -32602 {
            return Err(failed("Meta rejected the workflow parameters"));
        }
        let refusal = &reply["error"]["data"];
        if refusal["flow_id"] == request["flow_id"]
            && (refusal["kind"] == "flow_role_targets_refused"
                || (refusal["kind"] == "flow_run_idempotency_conflict"
                    && refusal["run_id"] == id.to_string()))
        {
            return Err(failed("Meta refused the scheduled binding or delivery key"));
        }
    }
    if reply
        .as_ref()
        .filter(|reply| reply["error"].is_null())
        .and_then(|reply| flow.admitted(&reply["result"]))
        .as_ref()
        != Some(id)
    {
        eprintln!("Scheduled admission unconfirmed. Checking Meta for run {id}.");
    }

    // Even an unconfirmed admission may have committed. Observe only the
    // deterministic run in Core's store, never a replacement or a timeout.
    let query = json!({"run_id":id});
    let mut delay = 1;
    loop {
        let status = rpc(runtime, "meta/flow_status", &query)
            .await
            .filter(|reply| reply["error"].is_null())
            .filter(|reply| reply["result"]["activation_params"] == request["params"])
            .and_then(|reply| flow.status(id, &reply["result"]));
        match status {
            Some(MobRunStatus::Completed) => return Ok(()),
            Some(MobRunStatus::Failed | MobRunStatus::Canceled) => {
                return Err(failed(&format!(
                    "scheduled workflow {id} failed or was canceled"
                )));
            }
            Some(MobRunStatus::Pending | MobRunStatus::Running) => delay = 1,
            None => {
                // A transport error cannot be treated as terminal failure.
                // Keep the same delivery outstanding and cap polling load.
                if delay == 1 {
                    eprintln!("Unconfirmed scheduled run {id}. Check /status {id}.");
                }
                delay = (2 * delay).min(30);
            }
        }
        tokio::time::sleep(Duration::from_secs(delay)).await;
    }
}
