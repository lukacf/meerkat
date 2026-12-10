---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Open " \o IF ((BOOLEAN) # {} /\ (WorkResponsibilityPartyKindValues) # {} /\ (WorkResponsibilityStandingAnswerValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:OpenDelegated " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Delegate " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (WorkResponsibilityActorRelationValues) # {} /\ (WorkResponsibilityPartyKindValues) # {} /\ (WorkResponsibilitySeatAnswerValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Name " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (WorkResponsibilityActorRelationValues) # {} /\ (WorkResponsibilityPartyKindValues) # {} /\ (WorkResponsibilitySeatAnswerValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:BindDecider " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (WorkResponsibilityActorRelationValues) # {} /\ (WorkResponsibilityGrantAnswerValues) # {} /\ (WorkResponsibilityPartyKindValues) # {} /\ (WorkResponsibilitySeatAnswerValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:TakeOver " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (WorkResponsibilityActorRelationValues) # {} /\ (WorkResponsibilityPartyKindValues) # {} /\ (WorkResponsibilitySuccessionAnswerValues) # {} /\ (WorkResponsibilitySuccessionUseValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordProposalStep " \o IF (TRUE) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_OpenUnboundAbsent(bound) ==
    /\ phase = "Absent"
    /\ (bound = FALSE)

GuardEnabled_OpenUnboundHeld(bound) ==
    /\ phase = "Held"
    /\ (bound = FALSE)

GuardEnabled_OpenByAnotherGraphAbsent(bound, actor_kind) ==
    /\ phase = "Absent"
    /\ bound
    /\ (actor_kind = "Counterpart")

GuardEnabled_OpenByAnotherGraphHeld(bound, actor_kind) ==
    /\ phase = "Held"
    /\ bound
    /\ (actor_kind = "Counterpart")

GuardEnabled_OpenMemberNoHostAbsent(bound, actor_kind, host_answers_installed) ==
    /\ phase = "Absent"
    /\ bound
    /\ (actor_kind = "Member")
    /\ (host_answers_installed = FALSE)

GuardEnabled_OpenMemberNoHostHeld(bound, actor_kind, host_answers_installed) ==
    /\ phase = "Held"
    /\ bound
    /\ (actor_kind = "Member")
    /\ (host_answers_installed = FALSE)

GuardEnabled_OpenNeedsOwnSeatAbsent(bound, actor_kind, host_answers_installed, standing) ==
    /\ phase = "Absent"
    /\ bound
    /\ (actor_kind = "Member")
    /\ host_answers_installed
    /\ (standing = "NotAsked")

GuardEnabled_OpenNeedsOwnSeatHeld(bound, actor_kind, host_answers_installed, standing) ==
    /\ phase = "Held"
    /\ bound
    /\ (actor_kind = "Member")
    /\ host_answers_installed
    /\ (standing = "NotAsked")

GuardEnabled_OpenNotTheSeatedSeatAbsent(bound, actor_kind, host_answers_installed, standing) ==
    /\ phase = "Absent"
    /\ bound
    /\ (actor_kind = "Member")
    /\ host_answers_installed
    /\ (standing = "NotCurrent")

GuardEnabled_OpenNotTheSeatedSeatHeld(bound, actor_kind, host_answers_installed, standing) ==
    /\ phase = "Held"
    /\ bound
    /\ (actor_kind = "Member")
    /\ host_answers_installed
    /\ (standing = "NotCurrent")

GuardEnabled_OpenOwnSeatNotKnownAbsent(bound, actor_kind, host_answers_installed, standing) ==
    /\ phase = "Absent"
    /\ bound
    /\ (actor_kind = "Member")
    /\ host_answers_installed
    /\ (standing = "NotKnown")

GuardEnabled_OpenOwnSeatNotKnownHeld(bound, actor_kind, host_answers_installed, standing) ==
    /\ phase = "Held"
    /\ bound
    /\ (actor_kind = "Member")
    /\ host_answers_installed
    /\ (standing = "NotKnown")

GuardEnabled_OpenWorkNotHeldAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Absent"
    /\ bound
    /\ own_seat_stands(actor_kind, host_answers_installed, standing)
    /\ (holds_work = FALSE)

GuardEnabled_OpenWorkNotHeldHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Held"
    /\ bound
    /\ own_seat_stands(actor_kind, host_answers_installed, standing)
    /\ (holds_work = FALSE)

