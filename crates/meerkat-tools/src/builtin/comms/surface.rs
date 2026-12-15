//! Comms tool surface - provides comms tools as a ToolDispatcher

use async_trait::async_trait;
use meerkat_comms::mcp::tools::{
    AcknowledgedAt, ArrivalAcknowledgeFailure, ArrivalAcknowledgement, ArrivalAcknowledger,
};
use meerkat_comms::{
    CommsExecutionAuthority, Router, RuntimeCommsCommandHandle, ToolContext, TrustedPeersView,
    comms_tool_defs, comms_tool_unavailable_reason, handle_tools_call_typed,
};
use meerkat_core::AgentToolDispatcher;
use meerkat_core::ToolCallArguments;
use meerkat_core::ToolDispatchContext;
use meerkat_core::error::ToolError;
use meerkat_core::types::{ToolCallView, ToolDef, ToolResult};
use meerkat_core::{ToolCallability, ToolCatalogCapabilities, ToolCatalogEntry};
#[cfg(test)]
use serde_json::Value;
use std::sync::Arc;

/// Tool dispatcher that provides comms tools.
///
/// Its comms owner ([`CommsExecutionAuthority`]) attaches each call's typed
/// operation target to the plan it resolves (the one peer a delivery
/// reaches, or the trusted-peer directory) and runs only a plan it resolved
/// for exactly that target. Governed work reaches the handler only when its
/// prepared authorization carries exactly that target, including through a
/// wrapper that forwards this dispatcher's dispatch.
pub struct CommsToolSurface {
    tool_context: ToolContext,
    tool_defs: Arc<[Arc<ToolDef>]>,
    execution_authority: CommsExecutionAuthority,
}

impl CommsToolSurface {
    /// Create a new comms tool surface
    pub fn new(router: Arc<Router>, trusted_peers: TrustedPeersView) -> Self {
        let tool_context = ToolContext {
            router,
            trusted_peers,
            runtime: None,
        };
        let tool_defs: Arc<[Arc<ToolDef>]> = comms_tool_defs().into();
        Self {
            tool_context,
            tool_defs,
            execution_authority: CommsExecutionAuthority::new(),
        }
    }

    pub fn new_with_runtime(
        router: Arc<Router>,
        trusted_peers: TrustedPeersView,
        runtime: Arc<dyn meerkat_core::agent::CommsRuntime>,
    ) -> Self {
        let tool_context = ToolContext {
            router,
            trusted_peers,
            runtime: Some(RuntimeCommsCommandHandle::new(runtime)),
        };
        let tool_defs: Arc<[Arc<ToolDef>]> = comms_tool_defs().into();
        Self {
            tool_context,
            tool_defs,
            execution_authority: CommsExecutionAuthority::new(),
        }
    }

    pub fn new_with_runtime_and_post_commit_hooks(
        router: Arc<Router>,
        trusted_peers: TrustedPeersView,
        runtime: Arc<dyn meerkat_core::agent::CommsRuntime>,
        post_commit_hooks: Arc<meerkat_core::PostCommitHookDispatcher>,
    ) -> Self {
        let tool_context = ToolContext {
            router,
            trusted_peers,
            runtime: Some(
                RuntimeCommsCommandHandle::new(runtime).with_post_commit_hooks(post_commit_hooks),
            ),
        };
        let tool_defs: Arc<[Arc<ToolDef>]> = comms_tool_defs().into();
        Self {
            tool_context,
            tool_defs,
            execution_authority: CommsExecutionAuthority::new(),
        }
    }

    fn callability_for_tool(&self, name: &str) -> ToolCallability {
        comms_tool_unavailable_reason(&self.tool_context, name)
            .map_or_else(ToolCallability::callable, ToolCallability::unavailable)
    }

    /// Attach the session's acknowledgement authority, which makes
    /// `acknowledge_arrival` callable. It rides on the runtime command
    /// handle: a surface built without a runtime has nowhere to hold it and
    /// stays as it is, with the tool unavailable.
    #[must_use]
    pub fn with_arrival_acknowledger(
        mut self,
        arrival_acknowledger: Arc<dyn ArrivalAcknowledger>,
    ) -> Self {
        self.tool_context.runtime = self
            .tool_context
            .runtime
            .take()
            .map(|runtime| runtime.with_arrival_acknowledger(arrival_acknowledger));
        self
    }

