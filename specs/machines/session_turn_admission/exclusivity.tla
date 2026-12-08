---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ProjectTurnAdmission " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClaimTurn " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AbortClaim " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:BeginTurn " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveTurn " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:FinalizeTurn " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RequestInterrupt " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RequestShutdown " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AuthorizeStartTurnDispatch " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AuthorizeCancelAfterBoundary " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveLastStartTurnPublicTerminal " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolvePendingAdmissionDrained " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AuthorizeSessionTeardown " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRuntimeKeepAlive " \o IF ((RuntimeKeepAliveRequestValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveStartTurnDisposition " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (PendingContinuationDispositionValues) # {} /\ (StartTurnExecutionKindValues) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_ProjectTurnAdmissionIdle ==
    /\ phase = "Idle"

GuardEnabled_ProjectTurnAdmissionAdmitted ==
    /\ phase = "Admitted"

GuardEnabled_ProjectTurnAdmissionRunning ==
    /\ phase = "Running"

GuardEnabled_ProjectTurnAdmissionCompleting ==
    /\ phase = "Completing"

GuardEnabled_ProjectTurnAdmissionShuttingDown ==
    /\ phase = "ShuttingDown"

GuardEnabled_ClaimTurn ==
    /\ phase = "Idle"

GuardEnabled_AbortClaim ==
    /\ phase = "Admitted"

GuardEnabled_ClaimTurnShuttingDown ==
    /\ phase = "ShuttingDown"

GuardEnabled_AbortClaimShuttingDown ==
    /\ phase = "ShuttingDown"

GuardEnabled_BeginTurn ==
    /\ phase = "Admitted"

GuardEnabled_BeginTurnShuttingDown ==
    /\ phase = "ShuttingDown"

GuardEnabled_ResolveTurn ==
    /\ phase = "Running"

GuardEnabled_FinalizeTurnToShutdown ==
    /\ phase = "Completing"
    /\ shutdown_pending

GuardEnabled_FinalizeTurnToIdle ==
    /\ phase = "Completing"
    /\ (shutdown_pending = FALSE)

GuardEnabled_RequestInterruptAdmittedFirst ==
    /\ phase = "Admitted"
    /\ (interrupt_pending = FALSE)

GuardEnabled_RequestInterruptAdmittedDuplicate ==
    /\ phase = "Admitted"
    /\ interrupt_pending

GuardEnabled_RequestInterruptRunningFirst ==
    /\ phase = "Running"
    /\ (interrupt_pending = FALSE)

GuardEnabled_RequestInterruptRunningDuplicate ==
    /\ phase = "Running"
    /\ interrupt_pending

GuardEnabled_RequestShutdownImmediateIdle ==
    /\ phase = "Idle"

GuardEnabled_RequestShutdownImmediateAdmitted ==
    /\ phase = "Admitted"

GuardEnabled_RequestShutdownDeferredRunning ==
    /\ phase = "Running"

GuardEnabled_RequestShutdownDeferredCompleting ==
    /\ phase = "Completing"

GuardEnabled_RequestShutdownAlreadyShuttingDown ==
    /\ phase = "ShuttingDown"

GuardEnabled_ResolvePendingAdmissionDrained ==
    /\ phase = "ShuttingDown"
    /\ admission_drain_pending

GuardEnabled_AuthorizeSessionTeardown ==
    /\ phase = "ShuttingDown"
    /\ ((admission_drain_pending = FALSE) /\ (teardown_authorized = FALSE))

GuardEnabled_AuthorizeCancelAfterBoundaryAdmitted ==
    /\ phase = "Admitted"

GuardEnabled_AuthorizeStartTurnDispatchAdmitted ==
    /\ phase = "Admitted"

GuardEnabled_AuthorizeStartTurnDispatchShuttingDown ==
    /\ phase = "ShuttingDown"

GuardEnabled_AuthorizeCancelAfterBoundaryRunning ==
    /\ phase = "Running"

GuardEnabled_ResolveDispositionContentTurn(execution_kind_present, execution_kind) ==
    /\ phase = "Admitted"
    /\ (execution_kind_present /\ (execution_kind = "ContentTurn"))

GuardEnabled_ResolveDispositionResumePendingWithBoundary(execution_kind_present, execution_kind, pending_continuation) ==
    /\ phase = "Admitted"
    /\ (execution_kind_present /\ (execution_kind = "ResumePending") /\ (pending_continuation = "RunPending"))

GuardEnabled_ResolveDispositionResumePendingWithoutBoundary(execution_kind_present, execution_kind, pending_continuation) ==
    /\ phase = "Admitted"
    /\ (execution_kind_present /\ (execution_kind = "ResumePending") /\ (pending_continuation = "NoPendingBoundary"))

GuardEnabled_ResolveDispositionResumeRun(execution_kind_present, execution_kind) ==
    /\ phase = "Admitted"
    /\ (execution_kind_present /\ (execution_kind = "ResumeRun"))

GuardEnabled_ResolveDispositionDirectPrompt(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count) ==
    /\ phase = "Admitted"
    /\ ((execution_kind_present = FALSE) /\ prompt_has_content(prompt_trimmed_text_byte_count, prompt_non_text_block_count))

GuardEnabled_ResolveDispositionDirectPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation) ==
    /\ phase = "Admitted"
    /\ ((execution_kind_present = FALSE) /\ (prompt_has_content(prompt_trimmed_text_byte_count, prompt_non_text_block_count) = FALSE) /\ (pending_continuation = "RunPending"))

GuardEnabled_ResolveDispositionDirectNoPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation) ==
    /\ phase = "Admitted"
    /\ ((execution_kind_present = FALSE) /\ (prompt_has_content(prompt_trimmed_text_byte_count, prompt_non_text_block_count) = FALSE) /\ (pending_continuation = "NoPendingBoundary"))

