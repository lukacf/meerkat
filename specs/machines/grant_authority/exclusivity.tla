---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Configure " \o IF ((0..2) # {} /\ (EvidenceIdValues) # {} /\ (GrantAuthorityIncarnationValues) # {} /\ (GrantPrincipalValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:IssueRoot " \o IF ((GrantPrincipalValues) # {} /\ (GrantRecordValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:IssueChild " \o IF ((0..2) # {} /\ (DerivedChildRestrictionsValues) # {} /\ (GrantPrincipalValues) # {} /\ (GrantRecordValues) # {} /\ (SeqOfGrantRecordValues) # {} /\ (Sha256DigestValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Revoke " \o IF ((GrantPrincipalValues) # {} /\ (GrantRecordValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveUse " \o IF ((0..2) # {} /\ (EvidenceIdValues) # {} /\ (GrantAuthorityIncarnationValues) # {} /\ (GrantPrincipalValues) # {} /\ (GrantRecordValues) # {} /\ (OptionGrantOperationBindingValues) # {} /\ (OptionGrantPrincipalValues) # {} /\ (OptionOriginalWorkRefValues) # {} /\ (SeqOfGrantRecordValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConsumeUse " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (EvidenceIdValues) # {} /\ (GrantAuthorityIncarnationValues) # {} /\ (GrantPrincipalValues) # {} /\ (GrantRecordValues) # {} /\ (OptionGrantOperationBindingValues) # {} /\ (OptionGrantPrincipalValues) # {} /\ (OptionOriginalWorkRefValues) # {} /\ (SeqOfGrantRecordValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReleaseCustody " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordUncertainAppend " \o IF (TRUE) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_Configure(arg_generation) ==
    /\ phase = "Unconfigured"
    /\ (arg_generation > 0)

GuardEnabled_IssueRoot(actor, record) ==
    /\ phase = "Active"
    /\ (Some(actor) = root)
    /\ (Some(record.authority_incarnation) = incarnation)
    /\ ((record.issuer = actor) /\ (record.parent = None))
    /\ (record.approval = None)
    /\ (((record.id \in DOMAIN records) = FALSE) /\ (revision < RustU64Max))
    /\ (record.issued_revision = (revision + 1))

GuardEnabled_IssueChild(actor, record, derived, chain, now_ms, terms_digest) ==
    /\ phase = "Active"
    /\ (revision < RustU64Max)
    /\ (Some(record.authority_incarnation) = incarnation)
    /\ (((record.id \in DOMAIN records) = FALSE) /\ (record.issued_revision = (revision + 1)))
    /\ ((64 > Len(chain)) /\ chain_links(chain, root, now_ms))
    /\ (\A link \in SeqElements(chain) : (((IF (link.id \in DOMAIN records) THEN Some((IF link.id \in DOMAIN records THEN records[link.id] ELSE "None")) ELSE None) = Some(link)) /\ ((link.id \in revoked) = FALSE)))
    /\ ((record.issuer = actor) /\ (record.restrictions = derived.effective) /\ (\E parent \in SeqElements(chain) : ((record.parent = Some(parent.id)) /\ (parent.grantee = actor) /\ (record.represented_subject = parent.represented_subject) /\ (derived.parent = parent.restrictions) /\ child_rank(parent.restrictions, record.restrictions) /\ approval_rule_admits(parent, record))))
    /\ approval_bounded(record)
    /\ (IF (record.approval = None) THEN TRUE ELSE (terms_digest = (IF "value" \in DOMAIN record.approval THEN record.approval["value"] ELSE None).request_digest))
    /\ (IF (record.approval = None) THEN TRUE ELSE (((IF "value" \in DOMAIN record.approval THEN record.approval["value"] ELSE None).decision_id \in carried_decisions) = FALSE))

GuardEnabled_RevokeNew(actor, record) ==
    /\ phase = "Active"
    /\ (revision < RustU64Max)
    /\ ((IF (record.id \in DOMAIN records) THEN Some((IF record.id \in DOMAIN records THEN records[record.id] ELSE "None")) ELSE None) = Some(record))
    /\ (IF (Some(actor) = root) THEN TRUE ELSE (actor = record.issuer))
    /\ ((record.id \in revoked) = FALSE)

GuardEnabled_RevokeAlready(actor, record) ==
    /\ phase = "Active"
    /\ ((IF (record.id \in DOMAIN records) THEN Some((IF record.id \in DOMAIN records THEN records[record.id] ELSE "None")) ELSE None) = Some(record))
    /\ (IF (Some(actor) = root) THEN TRUE ELSE (actor = record.issuer))
    /\ (record.id \in revoked)

GuardEnabled_ResolveUse(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms) ==
    /\ phase = "Active"
    /\ ((Some(arg_namespace) = namespace) /\ (arg_generation = generation) /\ (Some(arg_incarnation) = incarnation))
    /\ ((leaf.grantee = executor) /\ (leaf.represented_subject = represented_subject) /\ (leaf \in SeqElements(chain)))
    /\ chain_links(chain, root, now_ms)
    /\ (\A link \in SeqElements(chain) : (((IF (link.id \in DOMAIN records) THEN Some((IF link.id \in DOMAIN records THEN records[link.id] ELSE "None")) ELSE None) = Some(link)) /\ ((link.id \in revoked) = FALSE)))
    /\ approval_use_bound(leaf, requester, work, operation)
    /\ ((IF (leaf.approval = None) THEN TRUE ELSE (leaf.id \in DOMAIN spent)) /\ (IF (leaf.approval = None) THEN TRUE ELSE ((spent)[leaf.id] < (IF "value" \in DOMAIN leaf.approval THEN leaf.approval["value"] ELSE None).uses)))

GuardEnabled_ConsumeUse(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms, approver_current) ==
    /\ phase = "Active"
    /\ ((Some(arg_namespace) = namespace) /\ (arg_generation = generation) /\ (Some(arg_incarnation) = incarnation))
    /\ (revision < RustU64Max)
    /\ ((leaf.grantee = executor) /\ (leaf.represented_subject = represented_subject) /\ (leaf \in SeqElements(chain)))
    /\ chain_links(chain, root, now_ms)
    /\ (\A link \in SeqElements(chain) : (((IF (link.id \in DOMAIN records) THEN Some((IF link.id \in DOMAIN records THEN records[link.id] ELSE "None")) ELSE None) = Some(link)) /\ ((link.id \in revoked) = FALSE)))
    /\ ((leaf.approval # None) /\ approval_use_bound(leaf, requester, work, operation))
    /\ ((leaf.id \in DOMAIN spent) /\ ((spent)[leaf.id] < (IF "value" \in DOMAIN leaf.approval THEN leaf.approval["value"] ELSE None).uses))
    /\ approver_current

GuardEnabled_ConsumeUseRefusedApproverRevoked(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms, approver_current) ==
    /\ phase = "Active"
    /\ ((Some(arg_namespace) = namespace) /\ (arg_generation = generation) /\ (Some(arg_incarnation) = incarnation))
    /\ ((leaf.grantee = executor) /\ (leaf.represented_subject = represented_subject) /\ (leaf \in SeqElements(chain)))
    /\ chain_links(chain, root, now_ms)
    /\ (\A link \in SeqElements(chain) : (((IF (link.id \in DOMAIN records) THEN Some((IF link.id \in DOMAIN records THEN records[link.id] ELSE "None")) ELSE None) = Some(link)) /\ ((link.id \in revoked) = FALSE)))
    /\ ((leaf.approval # None) /\ approval_use_bound(leaf, requester, work, operation))
    /\ ((leaf.id \in DOMAIN spent) /\ ((spent)[leaf.id] < (IF "value" \in DOMAIN leaf.approval THEN leaf.approval["value"] ELSE None).uses))
    /\ (approver_current = FALSE)

GuardEnabled_ReleaseCustody ==
    /\ phase = "Active"

GuardEnabled_RecordUncertainAppend ==
    /\ phase = "Active"

GuardEnabled_ReleaseUncertainCustody ==
    /\ phase = "Uncertain"

GuardEnabled_ReleaseCustodyAgain ==
    /\ phase = "Released"

Checked_Configure(arg_root, arg_namespace, arg_generation, arg_incarnation) ==
    /\ Configure(arg_root, arg_namespace, arg_generation, arg_incarnation)
    /\ ambiguous_transition' = FALSE

Checked_IssueRoot(actor, record) ==
    /\ IssueRoot(actor, record)
    /\ ambiguous_transition' = FALSE

Checked_IssueChild(actor, record, derived, chain, now_ms, terms_digest) ==
    /\ IssueChild(actor, record, derived, chain, now_ms, terms_digest)
    /\ ambiguous_transition' = FALSE

Checked_RevokeNew(actor, record) ==
    /\ GuardEnabled_RevokeNew(actor, record)
    /\ IF ((GuardEnabled_RevokeAlready(actor, record)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeNew(actor, record)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAlready(actor, record) ==
    /\ GuardEnabled_RevokeAlready(actor, record)
    /\ IF ((GuardEnabled_RevokeNew(actor, record)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAlready(actor, record)
            /\ ambiguous_transition' = FALSE

Checked_ResolveUse(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms) ==
    /\ ResolveUse(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms)
    /\ ambiguous_transition' = FALSE

Checked_ConsumeUse(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms, approver_current) ==
    /\ GuardEnabled_ConsumeUse(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms, approver_current)
    /\ IF ((GuardEnabled_ConsumeUseRefusedApproverRevoked(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms, approver_current)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeUse(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms, approver_current)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeUseRefusedApproverRevoked(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms, approver_current) ==
    /\ GuardEnabled_ConsumeUseRefusedApproverRevoked(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms, approver_current)
    /\ IF ((GuardEnabled_ConsumeUse(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms, approver_current)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeUseRefusedApproverRevoked(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms, approver_current)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseCustody ==
    /\ ReleaseCustody
    /\ ambiguous_transition' = FALSE

Checked_RecordUncertainAppend ==
    /\ RecordUncertainAppend
    /\ ambiguous_transition' = FALSE

Checked_ReleaseUncertainCustody ==
    /\ ReleaseUncertainCustody
    /\ ambiguous_transition' = FALSE

Checked_ReleaseCustodyAgain ==
    /\ ReleaseCustodyAgain
    /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Unconfigured") /\ \E arg_root \in GrantPrincipalValues : \E arg_namespace \in EvidenceIdValues : \E arg_generation \in 0..2 : \E arg_incarnation \in GrantAuthorityIncarnationValues : Checked_Configure(arg_root, arg_namespace, arg_generation, arg_incarnation)
    \/ (phase = "Active") /\ \E actor \in GrantPrincipalValues : \E record \in GrantRecordValues : Checked_IssueRoot(actor, record)
    \/ (phase = "Active") /\ \E actor \in GrantPrincipalValues : \E record \in GrantRecordValues : \E derived \in DerivedChildRestrictionsValues : \E chain \in SeqOfGrantRecordValues : \E now_ms \in 0..2 : \E terms_digest \in Sha256DigestValues : Checked_IssueChild(actor, record, derived, chain, now_ms, terms_digest)
    \/ (phase = "Active") /\ \E actor \in GrantPrincipalValues : \E record \in GrantRecordValues : Checked_RevokeNew(actor, record)
    \/ (phase = "Active") /\ \E actor \in GrantPrincipalValues : \E record \in GrantRecordValues : Checked_RevokeAlready(actor, record)
    \/ (phase = "Active") /\ \E arg_namespace \in EvidenceIdValues : \E arg_generation \in 0..2 : \E arg_incarnation \in GrantAuthorityIncarnationValues : \E executor \in GrantPrincipalValues : \E represented_subject \in OptionGrantPrincipalValues : \E requester \in OptionGrantPrincipalValues : \E work \in OptionOriginalWorkRefValues : \E operation \in OptionGrantOperationBindingValues : \E leaf \in GrantRecordValues : \E chain \in SeqOfGrantRecordValues : \E now_ms \in 0..2 : Checked_ResolveUse(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms)
    \/ (phase = "Active") /\ \E arg_namespace \in EvidenceIdValues : \E arg_generation \in 0..2 : \E arg_incarnation \in GrantAuthorityIncarnationValues : \E executor \in GrantPrincipalValues : \E represented_subject \in OptionGrantPrincipalValues : \E requester \in OptionGrantPrincipalValues : \E work \in OptionOriginalWorkRefValues : \E operation \in OptionGrantOperationBindingValues : \E leaf \in GrantRecordValues : \E chain \in SeqOfGrantRecordValues : \E now_ms \in 0..2 : Checked_ConsumeUse(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms, TRUE)
    \/ (phase = "Active") /\ \E arg_namespace \in EvidenceIdValues : \E arg_generation \in 0..2 : \E arg_incarnation \in GrantAuthorityIncarnationValues : \E executor \in GrantPrincipalValues : \E represented_subject \in OptionGrantPrincipalValues : \E requester \in OptionGrantPrincipalValues : \E work \in OptionOriginalWorkRefValues : \E operation \in OptionGrantOperationBindingValues : \E leaf \in GrantRecordValues : \E chain \in SeqOfGrantRecordValues : \E now_ms \in 0..2 : Checked_ConsumeUseRefusedApproverRevoked(arg_namespace, arg_generation, arg_incarnation, executor, represented_subject, requester, work, operation, leaf, chain, now_ms, FALSE)
    \/ Checked_ReleaseCustody
    \/ Checked_RecordUncertainAppend
    \/ Checked_ReleaseUncertainCustody
    \/ Checked_ReleaseCustodyAgain
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