    /// Usage instructions for comms tools to be added to the system prompt
    pub fn usage_instructions() -> &'static str {
        r#"# Inter-agent Communication

You can communicate with other agents using these tools:

- **send_message**: Send a message to a peer. Always include `handling_mode` - use `"queue"` for normal collaboration and `"steer"` only for urgent preemption.
- **reply_to_peer**: Reply to the peer whose message triggered the current turn. Pre-addressed - no peer_id needed. Always include `handling_mode`. If several peer messages arrived this turn, set `reply_to` to one of the delivery ids listed by the ambiguity error.
- **send_request**: Use only for a structured request (intent + params) needing a correlated response. Always include `handling_mode`.
- **send_response**: Reply to a previous request using its ID.
- **peers**: Verify the trusted peer's canonical peer_id and allowed send kind before addressing a send. Reuse a current lookup. Refresh it if the roster changes or the target is uncertain. Never guess from a name.
- **acknowledge_arrival**: Record a requested or required receipt once by its `Delivery ID`. Read and acknowledge an urgent operator notice before other work. It sends nothing to the sender and starts no work. Offered only where the host lets this session acknowledge.
- **send_status**: Read what became of something you sent, by the `envelope_id` its send returned: still queued at the peer (and for how long), taken by a run, finished, failed, or ended without a run. It is a read of your own send and sends the peer nothing.

An FYI, routine status update or receipt needs no reply or acknowledgement by default. Honor explicit assignments, handoffs and required acknowledgements within your authority. Use `reply_to_peer` when an answer is needed and `send_message` for a result, material change or concrete blocker. Answer a typed peer request with `send_response`, never `acknowledge_arrival`.

Check `send_status` only when delivery affects a decision. Avoid polling or asking peers if they saw a message. Delivery, acknowledgement and silence do not establish ownership, completion or consent. Obtain any required approval explicitly before acting.

A tool named here that your tool list does not show is not available to you: do not call it. A call your policy refuses stays refused: do not retry it; say in your reply what you could not do."#
    }
}

/// The acknowledgement authority of one runtime-backed session, as the comms
/// tools' port ([`ArrivalAcknowledger`]).
///
/// It wraps the session's own authority
/// ([`meerkat_runtime::SessionArrivalAcknowledger`]), which is bound to that
/// session and can name no other. The id goes to the session as the agent
/// wrote it; what it names is the session's to say. The session's answer and
/// its failures are translated to the port's closed vocabulary here and
/// nowhere else, and no runtime error text reaches the agent.
pub struct RuntimeArrivalAcknowledger {
    session: meerkat_runtime::SessionArrivalAcknowledger,
}

