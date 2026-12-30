---- MODULE live_instant_connect_audit ----
\* Bounded audit of the Console's one-use transport handoff. One reservation,
\* one durable session, one ordinary public Live call. A different ticket,
\* caller, spelling, owner, member, session or SDP stands for any mismatch.
\* The callback input is the result of signature verification. The registry
\* only correlates transport evidence. The slot models InstantBook in
\* meta/crates/meerkat-meta/src/console_voice/instant.rs. Fresh random ids
\* and references are assumed unique. A conflicting key, second webhook
\* and callback for a different ticket are checked in every state.
\* In automatic mode the browser's session.started supplies a locator
\* after playback registration. Only the provider sideband attests to the original session.
\* Its immutable startup record is modeled as a typed observation. Signature
\* and transport validation themselves are outside this audit.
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

AuditLocators == {"first", "other"}
\* The instructions contain only the per-ticket public marker. No private
\* guidance or history and no client command capability at preparation.
AuditNeutral == [marker |-> "unique", model |-> "live", voice |-> "voice",
                 delegation |-> "client", client |-> "observe_only", input |-> <<>>]
AuditStarted == [via |-> "sideband", event |-> "session.started", expired |-> FALSE,
                 id |-> "first", marker |-> "unique", model |-> "live", voice |-> "voice",
                 delegation |-> "client", client |-> "observe_only", input |-> <<>>]
\* A real provider session can match the supplied id and still belong to a
\* different preparation. A browser copy or a mutable update is no proof.
AuditObservations ==
    {AuditStarted, [AuditStarted EXCEPT !.via = "browser"],
     [AuditStarted EXCEPT !.event = "session.updated"],
     [AuditStarted EXCEPT !.expired = TRUE],
     [AuditStarted EXCEPT !.model = "other"],
     [AuditStarted EXCEPT !.voice = "other"],
     [AuditStarted EXCEPT !.delegation = "other"],
     [AuditStarted EXCEPT !.client = "writable"],
     [AuditStarted EXCEPT !.input = <<"prior">>],
     [AuditStarted EXCEPT !.marker = "other"],
     [AuditStarted EXCEPT !.id = "other", !.marker = "other"]}

\* The configured mode is immutable. The history fields survive slot
\* removal so that cancellation cannot mask a release or a second claim.
VARIABLES auditMode, ticket
AuditVars == <<vars, auditMode, ticket>>
AuditInit ==
    /\ Init
    /\ auditMode \in {"disabled", "signed", "automatic"}
    /\ ticket = [slot |-> IF auditMode = "disabled" THEN "disabled" ELSE "empty",
                 claims |-> 0, order |-> "", provider |-> "", locator |-> "",
                 settings |-> None, observed |-> None, admitted |-> FALSE,
                 receipt |-> FALSE, privateSent |-> FALSE, starts |-> 0,
                 closeSent |-> FALSE, ready |-> FALSE, automaticApplied |-> FALSE]

AuditClaim(t, key, locator) ==
    IF t.slot = "prepared" /\ key = AuditKey
       /\ ((auditMode = "signed" /\ locator = "")
           \/ (auditMode = "automatic" /\ t.automaticApplied /\ locator \in AuditLocators))
    THEN [t EXCEPT !.slot = IF t.provider = "" /\ locator = "" THEN "claimed" ELSE "handed_off",
                   !.claims = @ + 1, !.locator = locator]
    ELSE t

AuditReceive(t, event) ==
    IF auditMode = "signed" /\ event.verified /\ event.ref = "correlation"
       /\ t.slot \in {"prepared", "claimed"} /\ t.provider = ""
    THEN [t EXCEPT !.provider = event.provider, !.order = t.slot]
    ELSE t

