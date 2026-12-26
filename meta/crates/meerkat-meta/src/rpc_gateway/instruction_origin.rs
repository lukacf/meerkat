//! One stdio host's private archive decisions. Only a request to reserve
//! submits an update, through the same identity family as an ordinary save.
//! The host retains the original and the independent reservation. A link
//! in a request is never authorization or evidence of that reservation.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use meerkat_core::{PrincipalKind, PrincipalRef};
use meerkat_mob::{
    AgentIdentity, CreatedIdentityObservation, CreatedIdentityPresence, IdentityChangeReceipt,
    IdentityChangeRequester, MobHandle,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::StdioCallbackBridge;
use crate::{
    UnifiedRuntime,
    identity_creation::{Sha256Digest, core_member_name},
    identity_first::runtime::instruction_origin::{
        GatewayInstructionWriter, InstructionEdit, InstructionMessageRef, InstructionOriginLink,
        InstructionOriginWriter, InstructionOriginal,
    },
    rpc::{
        JsonRpcError, JsonRpcRequest, JsonRpcResponse, candidate_launch_refused,
        identity_methods::{
            HOST_RPC_SURFACE, IDENTITY_UPDATE, IdentityFamilySurface, SurfaceTools,
            handle_identity_family_rpc, stdio_requester,
        },
    },
};

const RESERVE: &str = "meta/identity/instruction_origin/reserve";
const COMPLETE: &str = "meta/identity/instruction_origin/complete";
const VERIFY: &str = "meta/identity/instruction_origin/verify";
const ARCHIVE: &str = "meta/instruction_origin/archive";
pub(super) const CALLBACK_PREFIX: &str = "cb-origin-";
pub(super) const CALLBACK_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    accepted: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    jsonrpc: String,
    id: String,
    result: Decision,
}

