---- MODULE live_context_result_barrier_audit ----
\* Hand-written bounded audit of the live-context result barrier.
\*
\* A delegation result on a channel with a late bootstrap summary is released
\* once the summary has settled, and only then. The summary settles by its
\* provider acknowledgement, or by a failed preparation: a failure is terminal
\* for the channel's one lease, so no summary will arrive for a result to
\* follow, and a result that waited for one waited for the rest of the call
\* (the delegated work ran, its answer reached the text conversation, and the
\* voice kept promising to report back). A failed bootstrap also forgoes its
\* reserved history prefix (ForgoLiveContextBootstrap), after which the rows
\* queued during the call are delivered without a summary. Queued
\* context rows (replays of speech the provider already heard, typed and
\* runtime-work rows) do not hold the result: they wait for a provider turn
\* boundary, so a barrier that waited for them would hold results for as long
\* as the user keeps speaking (Turbo S S99). ObserveLiveContextDeliveryReadiness
\* and the AuthorizeLiveDelegationResultDelivery guard must state the same rule;
\* when they disagreed, the release task spun on refused authorizations.
\*
\* This audit keeps the generated MeerkatMachine model unchanged. A
\* deterministic prefix reaches one experimental channel whose bootstrap
\* summary is in flight behind a queued voiced row, with one delegation
\* whose worker completed and whose result release is authorized. The body
\* explores the summary's ACK cut and delivered resolution, its rejected
\* resolution and its failed preparation, the forgone prefix, the queued row's
\* delivery, result-delivery authorization and readiness observation. Every
\* explored state is checked against every generated invariant plus:
\*   AuditResultFollowsSummary: a result delivery is authorized only once the
\*     summary has settled (acknowledged or failed).
\*   AuditRowFollowsClosedPrefix: the queued row is delivered only once the
\*     reserved prefix is closed (summarized, or forgone after a failure).
\* live_context_result_barrier_audit.sh runs each goal below as the only
\* property and requires TLC to report it violated:
\*   - a result delivery is authorized while a replay is still queued;
\*   - a result delivery is authorized behind a failed summary;
\*   - a failed bootstrap forgoes its reserved prefix;
\*   - the row queued during the call is delivered behind a failed summary.
\*
\* With --mutants it also seeds three defects into a copy of the generated
\* model and requires each outcome: restoring the pre-#1597 tail-drain
\* conjuncts in the result-delivery authorization arms leaves the first goal
\* unreachable, restoring their acknowledgement-only conjunct leaves the
\* second goal unreachable, and dropping the conjunct violates
\* AuditResultFollowsSummary.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* live_context_result_barrier_audit.sh. Run a deeper bound by hand with:
\*   specs/machines/meerkat_machine/live_context_result_barrier_audit.sh 26
EXTENDS model

CONSTANT AuditMaxSteps

AuditSession == "sessionid_1"
AuditRuntime == "runtime_1"
\* Use one generated structural identity without widening this audit's domain.
ASSUME SessionLlmIdentityValuesDeep # {}
AuditIdentity == CHOOSE identity \in SessionLlmIdentityValuesDeep : TRUE
AuditIdentityValues == {AuditIdentity}
AuditChannel == "channel_a"
AuditLease == "lease_1"
AuditDigest == "digest_s"
AuditBootstrap == "append_boot"
AuditInteraction == "interaction_1"
AuditOperation == "operation_1"
AuditTurn == "turn_1"
AuditWorker == "worker_1"
AuditPrefixLength == 18