GuardEnabled_OpenOnExisting(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Held"
    /\ bound
    /\ own_seat_stands(actor_kind, host_answers_installed, standing)
    /\ holds_work

GuardEnabled_Open(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Absent"
    /\ bound
    /\ own_seat_stands(actor_kind, host_answers_installed, standing)
    /\ holds_work

GuardEnabled_OpenDelegatedOnExisting ==
    /\ phase = "Held"

GuardEnabled_OpenDelegated ==
    /\ phase = "Absent"

GuardEnabled_DelegateUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_DelegateUnboundHeld(actor) ==
    /\ phase = "Held"
    /\ (actor = "Unbound")

GuardEnabled_DelegateNoPartAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")

GuardEnabled_DelegateNoPartHeld(actor) ==
    /\ phase = "Held"
    /\ (actor = "Neither")

GuardEnabled_DelegateNoResponsibility(actor) ==
    /\ phase = "Absent"
    /\ (IF (actor = "Responsible") THEN TRUE ELSE (actor = "Participant"))

GuardEnabled_DelegateNotResponsible(actor) ==
    /\ phase = "Held"
    /\ (actor = "Participant")

GuardEnabled_DelegateStale(actor, expected_version) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version # version)

GuardEnabled_DelegateNotAChild(actor, expected_version, is_child) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (is_child = FALSE)

GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ (party_kind = "Counterpart")

GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ (party_kind = "Member")
    /\ (host_answers_installed = FALSE)

GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotAsked")

GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotSeated")

GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotKnown")

GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ (delegate_holds = FALSE)

GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ delegate_holds
    /\ (child_free = FALSE)

GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ delegate_holds
    /\ child_free

GuardEnabled_NameUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_NameUnboundHeld(actor) ==
    /\ phase = "Held"
    /\ (actor = "Unbound")

GuardEnabled_NameNoPartAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")

GuardEnabled_NameNoPartHeld(actor) ==
    /\ phase = "Held"
    /\ (actor = "Neither")

GuardEnabled_NameNoResponsibility(actor) ==
    /\ phase = "Absent"
    /\ (IF (actor = "Responsible") THEN TRUE ELSE (actor = "Participant"))

GuardEnabled_NameNotResponsible(actor) ==
    /\ phase = "Held"
    /\ (actor = "Participant")

GuardEnabled_NameStale(actor, expected_version) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version # version)

GuardEnabled_NamePartyOfAnotherGraph(actor, expected_version, party_kind) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Counterpart")

GuardEnabled_NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ (host_answers_installed = FALSE)

GuardEnabled_NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotAsked")

GuardEnabled_NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotSeated")

GuardEnabled_NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotKnown")

GuardEnabled_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ already_named

GuardEnabled_Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ (already_named = FALSE)

GuardEnabled_BindDeciderUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_BindDeciderUnboundHeld(actor) ==
    /\ phase = "Held"
    /\ (actor = "Unbound")

GuardEnabled_BindDeciderNoPartAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")

GuardEnabled_BindDeciderNoPartHeld(actor) ==
    /\ phase = "Held"
    /\ (actor = "Neither")

GuardEnabled_BindDeciderNoResponsibility(actor) ==
    /\ phase = "Absent"
    /\ (IF (actor = "Responsible") THEN TRUE ELSE (actor = "Participant"))

GuardEnabled_BindDeciderNotResponsible(actor) ==
    /\ phase = "Held"
    /\ (actor = "Participant")

GuardEnabled_BindDeciderStale(actor, expected_version) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version # version)

GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Counterpart")

GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ (host_answers_installed = FALSE)

GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotAsked")

GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotSeated")

GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotKnown")

GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Principal")
    /\ (host_answers_installed = FALSE)

GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ host_answers_installed
    /\ (grant = "NotAsked")

GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ host_answers_installed
    /\ (grant = "NotGranted")

GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ host_answers_installed
    /\ (grant = "NotKnown")

GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ host_answers_installed
    /\ (grant = "Granted")

GuardEnabled_TakeOverUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_TakeOverUnboundHeld(actor) ==
    /\ phase = "Held"
    /\ (actor = "Unbound")

GuardEnabled_TakeOverByAnotherGraphAbsent(actor, actor_kind) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")
    /\ (actor_kind = "Counterpart")

GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind) ==
    /\ phase = "Held"
    /\ (actor # "Unbound")
    /\ (actor_kind = "Counterpart")

GuardEnabled_TakeOverOfNothing(actor, actor_kind) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")
    /\ (actor_kind # "Counterpart")

GuardEnabled_TakeOverByResponsible(actor, actor_kind) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (actor_kind # "Counterpart")

GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ (host_answers_installed = FALSE)

GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "NotAsked")

GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "DoesNotSucceed")

GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "NotKnown")

GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (IF (succession = "Succeeds") THEN TRUE ELSE (succession = "Used"))
    /\ (expected_version # version)

GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "Succeeds")
    /\ (expected_version = version)
    /\ (succession_use = "NotAsked")

GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "Succeeds")
    /\ (expected_version = version)
    /\ (IF (succession_use = "Refused") THEN TRUE ELSE (succession_use = "NotServed"))

GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "Succeeds")
    /\ (expected_version = version)
    /\ (succession_use = "NotKnown")

GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "Used")
    /\ (expected_version = version)
    /\ generation_taken

GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "Used")
    /\ (expected_version = version)
    /\ (generation_taken = FALSE)

GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "Succeeds")
    /\ (expected_version = version)
    /\ (succession_use = "Written")

GuardEnabled_RecordProposalStepNoResponsibility ==
    /\ phase = "Absent"

GuardEnabled_RecordProposalStep ==
    /\ phase = "Held"

