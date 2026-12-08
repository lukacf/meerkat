---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Propose " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (WorkRulingActorRelationValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Answer " \o IF ((0..2) # {} /\ (WorkRulingActorRelationValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Rule " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (WorkRulingActorRelationValues) # {} /\ (WorkRulingGrantAnswerValues) # {} /\ (WorkRulingReplacedValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Supersede " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_ProposeUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_ProposeUnboundProposed(actor) ==
    /\ phase = "Proposed"
    /\ (actor = "Unbound")

GuardEnabled_ProposeUnboundRuled(actor) ==
    /\ phase = "Ruled"
    /\ (actor = "Unbound")

GuardEnabled_ProposeUnboundSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")

GuardEnabled_ProposeNoPartAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")

GuardEnabled_ProposeNoPartProposed(actor) ==
    /\ phase = "Proposed"
    /\ (actor = "Neither")

GuardEnabled_ProposeNoPartRuled(actor) ==
    /\ phase = "Ruled"
    /\ (actor = "Neither")

GuardEnabled_ProposeNoPartSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")

GuardEnabled_ProposeStaleAbsent(actor, expected_version, responsibility_version) ==
    /\ phase = "Absent"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)

GuardEnabled_ProposeStaleProposed(actor, expected_version, responsibility_version) ==
    /\ phase = "Proposed"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)

GuardEnabled_ProposeStaleRuled(actor, expected_version, responsibility_version) ==
    /\ phase = "Ruled"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)

GuardEnabled_ProposeStaleSuperseded(actor, expected_version, responsibility_version) ==
    /\ phase = "Superseded"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)

GuardEnabled_ProposeOnExistingProposed(actor, expected_version, responsibility_version) ==
    /\ phase = "Proposed"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)

GuardEnabled_ProposeOnExistingRuled(actor, expected_version, responsibility_version) ==
    /\ phase = "Ruled"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)

GuardEnabled_ProposeOnExistingSuperseded(actor, expected_version, responsibility_version) ==
    /\ phase = "Superseded"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)

GuardEnabled_ProposeWorkNotUnder(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Absent"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ (affects_under = FALSE)

GuardEnabled_Propose(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Absent"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ affects_under

GuardEnabled_AnswerUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_AnswerUnboundProposed(actor) ==
    /\ phase = "Proposed"
    /\ (actor = "Unbound")

GuardEnabled_AnswerUnboundRuled(actor) ==
    /\ phase = "Ruled"
    /\ (actor = "Unbound")

GuardEnabled_AnswerUnboundSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")

GuardEnabled_AnswerNoPartAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")

GuardEnabled_AnswerNoPartProposed(actor) ==
    /\ phase = "Proposed"
    /\ (actor = "Neither")

GuardEnabled_AnswerNoPartRuled(actor) ==
    /\ phase = "Ruled"
    /\ (actor = "Neither")

GuardEnabled_AnswerNoPartSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")

GuardEnabled_AnswerStaleAbsent(actor, expected_version, responsibility_version) ==
    /\ phase = "Absent"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)

GuardEnabled_AnswerStaleProposed(actor, expected_version, responsibility_version) ==
    /\ phase = "Proposed"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)

GuardEnabled_AnswerStaleRuled(actor, expected_version, responsibility_version) ==
    /\ phase = "Ruled"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)

GuardEnabled_AnswerStaleSuperseded(actor, expected_version, responsibility_version) ==
    /\ phase = "Superseded"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)

GuardEnabled_AnswerNoProposal(actor, expected_version, responsibility_version) ==
    /\ phase = "Absent"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)

GuardEnabled_AnswerNotOpenRuled(actor, expected_version, responsibility_version) ==
    /\ phase = "Ruled"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)

GuardEnabled_AnswerNotOpenSuperseded(actor, expected_version, responsibility_version) ==
    /\ phase = "Superseded"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)

GuardEnabled_Answer(actor, expected_version, responsibility_version) ==
    /\ phase = "Proposed"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)

GuardEnabled_RuleUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_RuleUnboundProposed(actor) ==
    /\ phase = "Proposed"
    /\ (actor = "Unbound")