GuardEnabled_ResolveStartTurnDispositionShuttingDown ==
    /\ phase = "ShuttingDown"

GuardEnabled_ResolveRuntimeKeepAliveEnable(keep_alive_request) ==
    /\ phase = "Admitted"
    /\ (keep_alive_request = "Enable")

GuardEnabled_ResolveRuntimeKeepAliveDisable(keep_alive_request) ==
    /\ phase = "Admitted"
    /\ (keep_alive_request = "Disable")

GuardEnabled_ResolveRuntimeKeepAlivePreserve(keep_alive_request) ==
    /\ phase = "Admitted"
    /\ (keep_alive_request = "Preserve")

GuardEnabled_ResolveRuntimeKeepAliveShuttingDown ==
    /\ phase = "ShuttingDown"

GuardEnabled_ResolveLastStartTurnPublicTerminalNoPendingIdle ==
    /\ phase = "Idle"
    /\ (last_public_terminal = Some("NoPendingBoundary"))

GuardEnabled_ResolveLastStartTurnPublicTerminalNoPendingAdmitted ==
    /\ phase = "Admitted"
    /\ (last_public_terminal = Some("NoPendingBoundary"))

GuardEnabled_ResolveLastStartTurnPublicTerminalNoPendingRunning ==
    /\ phase = "Running"
    /\ (last_public_terminal = Some("NoPendingBoundary"))

GuardEnabled_ResolveLastStartTurnPublicTerminalNoPendingCompleting ==
    /\ phase = "Completing"
    /\ (last_public_terminal = Some("NoPendingBoundary"))

GuardEnabled_ResolveLastStartTurnPublicTerminalNoPendingShuttingDown ==
    /\ phase = "ShuttingDown"
    /\ (last_public_terminal = Some("NoPendingBoundary"))

Checked_ProjectTurnAdmissionIdle ==
    /\ ProjectTurnAdmissionIdle
    /\ ambiguous_transition' = FALSE