\* Console mechanics stutter the complete generated machine. The wait for
\* the webhook consumes the one claim even if its future is dropped.
AuditTransport ==
    /\ model_step_count >= 3
    /\ UNCHANGED vars
    /\ \/ ticket.slot = "empty" /\ ticket' = [ticket EXCEPT !.slot = "reserved"]
       \/ ticket.slot = "reserved"
          /\ ticket' = [ticket EXCEPT !.slot = "prepared",
               !.settings = IF auditMode = "automatic" THEN Some(AuditNeutral) ELSE None]
       \/ ticket' = AuditReceive(ticket, AuditHook)
       \* Applying the answer starts a short provider replay window. The
       \* automatic peer waits until the playback owner is ready, even
       \* if admission takes longer than the entire window.
       \/ auditMode = "automatic" /\ ticket.slot = "prepared" /\ ~ticket.automaticApplied
          /\ model_step_count = 8 /\ ticket' = [ticket EXCEPT !.automaticApplied = TRUE]
       \/ model_step_count = 8
          /\ \E locator \in AuditLocators \cup {""} : ticket' = AuditClaim(ticket, AuditKey, locator)
       \/ ticket.slot = "claimed" /\ ticket.provider # ""
          /\ ticket' = [ticket EXCEPT !.slot = "handed_off"]
       \/ ticket.slot \in {"reserved", "prepared", "claimed"}
          /\ ticket' = [ticket EXCEPT !.slot =
              IF ticket.slot = "claimed" THEN "expired_claim" ELSE "expired"]
       \/ ticket.slot \in {"reserved", "prepared", "claimed", "handed_off", "admitted",
                            "verified", "signed_start", "seed_pending", "seeded"}
          /\ ticket' = [ticket EXCEPT
               !.closeSent = ticket.slot \in {"verified", "signed_start", "seed_pending", "seeded"},
               !.slot = IF ticket.slot = "claimed" THEN "dropped_claim" ELSE "dropped"]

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
          /\ ticket' = [ticket EXCEPT !.slot = "admitted", !.admitted = TRUE]
       \/ ResolveLiveWebrtcAnswerAdmissionTokenExpiredAttached(AuditSession, AuditChannel, "token", 3)
          /\ ticket' = [ticket EXCEPT !.slot = "rejected"]

\* Opening the automatic sideband is read-only. The first startup
\* observation either verifies the exact prepared session or ends this path.
AuditVerify ==
    /\ auditMode = "automatic" /\ ticket.slot = "admitted"
    /\ UNCHANGED vars
    /\ \/ ticket' = [ticket EXCEPT !.slot = "replay_lost"]
       \/ \E frame \in AuditObservations :
            LET matches ==
                /\ frame.via = "sideband" /\ frame.event = "session.started"
                /\ ~frame.expired
                /\ frame.voice = AuditNeutral.voice /\ frame.client = AuditNeutral.client
                /\ frame.delegation = AuditNeutral.delegation /\ frame.input = <<>>
                /\ frame.marker = AuditNeutral.marker
                /\ frame.id = ticket.locator
                /\ frame.model = AuditNeutral.model
            IN ticket' = [ticket EXCEPT !.observed = Some(frame),
                          !.slot = IF matches THEN "verified" ELSE "mismatch"]

\* The host's answer-delivery receipt gates all private seeding. A signed
\* pending connection gets one start and must observe session.started.
\* An already started automatic connection only gets its private seed.
\* One receipt abstracts the ordered successful append acknowledgements.
\* A missing acknowledgement permits no activation. Without private data
\* the verified automatic session needs no append.
AuditDelivery ==
    /\ UNCHANGED vars
    /\ \/ ~ticket.receipt
          /\ ((auditMode = "signed" /\ ticket.slot = "admitted") \/ ticket.slot = "verified")
          /\ ticket' = [ticket EXCEPT !.receipt = TRUE]
       \/ ticket.slot \in {"admitted", "verified"} /\ ticket.receipt /\ ~ticket.privateSent
          /\ ticket' = [ticket EXCEPT !.privateSent = TRUE,
               !.slot = IF auditMode = "signed" THEN "signed_start" ELSE "seed_pending",
               !.starts = IF auditMode = "signed" THEN @ + 1 ELSE @]
       \/ ticket.slot = "verified" /\ ticket.receipt
          /\ ticket' = [ticket EXCEPT !.slot = "seeded", !.ready = TRUE]
       \/ ticket.slot \in {"signed_start", "seed_pending"}
          /\ ticket' = [ticket EXCEPT !.slot = "seeded", !.ready = TRUE]

AuditActive == {"active_hook_first", "active_claim_first", "active_automatic", "active_empty"}
AuditActivate ==
    /\ ticket.slot = "seeded"
    /\ RecordLiveWebrtcAnswerAcceptedAndBindExecutionAttached(
        AuditSession, AuditChannel, 1, AuditRuntime, 1, 1, 0, "activation")
    /\ ticket' = [ticket EXCEPT !.slot =
        CASE auditMode = "automatic" -> IF ticket.privateSent THEN "active_automatic" ELSE "active_empty"
          [] ticket.order = "prepared" -> "active_hook_first"
          [] OTHER -> "active_claim_first"]

AuditNext ==
    /\ UNCHANGED auditMode
    /\ (AuditTransport \/ AuditOpen \/ AuditAdmission \/ AuditVerify \/ AuditDelivery \/ AuditActivate)
AuditSpec == AuditInit /\ [][AuditNext]_AuditVars

\* No depth cut. The one-shot protocol exhausts its own finite domain.
AuditStateConstraint == TRUE

