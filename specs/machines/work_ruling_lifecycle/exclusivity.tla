---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Propose " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (WorkRulingActorRelationValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Answer " \o IF ((0..2) # {} /\ (WorkRulingActorRelationValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Rule " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (WorkRulingActorRelationValues) # {} /\ (WorkRulingGrantAnswerValues) # {} /\ (WorkRulingReplacedValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Supersede " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Withdraw " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (WorkRulingActorRelationValues) # {} /\ (WorkRulingGrantAnswerValues) # {} /\ (WorkRulingWithdrawalValues) # {}) THEN "eligible" ELSE "empty")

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

GuardEnabled_ProposeUnboundRevoked(actor) ==
    /\ phase = "Revoked"
    /\ (actor = "Unbound")

GuardEnabled_ProposeUnboundSpent(actor) ==
    /\ phase = "Spent"
    /\ (actor = "Unbound")

GuardEnabled_ProposeUnboundDeleted(actor) ==
    /\ phase = "Deleted"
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

GuardEnabled_ProposeNoPartRevoked(actor) ==
    /\ phase = "Revoked"
    /\ (actor = "Neither")

GuardEnabled_ProposeNoPartSpent(actor) ==
    /\ phase = "Spent"
    /\ (actor = "Neither")

GuardEnabled_ProposeNoPartDeleted(actor) ==
    /\ phase = "Deleted"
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

GuardEnabled_ProposeStaleRevoked(actor, expected_version, responsibility_version) ==
    /\ phase = "Revoked"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)

GuardEnabled_ProposeStaleSpent(actor, expected_version, responsibility_version) ==
    /\ phase = "Spent"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)

GuardEnabled_ProposeStaleDeleted(actor, expected_version, responsibility_version) ==
    /\ phase = "Deleted"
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

GuardEnabled_ProposeOnExistingRevoked(actor, expected_version, responsibility_version) ==
    /\ phase = "Revoked"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)

GuardEnabled_ProposeOnExistingSpent(actor, expected_version, responsibility_version) ==
    /\ phase = "Spent"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)

GuardEnabled_ProposeOnExistingDeleted(actor, expected_version, responsibility_version) ==
    /\ phase = "Deleted"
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

GuardEnabled_AnswerUnboundRevoked(actor) ==
    /\ phase = "Revoked"
    /\ (actor = "Unbound")

GuardEnabled_AnswerUnboundSpent(actor) ==
    /\ phase = "Spent"
    /\ (actor = "Unbound")

GuardEnabled_AnswerUnboundDeleted(actor) ==
    /\ phase = "Deleted"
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

GuardEnabled_AnswerNoPartRevoked(actor) ==
    /\ phase = "Revoked"
    /\ (actor = "Neither")

GuardEnabled_AnswerNoPartSpent(actor) ==
    /\ phase = "Spent"
    /\ (actor = "Neither")

GuardEnabled_AnswerNoPartDeleted(actor) ==
    /\ phase = "Deleted"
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

GuardEnabled_AnswerStaleRevoked(actor, expected_version, responsibility_version) ==
    /\ phase = "Revoked"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)

GuardEnabled_AnswerStaleSpent(actor, expected_version, responsibility_version) ==
    /\ phase = "Spent"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)

GuardEnabled_AnswerStaleDeleted(actor, expected_version, responsibility_version) ==
    /\ phase = "Deleted"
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

GuardEnabled_AnswerNotOpenRevoked(actor, expected_version, responsibility_version) ==
    /\ phase = "Revoked"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)

GuardEnabled_AnswerNotOpenSpent(actor, expected_version, responsibility_version) ==
    /\ phase = "Spent"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)

GuardEnabled_AnswerNotOpenDeleted(actor, expected_version, responsibility_version) ==
    /\ phase = "Deleted"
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

GuardEnabled_RuleUnboundRevoked(actor) ==
    /\ phase = "Revoked"
    /\ (actor = "Unbound")

GuardEnabled_RuleUnboundSpent(actor) ==
    /\ phase = "Spent"
    /\ (actor = "Unbound")

GuardEnabled_RuleUnboundDeleted(actor) ==
    /\ phase = "Deleted"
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

GuardEnabled_RuleNoPartRevoked(actor) ==
    /\ phase = "Revoked"
    /\ (actor = "Neither")

GuardEnabled_RuleNoPartSpent(actor) ==
    /\ phase = "Spent"
    /\ (actor = "Neither")

GuardEnabled_RuleNoPartDeleted(actor) ==
    /\ phase = "Deleted"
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

GuardEnabled_RuleNotDeciderRevoked(actor) ==
    /\ phase = "Revoked"
    /\ takes_part_without_deciding(actor)

GuardEnabled_RuleNotDeciderSpent(actor) ==
    /\ phase = "Spent"
    /\ takes_part_without_deciding(actor)

GuardEnabled_RuleNotDeciderDeleted(actor) ==
    /\ phase = "Deleted"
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

GuardEnabled_RuleStaleRevoked(actor, expected_version, responsibility_version) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)

GuardEnabled_RuleStaleSpent(actor, expected_version, responsibility_version) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)

