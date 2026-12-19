---- MODULE live_instant_connect_audit ----
\* Bounded audit of the Console's one-use transport handoff. One reservation,
\* one durable session, one ordinary public Live call. A different ticket,
\* caller, spelling, owner, member, session or SDP stands for any mismatch.
\* The callback input is the result of signature verification. The registry
\* only correlates transport evidence. The slot models InstantBook in
\* meta/crates/meerkat-meta/src/console_voice/instant.rs. Fresh random ids
\* and references are assumed unique. A conflicting key, second webhook
\* and callback for a different ticket are checked in every state.
\* All runtime mutations below use generated actions, including rejection
\* of an expired WebRTC token.
EXTENDS model

AuditSession == "sessionid_1"
AuditChannel == "channel_a"
AuditRuntime == "runtime_1"
AuditIdentity == CHOOSE i \in SessionLlmIdentityValuesDeep : i.provider = "OpenAI"
AuditIdentityValues == {AuditIdentity}

AuditKey == [id |-> "ticket", principal |-> "caller", identity |-> "alias",
             owner |-> "owner", member |-> "canonical", session |-> AuditSession,
             offer |-> "offer"]
AuditWrongKeys ==
    {[AuditKey EXCEPT ![field] = "other"] : field \in DOMAIN AuditKey}
    \cup {[AuditKey EXCEPT !.owner = ""]}
AuditHook == [verified |-> TRUE, ref |-> "correlation", provider |-> "first"]
AuditWrongHooks == {[AuditHook EXCEPT !.verified = FALSE], [AuditHook EXCEPT !.ref = "other"]}

\* claims, order and provider are history witnesses retained after removal.
VARIABLE ticket
AuditInit ==
    /\ Init
    /\ ticket = [slot |-> "empty", claims |-> 0, order |-> "", provider |-> ""]

AuditClaim(t, key) ==
    IF t.slot = "prepared" /\ key = AuditKey
    THEN [t EXCEPT !.slot = IF t.provider = "" THEN "claimed" ELSE "handed_off",
                   !.claims = @ + 1]
    ELSE t

AuditReceive(t, event) ==
    IF event.verified /\ event.ref = "correlation"
       /\ t.slot \in {"prepared", "claimed"} /\ t.provider = ""
    THEN [t EXCEPT !.provider = event.provider, !.order = t.slot]
    ELSE t

\* Console mechanics stutter the complete generated machine. The wait for
\* the webhook consumes the one claim even if its future is dropped.
AuditTransport ==
    /\ model_step_count >= 3
    /\ UNCHANGED vars
    /\ \/ ticket.slot = "empty" /\ ticket' = [ticket EXCEPT !.slot = "reserved"]
       \/ ticket.slot = "reserved" /\ ticket' = [ticket EXCEPT !.slot = "prepared"]
       \/ ticket' = AuditReceive(ticket, AuditHook)
       \/ model_step_count = 8 /\ ticket' = AuditClaim(ticket, AuditKey)
       \/ ticket.slot = "claimed" /\ ticket.provider # ""
          /\ ticket' = [ticket EXCEPT !.slot = "handed_off"]
       \/ ticket.slot \in {"reserved", "prepared", "claimed"}
          /\ ticket' = [ticket EXCEPT !.slot =
              IF ticket.slot = "claimed" THEN "expired_claim" ELSE "expired"]
       \/ ticket.slot \in {"reserved", "prepared", "claimed", "handed_off", "admitted"}
          /\ ticket' = [ticket EXCEPT !.slot =
              IF ticket.slot = "claimed" THEN "dropped_claim" ELSE "dropped"]

\* Open is the explicit user gesture. The generated sequence follows
\* live_orchestration and the ordinary owner registration, with a callback
\* possible on either side of every step from preparation through claim.
AuditOpen ==
    /\ UNCHANGED ticket
    /\ \/ model_step_count = 0 /\ Initialize
       \/ model_step_count = 1 /\ RegisterSessionIdle(AuditSession, None, {})
       \/ model_step_count = 2
          /\ PrepareBindingsIdle(AuditRuntime, 1, Some(1), None, AuditSession, "Session")
       \/ ticket.slot = "prepared"
          /\ \/ model_step_count = 3
                /\ ResolveLiveOpenAdmissionAcceptedAttached(AuditSession, AuditChannel, AuditIdentity, None)
             \/ model_step_count = 4
                /\ RecordLiveWebrtcTokenIssuedAttached(AuditSession, AuditChannel, "token", 1, 1)
             \/ model_step_count = 5
                /\ ResolveLiveExecutionModeAdmissionAttached(AuditSession, AuditChannel, "profile", "ClientContext", FALSE, TRUE)
             \/ model_step_count = 6
                /\ StageExperimentalLiveExecutionAttached(AuditSession, AuditChannel, AuditRuntime, 1, 1, 0, "pending")
             \/ model_step_count = 7
                /\ RegisterLivePlaybackOwnerAttached(AuditSession, AuditChannel, AuditRuntime, 1, 1, "owner", "ready", "pending")