\* A deterministic prefix reaches a bound experimental channel whose summary
\* is in flight after the user started speaking, with a released delegation
\* result waiting.
AuditPrefix ==
    \/ model_step_count = 0 /\ Initialize
    \/ model_step_count = 1 /\ RegisterSessionIdle(AuditSession, None, {})
    \/ model_step_count = 2 /\ PrepareBindingsIdle(AuditRuntime, 1, Some(1), None, AuditSession, "Session")
    \/ model_step_count = 3 /\ ResolveLiveOpenAdmissionAcceptedAttached(AuditSession, AuditChannel, AuditIdentity, None)
    \/ model_step_count = 4 /\ ResolveLiveExecutionModeAdmissionAttached(AuditSession, AuditChannel, "profile_1", "ClientContext", FALSE, TRUE)
    \/ model_step_count = 5 /\ StageExperimentalLiveExecutionAttached(AuditSession, AuditChannel, AuditRuntime, 1, 1, 0, "pending_a")
    \/ model_step_count = 6 /\ BeginLiveContextPreparationAttached(AuditSession, AuditChannel, AuditLease, 1, AuditRuntime, 1, 1)
    \/ model_step_count = 7 /\ GenerateLiveContextPreparationAttached(AuditSession, AuditChannel, AuditLease)
    \/ model_step_count = 8 /\ RegisterLivePlaybackOwnerAttached(AuditSession, AuditChannel, AuditRuntime, 1, 1, "owner_1", "ready_1", "pending_a")
    \/ model_step_count = 9 /\ RecordLiveWebrtcAnswerAcceptedAndBindExecutionAttached(AuditSession, AuditChannel, 1, AuditRuntime, 1, 1, 0, "activation_a")
    \* A voiced row committed while the summary is pending is queued behind
    \* it above the reserved cursor; queuing it starts the conversation on the
    \* channel, which releases the held late summary.
    \/ model_step_count = 10 /\ EnqueueLiveContextRowAttached(AuditChannel, AuditRuntime, 1, 1, "append_2", 2, "digest_1", "commit_1", "MirrorParentText", "Materializable", "Conversation", "User", None)
    \/ model_step_count = 11 /\ AuthorizeLiveContextBootstrapAppendAttached(AuditSession, AuditChannel, AuditLease, AuditBootstrap, AuditDigest, 1)
    \/ model_step_count = 12 /\ AdmitLiveInteractionDelegationAttached(AuditSession, AuditChannel, AuditRuntime, 1, 1, AuditInteraction, AuditOperation, AuditTurn, TRUE, TRUE, TRUE)
    \/ model_step_count = 13 /\ ReconcileLiveDelegationTranscriptConfirmedAttached(AuditChannel, AuditRuntime, 1, 1, AuditInteraction, AuditOperation, AuditTurn, TRUE, TRUE)
    \/ model_step_count = 14 /\ AuthorizeLiveDelegationWorkerStartAttached(AuditChannel, AuditRuntime, 1, 1, AuditInteraction, AuditOperation, AuditTurn, AuditWorker, "ExistingMember")
    \/ model_step_count = 15 /\ ResolveLiveDelegationWorkerStartAttached(AuditChannel, AuditRuntime, 1, 1, AuditInteraction, AuditOperation, AuditWorker, TRUE)
    \/ model_step_count = 16 /\ RecordLiveDelegationWorkerTerminalAttached(AuditChannel, AuditRuntime, 1, 1, AuditInteraction, AuditOperation, AuditWorker, "Completed")
    \/ model_step_count = 17 /\ AuthorizeLiveDelegationResultReleaseAttached(AuditChannel, AuditRuntime, 1, 1, AuditInteraction, AuditOperation, AuditTurn)

