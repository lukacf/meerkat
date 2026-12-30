//! A person's file handoff goes through the same admission and durable
//! idempotency record as their Console input. Only opaque revision pins
//! enter the transcript. Reading a file or its metadata always goes back
//! to the host for the reader's current projection.
use super::{Caller, ConsoleJsonState, Problem, check_audience, recipient, runtime};
use crate::{
    console_aggregator::{ConsoleSendError, ConsoleSendRequest, ConsoleTurnOrigin},
    file_host::FileHostError,
    http_console::{
        AdmittedConsoleSendError, ConsoleCallerRefusal, ConsoleSendGovernance, ConsoleSendPath,
        console_send_route_mob, send_as_admitted_console_caller,
    },
    mob_handle_runtime::{LIVE_TOOLS_READ_BOUND, MobRuntime, live_resolved_tools_for_session},
    rpc::mob_addressing::NamedMob,
};
use axum::{
    Json,
    response::{IntoResponse, Response},
};
use meerkat_core::{
    PrincipalRef,
    artifact::{FileRevision, FileRight},
    comms::check_peer_files,
    types::{ContentBlock, ContentInput},
};
use meerkat_files::{FileError, FileMessage};
use meerkat_mob::{AgentIdentity, Generation, MobError, MobMemberEndpointStatus, MobMemberStatus};
use std::{collections::BTreeSet, sync::Arc};

pub(crate) const FILES_REQUIRE_AUTHENTICATED_SEND: &str =
    "Send files through the authenticated /console/files/v1/send route";

/// Older message doors accept extra parameters. Do not dispatch just the
/// caption if the caller requires attachments. Image uploads are separate
/// content blocks and stay on their existing route.
pub(crate) fn misplaced_files(params: &serde_json::Value) -> bool {
    params.get("files").is_some() || params.get("attachments").is_some()
}

/// Prepared by the signed-in person's file route. Both send lanes check the
/// actual seat to which their dispatch will be fenced before reserving it.
/// This value cannot be created from Console request data.
struct FileAdmission {
    caller: Caller,
    runtime: MobRuntime,
    identity: String,
    recipient: PrincipalRef,
    files: Vec<FileRevision>,
}

struct ReceivingSession {
    admission: Arc<FileAdmission>,
    session: meerkat_core::SessionId,
}

fn host_error(error: FileHostError) -> ConsoleSendError {
    match error {
        FileHostError::Unavailable | FileHostError::File(FileError::Unavailable) => {
            ConsoleSendError::State("File authorization unavailable")
        }
        FileHostError::Denied | FileHostError::File(_) => ConsoleSendError::GovernedRefused(
            "File handoff requires current read access for both parties on every revision".into(),
        ),
    }
}

impl FileAdmission {
    async fn authorize(self: Arc<Self>) -> Result<(), ConsoleSendError> {
        let admission = self;
        tokio::task::spawn_blocking(move || {
            let service = admission.runtime.file_service().map_err(host_error)?;
            service.with_consistent_access(|| {
                admission
                    .caller
                    .check(&admission.runtime)
                    .map_err(|_| host_error(FileHostError::Denied))?;
                check_audience(&admission.caller, &admission.identity)
                    .map_err(|_| host_error(FileHostError::Denied))?;
                for file in &admission.files {
                    for reader in [&admission.caller.principal, &admission.recipient] {
                        service
                            .authorize(reader, file, FileRight::Read)
                            .map_err(|error| host_error(FileHostError::File(error)))?;
                    }
                }
                Ok(())
            })
        })
        .await
        .map_err(|_| host_error(FileHostError::Unavailable))?
    }
}

#[async_trait::async_trait]
impl crate::console_aggregator::ConsoleFileAdmission for ReceivingSession {
    async fn check(
        self: Arc<Self>,
        member: &AgentIdentity,
        generation: Generation,
    ) -> Result<(), ConsoleSendError> {
        let handle = self.admission.runtime.handle();
        let (principal, actor) = self
            .admission
            .runtime
            .file_host()
            .ok_or_else(|| host_error(FileHostError::Unavailable))?
            .for_session(&handle, &self.session)
            .await
            .map_err(host_error)?;
        if principal.id.as_str() != member.as_str()
            || principal != self.admission.recipient
            || actor.party().seat()
                != Some(meerkat::WorkMemberSeat::new(
                    handle.incarnation(),
                    generation.get(),
                ))
        {
            return Err(host_error(FileHostError::Denied));
        }
        Arc::clone(&self.admission).authorize().await
    }
}

#[derive(serde::Serialize)]
struct Pins<'a> {
    files: &'a [FileRevision],
}

fn content(message: String, files: &[FileRevision]) -> Result<serde_json::Value, FileError> {
    let mut blocks = Vec::new();
    if !message.is_empty() {
        blocks.push(ContentBlock::Text { text: message });
    }
    blocks.push(ContentBlock::structured(&Pins { files }).map_err(|_| FileError::Unavailable)?);
    serde_json::to_value(ContentInput::Blocks(blocks)).map_err(|_| FileError::Unavailable)
}

pub(super) fn supported(state: &ConsoleJsonState) -> bool {
    !state.decisions.console.read_only
        && state
            .console_aggregator
            .as_ref()
            .is_some_and(|aggregator| aggregator.send_dedupe_durability().is_durable())
}