impl RuntimeArrivalAcknowledger {
    pub fn new(session: meerkat_runtime::SessionArrivalAcknowledger) -> Self {
        Self { session }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl ArrivalAcknowledger for RuntimeArrivalAcknowledger {
    async fn acknowledge(
        &self,
        shown_id: &str,
    ) -> Result<ArrivalAcknowledgement, ArrivalAcknowledgeFailure> {
        match self.session.acknowledge(shown_id).await {
            Ok(answer) => arrival_acknowledgement(answer).inspect_err(|failure| {
                tracing::warn!(
                    session_id = %self.session.session_id(),
                    code = failure.code(),
                    "the session gave an acknowledgement answer this build does not know"
                );
            }),
            Err(error) => {
                let failure = arrival_acknowledge_failure(&error);
                // The agent reads the code alone; the host's log keeps why.
                tracing::warn!(
                    session_id = %self.session.session_id(),
                    code = failure.code(),
                    %error,
                    "the session could not answer an arrival acknowledgement"
                );
                Err(failure)
            }
        }
    }
}

/// The port's answer for the session's answer. The time is the session's
/// record, rendered in UTC as RFC 3339, with a sub-second part where the
/// record has one.
///
/// # Errors
/// `RecordFailed` for an answer this build does not know: both enums can
/// grow, and such an answer may stand for a record this build cannot report.
/// It is never read as an acknowledgement, and never as an answer whose text
/// says nothing was recorded.
fn arrival_acknowledgement(
    answer: meerkat_runtime::ShownArrivalAcknowledgement,
) -> Result<ArrivalAcknowledgement, ArrivalAcknowledgeFailure> {
    use meerkat_runtime::InputAcknowledgement;
    use meerkat_runtime::ShownArrivalAcknowledgement as Shown;
    let at = |time: chrono::DateTime<chrono::Utc>| {
        AcknowledgedAt::new(time.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true))
    };
    Ok(match answer {
        Shown::Answered(InputAcknowledgement::Acknowledged {
            acknowledged_at, ..
        }) => ArrivalAcknowledgement::Acknowledged {
            at: at(acknowledged_at),
        },
        Shown::Answered(InputAcknowledgement::AlreadyAcknowledged {
            acknowledged_at, ..
        }) => ArrivalAcknowledgement::AlreadyAcknowledged {
            at: at(acknowledged_at),
        },
        Shown::Answered(InputAcknowledgement::NotTold { .. }) => ArrivalAcknowledgement::NotTold,
        Shown::Answered(InputAcknowledgement::Closed { .. }) => ArrivalAcknowledgement::Closed,
        Shown::Ambiguous => ArrivalAcknowledgement::Ambiguous,
        Shown::NoSuchArrival => ArrivalAcknowledgement::NoSuchArrival,
        _ => return Err(ArrivalAcknowledgeFailure::RecordFailed),
    })
}

/// The port's failure for a runtime error: which of the two things the
/// session can say about itself.
///
/// `SessionNotReady`: the session's runtime is not serving, is stopping or
/// being unregistered, is served elsewhere, asks its caller to back off, or
/// no longer holds what the call read. Nothing was recorded and a later
/// call may succeed.
///
/// `RecordFailed`: everything else, the failed durable commit first
/// (`RecoveryRepairBlocked`). Nothing is known to be recorded, so an error
/// this build cannot place is read as the write that may have failed, never
/// as a session that is merely busy.
fn arrival_acknowledge_failure(
    error: &meerkat_runtime::RuntimeDriverError,
) -> ArrivalAcknowledgeFailure {
    use meerkat_runtime::RuntimeDriverError as E;
    match error {
        E::NotReady { .. }
        | E::NotFound { .. }
        | E::Destroyed
        | E::ServedElsewhere { .. }
        | E::HostingUnavailable { .. }
        | E::UnregisterInProgress { .. }
        | E::RuntimeStopInProgress { .. }
        | E::RuntimeTerminalPublicationInProgress { .. }
        | E::RecoveryBackoff { .. }
        | E::StaleAuthority { .. } => ArrivalAcknowledgeFailure::SessionNotReady,
        _ => ArrivalAcknowledgeFailure::RecordFailed,
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for CommsToolSurface {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.tool_catalog()
            .iter()
            .filter(|entry| entry.currently_callable())
            .map(|entry| Arc::clone(&entry.tool))
            .collect::<Vec<_>>()
            .into()
    }

    /// `peers` is a roster read and `send_status` a read of the session's own
    /// send. `acknowledge_arrival` delivers nothing and writes one fact of
    /// this session, its record of the arrival. Every other comms tool
    /// delivers a message to another agent, which is a mutation of state
    /// outside this session.
    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        if !self.tool_defs.iter().any(|tool| tool.name == tool_name) {
            return meerkat_core::ToolMutationClass::Unknown;
        }
        match tool_name {
            "peers" | "send_status" => meerkat_core::ToolMutationClass::ReadOnly,
            _ => meerkat_core::ToolMutationClass::Mutating,
        }
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
        if self.tool_defs.iter().any(|tool| tool.name == tool_name) {
            meerkat_core::LiveBridgeEffectKind::Comms
        } else {
            meerkat_core::LiveBridgeEffectKind::ExternalIo
        }
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.tool_defs
            .iter()
            .map(|tool| {
                ToolCatalogEntry::session_inline_with_callability(
                    Arc::clone(tool),
                    self.callability_for_tool(&tool.name),
                )
            })
            .collect::<Vec<_>>()
            .into()
    }

    /// Every comms plan carries the call's typed operation target from the
    /// comms owner: the one peer a delivery reaches, or the trusted-peer
    /// directory.
    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        dispatch_context: &ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        if !self.tool_defs.iter().any(|tool| tool.name == call.name) {
            return Err(meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            });
        }
        self.execution_authority.resolve_plan(
            &self.tool_context,
            call,
            self.execution_binding_fingerprint(call.name)?,
            dispatch_context,
            resolution_context,
        )
    }

    /// A resolved plan runs only when the comms owner resolved it for
    /// exactly this call's current target and binding.
    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, ToolError> {
        if !self.tool_defs.iter().any(|tool| tool.name == call.name) {
            return Err(ToolError::NotFound {
                name: call.name.to_string(),
            });
        }
        if plan.mode() != meerkat_core::ToolExecutionMode::Fast {
            return Err(ToolError::unavailable(
                call.name,
                meerkat_core::ToolUnavailableReason::ExecutionModeOwnerUnavailable,
            ));
        }
        let binding = self
            .execution_binding_fingerprint(call.name)
            .map_err(ToolError::from)?;
        if !self
            .execution_authority
            .resolved(call, &binding, context, plan)
        {
            return Err(ToolError::unavailable(
                call.name,
                meerkat_core::ToolUnavailableReason::ExecutionOwnerChanged,
            ));
        }
        self.dispatch_with_context(call, context).await
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, ToolError> {
        self.dispatch_with_context(call, &ToolDispatchContext::default())
            .await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, ToolError> {
        let is_comms = self.tool_defs.iter().any(|t| t.name == call.name);
        if !is_comms {
            return Err(ToolError::NotFound {
                name: call.name.to_string(),
            });
        }
        if let Some(reason) = self.callability_for_tool(call.name).unavailable_reason() {
            return Err(ToolError::unavailable(call.name, reason));
        }

        let args = ToolCallArguments::from_raw_json(call.args)
            .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
        CommsExecutionAuthority::require_authorized_target(call, args.as_value(), context)?;
        let result =
            handle_tools_call_typed(&self.tool_context, call.name, args.as_value(), context)
                .await
                .map_err(|error| error.into_tool_error(call.name))?;
        Ok(ToolResult::new(call.id.to_string(), result.to_string(), false).into())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use meerkat_comms::{CommsConfig, Keypair};
    use meerkat_core::ToolUnavailableReason;

    fn make_keypair() -> Keypair {
        Keypair::generate()
    }

    #[test]
    fn comms_tool_names_match_the_tool_definitions() {
        let defined: Vec<String> = comms_tool_defs()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert_eq!(defined, crate::builtin::COMMS_TOOL_NAMES);
    }

    /// What a stock text that names comms tools tells a session whose tool
    /// list does not show one of them, or whose policy refuses a call. The
    /// three comms skills of `meerkat-comms` (`mob-communication`,
    /// `mob-communication-core` and `multi-agent-comms`) carry the same
    /// sentence.
    const MISSING_TOOL_RULE: &str = "A tool named here that your tool list does not show is not \
         available to you: do not call it. A call your policy refuses stays refused: do not \
         retry it; say in your reply what you could not do.";

    /// The words the usage text puts in backticks that are no tool: the
    /// arguments and values of the comms tools it describes.
    const USAGE_TEXT_ARGUMENT_WORDS: [&str; 6] = [
        "handling_mode",
        "\"queue\"",
        "\"steer\"",
        "reply_to",
        "Delivery ID",
        "envelope_id",
    ];

    /// The usage text's bullets: the tool each `- **name**:` line names, and
    /// what the line says of it.
    fn usage_text_bullets() -> Vec<(&'static str, &'static str)> {
        CommsToolSurface::usage_instructions()
            .lines()
            .filter_map(|line| line.strip_prefix("- **")?.split_once("**:"))
            .collect()
    }

    /// The usage text held against the comms tools: one bullet for each tool
    /// of the family, in the family's order, and every word in backticks is
    /// one of those tools or one of the argument words above. A tool the
    /// family does not have fails here, in a bullet or in the prose.
    #[test]
    fn the_usage_text_names_the_comms_tools_and_no_other() {
        let bulleted: Vec<&str> = usage_text_bullets()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(bulleted, crate::builtin::COMMS_TOOL_NAMES);

        for word in CommsToolSurface::usage_instructions()
            .split('`')
            .skip(1)
            .step_by(2)
        {
            assert!(
                crate::builtin::COMMS_TOOL_NAMES.contains(&word)
                    || USAGE_TEXT_ARGUMENT_WORDS.contains(&word),
                "the usage text puts {word:?} in backticks: it is no comms tool and no known \
                 argument word"
            );
        }
    }

    #[test]
    fn usage_distinguishes_routine_updates_from_required_actions() {
        let text = CommsToolSurface::usage_instructions();
        for rule in [
            "trusted peer's canonical peer_id",
            "Reuse a current lookup",
            "Refresh it if the roster changes or the target is uncertain",
            "An FYI, routine status update or receipt needs no reply or acknowledgement by default",
            "Honor explicit assignments, handoffs and required acknowledgements",
            "Read and acknowledge an urgent operator notice before other work",
            "Answer a typed peer request with `send_response`, never `acknowledge_arrival`",
            "Avoid polling",
            "do not establish ownership, completion or consent",
            "Obtain any required approval explicitly before acting",
        ] {
            assert!(text.contains(rule), "missing guidance: {rule}");
        }
    }

    /// The usage text held against the tools offered: the text goes to every
    /// session a build composes comms for, and such a surface (a runtime, and
    /// a session's authority only where its host attaches one) does not
    /// offer every tool. A tool it may not offer says so in its own bullet,
    /// and no other bullet claims a condition.
    #[test]
    fn a_tool_the_composed_surface_may_not_offer_states_its_condition_in_its_bullet() {
        let (router, trusted_peers) = make_tool_context();
        let composed = CommsToolSurface::new_with_runtime(router, trusted_peers, quiet_runtime());
        let offers = offered(&composed);
        let conditional: Vec<&str> = crate::builtin::COMMS_TOOL_NAMES
            .iter()
            .copied()
            .filter(|name| !offers.iter().any(|tool| tool == name))
            .collect();
        assert_eq!(
            conditional,
            ["acknowledge_arrival"],
            "the tools a surface with a runtime and no session authority does not offer"
        );
        for (name, says) in usage_text_bullets() {
            assert_eq!(
                says.contains("Offered only where"),
                conditional.contains(&name),
                "the bullet of {name} and whether the tool is offered only under a condition"
            );
        }
    }

    /// A session's allow and deny lists hide tools the text names, and a
    /// read-only profile refuses their calls: the text says what that means.
    #[test]
    fn the_usage_text_says_what_a_missing_tool_or_a_refused_call_means() {
        assert!(
            CommsToolSurface::usage_instructions().contains(MISSING_TOOL_RULE),
            "the usage text must say what a tool that is not offered, or a refused call, means"
        );
    }

    /// The session's answers reach the port one to one, the time as RFC 3339
    /// in UTC, and nothing of the input they are about.
    #[test]
    fn the_sessions_answers_reach_the_port_one_to_one() {
        use chrono::TimeZone;
        use meerkat_runtime::InputAcknowledgement;
        use meerkat_runtime::ShownArrivalAcknowledgement as Shown;

        let input_id = meerkat_core::lifecycle::InputId::new();
        let whole = chrono::Utc
            .with_ymd_and_hms(2026, 11, 30, 18, 4, 5)
            .single()
            .expect("a valid time");
        let with_millis = whole + chrono::Duration::milliseconds(250);
        for (answer, expected) in [
            (
                Shown::Answered(InputAcknowledgement::Acknowledged {
                    input_id: input_id.clone(),
                    acknowledged_at: whole,
                }),
                ArrivalAcknowledgement::Acknowledged {
                    at: AcknowledgedAt::new("2026-11-30T18:04:05Z"),
                },
            ),
            (
                Shown::Answered(InputAcknowledgement::AlreadyAcknowledged {
                    input_id: input_id.clone(),
                    acknowledged_at: with_millis,
                }),
                ArrivalAcknowledgement::AlreadyAcknowledged {
                    at: AcknowledgedAt::new("2026-11-30T18:04:05.250Z"),
                },
            ),
            (
                Shown::Answered(InputAcknowledgement::NotTold {
                    input_id: input_id.clone(),
                }),
                ArrivalAcknowledgement::NotTold,
            ),
            (
                Shown::Answered(InputAcknowledgement::Closed { input_id }),
                ArrivalAcknowledgement::Closed,
            ),
            (Shown::Ambiguous, ArrivalAcknowledgement::Ambiguous),
            (Shown::NoSuchArrival, ArrivalAcknowledgement::NoSuchArrival),
        ] {
            assert_eq!(
                arrival_acknowledgement(answer.clone()),
                Ok(expected),
                "{answer:?}"
            );
        }
    }

    /// A runtime error is one of the port's two failures, by what it says of
    /// the session: not serving or stopping reads `session_not_ready`; the
    /// failed commit, and every error this build cannot place, reads
    /// `record_failed`.
    #[test]
    fn runtime_errors_reach_the_port_as_one_of_two_failures() {
        use meerkat_runtime::RuntimeDriverError as E;
        let runtime_id = || meerkat_runtime::LogicalRuntimeId("session-runtime".to_string());
        for error in [
            E::NotReady {
                state: meerkat_runtime::RuntimeState::Destroyed,
            },
            E::NotFound {
                runtime_id: runtime_id(),
            },
            E::Destroyed,
            E::ServedElsewhere {
                session_id: meerkat_core::SessionId::new(),
            },
            E::HostingUnavailable {
                session_id: meerkat_core::SessionId::new(),
            },
            E::UnregisterInProgress {
                runtime_id: runtime_id(),
            },
            E::RuntimeStopInProgress {
                runtime_id: runtime_id(),
            },
            E::RuntimeTerminalPublicationInProgress {
                runtime_id: runtime_id(),
            },
            E::RecoveryBackoff {
                reason: "observation unavailable".to_string(),
            },
            E::StaleAuthority {
                reason: "another owner wrote the row".to_string(),
            },
        ] {
            assert_eq!(
                arrival_acknowledge_failure(&error),
                ArrivalAcknowledgeFailure::SessionNotReady,
                "{error}"
            );
        }
        for error in [
            E::RecoveryRepairBlocked {
                evidence_digest: None,
                reason: "the durable commit failed".to_string(),
            },
            E::RecoveryCorruption {
                reason: "row unreadable".to_string(),
            },
            E::Internal("owned acknowledgement ended without a result".to_string()),
            E::ValidationFailed {
                reason: "not a failure this call can meet".to_string(),
            },
        ] {
            assert_eq!(
                arrival_acknowledge_failure(&error),
                ArrivalAcknowledgeFailure::RecordFailed,
                "{error}"
            );
        }
    }

    struct QuietRuntime(Arc<tokio::sync::Notify>);

    #[async_trait]
    impl meerkat_core::agent::CommsRuntime for QuietRuntime {
        fn inbox_notify(&self) -> Arc<tokio::sync::Notify> {
            Arc::clone(&self.0)
        }
    }

    fn quiet_runtime() -> Arc<dyn meerkat_core::agent::CommsRuntime> {
        Arc::new(QuietRuntime(Arc::new(tokio::sync::Notify::new())))
    }

    fn offered(surface: &CommsToolSurface) -> Vec<String> {
        surface
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect()
    }

    /// The tool is offered by a surface that holds a session's authority,
    /// read from the runtime bindings a machine prepared for that session,
    /// and by no other: not without a runtime, and not with a runtime alone.
    /// Through the tool, an id that names nothing in the session reads as no
    /// acknowledgeable arrival; once the session's machine is gone the call
    /// fails with the port's code and no runtime text.
    #[tokio::test]
    async fn a_surface_with_the_sessions_authority_offers_the_tool_and_answers_through_it() {
        let (router, trusted_peers) = make_tool_context();
        let bare = CommsToolSurface::new(Arc::clone(&router), trusted_peers.clone());
        assert!(!offered(&bare).contains(&"acknowledge_arrival".to_string()));
        let runtime_only = CommsToolSurface::new_with_runtime(
            Arc::clone(&router),
            trusted_peers.clone(),
            quiet_runtime(),
        );
        assert!(
            !offered(&runtime_only).contains(&"acknowledge_arrival".to_string()),
            "a runtime alone attaches no authority"
        );

        let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
        let session_id = meerkat_core::SessionId::new();
        let bindings = machine
            .prepare_bindings(session_id.clone())
            .await
            .expect("the machine prepares bindings for its session");
        let session = meerkat_runtime::session_arrival_acknowledger(&bindings)
            .expect("machine-prepared bindings carry the session's authority");
        assert_eq!(session.session_id(), &session_id);
        let surface = CommsToolSurface::new_with_runtime(router, trusted_peers, quiet_runtime())
            .with_arrival_acknowledger(Arc::new(RuntimeArrivalAcknowledger::new(session)));
        assert!(
            offered(&surface).contains(&"acknowledge_arrival".to_string()),
            "{:?}",
            offered(&surface)
        );

        let shown = uuid::Uuid::new_v4().to_string();
        let args = raw_args(serde_json::json!({ "delivery_id": shown }));
        let call = ToolCallView {
            id: "acknowledge-1",
            name: "acknowledge_arrival",
            args: &args,
        };
        let outcome = surface
            .dispatch(call)
            .await
            .expect("the session answers an id that names nothing");
        let answer: Value =
            serde_json::from_str(&outcome.result.text_content()).expect("a JSON answer");
        assert_eq!(
            answer,
            serde_json::json!({ "kind": "no_acknowledgeable_arrival", "delivery_id": shown })
        );

        drop(bindings);
        drop(Arc::into_inner(machine).expect("the row holds the only machine handle"));
        let result = surface.dispatch(call).await;
        assert!(
            matches!(
                &result,
                Err(ToolError::ExecutionFailed { message })
                    if message == "acknowledgement_failed: session_not_ready"
            ),
            "an authority whose machine is gone says the session is not ready: {result:?}"
        );
    }

    fn make_tool_context() -> (Arc<Router>, TrustedPeersView) {
        let keypair = make_keypair();
        let (_, inbox_sender) = meerkat_comms::Inbox::new_transport_only();
        let router = Arc::new(Router::new(
            keypair,
            CommsConfig::default(),
            inbox_sender,
            true,
        ));
        let trusted_peers = router.trusted_peers_view();
        (router, trusted_peers)
    }

    #[test]
    fn comms_surface_reports_exact_catalog_support() {
        let (router, trusted_peers) = make_tool_context();
        let surface = CommsToolSurface::new(router, trusted_peers);
        assert!(surface.tool_catalog_capabilities().exact_catalog);
        let catalog = surface.tool_catalog();
        assert_eq!(catalog.len(), surface.tool_defs.len());
        assert!(catalog.iter().any(|entry| entry.tool.name == "send_request"
            && entry.callability.unavailable_reason()
                == Some(ToolUnavailableReason::RuntimeCommandAuthorityUnavailable)));
    }

    #[test]
    fn test_comms_tool_surface_trait() {
        let (router, trusted_peers) = make_tool_context();
        let surface = CommsToolSurface::new(router, trusted_peers);
        let tools = surface.tools();
        assert!(!tools.is_empty());
    }

    #[tokio::test]
    async fn test_comms_tool_surface_dispatch_unknown() {
        let (router, trusted_peers) = make_tool_context();
        let surface = CommsToolSurface::new(router, trusted_peers);
        let args_raw = serde_json::value::RawValue::from_string(Value::Null.to_string()).unwrap();
        let call = ToolCallView {
            id: "test-1",
            name: "unknown",
            args: &args_raw,
        };
        let result = surface.dispatch(call).await;
        assert!(matches!(result, Err(ToolError::NotFound { .. })));
    }

    #[test]
    fn test_comms_callability_true_with_trusted_peers() {
        let (_, inbox_sender) = meerkat_comms::Inbox::new_transport_only();
        let router = Arc::new(Router::new(
            make_keypair(),
            CommsConfig::default(),
            inbox_sender,
            true,
        ));
        let trusted_peers = router.trusted_peers_view();
        let surface = CommsToolSurface::new(router, trusted_peers);
        let tools = surface.tools();
        let tool_names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        assert!(tool_names.contains(&"send_message"));
        assert!(tool_names.contains(&"peers"));
        assert!(!tool_names.contains(&"send_request"));
        assert!(!tool_names.contains(&"send_response"));
    }

    #[tokio::test]
    async fn test_comms_tools_remain_visible_without_trusted_peers() {
        let (_, inbox_sender) = meerkat_comms::Inbox::new_transport_only();
        let router = Arc::new(Router::new(
            make_keypair(),
            CommsConfig::default(),
            inbox_sender,
            true,
        ));
        let trusted_peers = router.trusted_peers_view();
        let surface = CommsToolSurface::new(router, trusted_peers);
        let tools = surface.tools();
        let tool_names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        assert!(
            tool_names.contains(&"send_message"),
            "send_message must be advertised before peers appear so live providers can call it after later wiring: {tool_names:?}"
        );
        assert!(
            tool_names.contains(&"peers"),
            "peers must be advertised before peers appear so live providers can discover later wiring: {tool_names:?}"
        );
        assert!(!tool_names.contains(&"send_request"));
        assert!(!tool_names.contains(&"send_response"));

        let args_raw = serde_json::value::RawValue::from_string(Value::Null.to_string()).unwrap();
        let call = ToolCallView {
            id: "test-1",
            name: "send_request",
            args: &args_raw,
        };
        let result = surface.dispatch(call).await;
        assert!(matches!(result, Err(ToolError::Unavailable { .. })));
    }

    #[tokio::test]
    async fn send_request_without_runtime_returns_typed_unavailable_reason() {
        let (router, trusted_peers) = make_tool_context();
        let surface = CommsToolSurface::new(router, trusted_peers);
        let args_raw = serde_json::value::RawValue::from_string(
            serde_json::json!({
                "peer_id": meerkat_core::comms::PeerId::new(),
                "intent": "review",
                "params": {"file": "main.rs"},
                "handling_mode": "steer"
            })
            .to_string(),
        )
        .unwrap();
        let call = ToolCallView {
            id: "test-1",
            name: "send_request",
            args: &args_raw,
        };

        let result = surface.dispatch(call).await;
        assert!(matches!(
            result,
            Err(ToolError::Unavailable {
                reason: ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
                ..
            })
        ));
    }

    fn resolution() -> meerkat_core::ToolExecutionResolutionContext {
        meerkat_core::ToolExecutionResolutionContext::new(
            meerkat_core::ToolDeadlineChain::new(vec![
                meerkat_core::ToolDeadlineContributor::finite(
                    meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                    std::time::Duration::from_mins(10),
                ),
            ])
            .expect("deadline chain"),
        )
    }

    fn raw_args(value: Value) -> Box<serde_json::value::RawValue> {
        serde_json::value::RawValue::from_string(value.to_string()).expect("raw arguments")
    }

    fn send_args(peer: meerkat_core::comms::PeerId) -> Box<serde_json::value::RawValue> {
        raw_args(serde_json::json!({
            "peer_id": peer,
            "body": "hello",
            "handling_mode": "queue",
        }))
    }

    /// The operation targets a resolved plan carries, as their owners
    /// render them.
    fn plan_targets(plan: &meerkat_core::ResolvedToolExecutionPlan) -> Vec<String> {
        plan.owner_witnesses()
            .iter()
            .filter_map(|witness| witness.operation_target())
            .map(|target| format!("{target:?}"))
            .collect()
    }

    /// A delivery's plan names the peer the call is addressed to, and the
    /// roster read's plan names the trusted-peer directory: typed facts an
    /// operation policy owner can map, never the tool name.
    #[test]
    fn comms_plans_carry_their_typed_operation_target() {
        let (router, trusted_peers) = make_tool_context();
        let surface = CommsToolSurface::new(router, trusted_peers);
        let peer = meerkat_core::comms::PeerId::new();
        let args = send_args(peer);
        let plan = surface
            .resolve_execution_plan(
                ToolCallView {
                    id: "send-1",
                    name: "send_message",
                    args: &args,
                },
                &ToolDispatchContext::default(),
                &resolution(),
            )
            .expect("send_message plan");
        let targets = plan_targets(&plan);
        assert_eq!(
            targets.len(),
            1,
            "a delivery plan names exactly one operation target: {targets:?}"
        );
        assert!(
            targets[0].contains(&peer.to_string()),
            "the delivery target names the addressed peer: {targets:?}"
        );

        let empty = raw_args(serde_json::json!({}));
        let plan = surface
            .resolve_execution_plan(
                ToolCallView {
                    id: "peers-1",
                    name: "peers",
                    args: &empty,
                },
                &ToolDispatchContext::default(),
                &resolution(),
            )
            .expect("peers plan");
        assert_eq!(
            plan_targets(&plan).len(),
            1,
            "the roster read names its operation target"
        );
    }

    /// The comms owner revalidates its own target at dispatch: a plan
    /// resolved for one peer never delivers to another.
    #[tokio::test]
    async fn a_plan_resolved_for_one_peer_never_dispatches_to_another() {
        let (router, trusted_peers) = make_tool_context();
        let surface = CommsToolSurface::new(router, trusted_peers);
        let resolved_for = send_args(meerkat_core::comms::PeerId::new());
        let plan = surface
            .resolve_execution_plan(
                ToolCallView {
                    id: "send-1",
                    name: "send_message",
                    args: &resolved_for,
                },
                &ToolDispatchContext::default(),
                &resolution(),
            )
            .expect("send_message plan");
        let other = send_args(meerkat_core::comms::PeerId::new());
        let result = surface
            .dispatch_resolved_with_context(
                ToolCallView {
                    id: "send-1",
                    name: "send_message",
                    args: &other,
                },
                &ToolDispatchContext::default(),
                &plan,
            )
            .await;
        assert!(
            matches!(
                result,
                Err(ToolError::Unavailable {
                    reason: ToolUnavailableReason::ExecutionOwnerChanged,
                    ..
                })
            ),
            "a plan for another peer must not dispatch: {result:?}"
        );

        // The call the plan was resolved for passes the owner's check; the
        // handler's own trust check then refuses the untrusted peer.
        let result = surface
            .dispatch_resolved_with_context(
                ToolCallView {
                    id: "send-1",
                    name: "send_message",
                    args: &resolved_for,
                },
                &ToolDispatchContext::default(),
                &plan,
            )
            .await;
        assert!(
            matches!(
                &result,
                Err(ToolError::ExecutionFailed { message })
                    if message.starts_with("peer_not_found_or_not_trusted")
            ),
            "the resolved call reaches the comms handler: {result:?}"
        );
    }

    /// Bound work that allows every operation at R1, so only the comms
    /// owner's own checks decide.
    struct AllowAll;
    struct Allowed;

    /// The governed refusal these owners give: malformed facts.
    fn is_malformed<T>(result: &Result<T, ToolError>) -> bool {
        matches!(result, Err(ToolError::AuthorizationRefused { refusal })
            if refusal.kind() == meerkat_core::authorization::OperationRefusalKind::MalformedFacts)
    }

    impl meerkat_core::WorkAuthorization for AllowAll {
        fn prepare(
            &self,
            _: &meerkat_core::PreparedAuthorizationBinding,
        ) -> Result<
            Arc<dyn meerkat_core::PreparedOperationAuthorization>,
            meerkat_core::OperationAuthorizationError,
        > {
            Ok(Arc::new(Allowed))
        }
    }

    impl meerkat_core::PreparedOperationAuthorization for Allowed {
        fn review_tier(&self) -> meerkat_core::OperationReviewTier {
            meerkat_core::OperationReviewTier::R1
        }

        fn check_current(
            &self,
            _: &meerkat_core::PreparedAuthorizationBinding,
        ) -> Result<(), meerkat_core::OperationAuthorizationError> {
            Ok(())
        }

        fn spend_at_entry(&self) -> Result<(), meerkat_core::OperationAuthorizationError> {
            Ok(())
        }
    }

    /// An embedder's wrapper that forwards dispatch but resolves its own
    /// plan from its catalog, so the plan carries no operation target.
    struct NaiveWrapper(Arc<dyn AgentToolDispatcher>);

    #[async_trait]
    impl AgentToolDispatcher for NaiveWrapper {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.0.tools()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<meerkat_core::ops::ToolDispatchOutcome, ToolError> {
            self.0.dispatch(call).await
        }

        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &ToolDispatchContext,
        ) -> Result<meerkat_core::ops::ToolDispatchOutcome, ToolError> {
            self.0.dispatch_with_context(call, context).await
        }
    }

    fn governed() -> ToolDispatchContext {
        ToolDispatchContext::default().with_work_authorization(Some(
            meerkat_core::WorkAuthorizationContext::new(
                Arc::new(AllowAll),
                meerkat_core::OperationExecutionScope::Domain,
            ),
        ))
    }

    /// Governed work delivers only when its authorization covered exactly
    /// the peer the delivery reaches. Through a wrapper that resolved its
    /// own target-less plan (which the base lineage would cover), the comms
    /// owner refuses before any delivery; through its own plan the same
    /// governed call reaches the handler.
    #[tokio::test]
    async fn governed_delivery_requires_its_authorized_peer_target() {
        let (router, trusted_peers) = make_tool_context();
        let surface: Arc<dyn AgentToolDispatcher> =
            Arc::new(CommsToolSurface::new(router, trusted_peers));
        let naive: Arc<dyn AgentToolDispatcher> = Arc::new(NaiveWrapper(Arc::clone(&surface)));
        let governed = governed();
        let args = send_args(meerkat_core::comms::PeerId::new());
        let call = ToolCallView {
            id: "send-1",
            name: "send_message",
            args: &args,
        };

        let plan = meerkat_core::agent::resolve_tool_execution_plan_fenced(
            &naive,
            call,
            &governed,
            &resolution(),
        )
        .expect("wrapper plan");
        assert!(
            plan_targets(&plan).is_empty(),
            "the wrapper's plan is target-less"
        );
        let result = meerkat_core::agent::dispatch_tool_execution_plan_fenced(
            &naive, call, &governed, &plan,
        )
        .await;
        assert!(
            is_malformed(&result),
            "a delivery authorized without its peer target must not run: {result:?}"
        );

        let plan = meerkat_core::agent::resolve_tool_execution_plan_fenced(
            &surface,
            call,
            &governed,
            &resolution(),
        )
        .expect("owner plan");
        let result = meerkat_core::agent::dispatch_tool_execution_plan_fenced(
            &surface, call, &governed, &plan,
        )
        .await;
        assert!(
            matches!(
                &result,
                Err(ToolError::ExecutionFailed { message })
                    if message.starts_with("peer_not_found_or_not_trusted")
            ),
            "the owner's own governed plan reaches the handler: {result:?}"
        );
    }

    /// An embedder's wrapper that implements only `tools` and `dispatch`:
    /// its plans carry no target, and it drops the dispatch context before
    /// the comms owner.
    struct ContextDroppingWrapper(Arc<dyn AgentToolDispatcher>);

    #[async_trait]
    impl AgentToolDispatcher for ContextDroppingWrapper {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.0.tools()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<meerkat_core::ops::ToolDispatchOutcome, ToolError> {
            self.0.dispatch(call).await
        }
    }

    /// Governed work through a wrapper that drops the dispatch context
    /// before the comms owner, which then could no longer check it, is
    /// refused at the fenced dispatch: its plan carries no peer target.
    #[tokio::test]
    async fn governed_delivery_through_a_context_dropping_wrapper_is_refused() {
        let (router, trusted_peers) = make_tool_context();
        let wrapper: Arc<dyn AgentToolDispatcher> = Arc::new(ContextDroppingWrapper(Arc::new(
            CommsToolSurface::new(router, trusted_peers),
        )));
        let governed = governed();
        let args = send_args(meerkat_core::comms::PeerId::new());
        let call = ToolCallView {
            id: "send-1",
            name: "send_message",
            args: &args,
        };
        let plan = meerkat_core::agent::resolve_tool_execution_plan_fenced(
            &wrapper,
            call,
            &governed,
            &resolution(),
        )
        .expect("wrapper plan");
        let result = meerkat_core::agent::dispatch_tool_execution_plan_fenced(
            &wrapper, call, &governed, &plan,
        )
        .await;
        assert!(
            is_malformed(&result),
            "a governed delivery through a context-dropping wrapper must not run: {result:?}"
        );
    }

    #[tokio::test]
    async fn non_object_args_are_rejected_as_invalid_arguments() {
        let (router, trusted_peers) = make_tool_context();
        let surface = CommsToolSurface::new(router, trusted_peers);
        // `peers` is callable without runtime authority; non-object args must
        // be rejected at the boundary instead of being coerced to a string Value
        // and forwarded into handle_tools_call_with_context.
        for body in ["\"a string\"", "[1, 2, 3]", "42"] {
            let args_raw = serde_json::value::RawValue::from_string(body.to_string()).unwrap();
            let call = ToolCallView {
                id: "test-1",
                name: "peers",
                args: &args_raw,
            };
            let result = surface.dispatch(call).await;
            assert!(
                matches!(result, Err(ToolError::InvalidArguments { .. })),
                "non-object arg {body:?} must be rejected as InvalidArguments, got {result:?}"
            );
        }
    }
}