GuardEnabled_RuleUnboundRuled(actor) ==
    /\ phase = "Ruled"
    /\ (actor = "Unbound")

GuardEnabled_RuleUnboundSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")

GuardEnabled_RuleNoPartAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")

GuardEnabled_RuleNoPartProposed(actor) ==
    /\ phase = "Proposed"
    /\ (actor = "Neither")

GuardEnabled_RuleNoPartRuled(actor) ==
    /\ phase = "Ruled"
    /\ (actor = "Neither")

GuardEnabled_RuleNoPartSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")

GuardEnabled_RuleNotDeciderAbsent(actor) ==
    /\ phase = "Absent"
    /\ takes_part_without_deciding(actor)

GuardEnabled_RuleNotDeciderProposed(actor) ==
    /\ phase = "Proposed"
    /\ takes_part_without_deciding(actor)

GuardEnabled_RuleNotDeciderRuled(actor) ==
    /\ phase = "Ruled"
    /\ takes_part_without_deciding(actor)

GuardEnabled_RuleNotDeciderSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ takes_part_without_deciding(actor)

GuardEnabled_RuleStaleAbsent(actor, expected_version, responsibility_version) ==
    /\ phase = "Absent"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)

GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)

GuardEnabled_RuleStaleRuled(actor, expected_version, responsibility_version) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)

GuardEnabled_RuleStaleSuperseded(actor, expected_version, responsibility_version) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)

GuardEnabled_RuleNoProposal(actor, expected_version, responsibility_version) ==
    /\ phase = "Absent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)

GuardEnabled_RuleNotOpenRuled(actor, expected_version, responsibility_version) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)

GuardEnabled_RuleNotOpenSuperseded(actor, expected_version, responsibility_version) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)

GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ (scope_within_binding = FALSE)

GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ (exceptions_within = FALSE)

GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ (replaces = "NotOperative")

GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ (replaces = "Operative")
    /\ (replacement_covers = FALSE)

GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ replacement_admitted(replaces, replacement_covers)
    /\ (host_answers_installed = FALSE)

GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ replacement_admitted(replaces, replacement_covers)
    /\ host_answers_installed
    /\ (grant = "NotAsked")

GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ replacement_admitted(replaces, replacement_covers)
    /\ host_answers_installed
    /\ (grant = "NotGranted")

GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ replacement_admitted(replaces, replacement_covers)
    /\ host_answers_installed
    /\ (grant = "NotKnown")

GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ (replaces = "Nothing")
    /\ host_answers_installed
    /\ (grant = "Granted")

GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ (replaces = "Operative")
    /\ replacement_covers
    /\ host_answers_installed
    /\ (grant = "Granted")

GuardEnabled_SupersedeNotOperativeAbsent ==
    /\ phase = "Absent"

GuardEnabled_SupersedeNotOperativeProposed ==
    /\ phase = "Proposed"

GuardEnabled_SupersedeNotOperativeSuperseded ==
    /\ phase = "Superseded"

GuardEnabled_SupersedeOfAnotherResponsibility(of_this_responsibility) ==
    /\ phase = "Ruled"
    /\ (of_this_responsibility = FALSE)

GuardEnabled_Supersede(of_this_responsibility) ==
    /\ phase = "Ruled"
    /\ of_this_responsibility