Checked_OpenUnboundAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenUnboundAbsent(bound)
    /\ IF ((GuardEnabled_OpenByAnotherGraphAbsent(bound, actor_kind)) \/ (GuardEnabled_OpenMemberNoHostAbsent(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNeedsOwnSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenNotTheSeatedSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)) \/ (GuardEnabled_Open(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenUnboundAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenUnboundHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenUnboundHeld(bound)
    /\ IF ((GuardEnabled_OpenByAnotherGraphHeld(bound, actor_kind)) \/ (GuardEnabled_OpenMemberNoHostHeld(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNeedsOwnSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenNotTheSeatedSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldHeld(bound, actor_kind, host_answers_installed, standing, holds_work)) \/ (GuardEnabled_OpenOnExisting(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenUnboundHeld(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenByAnotherGraphAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenByAnotherGraphAbsent(bound, actor_kind)
    /\ IF ((GuardEnabled_OpenUnboundAbsent(bound)) \/ (GuardEnabled_OpenMemberNoHostAbsent(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNeedsOwnSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenNotTheSeatedSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)) \/ (GuardEnabled_Open(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenByAnotherGraphAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenByAnotherGraphHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenByAnotherGraphHeld(bound, actor_kind)
    /\ IF ((GuardEnabled_OpenUnboundHeld(bound)) \/ (GuardEnabled_OpenMemberNoHostHeld(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNeedsOwnSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenNotTheSeatedSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldHeld(bound, actor_kind, host_answers_installed, standing, holds_work)) \/ (GuardEnabled_OpenOnExisting(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenByAnotherGraphHeld(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenMemberNoHostAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenMemberNoHostAbsent(bound, actor_kind, host_answers_installed)
    /\ IF ((GuardEnabled_OpenUnboundAbsent(bound)) \/ (GuardEnabled_OpenByAnotherGraphAbsent(bound, actor_kind)) \/ (GuardEnabled_OpenNeedsOwnSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenNotTheSeatedSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)) \/ (GuardEnabled_Open(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenMemberNoHostAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenMemberNoHostHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenMemberNoHostHeld(bound, actor_kind, host_answers_installed)
    /\ IF ((GuardEnabled_OpenUnboundHeld(bound)) \/ (GuardEnabled_OpenByAnotherGraphHeld(bound, actor_kind)) \/ (GuardEnabled_OpenNeedsOwnSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenNotTheSeatedSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldHeld(bound, actor_kind, host_answers_installed, standing, holds_work)) \/ (GuardEnabled_OpenOnExisting(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenMemberNoHostHeld(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenNeedsOwnSeatAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenNeedsOwnSeatAbsent(bound, actor_kind, host_answers_installed, standing)
    /\ IF ((GuardEnabled_OpenUnboundAbsent(bound)) \/ (GuardEnabled_OpenByAnotherGraphAbsent(bound, actor_kind)) \/ (GuardEnabled_OpenMemberNoHostAbsent(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNotTheSeatedSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)) \/ (GuardEnabled_Open(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenNeedsOwnSeatAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenNeedsOwnSeatHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenNeedsOwnSeatHeld(bound, actor_kind, host_answers_installed, standing)
    /\ IF ((GuardEnabled_OpenUnboundHeld(bound)) \/ (GuardEnabled_OpenByAnotherGraphHeld(bound, actor_kind)) \/ (GuardEnabled_OpenMemberNoHostHeld(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNotTheSeatedSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldHeld(bound, actor_kind, host_answers_installed, standing, holds_work)) \/ (GuardEnabled_OpenOnExisting(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenNeedsOwnSeatHeld(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenNotTheSeatedSeatAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenNotTheSeatedSeatAbsent(bound, actor_kind, host_answers_installed, standing)
    /\ IF ((GuardEnabled_OpenUnboundAbsent(bound)) \/ (GuardEnabled_OpenByAnotherGraphAbsent(bound, actor_kind)) \/ (GuardEnabled_OpenMemberNoHostAbsent(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNeedsOwnSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)) \/ (GuardEnabled_Open(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenNotTheSeatedSeatAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenNotTheSeatedSeatHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenNotTheSeatedSeatHeld(bound, actor_kind, host_answers_installed, standing)
    /\ IF ((GuardEnabled_OpenUnboundHeld(bound)) \/ (GuardEnabled_OpenByAnotherGraphHeld(bound, actor_kind)) \/ (GuardEnabled_OpenMemberNoHostHeld(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNeedsOwnSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldHeld(bound, actor_kind, host_answers_installed, standing, holds_work)) \/ (GuardEnabled_OpenOnExisting(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenNotTheSeatedSeatHeld(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenOwnSeatNotKnownAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenOwnSeatNotKnownAbsent(bound, actor_kind, host_answers_installed, standing)
    /\ IF ((GuardEnabled_OpenUnboundAbsent(bound)) \/ (GuardEnabled_OpenByAnotherGraphAbsent(bound, actor_kind)) \/ (GuardEnabled_OpenMemberNoHostAbsent(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNeedsOwnSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenNotTheSeatedSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)) \/ (GuardEnabled_Open(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenOwnSeatNotKnownAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenOwnSeatNotKnownHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenOwnSeatNotKnownHeld(bound, actor_kind, host_answers_installed, standing)
    /\ IF ((GuardEnabled_OpenUnboundHeld(bound)) \/ (GuardEnabled_OpenByAnotherGraphHeld(bound, actor_kind)) \/ (GuardEnabled_OpenMemberNoHostHeld(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNeedsOwnSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenNotTheSeatedSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldHeld(bound, actor_kind, host_answers_installed, standing, holds_work)) \/ (GuardEnabled_OpenOnExisting(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenOwnSeatNotKnownHeld(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenWorkNotHeldAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenWorkNotHeldAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)
    /\ IF ((GuardEnabled_OpenUnboundAbsent(bound)) \/ (GuardEnabled_OpenByAnotherGraphAbsent(bound, actor_kind)) \/ (GuardEnabled_OpenMemberNoHostAbsent(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNeedsOwnSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenNotTheSeatedSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_Open(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenWorkNotHeldAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenWorkNotHeldHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenWorkNotHeldHeld(bound, actor_kind, host_answers_installed, standing, holds_work)
    /\ IF ((GuardEnabled_OpenUnboundHeld(bound)) \/ (GuardEnabled_OpenByAnotherGraphHeld(bound, actor_kind)) \/ (GuardEnabled_OpenMemberNoHostHeld(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNeedsOwnSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenNotTheSeatedSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOnExisting(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenWorkNotHeldHeld(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenOnExisting(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_OpenOnExisting(bound, actor_kind, host_answers_installed, standing, holds_work)
    /\ IF ((GuardEnabled_OpenUnboundHeld(bound)) \/ (GuardEnabled_OpenByAnotherGraphHeld(bound, actor_kind)) \/ (GuardEnabled_OpenMemberNoHostHeld(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNeedsOwnSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenNotTheSeatedSeatHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownHeld(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldHeld(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenOnExisting(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_Open(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ GuardEnabled_Open(bound, actor_kind, host_answers_installed, standing, holds_work)
    /\ IF ((GuardEnabled_OpenUnboundAbsent(bound)) \/ (GuardEnabled_OpenByAnotherGraphAbsent(bound, actor_kind)) \/ (GuardEnabled_OpenMemberNoHostAbsent(bound, actor_kind, host_answers_installed)) \/ (GuardEnabled_OpenNeedsOwnSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenNotTheSeatedSeatAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenOwnSeatNotKnownAbsent(bound, actor_kind, host_answers_installed, standing)) \/ (GuardEnabled_OpenWorkNotHeldAbsent(bound, actor_kind, host_answers_installed, standing, holds_work)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ Open(bound, actor_kind, host_answers_installed, standing, holds_work)
            /\ ambiguous_transition' = FALSE

Checked_OpenDelegatedOnExisting ==
    /\ OpenDelegatedOnExisting
    /\ ambiguous_transition' = FALSE

Checked_OpenDelegated ==
    /\ OpenDelegated
    /\ ambiguous_transition' = FALSE

Checked_DelegateUnboundAbsent(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateUnboundAbsent(actor)
    /\ IF ((GuardEnabled_DelegateNoPartAbsent(actor)) \/ (GuardEnabled_DelegateNoResponsibility(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateUnboundAbsent(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegateUnboundHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateUnboundHeld(actor)
    /\ IF ((GuardEnabled_DelegateNoPartHeld(actor)) \/ (GuardEnabled_DelegateNotResponsible(actor)) \/ (GuardEnabled_DelegateStale(actor, expected_version)) \/ (GuardEnabled_DelegateNotAChild(actor, expected_version, is_child)) \/ (GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind)) \/ (GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed)) \/ (GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds)) \/ (GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)) \/ (GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateUnboundHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegateNoPartAbsent(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateNoPartAbsent(actor)
    /\ IF ((GuardEnabled_DelegateUnboundAbsent(actor)) \/ (GuardEnabled_DelegateNoResponsibility(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateNoPartAbsent(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegateNoPartHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateNoPartHeld(actor)
    /\ IF ((GuardEnabled_DelegateUnboundHeld(actor)) \/ (GuardEnabled_DelegateNotResponsible(actor)) \/ (GuardEnabled_DelegateStale(actor, expected_version)) \/ (GuardEnabled_DelegateNotAChild(actor, expected_version, is_child)) \/ (GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind)) \/ (GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed)) \/ (GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds)) \/ (GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)) \/ (GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateNoPartHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegateNoResponsibility(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateNoResponsibility(actor)
    /\ IF ((GuardEnabled_DelegateUnboundAbsent(actor)) \/ (GuardEnabled_DelegateNoPartAbsent(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateNoResponsibility(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegateNotResponsible(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateNotResponsible(actor)
    /\ IF ((GuardEnabled_DelegateUnboundHeld(actor)) \/ (GuardEnabled_DelegateNoPartHeld(actor)) \/ (GuardEnabled_DelegateStale(actor, expected_version)) \/ (GuardEnabled_DelegateNotAChild(actor, expected_version, is_child)) \/ (GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind)) \/ (GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed)) \/ (GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds)) \/ (GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)) \/ (GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateNotResponsible(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegateStale(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateStale(actor, expected_version)
    /\ IF ((GuardEnabled_DelegateUnboundHeld(actor)) \/ (GuardEnabled_DelegateNoPartHeld(actor)) \/ (GuardEnabled_DelegateNotResponsible(actor)) \/ (GuardEnabled_DelegateNotAChild(actor, expected_version, is_child)) \/ (GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind)) \/ (GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed)) \/ (GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds)) \/ (GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)) \/ (GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateStale(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegateNotAChild(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateNotAChild(actor, expected_version, is_child)
    /\ IF ((GuardEnabled_DelegateUnboundHeld(actor)) \/ (GuardEnabled_DelegateNoPartHeld(actor)) \/ (GuardEnabled_DelegateNotResponsible(actor)) \/ (GuardEnabled_DelegateStale(actor, expected_version)) \/ (GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind)) \/ (GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed)) \/ (GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds)) \/ (GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)) \/ (GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateNotAChild(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind)
    /\ IF ((GuardEnabled_DelegateUnboundHeld(actor)) \/ (GuardEnabled_DelegateNoPartHeld(actor)) \/ (GuardEnabled_DelegateNotResponsible(actor)) \/ (GuardEnabled_DelegateStale(actor, expected_version)) \/ (GuardEnabled_DelegateNotAChild(actor, expected_version, is_child)) \/ (GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed)) \/ (GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds)) \/ (GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)) \/ (GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed)
    /\ IF ((GuardEnabled_DelegateUnboundHeld(actor)) \/ (GuardEnabled_DelegateNoPartHeld(actor)) \/ (GuardEnabled_DelegateNotResponsible(actor)) \/ (GuardEnabled_DelegateStale(actor, expected_version)) \/ (GuardEnabled_DelegateNotAChild(actor, expected_version, is_child)) \/ (GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind)) \/ (GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds)) \/ (GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)) \/ (GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat)
    /\ IF ((GuardEnabled_DelegateUnboundHeld(actor)) \/ (GuardEnabled_DelegateNoPartHeld(actor)) \/ (GuardEnabled_DelegateNotResponsible(actor)) \/ (GuardEnabled_DelegateStale(actor, expected_version)) \/ (GuardEnabled_DelegateNotAChild(actor, expected_version, is_child)) \/ (GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind)) \/ (GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed)) \/ (GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds)) \/ (GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)) \/ (GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat)
    /\ IF ((GuardEnabled_DelegateUnboundHeld(actor)) \/ (GuardEnabled_DelegateNoPartHeld(actor)) \/ (GuardEnabled_DelegateNotResponsible(actor)) \/ (GuardEnabled_DelegateStale(actor, expected_version)) \/ (GuardEnabled_DelegateNotAChild(actor, expected_version, is_child)) \/ (GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind)) \/ (GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed)) \/ (GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds)) \/ (GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)) \/ (GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat)
    /\ IF ((GuardEnabled_DelegateUnboundHeld(actor)) \/ (GuardEnabled_DelegateNoPartHeld(actor)) \/ (GuardEnabled_DelegateNotResponsible(actor)) \/ (GuardEnabled_DelegateStale(actor, expected_version)) \/ (GuardEnabled_DelegateNotAChild(actor, expected_version, is_child)) \/ (GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind)) \/ (GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed)) \/ (GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds)) \/ (GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)) \/ (GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds)
    /\ IF ((GuardEnabled_DelegateUnboundHeld(actor)) \/ (GuardEnabled_DelegateNoPartHeld(actor)) \/ (GuardEnabled_DelegateNotResponsible(actor)) \/ (GuardEnabled_DelegateStale(actor, expected_version)) \/ (GuardEnabled_DelegateNotAChild(actor, expected_version, is_child)) \/ (GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind)) \/ (GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed)) \/ (GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)) \/ (GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    /\ IF ((GuardEnabled_DelegateUnboundHeld(actor)) \/ (GuardEnabled_DelegateNoPartHeld(actor)) \/ (GuardEnabled_DelegateNotResponsible(actor)) \/ (GuardEnabled_DelegateStale(actor, expected_version)) \/ (GuardEnabled_DelegateNotAChild(actor, expected_version, is_child)) \/ (GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind)) \/ (GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed)) \/ (GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds)) \/ (GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ GuardEnabled_Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    /\ IF ((GuardEnabled_DelegateUnboundHeld(actor)) \/ (GuardEnabled_DelegateNoPartHeld(actor)) \/ (GuardEnabled_DelegateNotResponsible(actor)) \/ (GuardEnabled_DelegateStale(actor, expected_version)) \/ (GuardEnabled_DelegateNotAChild(actor, expected_version, is_child)) \/ (GuardEnabled_DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind)) \/ (GuardEnabled_DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed)) \/ (GuardEnabled_DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds)) \/ (GuardEnabled_DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
            /\ ambiguous_transition' = FALSE

Checked_NameUnboundAbsent(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_NameUnboundAbsent(actor)
    /\ IF ((GuardEnabled_NameNoPartAbsent(actor)) \/ (GuardEnabled_NameNoResponsibility(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NameUnboundAbsent(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_NameUnboundHeld(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_NameUnboundHeld(actor)
    /\ IF ((GuardEnabled_NameNoPartHeld(actor)) \/ (GuardEnabled_NameNotResponsible(actor)) \/ (GuardEnabled_NameStale(actor, expected_version)) \/ (GuardEnabled_NamePartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named)) \/ (GuardEnabled_Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NameUnboundHeld(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_NameNoPartAbsent(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_NameNoPartAbsent(actor)
    /\ IF ((GuardEnabled_NameUnboundAbsent(actor)) \/ (GuardEnabled_NameNoResponsibility(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NameNoPartAbsent(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_NameNoPartHeld(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_NameNoPartHeld(actor)
    /\ IF ((GuardEnabled_NameUnboundHeld(actor)) \/ (GuardEnabled_NameNotResponsible(actor)) \/ (GuardEnabled_NameStale(actor, expected_version)) \/ (GuardEnabled_NamePartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named)) \/ (GuardEnabled_Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NameNoPartHeld(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_NameNoResponsibility(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_NameNoResponsibility(actor)
    /\ IF ((GuardEnabled_NameUnboundAbsent(actor)) \/ (GuardEnabled_NameNoPartAbsent(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NameNoResponsibility(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_NameNotResponsible(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_NameNotResponsible(actor)
    /\ IF ((GuardEnabled_NameUnboundHeld(actor)) \/ (GuardEnabled_NameNoPartHeld(actor)) \/ (GuardEnabled_NameStale(actor, expected_version)) \/ (GuardEnabled_NamePartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named)) \/ (GuardEnabled_Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NameNotResponsible(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_NameStale(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_NameStale(actor, expected_version)
    /\ IF ((GuardEnabled_NameUnboundHeld(actor)) \/ (GuardEnabled_NameNoPartHeld(actor)) \/ (GuardEnabled_NameNotResponsible(actor)) \/ (GuardEnabled_NamePartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named)) \/ (GuardEnabled_Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NameStale(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_NamePartyOfAnotherGraph(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_NamePartyOfAnotherGraph(actor, expected_version, party_kind)
    /\ IF ((GuardEnabled_NameUnboundHeld(actor)) \/ (GuardEnabled_NameNoPartHeld(actor)) \/ (GuardEnabled_NameNotResponsible(actor)) \/ (GuardEnabled_NameStale(actor, expected_version)) \/ (GuardEnabled_NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named)) \/ (GuardEnabled_Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NamePartyOfAnotherGraph(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed)
    /\ IF ((GuardEnabled_NameUnboundHeld(actor)) \/ (GuardEnabled_NameNoPartHeld(actor)) \/ (GuardEnabled_NameNotResponsible(actor)) \/ (GuardEnabled_NameStale(actor, expected_version)) \/ (GuardEnabled_NamePartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named)) \/ (GuardEnabled_Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)
    /\ IF ((GuardEnabled_NameUnboundHeld(actor)) \/ (GuardEnabled_NameNoPartHeld(actor)) \/ (GuardEnabled_NameNotResponsible(actor)) \/ (GuardEnabled_NameStale(actor, expected_version)) \/ (GuardEnabled_NamePartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named)) \/ (GuardEnabled_Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)
    /\ IF ((GuardEnabled_NameUnboundHeld(actor)) \/ (GuardEnabled_NameNoPartHeld(actor)) \/ (GuardEnabled_NameNotResponsible(actor)) \/ (GuardEnabled_NameStale(actor, expected_version)) \/ (GuardEnabled_NamePartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named)) \/ (GuardEnabled_Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)
    /\ IF ((GuardEnabled_NameUnboundHeld(actor)) \/ (GuardEnabled_NameNoPartHeld(actor)) \/ (GuardEnabled_NameNotResponsible(actor)) \/ (GuardEnabled_NameStale(actor, expected_version)) \/ (GuardEnabled_NamePartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named)) \/ (GuardEnabled_Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    /\ IF ((GuardEnabled_NameUnboundHeld(actor)) \/ (GuardEnabled_NameNoPartHeld(actor)) \/ (GuardEnabled_NameNotResponsible(actor)) \/ (GuardEnabled_NameStale(actor, expected_version)) \/ (GuardEnabled_NamePartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ GuardEnabled_Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    /\ IF ((GuardEnabled_NameUnboundHeld(actor)) \/ (GuardEnabled_NameNoPartHeld(actor)) \/ (GuardEnabled_NameNotResponsible(actor)) \/ (GuardEnabled_NameStale(actor, expected_version)) \/ (GuardEnabled_NamePartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderUnboundAbsent(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderUnboundAbsent(actor)
    /\ IF ((GuardEnabled_BindDeciderNoPartAbsent(actor)) \/ (GuardEnabled_BindDeciderNoResponsibility(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderUnboundAbsent(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderUnboundHeld(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderUnboundHeld(actor)
    /\ IF ((GuardEnabled_BindDeciderNoPartHeld(actor)) \/ (GuardEnabled_BindDeciderNotResponsible(actor)) \/ (GuardEnabled_BindDeciderStale(actor, expected_version)) \/ (GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderUnboundHeld(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderNoPartAbsent(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderNoPartAbsent(actor)
    /\ IF ((GuardEnabled_BindDeciderUnboundAbsent(actor)) \/ (GuardEnabled_BindDeciderNoResponsibility(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderNoPartAbsent(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderNoPartHeld(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderNoPartHeld(actor)
    /\ IF ((GuardEnabled_BindDeciderUnboundHeld(actor)) \/ (GuardEnabled_BindDeciderNotResponsible(actor)) \/ (GuardEnabled_BindDeciderStale(actor, expected_version)) \/ (GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderNoPartHeld(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderNoResponsibility(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderNoResponsibility(actor)
    /\ IF ((GuardEnabled_BindDeciderUnboundAbsent(actor)) \/ (GuardEnabled_BindDeciderNoPartAbsent(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderNoResponsibility(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderNotResponsible(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderNotResponsible(actor)
    /\ IF ((GuardEnabled_BindDeciderUnboundHeld(actor)) \/ (GuardEnabled_BindDeciderNoPartHeld(actor)) \/ (GuardEnabled_BindDeciderStale(actor, expected_version)) \/ (GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderNotResponsible(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderStale(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderStale(actor, expected_version)
    /\ IF ((GuardEnabled_BindDeciderUnboundHeld(actor)) \/ (GuardEnabled_BindDeciderNoPartHeld(actor)) \/ (GuardEnabled_BindDeciderNotResponsible(actor)) \/ (GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderStale(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)
    /\ IF ((GuardEnabled_BindDeciderUnboundHeld(actor)) \/ (GuardEnabled_BindDeciderNoPartHeld(actor)) \/ (GuardEnabled_BindDeciderNotResponsible(actor)) \/ (GuardEnabled_BindDeciderStale(actor, expected_version)) \/ (GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)
    /\ IF ((GuardEnabled_BindDeciderUnboundHeld(actor)) \/ (GuardEnabled_BindDeciderNoPartHeld(actor)) \/ (GuardEnabled_BindDeciderNotResponsible(actor)) \/ (GuardEnabled_BindDeciderStale(actor, expected_version)) \/ (GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)
    /\ IF ((GuardEnabled_BindDeciderUnboundHeld(actor)) \/ (GuardEnabled_BindDeciderNoPartHeld(actor)) \/ (GuardEnabled_BindDeciderNotResponsible(actor)) \/ (GuardEnabled_BindDeciderStale(actor, expected_version)) \/ (GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)
    /\ IF ((GuardEnabled_BindDeciderUnboundHeld(actor)) \/ (GuardEnabled_BindDeciderNoPartHeld(actor)) \/ (GuardEnabled_BindDeciderNotResponsible(actor)) \/ (GuardEnabled_BindDeciderStale(actor, expected_version)) \/ (GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)
    /\ IF ((GuardEnabled_BindDeciderUnboundHeld(actor)) \/ (GuardEnabled_BindDeciderNoPartHeld(actor)) \/ (GuardEnabled_BindDeciderNotResponsible(actor)) \/ (GuardEnabled_BindDeciderStale(actor, expected_version)) \/ (GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)
    /\ IF ((GuardEnabled_BindDeciderUnboundHeld(actor)) \/ (GuardEnabled_BindDeciderNoPartHeld(actor)) \/ (GuardEnabled_BindDeciderNotResponsible(actor)) \/ (GuardEnabled_BindDeciderStale(actor, expected_version)) \/ (GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    /\ IF ((GuardEnabled_BindDeciderUnboundHeld(actor)) \/ (GuardEnabled_BindDeciderNoPartHeld(actor)) \/ (GuardEnabled_BindDeciderNotResponsible(actor)) \/ (GuardEnabled_BindDeciderStale(actor, expected_version)) \/ (GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    /\ IF ((GuardEnabled_BindDeciderUnboundHeld(actor)) \/ (GuardEnabled_BindDeciderNoPartHeld(actor)) \/ (GuardEnabled_BindDeciderNotResponsible(actor)) \/ (GuardEnabled_BindDeciderStale(actor, expected_version)) \/ (GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    /\ IF ((GuardEnabled_BindDeciderUnboundHeld(actor)) \/ (GuardEnabled_BindDeciderNoPartHeld(actor)) \/ (GuardEnabled_BindDeciderNotResponsible(actor)) \/ (GuardEnabled_BindDeciderStale(actor, expected_version)) \/ (GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ GuardEnabled_BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    /\ IF ((GuardEnabled_BindDeciderUnboundHeld(actor)) \/ (GuardEnabled_BindDeciderNoPartHeld(actor)) \/ (GuardEnabled_BindDeciderNotResponsible(actor)) \/ (GuardEnabled_BindDeciderStale(actor, expected_version)) \/ (GuardEnabled_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind)) \/ (GuardEnabled_BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat)) \/ (GuardEnabled_BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed)) \/ (GuardEnabled_BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant)) \/ (GuardEnabled_BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverUnboundAbsent(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverUnboundAbsent(actor)
    /\ IF ((GuardEnabled_TakeOverByAnotherGraphAbsent(actor, actor_kind)) \/ (GuardEnabled_TakeOverOfNothing(actor, actor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverUnboundAbsent(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverUnboundHeld(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverUnboundHeld(actor)
    /\ IF ((GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)) \/ (GuardEnabled_TakeOverByResponsible(actor, actor_kind)) \/ (GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)) \/ (GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverUnboundHeld(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverByAnotherGraphAbsent(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverByAnotherGraphAbsent(actor, actor_kind)
    /\ IF ((GuardEnabled_TakeOverUnboundAbsent(actor)) \/ (GuardEnabled_TakeOverOfNothing(actor, actor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverByAnotherGraphAbsent(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverByAnotherGraphHeld(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)
    /\ IF ((GuardEnabled_TakeOverUnboundHeld(actor)) \/ (GuardEnabled_TakeOverByResponsible(actor, actor_kind)) \/ (GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)) \/ (GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverByAnotherGraphHeld(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverOfNothing(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverOfNothing(actor, actor_kind)
    /\ IF ((GuardEnabled_TakeOverUnboundAbsent(actor)) \/ (GuardEnabled_TakeOverByAnotherGraphAbsent(actor, actor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverOfNothing(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverByResponsible(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverByResponsible(actor, actor_kind)
    /\ IF ((GuardEnabled_TakeOverUnboundHeld(actor)) \/ (GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)) \/ (GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)) \/ (GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverByResponsible(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverNoHost(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)
    /\ IF ((GuardEnabled_TakeOverUnboundHeld(actor)) \/ (GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)) \/ (GuardEnabled_TakeOverByResponsible(actor, actor_kind)) \/ (GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverNoHost(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverNeedsSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)
    /\ IF ((GuardEnabled_TakeOverUnboundHeld(actor)) \/ (GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)) \/ (GuardEnabled_TakeOverByResponsible(actor, actor_kind)) \/ (GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)) \/ (GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverNeedsSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverNotSucceeding(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)
    /\ IF ((GuardEnabled_TakeOverUnboundHeld(actor)) \/ (GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)) \/ (GuardEnabled_TakeOverByResponsible(actor, actor_kind)) \/ (GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)) \/ (GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverNotSucceeding(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverSuccessionNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)
    /\ IF ((GuardEnabled_TakeOverUnboundHeld(actor)) \/ (GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)) \/ (GuardEnabled_TakeOverByResponsible(actor, actor_kind)) \/ (GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)) \/ (GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverSuccessionNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)
    /\ IF ((GuardEnabled_TakeOverUnboundHeld(actor)) \/ (GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)) \/ (GuardEnabled_TakeOverByResponsible(actor, actor_kind)) \/ (GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)) \/ (GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)
    /\ IF ((GuardEnabled_TakeOverUnboundHeld(actor)) \/ (GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)) \/ (GuardEnabled_TakeOverByResponsible(actor, actor_kind)) \/ (GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)) \/ (GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)
    /\ IF ((GuardEnabled_TakeOverUnboundHeld(actor)) \/ (GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)) \/ (GuardEnabled_TakeOverByResponsible(actor, actor_kind)) \/ (GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)) \/ (GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)
    /\ IF ((GuardEnabled_TakeOverUnboundHeld(actor)) \/ (GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)) \/ (GuardEnabled_TakeOverByResponsible(actor, actor_kind)) \/ (GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)) \/ (GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)
    /\ IF ((GuardEnabled_TakeOverUnboundHeld(actor)) \/ (GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)) \/ (GuardEnabled_TakeOverByResponsible(actor, actor_kind)) \/ (GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)) \/ (GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)
    /\ IF ((GuardEnabled_TakeOverUnboundHeld(actor)) \/ (GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)) \/ (GuardEnabled_TakeOverByResponsible(actor, actor_kind)) \/ (GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)) \/ (GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ GuardEnabled_TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)
    /\ IF ((GuardEnabled_TakeOverUnboundHeld(actor)) \/ (GuardEnabled_TakeOverByAnotherGraphHeld(actor, actor_kind)) \/ (GuardEnabled_TakeOverByResponsible(actor, actor_kind)) \/ (GuardEnabled_TakeOverNoHost(actor, actor_kind, host_answers_installed)) \/ (GuardEnabled_TakeOverNeedsSuccession(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNotSucceeding(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverSuccessionNotKnown(actor, actor_kind, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession)) \/ (GuardEnabled_TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use)) \/ (GuardEnabled_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)) \/ (GuardEnabled_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, generation_taken)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
            /\ ambiguous_transition' = FALSE

Checked_RecordProposalStepNoResponsibility ==
    /\ RecordProposalStepNoResponsibility
    /\ ambiguous_transition' = FALSE

Checked_RecordProposalStep ==
    /\ RecordProposalStep
    /\ ambiguous_transition' = FALSE

ExclusivityNext ==
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : Checked_OpenUnboundAbsent(FALSE, actor_kind, host_answers_installed, standing, holds_work)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : Checked_OpenUnboundHeld(FALSE, actor_kind, host_answers_installed, standing, holds_work)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : Checked_OpenByAnotherGraphAbsent(TRUE, actor_kind, host_answers_installed, standing, holds_work)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : Checked_OpenByAnotherGraphHeld(TRUE, actor_kind, host_answers_installed, standing, holds_work)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : Checked_OpenMemberNoHostAbsent(TRUE, actor_kind, FALSE, standing, holds_work)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : Checked_OpenMemberNoHostHeld(TRUE, actor_kind, FALSE, standing, holds_work)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : Checked_OpenNeedsOwnSeatAbsent(TRUE, actor_kind, TRUE, standing, holds_work)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : Checked_OpenNeedsOwnSeatHeld(TRUE, actor_kind, TRUE, standing, holds_work)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : Checked_OpenNotTheSeatedSeatAbsent(TRUE, actor_kind, TRUE, standing, holds_work)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : Checked_OpenNotTheSeatedSeatHeld(TRUE, actor_kind, TRUE, standing, holds_work)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : Checked_OpenOwnSeatNotKnownAbsent(TRUE, actor_kind, TRUE, standing, holds_work)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : Checked_OpenOwnSeatNotKnownHeld(TRUE, actor_kind, TRUE, standing, holds_work)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : Checked_OpenWorkNotHeldAbsent(TRUE, actor_kind, host_answers_installed, standing, FALSE)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : Checked_OpenWorkNotHeldHeld(TRUE, actor_kind, host_answers_installed, standing, FALSE)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : Checked_OpenOnExisting(TRUE, actor_kind, host_answers_installed, standing, TRUE)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : Checked_Open(TRUE, actor_kind, host_answers_installed, standing, TRUE)
    \/ Checked_OpenDelegatedOnExisting
    \/ Checked_OpenDelegated
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : Checked_DelegateUnboundAbsent(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : Checked_DelegateUnboundHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : Checked_DelegateNoPartAbsent(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : Checked_DelegateNoPartHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : Checked_DelegateNoResponsibility(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : Checked_DelegateNotResponsible(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : Checked_DelegateStale(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : Checked_DelegateNotAChild(actor, expected_version, FALSE, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : Checked_DelegatePartyOfAnotherGraph(actor, expected_version, TRUE, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : Checked_DelegateMemberNoHost(actor, expected_version, TRUE, party_kind, FALSE, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : Checked_DelegateNeedsSeat(actor, expected_version, TRUE, party_kind, TRUE, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : Checked_DelegateMemberNotSeated(actor, expected_version, TRUE, party_kind, TRUE, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : Checked_DelegateSeatNotKnown(actor, expected_version, TRUE, party_kind, TRUE, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E child_free \in BOOLEAN : Checked_DelegateWorkNotHeld(actor, expected_version, TRUE, party_kind, host_answers_installed, seat, FALSE, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : Checked_DelegateChildTaken(actor, expected_version, TRUE, party_kind, host_answers_installed, seat, TRUE, FALSE)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : Checked_Delegate(actor, expected_version, TRUE, party_kind, host_answers_installed, seat, TRUE, TRUE)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : Checked_NameUnboundAbsent(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : Checked_NameUnboundHeld(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : Checked_NameNoPartAbsent(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : Checked_NameNoPartHeld(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : Checked_NameNoResponsibility(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : Checked_NameNotResponsible(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : Checked_NameStale(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : Checked_NamePartyOfAnotherGraph(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : Checked_NameMemberNoHost(actor, expected_version, party_kind, FALSE, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : Checked_NameNeedsSeat(actor, expected_version, party_kind, TRUE, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : Checked_NameMemberNotSeated(actor, expected_version, party_kind, TRUE, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : Checked_NameSeatNotKnown(actor, expected_version, party_kind, TRUE, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : Checked_NameExists(actor, expected_version, party_kind, host_answers_installed, seat, TRUE)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : Checked_Name(actor, expected_version, party_kind, host_answers_installed, seat, FALSE)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderUnboundAbsent(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderUnboundHeld(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderNoPartAbsent(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderNoPartHeld(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderNoResponsibility(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderNotResponsible(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderStale(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderMemberNoHost(actor, expected_version, party_kind, FALSE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderNeedsSeat(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderMemberNotSeated(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderSeatNotKnown(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderNoHost(actor, expected_version, party_kind, FALSE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderNeedsGrant(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderNotGranted(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDeciderGrantNotKnown(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : Checked_BindDecider(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E host_answers_installed \in BOOLEAN : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverUnboundAbsent(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E host_answers_installed \in BOOLEAN : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverUnboundHeld(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E host_answers_installed \in BOOLEAN : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverByAnotherGraphAbsent(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E host_answers_installed \in BOOLEAN : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverByAnotherGraphHeld(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E host_answers_installed \in BOOLEAN : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverOfNothing(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E host_answers_installed \in BOOLEAN : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverByResponsible(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverNoHost(actor, actor_kind, expected_version, FALSE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverNeedsSuccession(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverNotSucceeding(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverSuccessionNotKnown(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverStale(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverNeedsTheUse(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverUseRefused(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOverUseNotKnown(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : Checked_TakeOverOnASpentSuccession(actor, actor_kind, expected_version, TRUE, succession, succession_use, TRUE)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : Checked_TakeOverOnAWrittenUse(actor, actor_kind, expected_version, TRUE, succession, succession_use, FALSE)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : Checked_TakeOver(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ Checked_RecordProposalStepNoResponsibility
    \/ Checked_RecordProposalStep

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