// File delivery requires a usable consumer. Check the visible tools on the
// exact live session. A newly seated agent or a gateway after restart can
// have no local executor yet. Only after checking both parties' current
// access, materialize that member via MobMachine. This runs no model turn.
// Admission checks the session, seat and rights again before reservation.
async fn receiving_session(
    admission: &Arc<FileAdmission>,
    target: &AgentIdentity,
) -> Result<meerkat_core::SessionId, Problem> {
    let runtime = &admission.runtime;
    let handle = runtime.handle();
    // A failed restore leaves the member Broken. The first request and
    // retries must agree, without interpreting or disclosing startup logs.
    let broken = matches!(
        handle
            .member_lifecycle_status(target)
            .map_err(|_| FileError::Unavailable)?,
        MobMemberStatus::Broken
    );
    if broken || handle.member_unmaterialized(target) {
        Arc::clone(admission)
            .authorize()
            .await
            .map_err(|error| refusal(AdmittedConsoleSendError::Send(error)))?;
        if broken {
            return Err(Problem::FileMemberStartup);
        }
        handle
            .ensure_member_live(target)
            .await
            .map_err(|error| match error {
                MobError::MemberRestoreFailed { .. } => Problem::FileMemberStartup,
                _ => Problem::File(FileError::Unavailable),
            })?;
    }
    let endpoint = handle
        .member_endpoint_status(target)
        .await
        .map_err(|_| FileError::Unavailable)?
        .ok_or(FileError::NotFound)?;
    // A local agent can receive a human turn without a peer endpoint.
    if !matches!(
        endpoint,
        MobMemberEndpointStatus::Local(_) | MobMemberEndpointStatus::LocalUnavailable { .. }
    ) || runtime
        .file_host()
        .is_none_or(|host| host.file_tools.get().is_none())
    {
        return Err(FileError::Unsupported.into());
    }
    let session = handle
        .resolve_bridge_session_id(target)
        .await
        .ok_or(FileError::Unsupported)?;
    let snapshot = tokio::time::timeout(
        LIVE_TOOLS_READ_BOUND,
        live_resolved_tools_for_session(
            runtime.session_service(),
            target.as_str(),
            session.clone(),
        ),
    )
    .await
    .map_err(|_| FileError::Unavailable)?
    .map_err(|_| FileError::Unavailable)?
    .ok_or(FileError::Unavailable)?;
    if !snapshot
        .tools
        .iter()
        .any(|name| name == crate::file_tools::STAT)
    {
        return Err(FileError::Unsupported.into());
    }
    Ok(session)
}

pub(super) async fn dispatch(
    state: &ConsoleJsonState,
    caller: Caller,
    body: &[u8],
) -> Result<Response, Problem> {
    let FileMessage {
        member,
        expected_member,
        message,
        files,
        operation_id,
    } = serde_json::from_slice(body).map_err(|_| FileError::InvalidRequest)?;
    meerkat_files::operation(&operation_id)?;
    check_peer_files(&files, 0).map_err(|_| FileError::InvalidRequest)?;
    if files.iter().collect::<BTreeSet<_>>().len() != files.len() || member.trim().is_empty() {
        return Err(FileError::InvalidRequest.into());
    }
    if !supported(state) {
        return Err(FileError::Unsupported.into());
    }
    let route = console_send_route_mob(
        state,
        None,
        &NamedMob::from_query(None),
        &caller.auth.audience,
    )
    .await
    .map_err(|_| FileError::Unavailable)?;
    let (identity, principal) = recipient(state, &caller, &member).await?;
    if expected_member.is_some_and(|expected| expected != principal) {
        return Err(FileError::Conflict.into());
    }
    let runtime = runtime(state)?;
    let target = runtime
        .file_member_for_principal(&principal)
        .await
        .map_err(|_| FileError::NotFound)?;
    caller.check(runtime)?;
    check_audience(&caller, &identity)?;
    let request = ConsoleSendRequest {
        identity: identity.clone(),
        content: content(message, &files)?,
        origin: "console.files".to_string(),
        idempotency_key: operation_id,
        handling_mode: None,
        origin_kind: Some(ConsoleTurnOrigin::Operator),
        skill_refs: Vec::new(),
    };
    let mut governance =
        ConsoleSendGovernance::for_request(state, &caller.auth).serving_route(&route);
    let audience = caller.auth.audience.clone();
    let admission = Arc::new(FileAdmission {
        caller,
        runtime: runtime.clone(),
        identity,
        recipient: principal,
        files,
    });
    let session = receiving_session(&admission, &target).await?;
    admission.caller.check(runtime)?;
    check_audience(&admission.caller, &admission.identity)?;
    governance.file_admission = Some(Arc::new(ReceivingSession { admission, session }));
    let path = ConsoleSendPath::of_state(state).of_route(&route);
    let accepted = Box::pin(send_as_admitted_console_caller(
        &path,
        Some(&audience),
        &governance,
        request,
    ))
    .await
    .map_err(refusal)?;
    Ok(Json(accepted).into_response())
}

fn refusal(error: AdmittedConsoleSendError) -> Problem {
    use AdmittedConsoleSendError as E;
    use ConsoleSendError as S;
    match error {
        E::CallerNotCurrent => ConsoleCallerRefusal::NotCurrent.into(),
        E::Send(S::IdempotencyConflict(_)) => FileError::Conflict.into(),
        E::Send(S::InvalidContent(_) | S::InvalidHandlingMode(_) | S::InvalidRequest(_)) => {
            FileError::InvalidRequest.into()
        }
        E::Send(
            S::UnknownIdentity(_)
            | S::AmbiguousIdentity { .. }
            | S::NotAddressable(_)
            | S::Retired(_),
        ) => FileError::NotFound.into(),
        E::Gate(_)
        | E::GovernedForAHostedMob(_)
        | E::Send(S::UnqualifiedPrincipal(_) | S::GovernedRefused(_)) => Problem::FileMessageDenied,
        E::AggregatorUnavailable | E::CandidateLaunch | E::Send(_) => FileError::Unavailable.into(),
    }
}