Checked_ProjectTurnAdmissionAdmitted ==
    /\ ProjectTurnAdmissionAdmitted
    /\ ambiguous_transition' = FALSE

Checked_ProjectTurnAdmissionRunning ==
    /\ ProjectTurnAdmissionRunning
    /\ ambiguous_transition' = FALSE

Checked_ProjectTurnAdmissionCompleting ==
    /\ ProjectTurnAdmissionCompleting
    /\ ambiguous_transition' = FALSE

Checked_ProjectTurnAdmissionShuttingDown ==
    /\ ProjectTurnAdmissionShuttingDown
    /\ ambiguous_transition' = FALSE

Checked_ClaimTurn ==
    /\ ClaimTurn
    /\ ambiguous_transition' = FALSE

Checked_AbortClaim ==
    /\ AbortClaim
    /\ ambiguous_transition' = FALSE

Checked_ClaimTurnShuttingDown ==
    /\ ClaimTurnShuttingDown
    /\ ambiguous_transition' = FALSE

Checked_AbortClaimShuttingDown ==
    /\ AbortClaimShuttingDown
    /\ ambiguous_transition' = FALSE

Checked_BeginTurn ==
    /\ BeginTurn
    /\ ambiguous_transition' = FALSE

Checked_BeginTurnShuttingDown ==
    /\ BeginTurnShuttingDown
    /\ ambiguous_transition' = FALSE

Checked_ResolveTurn ==
    /\ ResolveTurn
    /\ ambiguous_transition' = FALSE

Checked_FinalizeTurnToShutdown ==
    /\ GuardEnabled_FinalizeTurnToShutdown
    /\ IF ((GuardEnabled_FinalizeTurnToIdle))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinalizeTurnToShutdown
            /\ ambiguous_transition' = FALSE

Checked_FinalizeTurnToIdle ==
    /\ GuardEnabled_FinalizeTurnToIdle
    /\ IF ((GuardEnabled_FinalizeTurnToShutdown))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinalizeTurnToIdle
            /\ ambiguous_transition' = FALSE

Checked_RequestInterruptAdmittedFirst ==
    /\ GuardEnabled_RequestInterruptAdmittedFirst
    /\ IF ((GuardEnabled_RequestInterruptAdmittedDuplicate))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestInterruptAdmittedFirst
            /\ ambiguous_transition' = FALSE

Checked_RequestInterruptAdmittedDuplicate ==
    /\ GuardEnabled_RequestInterruptAdmittedDuplicate
    /\ IF ((GuardEnabled_RequestInterruptAdmittedFirst))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestInterruptAdmittedDuplicate
            /\ ambiguous_transition' = FALSE

Checked_RequestInterruptRunningFirst ==
    /\ GuardEnabled_RequestInterruptRunningFirst
    /\ IF ((GuardEnabled_RequestInterruptRunningDuplicate))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestInterruptRunningFirst
            /\ ambiguous_transition' = FALSE

Checked_RequestInterruptRunningDuplicate ==
    /\ GuardEnabled_RequestInterruptRunningDuplicate
    /\ IF ((GuardEnabled_RequestInterruptRunningFirst))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestInterruptRunningDuplicate
            /\ ambiguous_transition' = FALSE

Checked_RequestShutdownImmediateIdle ==
    /\ RequestShutdownImmediateIdle
    /\ ambiguous_transition' = FALSE

Checked_RequestShutdownImmediateAdmitted ==
    /\ RequestShutdownImmediateAdmitted
    /\ ambiguous_transition' = FALSE

Checked_RequestShutdownDeferredRunning ==
    /\ RequestShutdownDeferredRunning
    /\ ambiguous_transition' = FALSE

Checked_RequestShutdownDeferredCompleting ==
    /\ RequestShutdownDeferredCompleting
    /\ ambiguous_transition' = FALSE