GuardEnabled_RuleStaleDeleted(actor, expected_version, responsibility_version) ==
    /\ phase = "Deleted"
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

GuardEnabled_RuleNotOpenRevoked(actor, expected_version, responsibility_version) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)

GuardEnabled_RuleNotOpenSpent(actor, expected_version, responsibility_version) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)

GuardEnabled_RuleNotOpenDeleted(actor, expected_version, responsibility_version) ==
    /\ phase = "Deleted"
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

GuardEnabled_SupersedeNotOperativeRevoked ==
    /\ phase = "Revoked"

GuardEnabled_SupersedeNotOperativeSpent ==
    /\ phase = "Spent"

GuardEnabled_SupersedeNotOperativeDeleted ==
    /\ phase = "Deleted"

GuardEnabled_SupersedeOfAnotherResponsibility(of_this_responsibility) ==
    /\ phase = "Ruled"
    /\ (of_this_responsibility = FALSE)

GuardEnabled_Supersede(of_this_responsibility) ==
    /\ phase = "Ruled"
    /\ of_this_responsibility

GuardEnabled_WithdrawUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundProposed(actor) ==
    /\ phase = "Proposed"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundRuled(actor) ==
    /\ phase = "Ruled"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundRevoked(actor) ==
    /\ phase = "Revoked"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundSpent(actor) ==
    /\ phase = "Spent"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundDeleted(actor) ==
    /\ phase = "Deleted"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawNoPartAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartProposed(actor) ==
    /\ phase = "Proposed"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartRuled(actor) ==
    /\ phase = "Ruled"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartRevoked(actor) ==
    /\ phase = "Revoked"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartSpent(actor) ==
    /\ phase = "Spent"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartDeleted(actor) ==
    /\ phase = "Deleted"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNotDeciderAbsent(actor) ==
    /\ phase = "Absent"
    /\ takes_part_without_deciding(actor)

GuardEnabled_WithdrawNotDeciderProposed(actor) ==
    /\ phase = "Proposed"
    /\ takes_part_without_deciding(actor)

GuardEnabled_WithdrawNotDeciderRuled(actor) ==
    /\ phase = "Ruled"
    /\ takes_part_without_deciding(actor)

GuardEnabled_WithdrawNotDeciderSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ takes_part_without_deciding(actor)

GuardEnabled_WithdrawNotDeciderRevoked(actor) ==
    /\ phase = "Revoked"
    /\ takes_part_without_deciding(actor)

GuardEnabled_WithdrawNotDeciderSpent(actor) ==
    /\ phase = "Spent"
    /\ takes_part_without_deciding(actor)

GuardEnabled_WithdrawNotDeciderDeleted(actor) ==
    /\ phase = "Deleted"
    /\ takes_part_without_deciding(actor)

GuardEnabled_WithdrawStaleAbsent(actor, expected_version, responsibility_version) ==
    /\ phase = "Absent"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)

GuardEnabled_WithdrawStaleProposed(actor, expected_version, responsibility_version) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)

GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)

GuardEnabled_WithdrawStaleSuperseded(actor, expected_version, responsibility_version) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)

GuardEnabled_WithdrawStaleRevoked(actor, expected_version, responsibility_version) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)

GuardEnabled_WithdrawStaleSpent(actor, expected_version, responsibility_version) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)

GuardEnabled_WithdrawStaleDeleted(actor, expected_version, responsibility_version) ==
    /\ phase = "Deleted"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)

GuardEnabled_WithdrawNotOperativeAbsent(actor, expected_version, responsibility_version) ==
    /\ phase = "Absent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)

GuardEnabled_WithdrawNotOperativeProposed(actor, expected_version, responsibility_version) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)

GuardEnabled_WithdrawNotOperativeDeleted(actor, expected_version, responsibility_version) ==
    /\ phase = "Deleted"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)

GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ (original_decider = FALSE)

GuardEnabled_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ (original_decider = FALSE)

GuardEnabled_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ (original_decider = FALSE)

GuardEnabled_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ (original_decider = FALSE)

GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ (scope_within_binding = FALSE)

GuardEnabled_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ (scope_within_binding = FALSE)

GuardEnabled_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ (scope_within_binding = FALSE)

GuardEnabled_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ (scope_within_binding = FALSE)

GuardEnabled_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action # "Delete")

GuardEnabled_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action # "Delete")

GuardEnabled_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action # "Delete")

GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Spend")
    /\ (spendable = FALSE)

GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (IF (action # "Spend") THEN TRUE ELSE spendable)
    /\ (grant = "NotAsked")

GuardEnabled_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotAsked")

GuardEnabled_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotAsked")

GuardEnabled_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotAsked")

GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (IF (action # "Spend") THEN TRUE ELSE spendable)
    /\ (grant = "NotGranted")

GuardEnabled_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotGranted")

GuardEnabled_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotGranted")

GuardEnabled_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotGranted")

GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (IF (action # "Spend") THEN TRUE ELSE spendable)
    /\ (grant = "NotKnown")

GuardEnabled_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotKnown")

GuardEnabled_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotKnown")

GuardEnabled_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotKnown")

GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (grant = "Granted")
    /\ (action = "Revoke")

GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (grant = "Granted")
    /\ (action = "Spend")
    /\ spendable

GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant) ==
    /\ phase = "Ruled" \/ phase = "Superseded" \/ phase = "Revoked" \/ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (grant = "Granted")
    /\ (action = "Delete")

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

Checked_ProposeUnboundRevoked(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeUnboundRevoked(actor)
    /\ IF ((GuardEnabled_ProposeNoPartRevoked(actor)) \/ (GuardEnabled_ProposeStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeOnExistingRevoked(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeUnboundRevoked(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeUnboundSpent(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeUnboundSpent(actor)
    /\ IF ((GuardEnabled_ProposeNoPartSpent(actor)) \/ (GuardEnabled_ProposeStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeOnExistingSpent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeUnboundSpent(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeUnboundDeleted(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeUnboundDeleted(actor)
    /\ IF ((GuardEnabled_ProposeNoPartDeleted(actor)) \/ (GuardEnabled_ProposeStaleDeleted(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeOnExistingDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeUnboundDeleted(actor, expected_version, responsibility_version, affects_under)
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

Checked_ProposeNoPartRevoked(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeNoPartRevoked(actor)
    /\ IF ((GuardEnabled_ProposeUnboundRevoked(actor)) \/ (GuardEnabled_ProposeStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeOnExistingRevoked(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeNoPartRevoked(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeNoPartSpent(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeNoPartSpent(actor)
    /\ IF ((GuardEnabled_ProposeUnboundSpent(actor)) \/ (GuardEnabled_ProposeStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeOnExistingSpent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeNoPartSpent(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeNoPartDeleted(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeNoPartDeleted(actor)
    /\ IF ((GuardEnabled_ProposeUnboundDeleted(actor)) \/ (GuardEnabled_ProposeStaleDeleted(actor, expected_version, responsibility_version)) \/ (GuardEnabled_ProposeOnExistingDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeNoPartDeleted(actor, expected_version, responsibility_version, affects_under)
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

Checked_ProposeStaleRevoked(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeStaleRevoked(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_ProposeUnboundRevoked(actor)) \/ (GuardEnabled_ProposeNoPartRevoked(actor)) \/ (GuardEnabled_ProposeOnExistingRevoked(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeStaleRevoked(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeStaleSpent(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeStaleSpent(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_ProposeUnboundSpent(actor)) \/ (GuardEnabled_ProposeNoPartSpent(actor)) \/ (GuardEnabled_ProposeOnExistingSpent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeStaleSpent(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeStaleDeleted(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeStaleDeleted(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_ProposeUnboundDeleted(actor)) \/ (GuardEnabled_ProposeNoPartDeleted(actor)) \/ (GuardEnabled_ProposeOnExistingDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeStaleDeleted(actor, expected_version, responsibility_version, affects_under)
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

Checked_ProposeOnExistingRevoked(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeOnExistingRevoked(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_ProposeUnboundRevoked(actor)) \/ (GuardEnabled_ProposeNoPartRevoked(actor)) \/ (GuardEnabled_ProposeStaleRevoked(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeOnExistingRevoked(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeOnExistingSpent(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeOnExistingSpent(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_ProposeUnboundSpent(actor)) \/ (GuardEnabled_ProposeNoPartSpent(actor)) \/ (GuardEnabled_ProposeStaleSpent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeOnExistingSpent(actor, expected_version, responsibility_version, affects_under)
            /\ ambiguous_transition' = FALSE

Checked_ProposeOnExistingDeleted(actor, expected_version, responsibility_version, affects_under) ==
    /\ GuardEnabled_ProposeOnExistingDeleted(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_ProposeUnboundDeleted(actor)) \/ (GuardEnabled_ProposeNoPartDeleted(actor)) \/ (GuardEnabled_ProposeStaleDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ProposeOnExistingDeleted(actor, expected_version, responsibility_version, affects_under)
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

Checked_AnswerUnboundRevoked(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerUnboundRevoked(actor)
    /\ IF ((GuardEnabled_AnswerNoPartRevoked(actor)) \/ (GuardEnabled_AnswerStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_AnswerNotOpenRevoked(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerUnboundRevoked(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerUnboundSpent(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerUnboundSpent(actor)
    /\ IF ((GuardEnabled_AnswerNoPartSpent(actor)) \/ (GuardEnabled_AnswerStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_AnswerNotOpenSpent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerUnboundSpent(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerUnboundDeleted(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerUnboundDeleted(actor)
    /\ IF ((GuardEnabled_AnswerNoPartDeleted(actor)) \/ (GuardEnabled_AnswerStaleDeleted(actor, expected_version, responsibility_version)) \/ (GuardEnabled_AnswerNotOpenDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerUnboundDeleted(actor, expected_version, responsibility_version)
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

Checked_AnswerNoPartRevoked(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerNoPartRevoked(actor)
    /\ IF ((GuardEnabled_AnswerUnboundRevoked(actor)) \/ (GuardEnabled_AnswerStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_AnswerNotOpenRevoked(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerNoPartRevoked(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerNoPartSpent(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerNoPartSpent(actor)
    /\ IF ((GuardEnabled_AnswerUnboundSpent(actor)) \/ (GuardEnabled_AnswerStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_AnswerNotOpenSpent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerNoPartSpent(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerNoPartDeleted(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerNoPartDeleted(actor)
    /\ IF ((GuardEnabled_AnswerUnboundDeleted(actor)) \/ (GuardEnabled_AnswerStaleDeleted(actor, expected_version, responsibility_version)) \/ (GuardEnabled_AnswerNotOpenDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerNoPartDeleted(actor, expected_version, responsibility_version)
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

Checked_AnswerStaleRevoked(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerStaleRevoked(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundRevoked(actor)) \/ (GuardEnabled_AnswerNoPartRevoked(actor)) \/ (GuardEnabled_AnswerNotOpenRevoked(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerStaleRevoked(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerStaleSpent(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerStaleSpent(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundSpent(actor)) \/ (GuardEnabled_AnswerNoPartSpent(actor)) \/ (GuardEnabled_AnswerNotOpenSpent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerStaleSpent(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerStaleDeleted(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerStaleDeleted(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundDeleted(actor)) \/ (GuardEnabled_AnswerNoPartDeleted(actor)) \/ (GuardEnabled_AnswerNotOpenDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerStaleDeleted(actor, expected_version, responsibility_version)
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

Checked_AnswerNotOpenRevoked(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerNotOpenRevoked(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundRevoked(actor)) \/ (GuardEnabled_AnswerNoPartRevoked(actor)) \/ (GuardEnabled_AnswerStaleRevoked(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerNotOpenRevoked(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerNotOpenSpent(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerNotOpenSpent(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundSpent(actor)) \/ (GuardEnabled_AnswerNoPartSpent(actor)) \/ (GuardEnabled_AnswerStaleSpent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerNotOpenSpent(actor, expected_version, responsibility_version)
            /\ ambiguous_transition' = FALSE

Checked_AnswerNotOpenDeleted(actor, expected_version, responsibility_version) ==
    /\ GuardEnabled_AnswerNotOpenDeleted(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_AnswerUnboundDeleted(actor)) \/ (GuardEnabled_AnswerNoPartDeleted(actor)) \/ (GuardEnabled_AnswerStaleDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AnswerNotOpenDeleted(actor, expected_version, responsibility_version)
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

Checked_RuleUnboundRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleUnboundRevoked(actor)
    /\ IF ((GuardEnabled_RuleNoPartRevoked(actor)) \/ (GuardEnabled_RuleNotDeciderRevoked(actor)) \/ (GuardEnabled_RuleStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenRevoked(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleUnboundRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleUnboundSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleUnboundSpent(actor)
    /\ IF ((GuardEnabled_RuleNoPartSpent(actor)) \/ (GuardEnabled_RuleNotDeciderSpent(actor)) \/ (GuardEnabled_RuleStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenSpent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleUnboundSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleUnboundDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleUnboundDeleted(actor)
    /\ IF ((GuardEnabled_RuleNoPartDeleted(actor)) \/ (GuardEnabled_RuleNotDeciderDeleted(actor)) \/ (GuardEnabled_RuleStaleDeleted(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleUnboundDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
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

Checked_RuleNoPartRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNoPartRevoked(actor)
    /\ IF ((GuardEnabled_RuleUnboundRevoked(actor)) \/ (GuardEnabled_RuleNotDeciderRevoked(actor)) \/ (GuardEnabled_RuleStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenRevoked(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNoPartRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNoPartSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNoPartSpent(actor)
    /\ IF ((GuardEnabled_RuleUnboundSpent(actor)) \/ (GuardEnabled_RuleNotDeciderSpent(actor)) \/ (GuardEnabled_RuleStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenSpent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNoPartSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNoPartDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNoPartDeleted(actor)
    /\ IF ((GuardEnabled_RuleUnboundDeleted(actor)) \/ (GuardEnabled_RuleNotDeciderDeleted(actor)) \/ (GuardEnabled_RuleStaleDeleted(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNoPartDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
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

Checked_RuleNotDeciderRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNotDeciderRevoked(actor)
    /\ IF ((GuardEnabled_RuleUnboundRevoked(actor)) \/ (GuardEnabled_RuleNoPartRevoked(actor)) \/ (GuardEnabled_RuleStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenRevoked(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNotDeciderRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNotDeciderSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNotDeciderSpent(actor)
    /\ IF ((GuardEnabled_RuleUnboundSpent(actor)) \/ (GuardEnabled_RuleNoPartSpent(actor)) \/ (GuardEnabled_RuleStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenSpent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNotDeciderSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNotDeciderDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNotDeciderDeleted(actor)
    /\ IF ((GuardEnabled_RuleUnboundDeleted(actor)) \/ (GuardEnabled_RuleNoPartDeleted(actor)) \/ (GuardEnabled_RuleStaleDeleted(actor, expected_version, responsibility_version)) \/ (GuardEnabled_RuleNotOpenDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNotDeciderDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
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

Checked_RuleStaleRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleStaleRevoked(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_RuleUnboundRevoked(actor)) \/ (GuardEnabled_RuleNoPartRevoked(actor)) \/ (GuardEnabled_RuleNotDeciderRevoked(actor)) \/ (GuardEnabled_RuleNotOpenRevoked(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleStaleRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleStaleSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleStaleSpent(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_RuleUnboundSpent(actor)) \/ (GuardEnabled_RuleNoPartSpent(actor)) \/ (GuardEnabled_RuleNotDeciderSpent(actor)) \/ (GuardEnabled_RuleNotOpenSpent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleStaleSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleStaleDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleStaleDeleted(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_RuleUnboundDeleted(actor)) \/ (GuardEnabled_RuleNoPartDeleted(actor)) \/ (GuardEnabled_RuleNotDeciderDeleted(actor)) \/ (GuardEnabled_RuleNotOpenDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleStaleDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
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

Checked_RuleNotOpenRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNotOpenRevoked(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_RuleUnboundRevoked(actor)) \/ (GuardEnabled_RuleNoPartRevoked(actor)) \/ (GuardEnabled_RuleNotDeciderRevoked(actor)) \/ (GuardEnabled_RuleStaleRevoked(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNotOpenRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNotOpenSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNotOpenSpent(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_RuleUnboundSpent(actor)) \/ (GuardEnabled_RuleNoPartSpent(actor)) \/ (GuardEnabled_RuleNotDeciderSpent(actor)) \/ (GuardEnabled_RuleStaleSpent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNotOpenSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
            /\ ambiguous_transition' = FALSE

Checked_RuleNotOpenDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ GuardEnabled_RuleNotOpenDeleted(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_RuleUnboundDeleted(actor)) \/ (GuardEnabled_RuleNoPartDeleted(actor)) \/ (GuardEnabled_RuleNotDeciderDeleted(actor)) \/ (GuardEnabled_RuleStaleDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuleNotOpenDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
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

Checked_SupersedeNotOperativeRevoked(of_this_responsibility) ==
    /\ SupersedeNotOperativeRevoked(of_this_responsibility)
    /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOperativeSpent(of_this_responsibility) ==
    /\ SupersedeNotOperativeSpent(of_this_responsibility)
    /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOperativeDeleted(of_this_responsibility) ==
    /\ SupersedeNotOperativeDeleted(of_this_responsibility)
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

Checked_WithdrawUnboundAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawUnboundAbsent(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartAbsent(actor)) \/ (GuardEnabled_WithdrawNotDeciderAbsent(actor)) \/ (GuardEnabled_WithdrawStaleAbsent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawNotOperativeAbsent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawUnboundProposed(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartProposed(actor)) \/ (GuardEnabled_WithdrawNotDeciderProposed(actor)) \/ (GuardEnabled_WithdrawStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawNotOperativeProposed(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawUnboundRuled(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartRuled(actor)) \/ (GuardEnabled_WithdrawNotDeciderRuled(actor)) \/ (GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable)) \/ (GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawUnboundSuperseded(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartSuperseded(actor)) \/ (GuardEnabled_WithdrawNotDeciderSuperseded(actor)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawUnboundRevoked(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartRevoked(actor)) \/ (GuardEnabled_WithdrawNotDeciderRevoked(actor)) \/ (GuardEnabled_WithdrawStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawUnboundSpent(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartSpent(actor)) \/ (GuardEnabled_WithdrawNotDeciderSpent(actor)) \/ (GuardEnabled_WithdrawStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawUnboundDeleted(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartDeleted(actor)) \/ (GuardEnabled_WithdrawNotDeciderDeleted(actor)) \/ (GuardEnabled_WithdrawStaleDeleted(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawNotOperativeDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNoPartAbsent(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundAbsent(actor)) \/ (GuardEnabled_WithdrawNotDeciderAbsent(actor)) \/ (GuardEnabled_WithdrawStaleAbsent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawNotOperativeAbsent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNoPartProposed(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundProposed(actor)) \/ (GuardEnabled_WithdrawNotDeciderProposed(actor)) \/ (GuardEnabled_WithdrawStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawNotOperativeProposed(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNoPartRuled(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundRuled(actor)) \/ (GuardEnabled_WithdrawNotDeciderRuled(actor)) \/ (GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable)) \/ (GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNoPartSuperseded(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawNotDeciderSuperseded(actor)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNoPartRevoked(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundRevoked(actor)) \/ (GuardEnabled_WithdrawNotDeciderRevoked(actor)) \/ (GuardEnabled_WithdrawStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNoPartSpent(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundSpent(actor)) \/ (GuardEnabled_WithdrawNotDeciderSpent(actor)) \/ (GuardEnabled_WithdrawStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNoPartDeleted(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundDeleted(actor)) \/ (GuardEnabled_WithdrawNotDeciderDeleted(actor)) \/ (GuardEnabled_WithdrawStaleDeleted(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawNotOperativeDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotDeciderAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNotDeciderAbsent(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundAbsent(actor)) \/ (GuardEnabled_WithdrawNoPartAbsent(actor)) \/ (GuardEnabled_WithdrawStaleAbsent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawNotOperativeAbsent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotDeciderAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotDeciderProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNotDeciderProposed(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundProposed(actor)) \/ (GuardEnabled_WithdrawNoPartProposed(actor)) \/ (GuardEnabled_WithdrawStaleProposed(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawNotOperativeProposed(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotDeciderProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotDeciderRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNotDeciderRuled(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundRuled(actor)) \/ (GuardEnabled_WithdrawNoPartRuled(actor)) \/ (GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable)) \/ (GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotDeciderRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotDeciderSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNotDeciderSuperseded(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawNoPartSuperseded(actor)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotDeciderSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotDeciderRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNotDeciderRevoked(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundRevoked(actor)) \/ (GuardEnabled_WithdrawNoPartRevoked(actor)) \/ (GuardEnabled_WithdrawStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotDeciderRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotDeciderSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNotDeciderSpent(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundSpent(actor)) \/ (GuardEnabled_WithdrawNoPartSpent(actor)) \/ (GuardEnabled_WithdrawStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotDeciderSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotDeciderDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNotDeciderDeleted(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundDeleted(actor)) \/ (GuardEnabled_WithdrawNoPartDeleted(actor)) \/ (GuardEnabled_WithdrawStaleDeleted(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawNotOperativeDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotDeciderDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawStaleAbsent(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_WithdrawUnboundAbsent(actor)) \/ (GuardEnabled_WithdrawNoPartAbsent(actor)) \/ (GuardEnabled_WithdrawNotDeciderAbsent(actor)) \/ (GuardEnabled_WithdrawNotOperativeAbsent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawStaleProposed(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_WithdrawUnboundProposed(actor)) \/ (GuardEnabled_WithdrawNoPartProposed(actor)) \/ (GuardEnabled_WithdrawNotDeciderProposed(actor)) \/ (GuardEnabled_WithdrawNotOperativeProposed(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_WithdrawUnboundRuled(actor)) \/ (GuardEnabled_WithdrawNoPartRuled(actor)) \/ (GuardEnabled_WithdrawNotDeciderRuled(actor)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable)) \/ (GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawStaleSuperseded(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawNoPartSuperseded(actor)) \/ (GuardEnabled_WithdrawNotDeciderSuperseded(actor)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawStaleRevoked(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_WithdrawUnboundRevoked(actor)) \/ (GuardEnabled_WithdrawNoPartRevoked(actor)) \/ (GuardEnabled_WithdrawNotDeciderRevoked(actor)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawStaleSpent(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_WithdrawUnboundSpent(actor)) \/ (GuardEnabled_WithdrawNoPartSpent(actor)) \/ (GuardEnabled_WithdrawNotDeciderSpent(actor)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawStaleDeleted(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_WithdrawUnboundDeleted(actor)) \/ (GuardEnabled_WithdrawNoPartDeleted(actor)) \/ (GuardEnabled_WithdrawNotDeciderDeleted(actor)) \/ (GuardEnabled_WithdrawNotOperativeDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotOperativeAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNotOperativeAbsent(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_WithdrawUnboundAbsent(actor)) \/ (GuardEnabled_WithdrawNoPartAbsent(actor)) \/ (GuardEnabled_WithdrawNotDeciderAbsent(actor)) \/ (GuardEnabled_WithdrawStaleAbsent(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotOperativeAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotOperativeProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNotOperativeProposed(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_WithdrawUnboundProposed(actor)) \/ (GuardEnabled_WithdrawNoPartProposed(actor)) \/ (GuardEnabled_WithdrawNotDeciderProposed(actor)) \/ (GuardEnabled_WithdrawStaleProposed(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotOperativeProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotOperativeDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNotOperativeDeleted(actor, expected_version, responsibility_version)
    /\ IF ((GuardEnabled_WithdrawUnboundDeleted(actor)) \/ (GuardEnabled_WithdrawNoPartDeleted(actor)) \/ (GuardEnabled_WithdrawNotDeciderDeleted(actor)) \/ (GuardEnabled_WithdrawStaleDeleted(actor, expected_version, responsibility_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotOperativeDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider)
    /\ IF ((GuardEnabled_WithdrawUnboundRuled(actor)) \/ (GuardEnabled_WithdrawNoPartRuled(actor)) \/ (GuardEnabled_WithdrawNotDeciderRuled(actor)) \/ (GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable)) \/ (GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider)
    /\ IF ((GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawNoPartSuperseded(actor)) \/ (GuardEnabled_WithdrawNotDeciderSuperseded(actor)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider)
    /\ IF ((GuardEnabled_WithdrawUnboundRevoked(actor)) \/ (GuardEnabled_WithdrawNoPartRevoked(actor)) \/ (GuardEnabled_WithdrawNotDeciderRevoked(actor)) \/ (GuardEnabled_WithdrawStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider)
    /\ IF ((GuardEnabled_WithdrawUnboundSpent(actor)) \/ (GuardEnabled_WithdrawNoPartSpent(actor)) \/ (GuardEnabled_WithdrawNotDeciderSpent(actor)) \/ (GuardEnabled_WithdrawStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding)
    /\ IF ((GuardEnabled_WithdrawUnboundRuled(actor)) \/ (GuardEnabled_WithdrawNoPartRuled(actor)) \/ (GuardEnabled_WithdrawNotDeciderRuled(actor)) \/ (GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable)) \/ (GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding)
    /\ IF ((GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawNoPartSuperseded(actor)) \/ (GuardEnabled_WithdrawNotDeciderSuperseded(actor)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding)
    /\ IF ((GuardEnabled_WithdrawUnboundRevoked(actor)) \/ (GuardEnabled_WithdrawNoPartRevoked(actor)) \/ (GuardEnabled_WithdrawNotDeciderRevoked(actor)) \/ (GuardEnabled_WithdrawStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding)
    /\ IF ((GuardEnabled_WithdrawUnboundSpent(actor)) \/ (GuardEnabled_WithdrawNoPartSpent(actor)) \/ (GuardEnabled_WithdrawNotDeciderSpent(actor)) \/ (GuardEnabled_WithdrawStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)
    /\ IF ((GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawNoPartSuperseded(actor)) \/ (GuardEnabled_WithdrawNotDeciderSuperseded(actor)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)
    /\ IF ((GuardEnabled_WithdrawUnboundRevoked(actor)) \/ (GuardEnabled_WithdrawNoPartRevoked(actor)) \/ (GuardEnabled_WithdrawNotDeciderRevoked(actor)) \/ (GuardEnabled_WithdrawStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)
    /\ IF ((GuardEnabled_WithdrawUnboundSpent(actor)) \/ (GuardEnabled_WithdrawNoPartSpent(actor)) \/ (GuardEnabled_WithdrawNotDeciderSpent(actor)) \/ (GuardEnabled_WithdrawStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable)
    /\ IF ((GuardEnabled_WithdrawUnboundRuled(actor)) \/ (GuardEnabled_WithdrawNoPartRuled(actor)) \/ (GuardEnabled_WithdrawNotDeciderRuled(actor)) \/ (GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundRuled(actor)) \/ (GuardEnabled_WithdrawNoPartRuled(actor)) \/ (GuardEnabled_WithdrawNotDeciderRuled(actor)) \/ (GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable)) \/ (GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawNoPartSuperseded(actor)) \/ (GuardEnabled_WithdrawNotDeciderSuperseded(actor)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundRevoked(actor)) \/ (GuardEnabled_WithdrawNoPartRevoked(actor)) \/ (GuardEnabled_WithdrawNotDeciderRevoked(actor)) \/ (GuardEnabled_WithdrawStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundSpent(actor)) \/ (GuardEnabled_WithdrawNoPartSpent(actor)) \/ (GuardEnabled_WithdrawNotDeciderSpent(actor)) \/ (GuardEnabled_WithdrawStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundRuled(actor)) \/ (GuardEnabled_WithdrawNoPartRuled(actor)) \/ (GuardEnabled_WithdrawNotDeciderRuled(actor)) \/ (GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable)) \/ (GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawNoPartSuperseded(actor)) \/ (GuardEnabled_WithdrawNotDeciderSuperseded(actor)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundRevoked(actor)) \/ (GuardEnabled_WithdrawNoPartRevoked(actor)) \/ (GuardEnabled_WithdrawNotDeciderRevoked(actor)) \/ (GuardEnabled_WithdrawStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundSpent(actor)) \/ (GuardEnabled_WithdrawNoPartSpent(actor)) \/ (GuardEnabled_WithdrawNotDeciderSpent(actor)) \/ (GuardEnabled_WithdrawStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundRuled(actor)) \/ (GuardEnabled_WithdrawNoPartRuled(actor)) \/ (GuardEnabled_WithdrawNotDeciderRuled(actor)) \/ (GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable)) \/ (GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawNoPartSuperseded(actor)) \/ (GuardEnabled_WithdrawNotDeciderSuperseded(actor)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundRevoked(actor)) \/ (GuardEnabled_WithdrawNoPartRevoked(actor)) \/ (GuardEnabled_WithdrawNotDeciderRevoked(actor)) \/ (GuardEnabled_WithdrawStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundSpent(actor)) \/ (GuardEnabled_WithdrawNoPartSpent(actor)) \/ (GuardEnabled_WithdrawNotDeciderSpent(actor)) \/ (GuardEnabled_WithdrawStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundRuled(actor)) \/ (GuardEnabled_WithdrawNoPartRuled(actor)) \/ (GuardEnabled_WithdrawNotDeciderRuled(actor)) \/ (GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable)) \/ (GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundRuled(actor)) \/ (GuardEnabled_WithdrawNoPartRuled(actor)) \/ (GuardEnabled_WithdrawNotDeciderRuled(actor)) \/ (GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable)) \/ (GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

Checked_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ GuardEnabled_Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)
    /\ IF ((GuardEnabled_WithdrawUnboundRuled(actor)) \/ (GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawUnboundRevoked(actor)) \/ (GuardEnabled_WithdrawUnboundSpent(actor)) \/ (GuardEnabled_WithdrawNoPartRuled(actor)) \/ (GuardEnabled_WithdrawNoPartSuperseded(actor)) \/ (GuardEnabled_WithdrawNoPartRevoked(actor)) \/ (GuardEnabled_WithdrawNoPartSpent(actor)) \/ (GuardEnabled_WithdrawNotDeciderRuled(actor)) \/ (GuardEnabled_WithdrawNotDeciderSuperseded(actor)) \/ (GuardEnabled_WithdrawNotDeciderRevoked(actor)) \/ (GuardEnabled_WithdrawNotDeciderSpent(actor)) \/ (GuardEnabled_WithdrawStaleRuled(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawStaleRevoked(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawStaleSpent(actor, expected_version, responsibility_version)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider)) \/ (GuardEnabled_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding)) \/ (GuardEnabled_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action)) \/ (GuardEnabled_SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable)) \/ (GuardEnabled_WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, grant)) \/ (GuardEnabled_Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
            /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeUnboundAbsent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeUnboundProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeUnboundRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeUnboundSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeUnboundRevoked(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeUnboundSpent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeUnboundDeleted(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeNoPartAbsent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeNoPartProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeNoPartRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeNoPartSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeNoPartRevoked(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeNoPartSpent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeNoPartDeleted(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeStaleAbsent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeStaleProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeStaleRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeStaleSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeStaleRevoked(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeStaleSpent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeStaleDeleted(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeOnExistingProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeOnExistingRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeOnExistingSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeOnExistingRevoked(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeOnExistingSpent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : Checked_ProposeOnExistingDeleted(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_ProposeWorkNotUnder(actor, expected_version, responsibility_version, FALSE)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_Propose(actor, expected_version, responsibility_version, TRUE)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerUnboundAbsent(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerUnboundProposed(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerUnboundRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerUnboundSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerUnboundRevoked(actor, expected_version, responsibility_version)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerUnboundSpent(actor, expected_version, responsibility_version)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerUnboundDeleted(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNoPartAbsent(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNoPartProposed(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNoPartRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNoPartSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNoPartRevoked(actor, expected_version, responsibility_version)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNoPartSpent(actor, expected_version, responsibility_version)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNoPartDeleted(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerStaleAbsent(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerStaleProposed(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerStaleRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerStaleSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerStaleRevoked(actor, expected_version, responsibility_version)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerStaleSpent(actor, expected_version, responsibility_version)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerStaleDeleted(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNoProposal(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNotOpenRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNotOpenSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNotOpenRevoked(actor, expected_version, responsibility_version)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNotOpenSpent(actor, expected_version, responsibility_version)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_AnswerNotOpenDeleted(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Checked_Answer(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleUnboundAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleUnboundProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleUnboundRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleUnboundSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleUnboundRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleUnboundSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleUnboundDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoPartAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoPartProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoPartRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoPartSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoPartRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoPartSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoPartDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotDeciderAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotDeciderProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotDeciderRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotDeciderSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotDeciderRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotDeciderSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotDeciderDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleStaleAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleStaleProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleStaleRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleStaleSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleStaleRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleStaleSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleStaleDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNoProposal(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotOpenRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotOpenSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotOpenRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotOpenSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_RuleNotOpenDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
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
    \/ (phase = "Revoked") /\ \E of_this_responsibility \in BOOLEAN : Checked_SupersedeNotOperativeRevoked(of_this_responsibility)
    \/ (phase = "Spent") /\ \E of_this_responsibility \in BOOLEAN : Checked_SupersedeNotOperativeSpent(of_this_responsibility)
    \/ (phase = "Deleted") /\ \E of_this_responsibility \in BOOLEAN : Checked_SupersedeNotOperativeDeleted(of_this_responsibility)
    \/ Checked_SupersedeOfAnotherResponsibility(FALSE)
    \/ Checked_Supersede(TRUE)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawUnboundAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawUnboundProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawUnboundRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawUnboundSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawUnboundRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawUnboundSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawUnboundDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNoPartAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNoPartProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNoPartRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNoPartSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNoPartRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNoPartSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNoPartDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNotDeciderAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNotDeciderProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNotDeciderRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNotDeciderSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNotDeciderRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNotDeciderSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNotDeciderDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawStaleAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawStaleProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawStaleRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawStaleSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawStaleRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawStaleSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawStaleDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNotOperativeAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNotOperativeProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNotOperativeDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, FALSE, scope_within_binding, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, FALSE, scope_within_binding, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, FALSE, scope_within_binding, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, FALSE, scope_within_binding, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, TRUE, FALSE, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, TRUE, FALSE, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, TRUE, FALSE, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, TRUE, FALSE, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawHistoricalSpent(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E grant \in WorkRulingGrantAnswerValues : Checked_SpendUnavailable(actor, expected_version, responsibility_version, TRUE, TRUE, action, FALSE, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNeedsGrant(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawNotGranted(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_DeleteNotGrantedSpent(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_WithdrawGrantNotKnown(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_Revoke(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E grant \in WorkRulingGrantAnswerValues : Checked_Spend(actor, expected_version, responsibility_version, TRUE, TRUE, action, TRUE, grant)
    \/ (phase = "Ruled" \/ phase = "Superseded" \/ phase = "Revoked" \/ phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Checked_Delete(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