Checked_ProposeUnboundAbsent(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeUnboundAbsent(actor)
    /\ IF ((GuardEnabled_ProposeNoPartAbsent(actor)) \/ (GuardEnabled_ProposeStaleAbsent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeWorkNotUnder(actor, expected_version, responsibility_version, affects_under)) \/ (GuardEnabled_Propose(actor, expected_version, responsibility_version, affects_under)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeUnboundAbsent(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeUnboundProposed(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeUnboundProposed(actor)
    /\ IF ((GuardEnabled_ProposeNoPartProposed(actor)) \/ (GuardEnabled_ProposeStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeOnExistingProposed(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeUnboundProposed(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeUnboundRuled(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeUnboundRuled(actor)
    /\ IF ((GuardEnabled_ProposeNoPartRuled(actor)) \/ (GuardEnabled_ProposeStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeOnExistingRuled(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeUnboundRuled(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeUnboundSuperseded(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeUnboundSuperseded(actor)
    /\ IF ((GuardEnabled_ProposeNoPartSuperseded(actor)) \/ (GuardEnabled_ProposeStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeOnExistingSuperseded(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeUnboundSuperseded(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeNoPartAbsent(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeNoPartAbsent(actor)
    /\ IF ((GuardEnabled_ProposeUnboundAbsent(actor)) \/ (GuardEnabled_ProposeStaleAbsent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeWorkNotUnder(actor, expected_version, responsibility_version, affects_under)) \/ (GuardEnabled_Propose(actor, expected_version, responsibility_version, affects_under)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeNoPartAbsent(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeNoPartProposed(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeNoPartProposed(actor)
    /\ IF ((GuardEnabled_ProposeUnboundProposed(actor)) \/ (GuardEnabled_ProposeStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeOnExistingProposed(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeNoPartProposed(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeNoPartRuled(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeNoPartRuled(actor)
    /\ IF ((GuardEnabled_ProposeUnboundRuled(actor)) \/ (GuardEnabled_ProposeStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeOnExistingRuled(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeNoPartRuled(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeNoPartSuperseded(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeNoPartSuperseded(actor)
    /\ IF ((GuardEnabled_ProposeUnboundSuperseded(actor)) \/ (GuardEnabled_ProposeStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeOnExistingSuperseded(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeNoPartSuperseded(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeStaleAbsent(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeStaleAbsent(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_ProposeUnboundAbsent(actor)) \/ (GuardEnabled_ProposeNoPartAbsent(actor)) \/ (GuardEnabled_ProposeWorkNotUnder(actor, expected_version, responsibility_version, affects_under)) \/ (GuardEnabled_Propose(actor, expected_version, responsibility_version, affects_under)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeStaleAbsent(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeStaleProposed(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeStaleProposed(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_ProposeUnboundProposed(actor)) \/ (GuardEnabled_ProposeNoPartProposed(actor)) \/ (GuardEnabled_ProposeOnExistingProposed(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeStaleProposed(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeStaleRuled(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeStaleRuled(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_ProposeUnboundRuled(actor)) \/ (GuardEnabled_ProposeNoPartRuled(actor)) \/ (GuardEnabled_ProposeOnExistingRuled(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeStaleRuled(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeStaleSuperseded(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeStaleSuperseded(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_ProposeUnboundSuperseded(actor)) \/ (GuardEnabled_ProposeNoPartSuperseded(actor)) \/ (GuardEnabled_ProposeOnExistingSuperseded(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeStaleSuperseded(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeOnExistingProposed(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeOnExistingProposed(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_ProposeUnboundProposed(actor)) \/ (GuardEnabled_ProposeNoPartProposed(actor)) \/ (GuardEnabled_ProposeStaleProposed(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeOnExistingProposed(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeOnExistingRuled(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeOnExistingRuled(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_ProposeUnboundRuled(actor)) \/ (GuardEnabled_ProposeNoPartRuled(actor)) \/ (GuardEnabled_ProposeStaleRuled(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeOnExistingRuled(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeOnExistingSuperseded(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeOnExistingSuperseded(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_ProposeUnboundSuperseded(actor)) \/ (GuardEnabled_ProposeNoPartSuperseded(actor)) \/ (GuardEnabled_ProposeStaleSuperseded(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeOnExistingSuperseded(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeWorkNotUnder(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeWorkNotUnder(actor, expected_version, responsibility_version, affects_under)
    /\ IF ((GuardEnabled_ProposeUnboundAbsent(actor)) \/ (GuardEnabled_ProposeNoPartAbsent(actor)) \/ (GuardEnabled_ProposeStaleAbsent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_Propose(actor, expected_version, responsibility_version, affects_under)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeWorkNotUnder(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_Propose(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_Propose(actor, expected_version, responsibility_version, affects_under)
    /\ IF ((GuardEnabled_ProposeUnboundAbsent(actor)) \/ (GuardEnabled_ProposeNoPartAbsent(actor)) \/ (GuardEnabled_ProposeStaleAbsent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeWorkNotUnder(actor, expected_version, responsibility_version, affects_under)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ Propose(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_AnswerUnboundAbsent(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerUnboundAbsent(actor)
    /\ IF ((GuardEnabled_AnswerNoPartAbsent(actor)) \/ (GuardEnabled_AnswerStaleAbsent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_AnswerNoProposal(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerUnboundAbsent(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerUnboundProposed(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerUnboundProposed(actor)
    /\ IF ((GuardEnabled_AnswerNoPartProposed(actor)) \/ (GuardEnabled_AnswerStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_Answer(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerUnboundProposed(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerUnboundRuled(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerUnboundRuled(actor)
    /\ IF ((GuardEnabled_AnswerNoPartRuled(actor)) \/ (GuardEnabled_AnswerStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_AnswerNotOpenRuled(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerUnboundRuled(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerUnboundSuperseded(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerUnboundSuperseded(actor)
    /\ IF ((GuardEnabled_AnswerNoPartSuperseded(actor)) \/ (GuardEnabled_AnswerStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_AnswerNotOpenSuperseded(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerUnboundSuperseded(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerNoPartAbsent(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerNoPartAbsent(actor)
    /\ IF ((GuardEnabled_AnswerUnboundAbsent(actor)) \/ (GuardEnabled_AnswerStaleAbsent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_AnswerNoProposal(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerNoPartAbsent(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerNoPartProposed(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerNoPartProposed(actor)
    /\ IF ((GuardEnabled_AnswerUnboundProposed(actor)) \/ (GuardEnabled_AnswerStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_Answer(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerNoPartProposed(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerNoPartRuled(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerNoPartRuled(actor)
    /\ IF ((GuardEnabled_AnswerUnboundRuled(actor)) \/ (GuardEnabled_AnswerStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_AnswerNotOpenRuled(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerNoPartRuled(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerNoPartSuperseded(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerNoPartSuperseded(actor)
    /\ IF ((GuardEnabled_AnswerUnboundSuperseded(actor)) \/ (GuardEnabled_AnswerStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_AnswerNotOpenSuperseded(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerNoPartSuperseded(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerStaleAbsent(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerStaleAbsent(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundAbsent(actor)) \/ (GuardEnabled_AnswerNoPartAbsent(actor)) \/ (GuardEnabled_AnswerNoProposal(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerStaleAbsent(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerStaleProposed(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerStaleProposed(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundProposed(actor)) \/ (GuardEnabled_AnswerNoPartProposed(actor)) \/ (GuardEnabled_Answer(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerStaleProposed(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerStaleRuled(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerStaleRuled(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundRuled(actor)) \/ (GuardEnabled_AnswerNoPartRuled(actor)) \/ (GuardEnabled_AnswerNotOpenRuled(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerStaleRuled(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerStaleSuperseded(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerStaleSuperseded(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundSuperseded(actor)) \/ (GuardEnabled_AnswerNoPartSuperseded(actor)) \/ (GuardEnabled_AnswerNotOpenSuperseded(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerStaleSuperseded(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerNoProposal(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerNoProposal(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundAbsent(actor)) \/ (GuardEnabled_AnswerNoPartAbsent(actor)) \/ (GuardEnabled_AnswerStaleAbsent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerNoProposal(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerNotOpenRuled(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerNotOpenRuled(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundRuled(actor)) \/ (GuardEnabled_AnswerNoPartRuled(actor)) \/ (GuardEnabled_AnswerStaleRuled(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerNotOpenRuled(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerNotOpenSuperseded(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerNotOpenSuperseded(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundSuperseded(actor)) \/ (GuardEnabled_AnswerNoPartSuperseded(actor)) \/ (GuardEnabled_AnswerStaleSuperseded(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerNotOpenSuperseded(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_Answer(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_Answer(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundProposed(actor)) \/ (GuardEnabled_AnswerNoPartProposed(actor)) \/ (GuardEnabled_AnswerStaleProposed(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ Answer(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_RuleUnboundAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleUnboundAbsent(actor)
    /\ IF ((GuardEnabled_RuleNoPartAbsent(actor)) \/ (GuardEnabled_RuleNotDeciderAbsent(actor)) \/ (GuardEnabled_RuleStaleAbsent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNoProposal(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleUnboundAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleUnboundProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleUnboundProposed(actor)
    /\ IF ((GuardEnabled_RuleNoPartProposed(actor)) \/ (GuardEnabled_RuleNotDeciderProposed(actor)) \/ (GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)) \/ (GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)) \/ (GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)) \/ (GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)) \/ (GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)) \/ (GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)) \/ (GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleUnboundProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleUnboundRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleUnboundRuled(actor)
    /\ IF ((GuardEnabled_RuleNoPartRuled(actor)) \/ (GuardEnabled_RuleNotDeciderRuled(actor)) \/ (GuardEnabled_RuleStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenRuled(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleUnboundRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleUnboundSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleUnboundSuperseded(actor)
    /\ IF ((GuardEnabled_RuleNoPartSuperseded(actor)) \/ (GuardEnabled_RuleNotDeciderSuperseded(actor)) \/ (GuardEnabled_RuleStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenSuperseded(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleUnboundSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNoPartAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNoPartAbsent(actor)
    /\ IF ((GuardEnabled_RuleUnboundAbsent(actor)) \/ (GuardEnabled_RuleNotDeciderAbsent(actor)) \/ (GuardEnabled_RuleStaleAbsent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNoProposal(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNoPartAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNoPartProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNoPartProposed(actor)
    /\ IF ((GuardEnabled_RuleUnboundProposed(actor)) \/ (GuardEnabled_RuleNotDeciderProposed(actor)) \/ (GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)) \/ (GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)) \/ (GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)) \/ (GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)) \/ (GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)) \/ (GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)) \/ (GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNoPartProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNoPartRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNoPartRuled(actor)
    /\ IF ((GuardEnabled_RuleUnboundRuled(actor)) \/ (GuardEnabled_RuleNotDeciderRuled(actor)) \/ (GuardEnabled_RuleStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenRuled(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNoPartRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNoPartSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNoPartSuperseded(actor)
    /\ IF ((GuardEnabled_RuleUnboundSuperseded(actor)) \/ (GuardEnabled_RuleNotDeciderSuperseded(actor)) \/ (GuardEnabled_RuleStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenSuperseded(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNoPartSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNotDeciderAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNotDeciderAbsent(actor)
    /\ IF ((GuardEnabled_RuleUnboundAbsent(actor)) \/ (GuardEnabled_RuleNoPartAbsent(actor)) \/ (GuardEnabled_RuleStaleAbsent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNoProposal(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNotDeciderAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNotDeciderProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNotDeciderProposed(actor)
    /\ IF ((GuardEnabled_RuleUnboundProposed(actor)) \/ (GuardEnabled_RuleNoPartProposed(actor)) \/ (GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)) \/ (GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)) \/ (GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)) \/ (GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)) \/ (GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)) \/ (GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)) \/ (GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNotDeciderProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNotDeciderRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNotDeciderRuled(actor)
    /\ IF ((GuardEnabled_RuleUnboundRuled(actor)) \/ (GuardEnabled_RuleNoPartRuled(actor)) \/ (GuardEnabled_RuleStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenRuled(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNotDeciderRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNotDeciderSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNotDeciderSuperseded(actor)
    /\ IF ((GuardEnabled_RuleUnboundSuperseded(actor)) \/ (GuardEnabled_RuleNoPartSuperseded(actor)) \/ (GuardEnabled_RuleStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenSuperseded(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNotDeciderSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleStaleAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleStaleAbsent(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_RuleUnboundAbsent(actor)) \/ (GuardEnabled_RuleNoPartAbsent(actor)) \/ (GuardEnabled_RuleNotDeciderAbsent(actor)) \/ (GuardEnabled_RuleNoProposal(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleStaleAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleStaleProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_RuleUnboundProposed(actor)) \/ (GuardEnabled_RuleNoPartProposed(actor)) \/ (GuardEnabled_RuleNotDeciderProposed(actor)) \/ (GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)) \/ (GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)) \/ (GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)) \/ (GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)) \/ (GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)) \/ (GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)) \/ (GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleStaleProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleStaleRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleStaleRuled(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_RuleUnboundRuled(actor)) \/ (GuardEnabled_RuleNoPartRuled(actor)) \/ (GuardEnabled_RuleNotDeciderRuled(actor)) \/ (GuardEnabled_RuleNotOpenRuled(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleStaleRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleStaleSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleStaleSuperseded(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_RuleUnboundSuperseded(actor)) \/ (GuardEnabled_RuleNoPartSuperseded(actor)) \/ (GuardEnabled_RuleNotDeciderSuperseded(actor)) \/ (GuardEnabled_RuleNotOpenSuperseded(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleStaleSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNoProposal(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNoProposal(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_RuleUnboundAbsent(actor)) \/ (GuardEnabled_RuleNoPartAbsent(actor)) \/ (GuardEnabled_RuleNotDeciderAbsent(actor)) \/ (GuardEnabled_RuleStaleAbsent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNoProposal(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNotOpenRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNotOpenRuled(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_RuleUnboundRuled(actor)) \/ (GuardEnabled_RuleNoPartRuled(actor)) \/ (GuardEnabled_RuleNotDeciderRuled(actor)) \/ (GuardEnabled_RuleStaleRuled(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNotOpenRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNotOpenSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNotOpenSuperseded(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_RuleUnboundSuperseded(actor)) \/ (GuardEnabled_RuleNoPartSuperseded(actor)) \/ (GuardEnabled_RuleNotDeciderSuperseded(actor)) \/ (GuardEnabled_RuleStaleSuperseded(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNotOpenSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)
    /\ IF ((GuardEnabled_RuleUnboundProposed(actor)) \/ (GuardEnabled_RuleNoPartProposed(actor)) \/ (GuardEnabled_RuleNotDeciderProposed(actor)) \/ (GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)) \/ (GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)) \/ (GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)) \/ (GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)) \/ (GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)) \/ (GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)
    /\ IF ((GuardEnabled_RuleUnboundProposed(actor)) \/ (GuardEnabled_RuleNoPartProposed(actor)) \/ (GuardEnabled_RuleNotDeciderProposed(actor)) \/ (GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)) \/ (GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)) \/ (GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)) \/ (GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)) \/ (GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)) \/ (GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)
    /\ IF ((GuardEnabled_RuleUnboundProposed(actor)) \/ (GuardEnabled_RuleNoPartProposed(actor)) \/ (GuardEnabled_RuleNotDeciderProposed(actor)) \/ (GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)) \/ (GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)) \/ (GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)) \/ (GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)) \/ (GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)) \/ (GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)
    /\ IF ((GuardEnabled_RuleUnboundProposed(actor)) \/ (GuardEnabled_RuleNoPartProposed(actor)) \/ (GuardEnabled_RuleNotDeciderProposed(actor)) \/ (GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)) \/ (GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)) \/ (GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)) \/ (GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)) \/ (GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)) \/ (GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)
    /\ IF ((GuardEnabled_RuleUnboundProposed(actor)) \/ (GuardEnabled_RuleNoPartProposed(actor)) \/ (GuardEnabled_RuleNotDeciderProposed(actor)) \/ (GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)) \/ (GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)) \/ (GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)) \/ (GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)) \/ (GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)) \/ (GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    /\ IF ((GuardEnabled_RuleUnboundProposed(actor)) \/ (GuardEnabled_RuleNoPartProposed(actor)) \/ (GuardEnabled_RuleNotDeciderProposed(actor)) \/ (GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)) \/ (GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)) \/ (GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)) \/ (GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)) \/ (GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)) \/ (GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)) \/ (GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    /\ IF ((GuardEnabled_RuleUnboundProposed(actor)) \/ (GuardEnabled_RuleNoPartProposed(actor)) \/ (GuardEnabled_RuleNotDeciderProposed(actor)) \/ (GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)) \/ (GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)) \/ (GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)) \/ (GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)) \/ (GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)) \/ (GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)) \/ (GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    /\ IF ((GuardEnabled_RuleUnboundProposed(actor)) \/ (GuardEnabled_RuleNoPartProposed(actor)) \/ (GuardEnabled_RuleNotDeciderProposed(actor)) \/ (GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)) \/ (GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)) \/ (GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)) \/ (GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)) \/ (GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)) \/ (GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)) \/ (GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)
    /\ IF ((GuardEnabled_RuleUnboundProposed(actor)) \/ (GuardEnabled_RuleNoPartProposed(actor)) \/ (GuardEnabled_RuleNotDeciderProposed(actor)) \/ (GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)) \/ (GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)) \/ (GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)) \/ (GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)) \/ (GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)) \/ (GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    /\ IF ((GuardEnabled_RuleUnboundProposed(actor)) \/ (GuardEnabled_RuleNoPartProposed(actor)) \/ (GuardEnabled_RuleNotDeciderProposed(actor)) \/ (GuardEnabled_RuleStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding)) \/ (GuardEnabled_RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within)) \/ (GuardEnabled_RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces)) \/ (GuardEnabled_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers)) \/ (GuardEnabled_RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed)) \/ (GuardEnabled_RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)) \/ (GuardEnabled_RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, host_answers_installed, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOperativeAbsent(of_this_responsibility) ==
    /\ SupersedeNotOperativeAbsent(of_this_responsibility)
    /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOperativeProposed(of_this_responsibility) ==
    /\ SupersedeNotOperativeProposed(of_this_responsibility)
    /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOperativeSuperseded(of_this_responsibility) ==
    /\ SupersedeNotOperativeSuperseded(of_this_responsibility)
    /\ ambiguous_transition' = FALSE

Checked_SupersedeOfAnotherResponsibility(of_this_responsibility) ==
    /\ GuardEnabled_SupersedeOfAnotherResponsibility(of_this_responsibility)
    /\ IF ((GuardEnabled_Supersede(of_this_responsibility)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeOfAnotherResponsibility(of_this_responsibility)
            /\ ambiguous_transition' = FALSE

Checked_Supersede(of_this_responsibility) ==
    /\ GuardEnabled_Supersede(of_this_responsibility)
    /\ IF ((GuardEnabled_SupersedeOfAnotherResponsibility(of_this_responsibility)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ Supersede(of_this_responsibility)
            /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeUnboundAbsent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeUnboundProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeUnboundRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeUnboundSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeNoPartAbsent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeNoPartProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeNoPartRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeNoPartSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeStaleAbsent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeStaleProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeStaleRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeStaleSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeOnExistingProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeOnExistingRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeOnExistingSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_ProposeWorkNotUnder(actor, expected_version, responsibility_version, FALSE)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_Propose(actor, expected_version, responsibility_version, TRUE)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerUnboundAbsent(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerUnboundProposed(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerUnboundRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerUnboundSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNoPartAbsent(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNoPartProposed(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNoPartRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNoPartSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerStaleAbsent(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerStaleProposed(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerStaleRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerStaleSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNoProposal(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNotOpenRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNotOpenSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_Answer(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleUnboundAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleUnboundProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleUnboundRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleUnboundSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoPartAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoPartProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoPartRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoPartSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotDeciderAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotDeciderProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotDeciderRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotDeciderSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleStaleAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleStaleProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleStaleRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleStaleSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoProposal(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotOpenRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotOpenSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleOutsideScope(actor, expected_version, responsibility_version, FALSE, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleExceptionOutside(actor, expected_version, responsibility_version, TRUE, FALSE, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleReplacedNotOperative(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleReplacementTooNarrow(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, FALSE, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoHost(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, replacement_covers, FALSE, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNeedsGrant(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, replacement_covers, TRUE, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotGranted(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, replacement_covers, TRUE, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleGrantNotKnown(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, replacement_covers, TRUE, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleFirst(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, replacement_covers, TRUE, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleReplacing(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, TRUE, TRUE, grant)
    \/ (phase = "Absent") /\ \E of_this_responsibility \in BOOLEAN : Checked_SupersedeNotOperativeAbsent(of_this_responsibility)
    \/ (phase = "Proposed") /\ \E of_this_responsibility \in BOOLEAN : Checked_SupersedeNotOperativeProposed(of_this_responsibility)
    \/ (phase = "Superseded") /\ \E of_this_responsibility \in BOOLEAN : Checked_SupersedeNotOperativeSuperseded(of_this_responsibility)
    \/ Checked_SupersedeOfAnotherResponsibility(FALSE)
    \/ Checked_Supersede(TRUE)
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