Checked_RequestShutdownAlreadyShuttingDown ==
    /\ RequestShutdownAlreadyShuttingDown
    /\ ambiguous_transition' = FALSE

Checked_ResolvePendingAdmissionDrained ==
    /\ ResolvePendingAdmissionDrained
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeSessionTeardown ==
    /\ AuthorizeSessionTeardown
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeCancelAfterBoundaryAdmitted ==
    /\ AuthorizeCancelAfterBoundaryAdmitted
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeStartTurnDispatchAdmitted ==
    /\ AuthorizeStartTurnDispatchAdmitted
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeStartTurnDispatchShuttingDown ==
    /\ AuthorizeStartTurnDispatchShuttingDown
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeCancelAfterBoundaryRunning ==
    /\ AuthorizeCancelAfterBoundaryRunning
    /\ ambiguous_transition' = FALSE

Checked_ResolveDispositionContentTurn(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation) ==
    /\ GuardEnabled_ResolveDispositionContentTurn(execution_kind_present, execution_kind)
    /\ IF ((GuardEnabled_ResolveDispositionResumePendingWithBoundary(execution_kind_present, execution_kind, pending_continuation)) \/ (GuardEnabled_ResolveDispositionResumePendingWithoutBoundary(execution_kind_present, execution_kind, pending_continuation)) \/ (GuardEnabled_ResolveDispositionResumeRun(execution_kind_present, execution_kind)) \/ (GuardEnabled_ResolveDispositionDirectPrompt(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count)) \/ (GuardEnabled_ResolveDispositionDirectPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)) \/ (GuardEnabled_ResolveDispositionDirectNoPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveDispositionContentTurn(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
            /\ ambiguous_transition' = FALSE

Checked_ResolveDispositionResumePendingWithBoundary(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation) ==
    /\ GuardEnabled_ResolveDispositionResumePendingWithBoundary(execution_kind_present, execution_kind, pending_continuation)
    /\ IF ((GuardEnabled_ResolveDispositionContentTurn(execution_kind_present, execution_kind)) \/ (GuardEnabled_ResolveDispositionResumePendingWithoutBoundary(execution_kind_present, execution_kind, pending_continuation)) \/ (GuardEnabled_ResolveDispositionResumeRun(execution_kind_present, execution_kind)) \/ (GuardEnabled_ResolveDispositionDirectPrompt(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count)) \/ (GuardEnabled_ResolveDispositionDirectPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)) \/ (GuardEnabled_ResolveDispositionDirectNoPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveDispositionResumePendingWithBoundary(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
            /\ ambiguous_transition' = FALSE

Checked_ResolveDispositionResumePendingWithoutBoundary(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation) ==
    /\ GuardEnabled_ResolveDispositionResumePendingWithoutBoundary(execution_kind_present, execution_kind, pending_continuation)
    /\ IF ((GuardEnabled_ResolveDispositionContentTurn(execution_kind_present, execution_kind)) \/ (GuardEnabled_ResolveDispositionResumePendingWithBoundary(execution_kind_present, execution_kind, pending_continuation)) \/ (GuardEnabled_ResolveDispositionResumeRun(execution_kind_present, execution_kind)) \/ (GuardEnabled_ResolveDispositionDirectPrompt(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count)) \/ (GuardEnabled_ResolveDispositionDirectPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)) \/ (GuardEnabled_ResolveDispositionDirectNoPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveDispositionResumePendingWithoutBoundary(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
            /\ ambiguous_transition' = FALSE

Checked_ResolveDispositionResumeRun(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation) ==
    /\ GuardEnabled_ResolveDispositionResumeRun(execution_kind_present, execution_kind)
    /\ IF ((GuardEnabled_ResolveDispositionContentTurn(execution_kind_present, execution_kind)) \/ (GuardEnabled_ResolveDispositionResumePendingWithBoundary(execution_kind_present, execution_kind, pending_continuation)) \/ (GuardEnabled_ResolveDispositionResumePendingWithoutBoundary(execution_kind_present, execution_kind, pending_continuation)) \/ (GuardEnabled_ResolveDispositionDirectPrompt(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count)) \/ (GuardEnabled_ResolveDispositionDirectPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)) \/ (GuardEnabled_ResolveDispositionDirectNoPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveDispositionResumeRun(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
            /\ ambiguous_transition' = FALSE

Checked_ResolveDispositionDirectPrompt(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation) ==
    /\ GuardEnabled_ResolveDispositionDirectPrompt(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count)
    /\ IF ((GuardEnabled_ResolveDispositionContentTurn(execution_kind_present, execution_kind)) \/ (GuardEnabled_ResolveDispositionResumePendingWithBoundary(execution_kind_present, execution_kind, pending_continuation)) \/ (GuardEnabled_ResolveDispositionResumePendingWithoutBoundary(execution_kind_present, execution_kind, pending_continuation)) \/ (GuardEnabled_ResolveDispositionResumeRun(execution_kind_present, execution_kind)) \/ (GuardEnabled_ResolveDispositionDirectPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)) \/ (GuardEnabled_ResolveDispositionDirectNoPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveDispositionDirectPrompt(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
            /\ ambiguous_transition' = FALSE

Checked_ResolveDispositionDirectPending(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation) ==
    /\ GuardEnabled_ResolveDispositionDirectPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
    /\ IF ((GuardEnabled_ResolveDispositionContentTurn(execution_kind_present, execution_kind)) \/ (GuardEnabled_ResolveDispositionResumePendingWithBoundary(execution_kind_present, execution_kind, pending_continuation)) \/ (GuardEnabled_ResolveDispositionResumePendingWithoutBoundary(execution_kind_present, execution_kind, pending_continuation)) \/ (GuardEnabled_ResolveDispositionResumeRun(execution_kind_present, execution_kind)) \/ (GuardEnabled_ResolveDispositionDirectPrompt(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count)) \/ (GuardEnabled_ResolveDispositionDirectNoPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveDispositionDirectPending(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
            /\ ambiguous_transition' = FALSE

Checked_ResolveDispositionDirectNoPending(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation) ==
    /\ GuardEnabled_ResolveDispositionDirectNoPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
    /\ IF ((GuardEnabled_ResolveDispositionContentTurn(execution_kind_present, execution_kind)) \/ (GuardEnabled_ResolveDispositionResumePendingWithBoundary(execution_kind_present, execution_kind, pending_continuation)) \/ (GuardEnabled_ResolveDispositionResumePendingWithoutBoundary(execution_kind_present, execution_kind, pending_continuation)) \/ (GuardEnabled_ResolveDispositionResumeRun(execution_kind_present, execution_kind)) \/ (GuardEnabled_ResolveDispositionDirectPrompt(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count)) \/ (GuardEnabled_ResolveDispositionDirectPending(execution_kind_present, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveDispositionDirectNoPending(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
            /\ ambiguous_transition' = FALSE

Checked_ResolveStartTurnDispositionShuttingDown(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation) ==
    /\ ResolveStartTurnDispositionShuttingDown(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
    /\ ambiguous_transition' = FALSE

Checked_ResolveRuntimeKeepAliveEnable(keep_alive_request) ==
    /\ GuardEnabled_ResolveRuntimeKeepAliveEnable(keep_alive_request)
    /\ IF ((GuardEnabled_ResolveRuntimeKeepAliveDisable(keep_alive_request)) \/ (GuardEnabled_ResolveRuntimeKeepAlivePreserve(keep_alive_request)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRuntimeKeepAliveEnable(keep_alive_request)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRuntimeKeepAliveDisable(keep_alive_request) ==
    /\ GuardEnabled_ResolveRuntimeKeepAliveDisable(keep_alive_request)
    /\ IF ((GuardEnabled_ResolveRuntimeKeepAliveEnable(keep_alive_request)) \/ (GuardEnabled_ResolveRuntimeKeepAlivePreserve(keep_alive_request)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRuntimeKeepAliveDisable(keep_alive_request)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRuntimeKeepAlivePreserve(keep_alive_request) ==
    /\ GuardEnabled_ResolveRuntimeKeepAlivePreserve(keep_alive_request)
    /\ IF ((GuardEnabled_ResolveRuntimeKeepAliveEnable(keep_alive_request)) \/ (GuardEnabled_ResolveRuntimeKeepAliveDisable(keep_alive_request)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRuntimeKeepAlivePreserve(keep_alive_request)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRuntimeKeepAliveShuttingDown(keep_alive_request) ==
    /\ ResolveRuntimeKeepAliveShuttingDown(keep_alive_request)
    /\ ambiguous_transition' = FALSE

Checked_ResolveLastStartTurnPublicTerminalNoPendingIdle ==
    /\ ResolveLastStartTurnPublicTerminalNoPendingIdle
    /\ ambiguous_transition' = FALSE

Checked_ResolveLastStartTurnPublicTerminalNoPendingAdmitted ==
    /\ ResolveLastStartTurnPublicTerminalNoPendingAdmitted
    /\ ambiguous_transition' = FALSE

Checked_ResolveLastStartTurnPublicTerminalNoPendingRunning ==
    /\ ResolveLastStartTurnPublicTerminalNoPendingRunning
    /\ ambiguous_transition' = FALSE

Checked_ResolveLastStartTurnPublicTerminalNoPendingCompleting ==
    /\ ResolveLastStartTurnPublicTerminalNoPendingCompleting
    /\ ambiguous_transition' = FALSE

Checked_ResolveLastStartTurnPublicTerminalNoPendingShuttingDown ==
    /\ ResolveLastStartTurnPublicTerminalNoPendingShuttingDown
    /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ Checked_ProjectTurnAdmissionIdle
    \/ Checked_ProjectTurnAdmissionAdmitted
    \/ Checked_ProjectTurnAdmissionRunning
    \/ Checked_ProjectTurnAdmissionCompleting
    \/ Checked_ProjectTurnAdmissionShuttingDown
    \/ Checked_ClaimTurn
    \/ Checked_AbortClaim
    \/ Checked_ClaimTurnShuttingDown
    \/ Checked_AbortClaimShuttingDown
    \/ Checked_BeginTurn
    \/ Checked_BeginTurnShuttingDown
    \/ Checked_ResolveTurn
    \/ Checked_FinalizeTurnToShutdown
    \/ Checked_FinalizeTurnToIdle
    \/ Checked_RequestInterruptAdmittedFirst
    \/ Checked_RequestInterruptAdmittedDuplicate
    \/ Checked_RequestInterruptRunningFirst
    \/ Checked_RequestInterruptRunningDuplicate
    \/ Checked_RequestShutdownImmediateIdle
    \/ Checked_RequestShutdownImmediateAdmitted
    \/ Checked_RequestShutdownDeferredRunning
    \/ Checked_RequestShutdownDeferredCompleting
    \/ Checked_RequestShutdownAlreadyShuttingDown
    \/ Checked_ResolvePendingAdmissionDrained
    \/ Checked_AuthorizeSessionTeardown
    \/ Checked_AuthorizeCancelAfterBoundaryAdmitted
    \/ Checked_AuthorizeStartTurnDispatchAdmitted
    \/ Checked_AuthorizeStartTurnDispatchShuttingDown
    \/ Checked_AuthorizeCancelAfterBoundaryRunning
    \/ (phase = "Admitted") /\ \E execution_kind \in StartTurnExecutionKindValues : \E prompt_trimmed_text_byte_count \in 0..2 : \E prompt_non_text_block_count \in 0..2 : \E pending_continuation \in PendingContinuationDispositionValues : Checked_ResolveDispositionContentTurn(TRUE, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
    \/ (phase = "Admitted") /\ \E execution_kind \in StartTurnExecutionKindValues : \E prompt_trimmed_text_byte_count \in 0..2 : \E prompt_non_text_block_count \in 0..2 : \E pending_continuation \in PendingContinuationDispositionValues : Checked_ResolveDispositionResumePendingWithBoundary(TRUE, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
    \/ (phase = "Admitted") /\ \E execution_kind \in StartTurnExecutionKindValues : \E prompt_trimmed_text_byte_count \in 0..2 : \E prompt_non_text_block_count \in 0..2 : \E pending_continuation \in PendingContinuationDispositionValues : Checked_ResolveDispositionResumePendingWithoutBoundary(TRUE, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
    \/ (phase = "Admitted") /\ \E execution_kind \in StartTurnExecutionKindValues : \E prompt_trimmed_text_byte_count \in 0..2 : \E prompt_non_text_block_count \in 0..2 : \E pending_continuation \in PendingContinuationDispositionValues : Checked_ResolveDispositionResumeRun(TRUE, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
    \/ (phase = "Admitted") /\ \E execution_kind \in StartTurnExecutionKindValues : \E prompt_trimmed_text_byte_count \in 0..2 : \E prompt_non_text_block_count \in 0..2 : \E pending_continuation \in PendingContinuationDispositionValues : Checked_ResolveDispositionDirectPrompt(FALSE, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
    \/ (phase = "Admitted") /\ \E execution_kind \in StartTurnExecutionKindValues : \E prompt_trimmed_text_byte_count \in 0..2 : \E prompt_non_text_block_count \in 0..2 : \E pending_continuation \in PendingContinuationDispositionValues : Checked_ResolveDispositionDirectPending(FALSE, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
    \/ (phase = "Admitted") /\ \E execution_kind \in StartTurnExecutionKindValues : \E prompt_trimmed_text_byte_count \in 0..2 : \E prompt_non_text_block_count \in 0..2 : \E pending_continuation \in PendingContinuationDispositionValues : Checked_ResolveDispositionDirectNoPending(FALSE, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
    \/ (phase = "ShuttingDown") /\ \E execution_kind_present \in BOOLEAN : \E execution_kind \in StartTurnExecutionKindValues : \E prompt_trimmed_text_byte_count \in 0..2 : \E prompt_non_text_block_count \in 0..2 : \E pending_continuation \in PendingContinuationDispositionValues : Checked_ResolveStartTurnDispositionShuttingDown(execution_kind_present, execution_kind, prompt_trimmed_text_byte_count, prompt_non_text_block_count, pending_continuation)
    \/ (phase = "Admitted") /\ \E keep_alive_request \in RuntimeKeepAliveRequestValues : Checked_ResolveRuntimeKeepAliveEnable(keep_alive_request)
    \/ (phase = "Admitted") /\ \E keep_alive_request \in RuntimeKeepAliveRequestValues : Checked_ResolveRuntimeKeepAliveDisable(keep_alive_request)
    \/ (phase = "Admitted") /\ \E keep_alive_request \in RuntimeKeepAliveRequestValues : Checked_ResolveRuntimeKeepAlivePreserve(keep_alive_request)
    \/ (phase = "ShuttingDown") /\ \E keep_alive_request \in RuntimeKeepAliveRequestValues : Checked_ResolveRuntimeKeepAliveShuttingDown(keep_alive_request)
    \/ Checked_ResolveLastStartTurnPublicTerminalNoPendingIdle
    \/ Checked_ResolveLastStartTurnPublicTerminalNoPendingAdmitted
    \/ Checked_ResolveLastStartTurnPublicTerminalNoPendingRunning
    \/ Checked_ResolveLastStartTurnPublicTerminalNoPendingCompleting
    \/ Checked_ResolveLastStartTurnPublicTerminalNoPendingShuttingDown
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