AuditAdmission ==
    /\ ticket.slot = "handed_off"
    /\ \/ ResolveLiveWebrtcAnswerAdmissionAcceptedAttached(AuditSession, AuditChannel, "token", 2)
          /\ ticket' = [ticket EXCEPT !.slot = "admitted"]
       \/ ResolveLiveWebrtcAnswerAdmissionTokenExpiredAttached(AuditSession, AuditChannel, "token", 3)
          /\ ticket' = [ticket EXCEPT !.slot = "rejected"]

\* Successful answer delivery and provider startup are one abstract success
\* input here. A failed or abandoned start is represented by dropped.
AuditActivate ==
    /\ ticket.slot = "admitted"
    /\ RecordLiveWebrtcAnswerAcceptedAndBindExecutionAttached(
        AuditSession, AuditChannel, 1, AuditRuntime, 1, 1, 0, "activation")
    /\ ticket' = [ticket EXCEPT !.slot =
        IF ticket.order = "prepared" THEN "active_hook_first" ELSE "active_claim_first"]

AuditNext == AuditTransport \/ AuditOpen \/ AuditAdmission \/ AuditActivate
AuditSpec == AuditInit /\ [][AuditNext]_<<vars, ticket>>

\* No depth cut. The one-shot protocol exhausts its own finite domain.
AuditStateConstraint == TRUE

AuditExactHandoff ==
    /\ ticket.claims \in 0..1
    /\ \A k \in AuditWrongKeys : AuditClaim(ticket, k) = ticket
    /\ \A h \in AuditWrongHooks : AuditReceive(ticket, h) = ticket
    /\ ticket.slot # "prepared" => AuditClaim(ticket, AuditKey) = ticket
    /\ ticket.slot \notin {"prepared", "claimed"} => AuditReceive(ticket, AuditHook) = ticket
    /\ ticket.provider # "" =>
        /\ AuditReceive(ticket, [AuditHook EXCEPT !.provider = "second"]) = ticket
        /\ ticket.order \in {"prepared", "claimed"}
    /\ ticket.claims = 1 => AuditChannel \in DOMAIN live_playback_owner_by_channel
    /\ ticket.slot \in {"expired_claim", "dropped_claim"} => ticket.claims = 1
    /\ ticket.slot \in {"handed_off", "admitted", "rejected", "active_hook_first", "active_claim_first"} =>
        /\ ticket.claims = 1
        /\ ticket.provider = "first"

AuditOrdinaryAuthority ==
    /\ live_webrtc_answer_admission_sequence \in 0..1
    /\ (live_webrtc_answer_admission_sequence = 1) =>
        /\ ticket.claims = 1
        /\ ticket.provider = "first"
        /\ ticket.slot \in {"admitted", "rejected", "dropped", "active_hook_first", "active_claim_first"}
    /\ (AuditChannel \in DOMAIN live_activation_receipt_by_channel)
        <=> ticket.slot \in {"active_hook_first", "active_claim_first"}
    /\ (AuditChannel \in DOMAIN live_execution_runtime_id_by_channel) =>
        /\ AuditChannel \in DOMAIN live_activation_receipt_by_channel
        /\ live_webrtc_answer_admission_sequence = 1
        /\ "token" \in live_webrtc_consumed_tokens
        /\ live_execution_phase_by_channel[AuditChannel] = "Active"

\* Both acceptance and refusal consume the WebRTC token. Only an
\* acceptance can be the predecessor of an activation receipt.
AuditActivationRequiresAdmission ==
    [][(AuditChannel \in (DOMAIN live_activation_receipt_by_channel'
                          \ DOMAIN live_activation_receipt_by_channel))
       => ticket.slot = "admitted"]_<<vars, ticket>>

AuditNoReclaim ==
    [][ticket.claims = 1 => ticket'.claims = 1 /\ ticket'.slot # "prepared"]_<<vars, ticket>>
====