AuditExactHandoff ==
    /\ ticket.claims \in 0..1
    /\ \A locator \in AuditLocators \cup {""} :
        /\ \A k \in AuditWrongKeys : AuditClaim(ticket, k, locator) = ticket
        /\ ticket.slot # "prepared" => AuditClaim(ticket, AuditKey, locator) = ticket
    /\ \A h \in AuditWrongHooks : AuditReceive(ticket, h) = ticket
    /\ ticket.slot \notin {"prepared", "claimed"} => AuditReceive(ticket, AuditHook) = ticket
    /\ ticket.provider # "" =>
        /\ AuditReceive(ticket, [AuditHook EXCEPT !.provider = "second"]) = ticket
        /\ ticket.order \in {"prepared", "claimed"}
    /\ ticket.claims = 1 => AuditChannel \in DOMAIN live_playback_owner_by_channel
    /\ ticket.slot \in {"expired_claim", "dropped_claim"} => ticket.claims = 1
    /\ (ticket.slot = "handed_off" \/ live_webrtc_answer_admission_sequence = 1) =>
        /\ ticket.claims = 1
        /\ IF auditMode = "signed" THEN ticket.provider = "first" ELSE ticket.locator \in AuditLocators

AuditModeSeparation ==
    /\ ticket.automaticApplied =>
        /\ auditMode = "automatic"
        /\ AuditChannel \in DOMAIN live_playback_owner_by_channel
    /\ ticket.slot = "replay_lost" =>
        /\ ticket.admitted /\ ticket.automaticApplied /\ ticket.observed = None
        /\ ~ticket.receipt /\ ~ticket.privateSent /\ ~ticket.ready /\ ~ticket.closeSent
    /\ auditMode = "disabled" => ticket.slot = "disabled" /\ model_step_count <= 3
    /\ auditMode # "automatic" =>
        /\ ticket.settings = None /\ ticket.locator = "" /\ ticket.observed = None
        /\ \A locator \in AuditLocators : AuditClaim(ticket, AuditKey, locator) = ticket
    /\ auditMode = "automatic" =>
        /\ (ticket.settings = None \/ ticket.settings = Some(AuditNeutral))
        /\ ticket.slot = "prepared" => ticket.settings = Some(AuditNeutral)
        /\ ticket.provider = "" /\ ticket.order = "" /\ ticket.starts = 0
        /\ AuditReceive(ticket, AuditHook) = ticket
        /\ AuditClaim(ticket, AuditKey, "") = ticket
        /\ ticket.locator # "" => ticket.automaticApplied /\ ticket.claims = 1 /\ model_step_count >= 8

AuditRelease ==
    /\ ticket.starts \in 0..1
    /\ ticket.starts = 1 => auditMode = "signed" /\ ticket.privateSent
    /\ ticket.privateSent => ticket.admitted /\ ticket.receipt
    /\ ticket.receipt => ticket.admitted
    /\ ticket.ready => ticket.receipt
    /\ (ticket.slot = "verified" \/ ticket.privateSent \/ ticket.closeSent \/ ticket.ready) =>
        IF auditMode = "automatic"
        THEN ticket.observed = Some(AuditStarted) /\ ticket.locator = AuditStarted.id
        ELSE ticket.provider = "first" /\ ticket.starts = 1
    /\ ticket.slot = "mismatch" => ~ticket.receipt /\ ~ticket.privateSent

AuditOrdinaryAuthority ==
    /\ live_webrtc_answer_admission_sequence \in 0..1
    /\ ticket.admitted => live_webrtc_answer_admission_sequence = 1
    /\ live_webrtc_answer_admission_sequence = 1 =>
        ticket.admitted \/ ticket.slot = "rejected"
    /\ (AuditChannel \in DOMAIN live_activation_receipt_by_channel) <=> ticket.slot \in AuditActive
    /\ (AuditChannel \in DOMAIN live_execution_runtime_id_by_channel) =>
        /\ AuditChannel \in DOMAIN live_activation_receipt_by_channel
        /\ live_webrtc_answer_admission_sequence = 1
        /\ ticket.ready
        /\ "token" \in live_webrtc_consumed_tokens
        /\ live_execution_phase_by_channel[AuditChannel] = "Active"

\* Both acceptance and refusal consume the WebRTC token. An acceptance
\* followed by verified startup and delivery is required for activation.
AuditActivationRequiresAdmission ==
    [][(AuditChannel \in (DOMAIN live_activation_receipt_by_channel'
                          \ DOMAIN live_activation_receipt_by_channel))
       => ticket.admitted /\ ticket.slot = "seeded"]_live_activation_receipt_by_channel

AuditSpent ==
    [][ticket.slot \in {"dropped", "dropped_claim", "expired", "expired_claim",
                       "mismatch", "replay_lost", "rejected", "disabled"} => ticket' = ticket]_ticket

AuditNoReclaim ==
    [][ticket.claims = 1 => ticket'.claims = 1 /\ ticket'.slot # "prepared"]_ticket
====