pub(super) fn accepted_frame(line: &str, id: &str) -> bool {
    serde_json::from_str::<Reply>(line)
        .is_ok_and(|reply| reply.jsonrpc == "2.0" && reply.id == id && reply.result.accepted)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reserve {
    name: String,
    request_id: String,
    expected_spec_digest: String,
    source: InstructionMessageRef,
    words: String,
    include_forks: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Complete {
    pending: InstructionOriginLink,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Verify {
    reader: PrincipalRef,
    link: InstructionOriginLink,
}

fn unavailable() -> JsonRpcError {
    JsonRpcError::new(-32004, "instruction origin unavailable")
        .with_data(json!({"kind":"instruction_origin_unavailable"}))
}

/// Never replace an existing set of sections with the one supported here.
/// The normal update still checks its expected digest against the live row.
async fn check_sections(
    mob: &MobHandle,
    member: &AgentIdentity,
    expected_digest: &str,
) -> Result<(), JsonRpcError> {
    let Some(CreatedIdentityObservation::Created(row)) = mob
        .identity_record(member)
        .await
        .map_err(|_| unavailable())?
    else {
        return Err(unavailable());
    };
    if row.presence != CreatedIdentityPresence::Present {
        return Err(unavailable());
    }
    let spec = row.spec.ok_or_else(unavailable)?;
    if spec.additional_instructions.len() > 1 {
        return Err(
            JsonRpcError::new(-32004, "multiple instruction sections unsupported")
                .with_data(json!({"kind":"instruction_origin_sections_unsupported"})),
        );
    }
    if spec.spec_digest().map_err(|_| unavailable())? != expected_digest {
        return Err(unavailable());
    }
    Ok(())
}

struct Archive {
    bridge: StdioCallbackBridge,
    scope: String,
}

impl Archive {
    async fn accepts(&self, params: Value) -> bool {
        self.bridge
            .call_scoped(ARCHIVE, params, Some(&self.scope))
            .await
            .is_ok()
    }
}

struct Writer {
    archive: Archive,
    mob: MobHandle,
    submitted: InstructionOriginal,
    reservation: OnceLock<InstructionEdit>,
    pending: OnceLock<InstructionOriginLink>,
}

fn stdio_edit(edit: &InstructionEdit) -> bool {
    matches!(&edit.requester, IdentityChangeRequester::Host { surface } if surface == HOST_RPC_SURFACE)
}

#[async_trait]
impl InstructionOriginWriter for Writer {
    fn original_for_edit(&self, edit: &InstructionEdit) -> Option<&InstructionOriginal> {
        // Only the normal edit bytes are present locally. The host must
        // independently match the original and approve delivery at reserve.
        (stdio_edit(edit) && edit.source == self.submitted.source).then_some(&self.submitted)
    }

    async fn reserve(&self, edit: &InstructionEdit) -> bool {
        self.original_for_edit(edit).is_some()
            && self
                .archive
                .accepts(json!({"action":"reserve","edit":edit}))
                .await
            && self.reservation.set(edit.clone()).is_ok()
    }

    async fn complete(&self, _link: &InstructionOriginLink) -> bool {
        // Completion requires a separate request after native application.
        false
    }
}

#[async_trait]
impl GatewayInstructionWriter for Writer {
    async fn refused(&self) {
        // A reservation without a fresh commit is never eligible for completion.
    }

    async fn committed(&self, receipt: &IdentityChangeReceipt) -> bool {
        let Some(edit) = self.reservation.get() else {
            return false;
        };
        let Some(receipt_digest) = Sha256Digest::parse(&receipt.authority_digest) else {
            return false;
        };
        let link = InstructionOriginLink {
            edit: edit.clone(),
            receipt_digest,
        };
        receipt.validate().is_ok()
            && link.check_receipt(&self.mob).await.is_some()
            && self
                .archive
                .accepts(json!({"action":"committed","link":link}))
                .await
            && self.pending.set(link).is_ok()
    }
}

async fn reserve(
    runtime: &UnifiedRuntime,
    archive: Archive,
    save: Reserve,
) -> Result<Value, JsonRpcError> {
    let member = core_member_name(&save.name).ok_or_else(unavailable)?;
    let mob = runtime.mob_handle();
    check_sections(&mob, &member, &save.expected_spec_digest).await?;
    if !save.include_forks || !save.source.valid() || !save.source.matches(&save.words) {
        return Err(unavailable());
    }
    let writer = Arc::new(Writer {
        archive,
        mob: mob.clone(),
        submitted: InstructionOriginal {
            source: save.source.clone(),
            words: save.words,
        },
        reservation: OnceLock::new(),
        pending: OnceLock::new(),
    });
    let served = runtime
        .identity_runtime_ref()
        .ok_or_else(unavailable)?
        .identity_family_for_stdio_instruction_edit(
            runtime.mob_runtime().clone(),
            save.source,
            writer.clone(),
        )
        .filter(|family| family.launchs_own)
        .ok_or_else(unavailable)?;
    let surface = IdentityFamilySurface {
        mob: &mob,
        family: served.family.as_ref(),
        requester: stdio_requester(),
        access: None,
        tools_change_refused: None,
        tools: SurfaceTools::Left,
    };
    let params = json!({
        "request_id":save.request_id,
        "name":save.name,
        "expected_spec_digest":save.expected_spec_digest,
        "set":{"instructions":[writer.submitted.words]},
    });
    let change = handle_identity_family_rpc(&surface, IDENTITY_UPDATE, Value::Null, &params)
        .await
        .and_then(|response| response.result)
        .ok_or_else(unavailable)?;
    // An interrupted commit acknowledgement cannot undo a native update.
    Ok(json!({"change":change,"pending":writer.pending.get()}))
}

async fn answer(
    runtime: &UnifiedRuntime,
    method: &str,
    mut params: Value,
    archive: Archive,
) -> Result<Value, JsonRpcError> {
    let mob = runtime.mob_handle();
    if let Some(id) = params
        .as_object_mut()
        .ok_or_else(unavailable)?
        .remove("mob_id")
        && id.as_str() != Some(mob.mob_id().as_str())
    {
        return Err(unavailable());
    }
    let (link, reader) = match method {
        RESERVE => {
            let save = serde_json::from_value(params).map_err(|_| unavailable())?;
            return Box::pin(reserve(runtime, archive, save)).await;
        }
        COMPLETE => {
            let Complete { pending } = serde_json::from_value(params).map_err(|_| unavailable())?;
            (pending, None)
        }
        VERIFY => {
            let Verify { link, reader } =
                serde_json::from_value(params).map_err(|_| unavailable())?;
            if reader.kind != PrincipalKind::Human || reader.validate_qualified().is_err() {
                return Err(unavailable());
            }
            (link, Some(reader))
        }
        _ => return Err(unavailable()),
    };

    if !stdio_edit(&link.edit) || &link.edit.mob_id != mob.mob_id() {
        return Err(unavailable());
    }
    check_sections(
        &mob,
        &link.edit.member.identity,
        link.edit.spec_digest.as_str(),
    )
    .await?;
    // The native check binds the current single section's length and digest
    // to the source, receipt, session, exact generation and applied slot.
    // The final callback must reopen the independent host archive now.
    link.verify(runtime.mob_runtime())
        .await
        .ok_or_else(unavailable)?;
    let (decision, result) = match reader {
        Some(reader) => (
            json!({"action":"disclose","link":link,"reader":reader}),
            json!({"verified":true}),
        ),
        None => (
            json!({"action":"complete","link":link}),
            json!({"link":link}),
        ),
    };
    if !archive.accepts(decision).await {
        return Err(unavailable());
    }
    // The callback could have waited while a different edit took effect.
    // Its answer can authorize disclosure, but cannot keep a link current.
    link.verify(runtime.mob_runtime())
        .await
        .ok_or_else(unavailable)?;
    Ok(result)
}

/// Called at the stdio boundary, before the shared RPC dispatcher. No
/// notification can write or trigger a decision without a request scope.
pub(super) async fn handle_line(
    runtime: &UnifiedRuntime,
    line: &str,
    bridge: &StdioCallbackBridge,
) -> Option<String> {
    // The gateway normalizes JSON before dispatch.
    if !line.contains("meta/identity/instruction_origin/") {
        return None;
    }
    let request: JsonRpcRequest = serde_json::from_str(line).ok()?;
    let method = request.method.as_str();
    if !matches!(method, RESERVE | COMPLETE | VERIFY) {
        return None;
    }
    let Some(id) = request.id else {
        return Some(String::new());
    };
    if !runtime.speaks_for_composition() && matches!(method, RESERVE | COMPLETE) {
        return Some(
            serde_json::to_string(&candidate_launch_refused(method, id)).unwrap_or_default(),
        );
    }
    let scope = match &id {
        Value::String(text)
            if !text.is_empty()
                && text.len() <= 256
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_:./".contains(&b)) =>
        {
            Some(text.clone())
        }
        Value::Number(n) if n.is_u64() => Some(n.to_string()),
        _ => None,
    };
    let result = match scope {
        Some(scope) if request.jsonrpc == "2.0" && runtime.speaks_for_composition() => {
            let archive = Archive {
                bridge: bridge.clone(),
                scope,
            };
            Box::pin(answer(runtime, method, request.params, archive)).await
        }
        _ => Err(unavailable()),
    };
    let (result, error) = match result {
        Ok(result) => (Some(result), None),
        Err(error) => (None, Some(error)),
    };
    Some(
        serde_json::to_string(&JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id,
            result,
            error,
        })
        .unwrap_or_default(),
    )
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    #[test]
    fn archive_decision_requires_one_exact_acknowledgement() {
        let id = "cb-origin-1-request";
        let yes = r#"{"id":"cb-origin-1-request","jsonrpc":"2.0","result":{"accepted":true}}"#;
        assert!(accepted_frame(yes, id));
        assert!(!accepted_frame(yes, "cb-origin-2-request"));
        for reply in [
            yes.replace("true", "false"),
            yes.replace("true", "1"),
            yes.replace("true", r#"true,"extra":1"#),
            yes.replace("true", r#"false,"accepted":true"#),
            yes.replace("2.0", "1.0"),
            yes.replace(r#""result""#, r#""error":null,"result""#),
            yes.replace(r#""result""#, r#""result":{},"result""#),
        ] {
            assert!(!accepted_frame(&reply, id));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn late_archive_decision_cannot_reach_a_later_request() {
        let (tx, mut rx) = mpsc::channel(1);
        let bridge = StdioCallbackBridge::new(tx);
        let archive = |scope: &str| Archive {
            bridge: bridge.clone(),
            scope: scope.into(),
        };
        let first = archive("meta/identity/instruction_origin/verify:1");
        let second = archive("meta/identity/instruction_origin/verify:2");
        let mut call = Box::pin(first.accepts(json!({"action":"disclose"})));
        assert!(futures::poll!(&mut call).is_pending());
        let request: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
        assert_eq!(request["method"], ARCHIVE);
        assert!(request["id"].as_str().unwrap().starts_with(CALLBACK_PREFIX));
        assert!(request["id"].as_str().unwrap().ends_with(&first.scope));
        tokio::time::advance(CALLBACK_TIMEOUT).await;
        assert!(!call.await);
        assert!(bridge.state.lock().await.pending.is_empty());

        let mut next = Box::pin(second.accepts(json!({"action":"disclose"})));
        assert!(futures::poll!(&mut next).is_pending());
        let current: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
        assert!(current["id"].as_str().unwrap().ends_with(&second.scope));
        let yes = |id: &Value| json!({"jsonrpc":"2.0","id":id,"result":{"accepted":true}});
        bridge.route_callback_response(yes(&request["id"])).await;
        assert!(futures::poll!(&mut next).is_pending());
        bridge.route_callback_response(yes(&current["id"])).await;
        assert!(next.await);
        assert!(bridge.state.lock().await.pending.is_empty());
    }
}