AuditBody ==
    \/ RecordLiveContextBootstrapAckCutAttached(AuditSession, AuditChannel, AuditLease, AuditRuntime, 1, 1, AuditBootstrap, AuditDigest, 1)
    \* The only queued row is above the reserved cursor, so the exact
    \* complement is the whole outbox: for the delivered resolution, for a
    \* resolution that is not an acknowledgement, and for the forgone prefix.
    \/ \E observation \in {"Delivered", "Rejected"} :
        ResolveLiveContextBootstrapAppendAttached(AuditSession, AuditChannel, AuditLease, AuditBootstrap, AuditDigest, 1, observation,
            live_context_queued_session_by_append, live_context_queued_cursor_by_append,
            live_context_queued_digest_by_append, live_context_queued_commit_token_by_append,
            live_context_queued_disposition_by_append, live_context_queued_append_by_cursor)
    \* The summary's producer fails for good (its generation, here).
    \/ FailLiveContextPreparationAttached(AuditSession, AuditChannel, AuditLease, "Generation")
    \/ ForgoLiveContextBootstrapAttached(AuditSession, AuditChannel, AuditLease, 1,
            live_context_queued_session_by_append, live_context_queued_cursor_by_append,
            live_context_queued_digest_by_append, live_context_queued_commit_token_by_append,
            live_context_queued_disposition_by_append, live_context_queued_append_by_cursor)
    \* The row queued during the call, across the closed reserved prefix.
    \/ AuthorizeLiveContextAppendAttached(AuditChannel, AuditRuntime, 1, 1, "append_2", 1, 2)
    \/ \E disposition \in LiveDelegationResultDispositionValues :
        AuthorizeLiveDelegationResultDeliveryAttached(AuditChannel, AuditRuntime, 1, 1, AuditInteraction, AuditOperation, AuditTurn, "result_1", disposition)
    \/ ObserveLiveContextDeliveryReadinessAttached(AuditSession, AuditChannel)

AuditNext ==
    \/ AuditPrefix
    \/ (model_step_count >= AuditPrefixLength /\ AuditBody)

AuditSpec == Init /\ [][AuditNext]_vars

AuditStateConstraint == model_step_count <= AuditMaxSteps

AuditPreparationIs(preparation) ==
    /\ AuditChannel \in DOMAIN live_context_preparation_phase_by_channel
    /\ live_context_preparation_phase_by_channel[AuditChannel] = preparation

AuditAcknowledged == AuditPreparationIs("ProviderAcknowledged")

AuditFailed == AuditPreparationIs("Failed")

\* The context cursor is across the reserved prefix (the reserved cursor is 1).
AuditPrefixCrossed ==
    /\ AuditChannel \in DOMAIN live_context_cursor_by_channel
    /\ live_context_cursor_by_channel[AuditChannel] >= 1

AuditResultAuthorized == AuditOperation \in DOMAIN live_result_delivery_digest_by_operation

\* The row queued during the call left the outbox for the provider.
AuditRowAuthorized == "append_2" \in DOMAIN live_context_pending_channel_by_append

\* Safety: a result delivery is authorized only once the summary has
\* settled: acknowledged, or failed for good.
AuditResultFollowsSummary == AuditResultAuthorized => (AuditAcknowledged \/ AuditFailed)

\* Safety: the queued row is delivered only once the reserved prefix is
\* closed, by the acknowledgement or by a forgone failed bootstrap.
AuditRowFollowsClosedPrefix ==
    AuditRowAuthorized => ((AuditAcknowledged \/ AuditFailed) /\ AuditPrefixCrossed)

\* Goal: a result delivery is authorized while a replay is still queued.
AuditNeverDeliveredWithQueuedReplay ==
    ~(AuditResultAuthorized /\ DOMAIN live_context_queued_append_by_cursor # {})

\* Goal: a result delivery is authorized behind a failed summary.
AuditNeverDeliveredAfterFailedSummary == ~(AuditResultAuthorized /\ AuditFailed)

\* Goal: a failed bootstrap forgoes its reserved prefix.
AuditNeverForgoesFailedPrefix == ~(AuditFailed /\ AuditPrefixCrossed)

\* Goal: the row queued during the call is delivered behind a failed summary.
AuditNeverDeliversRowAfterFailedSummary == ~(AuditRowAuthorized /\ AuditFailed)

\* Prefix reachability probe (run by hand): the prefix completes.
AuditNeverPrefixComplete == model_step_count < AuditPrefixLength
====
