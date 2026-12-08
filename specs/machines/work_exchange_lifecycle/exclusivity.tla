---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Open " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:BeginRecordRead " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AdoptRow " \o IF ((0..2) # {} /\ (SetOfStringValues) # {} /\ (StringValues) # {} /\ (WorkExchangeOfferersValues) # {} /\ (WorkExchangeRouteValues) # {} /\ (WorkExchangeRowStandingValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AdoptSettled " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:EndRecordRead " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:BeginDeclaration " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:DeclareRow " \o IF ((BOOLEAN) # {} /\ (SetOfStringValues) # {} /\ (StringValues) # {} /\ (WorkExchangeOfferersValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:JudgeDeclaration " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AbandonDeclaration " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:MarkApply " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:PinUnchanged " \o IF ((MapStringStringValues) # {} /\ (MapStringU64Values) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConcludeLaunch " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ApplyWritten " \o IF ((MapStringStringValues) # {} /\ (MapStringU64Values) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:LaunchWritten " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ApplyNotWritten " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ApplyOutcomeNotKnown " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SettleWithdrawn " \o IF ((StringValues) # {} /\ (WorkExchangeGraphReadingValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SettleWritten " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SettleNotSettled " \o IF ((WorkExchangeWriteEndValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:MobLoadBegan " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:MobLoaded " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyRow " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyUse " \o IF ((0..2) # {} /\ (StringValues) # {} /\ (WorkExchangeUsageValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyOffer " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifySever " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyChange " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyTable " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyLaunch " \o IF (TRUE) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_OpenSpeaking(arg_speaks) ==
    /\ phase = "Closed"
    /\ arg_speaks

GuardEnabled_OpenCandidate(arg_speaks) ==
    /\ phase = "Closed"
    /\ (arg_speaks = FALSE)

GuardEnabled_OpenAgainCandidate ==
    /\ phase = "Candidate"

GuardEnabled_OpenAgainRefused ==
    /\ phase = "Refused"

GuardEnabled_OpenAgainIdle ==
    /\ phase = "Idle"

GuardEnabled_OpenAgainReading ==
    /\ phase = "Reading"

GuardEnabled_OpenAgainDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_OpenAgainMarked ==
    /\ phase = "Marked"

GuardEnabled_OpenAgainUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_OpenAgainSettling ==
    /\ phase = "Settling"

GuardEnabled_BeginRecordReadIdle ==
    /\ phase = "Idle"

GuardEnabled_BeginRecordReadUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_BeginRecordReadCandidate ==
    /\ phase = "Candidate"
    /\ (record = "NotRead")

GuardEnabled_BeginRecordReadCandidateAgain ==
    /\ phase = "Candidate"
    /\ (record # "NotRead")

GuardEnabled_BeginRecordReadOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_BeginRecordReadOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_BeginRecordReadOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_BeginRecordReadOutOfOrderDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_BeginRecordReadOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_BeginRecordReadOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_AdoptRowInForce(row, pair, generation, standing) ==
    /\ phase = "Reading"
    /\ (standing = "InForce")
    /\ row_is_new(row_pair, row_generation, settled_generation, row, pair, generation)
    /\ ~((pair \in DOMAIN in_force_row))

GuardEnabled_AdoptRowWithdrawn(row, pair, generation, standing, withdrawn_at) ==
    /\ phase = "Reading"
    /\ (standing = "Withdrawn")
    /\ row_is_new(row_pair, row_generation, settled_generation, row, pair, generation)
    /\ (withdrawn_at > generation)

GuardEnabled_AdoptRowInForceMalformed(row, pair, generation, standing) ==
    /\ phase = "Reading"
    /\ (standing = "InForce")
    /\ (IF ~(row_is_new(row_pair, row_generation, settled_generation, row, pair, generation)) THEN TRUE ELSE (pair \in DOMAIN in_force_row))

GuardEnabled_AdoptRowWithdrawnMalformed(row, pair, generation, standing, withdrawn_at) ==
    /\ phase = "Reading"
    /\ (standing = "Withdrawn")
    /\ (IF ~(row_is_new(row_pair, row_generation, settled_generation, row, pair, generation)) THEN TRUE ELSE (withdrawn_at <= generation))

GuardEnabled_AdoptRowOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_AdoptRowOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_AdoptRowOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_AdoptRowOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_AdoptRowOutOfOrderDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_AdoptRowOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_AdoptRowOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_AdoptRowOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_AdoptSettled(row, pair, generation) ==
    /\ phase = "Reading"
    /\ entry_is_new(row_pair, row_generation, settled_generation, row, pair, generation)

GuardEnabled_AdoptSettledMalformed(row, pair, generation) ==
    /\ phase = "Reading"
    /\ ~(entry_is_new(row_pair, row_generation, settled_generation, row, pair, generation))

GuardEnabled_AdoptSettledOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_AdoptSettledOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_AdoptSettledOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_AdoptSettledOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_AdoptSettledOutOfOrderDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_AdoptSettledOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_AdoptSettledOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_AdoptSettledOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_EndRecordRead(arg_revision, readable) ==
    /\ phase = "Reading"
    /\ speaks
    /\ (readable /\ (read_malformed = FALSE) /\ table_within(row_generation, row_withdrawn_at, settled_generation, arg_revision))

GuardEnabled_EndRecordReadCandidate(arg_revision, readable) ==
    /\ phase = "Reading"
    /\ (speaks = FALSE)
    /\ (readable /\ (read_malformed = FALSE) /\ table_within(row_generation, row_withdrawn_at, settled_generation, arg_revision))

GuardEnabled_EndRecordReadUnreadable(arg_revision, readable) ==
    /\ phase = "Reading"
    /\ speaks
    /\ (IF (readable = FALSE) THEN TRUE ELSE (IF read_malformed THEN TRUE ELSE ~(table_within(row_generation, row_withdrawn_at, settled_generation, arg_revision))))

GuardEnabled_EndRecordReadUnreadableCandidate(arg_revision, readable) ==
    /\ phase = "Reading"
    /\ (speaks = FALSE)
    /\ (IF (readable = FALSE) THEN TRUE ELSE (IF read_malformed THEN TRUE ELSE ~(table_within(row_generation, row_withdrawn_at, settled_generation, arg_revision))))

GuardEnabled_EndRecordReadOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_EndRecordReadOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_EndRecordReadOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_EndRecordReadOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_EndRecordReadOutOfOrderDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_EndRecordReadOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_EndRecordReadOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_EndRecordReadOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_ApplyRouteNotServedCandidate(arg_for_launch, another_gateways_row) ==
    /\ phase = "Candidate"
    /\ (arg_for_launch = FALSE)
    /\ another_gateways_row

GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ another_gateways_row

GuardEnabled_ApplyByACandidate(arg_for_launch, another_gateways_row) ==
    /\ phase = "Candidate"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)

GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)
    /\ (keeps_document = FALSE)

GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)
    /\ keeps_document
    /\ (record = "Unreadable")

GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)
    /\ keeps_document
    /\ (record = "NotRead")

GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)
    /\ keeps_document
    /\ (record = "Read")
    /\ (arg_revision = 0)

GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)
    /\ keeps_document
    /\ (record = "Read")
    /\ (arg_revision >= 1)
    /\ (arg_revision < revision)

GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)
    /\ keeps_document
    /\ (record = "Read")
    /\ (arg_revision >= 1)
    /\ (arg_revision >= revision)

GuardEnabled_LaunchTakenTwiceCandidate(arg_for_launch) ==
    /\ phase = "Candidate"
    /\ arg_for_launch
    /\ (launch_revision # None)

GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision # None)

GuardEnabled_LaunchRouteNotServedCandidate(arg_for_launch, another_gateways_row) ==
    /\ phase = "Candidate"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ another_gateways_row

GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ another_gateways_row

GuardEnabled_LaunchBeforeAReadCandidate(arg_for_launch, another_gateways_row) ==
    /\ phase = "Candidate"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "NotRead")

GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "NotRead")

GuardEnabled_LaunchOverUnreadableCandidate(arg_for_launch, another_gateways_row) ==
    /\ phase = "Candidate"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "Unreadable")

GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "Unreadable")

GuardEnabled_LaunchByACandidate(arg_for_launch, another_gateways_row) ==
    /\ phase = "Candidate"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "Read")

GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "Read")
    /\ (arg_revision = 0)

GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "Read")
    /\ (arg_revision >= 1)
    /\ (arg_revision < revision)

GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "Read")
    /\ (arg_revision >= 1)
    /\ (arg_revision >= revision)

GuardEnabled_BeginDeclarationOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_BeginDeclarationOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_BeginDeclarationOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_BeginDeclarationOutOfOrderDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_BeginDeclarationOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_BeginDeclarationOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_BeginDeclarationOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_DeclareRowTwice(pair) ==
    /\ phase = "Declaring"
    /\ (pair \in declared_pairs)

GuardEnabled_DeclareRowAgainstAnotherRow(pair, row) ==
    /\ phase = "Declaring"
    /\ ~((pair \in declared_pairs))
    /\ ((pair \in DOMAIN in_force_row) /\ ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) # Some(row)))

GuardEnabled_DeclareRowKept(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor) ==
    /\ phase = "Declaring"
    /\ ~((pair \in declared_pairs))
    /\ ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row))
    /\ same_authority(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)

GuardEnabled_DeclareRowStaged(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor) ==
    /\ phase = "Declaring"
    /\ ~((pair \in declared_pairs))
    /\ (staged_revision > revision)
    /\ (IF ~((pair \in DOMAIN in_force_row)) THEN TRUE ELSE (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ~(same_authority(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor))))
    /\ row_is_new(row_pair, row_generation, settled_generation, new_row, pair, staged_revision)

GuardEnabled_DeclareRowStaleReference(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor) ==
    /\ phase = "Declaring"
    /\ ~((pair \in declared_pairs))
    /\ (staged_revision > revision)
    /\ (IF ~((pair \in DOMAIN in_force_row)) THEN TRUE ELSE (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ~(same_authority(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor))))
    /\ ~(row_is_new(row_pair, row_generation, settled_generation, new_row, pair, staged_revision))

GuardEnabled_DeclareRowDiffers(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor) ==
    /\ phase = "Declaring"
    /\ ~((pair \in declared_pairs))
    /\ (staged_revision = revision)
    /\ (IF ~((pair \in DOMAIN in_force_row)) THEN TRUE ELSE (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ~(same_authority(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor))))

GuardEnabled_DeclareRowOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_DeclareRowOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_DeclareRowOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_DeclareRowOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_DeclareRowOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_DeclareRowOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_DeclareRowOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_DeclareRowOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_JudgeUnchanged ==
    /\ phase = "Declaring"
    /\ (staged_revision = revision)
    /\ ((declaration_differs = FALSE) /\ (Cardinality(to_withdraw) = 0) /\ (Cardinality(content_changed) = 0))

GuardEnabled_JudgeConflict ==
    /\ phase = "Declaring"
    /\ (staged_revision = revision)
    /\ (IF declaration_differs THEN TRUE ELSE (IF (Cardinality(to_withdraw) > 0) THEN TRUE ELSE (Cardinality(content_changed) > 0)))

GuardEnabled_JudgeTooManyWithdrawn ==
    /\ phase = "Declaring"
    /\ (staged_revision > revision)
    /\ (Cardinality(staged_set) > 0)
    /\ (withdrawn_limit < (Cardinality(withdrawn_set) + Cardinality(to_withdraw)))

GuardEnabled_JudgeStep ==
    /\ phase = "Declaring"
    /\ (staged_revision > revision)
    /\ (IF (Cardinality(staged_set) = 0) THEN TRUE ELSE (withdrawn_limit >= (Cardinality(withdrawn_set) + Cardinality(to_withdraw))))

GuardEnabled_JudgeDeclarationOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_JudgeDeclarationOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_JudgeDeclarationOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_JudgeDeclarationOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_JudgeDeclarationOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_JudgeDeclarationOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_JudgeDeclarationOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_JudgeDeclarationOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_AbandonDeclaration ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)

GuardEnabled_AbandonLaunchDeclaration ==
    /\ phase = "Declaring"
    /\ for_launch

GuardEnabled_AbandonDeclarationOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_AbandonDeclarationOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_AbandonDeclarationOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_AbandonDeclarationOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_AbandonDeclarationOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_AbandonDeclarationOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_AbandonDeclarationOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_AbandonDeclarationOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_MarkApply ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)
    /\ (staged_revision > revision)
    /\ (IF (Cardinality(staged_set) = 0) THEN TRUE ELSE (withdrawn_limit >= (Cardinality(withdrawn_set) + Cardinality(to_withdraw))))

GuardEnabled_MarkApplyAtTheAppliedRevision ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)
    /\ (staged_revision = revision)

GuardEnabled_MarkApplyOverTheLimit ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)
    /\ (staged_revision > revision)
    /\ (Cardinality(staged_set) > 0)
    /\ (withdrawn_limit < (Cardinality(withdrawn_set) + Cardinality(to_withdraw)))

GuardEnabled_MarkApplyForTheLaunch ==
    /\ phase = "Declaring"
    /\ for_launch

GuardEnabled_MarkApplyOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_MarkApplyOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_MarkApplyOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_MarkApplyOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_MarkApplyOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_MarkApplyOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_MarkApplyOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_MarkApplyOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_PinUnchanged ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)
    /\ (staged_revision = revision)
    /\ ((declaration_differs = FALSE) /\ (Cardinality(to_withdraw) = 0) /\ (Cardinality(content_changed) = 0))

GuardEnabled_PinUnchangedOverAnotherDeclaration ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)
    /\ (IF (staged_revision > revision) THEN TRUE ELSE (IF declaration_differs THEN TRUE ELSE (IF (Cardinality(to_withdraw) > 0) THEN TRUE ELSE (Cardinality(content_changed) > 0))))

GuardEnabled_PinUnchangedForTheLaunch ==
    /\ phase = "Declaring"
    /\ for_launch

GuardEnabled_PinUnchangedOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_PinUnchangedOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_PinUnchangedOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_PinUnchangedOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_PinUnchangedOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_PinUnchangedOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_PinUnchangedOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_PinUnchangedOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_LaunchSameAsApplied ==
    /\ phase = "Declaring"
    /\ for_launch
    /\ (staged_revision = revision)
    /\ ((declaration_differs = FALSE) /\ (Cardinality(to_withdraw) = 0) /\ (Cardinality(content_changed) = 0))

GuardEnabled_LaunchConflictsWithApplied ==
    /\ phase = "Declaring"
    /\ for_launch
    /\ (staged_revision = revision)
    /\ (IF declaration_differs THEN TRUE ELSE (IF (Cardinality(to_withdraw) > 0) THEN TRUE ELSE (Cardinality(content_changed) > 0)))

GuardEnabled_LaunchTooManyWithdrawn ==
    /\ phase = "Declaring"
    /\ for_launch
    /\ (staged_revision > revision)
    /\ (Cardinality(staged_set) > 0)
    /\ (withdrawn_limit < (Cardinality(withdrawn_set) + Cardinality(to_withdraw)))

GuardEnabled_LaunchMarked ==
    /\ phase = "Declaring"
    /\ for_launch
    /\ (staged_revision > revision)
    /\ (IF (Cardinality(staged_set) = 0) THEN TRUE ELSE (withdrawn_limit >= (Cardinality(withdrawn_set) + Cardinality(to_withdraw))))

GuardEnabled_ConcludeLaunchForAnApply ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)

GuardEnabled_ConcludeLaunchOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_ConcludeLaunchOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_ConcludeLaunchOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_ConcludeLaunchOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_ConcludeLaunchOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_ConcludeLaunchOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_ConcludeLaunchOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_ConcludeLaunchOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_ApplyWritten ==
    /\ phase = "Marked"
    /\ (for_launch = FALSE)

GuardEnabled_ApplyWrittenForTheLaunch ==
    /\ phase = "Marked"
    /\ for_launch

GuardEnabled_ApplyWrittenOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_ApplyWrittenOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_ApplyWrittenOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_ApplyWrittenOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_ApplyWrittenOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_ApplyWrittenOutOfOrderDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_ApplyWrittenOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_ApplyWrittenOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_LaunchWritten ==
    /\ phase = "Marked"
    /\ for_launch

GuardEnabled_LaunchWrittenForAnApply ==
    /\ phase = "Marked"
    /\ (for_launch = FALSE)

GuardEnabled_LaunchWrittenOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_LaunchWrittenOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_LaunchWrittenOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_LaunchWrittenOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_LaunchWrittenOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_LaunchWrittenOutOfOrderDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_LaunchWrittenOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_LaunchWrittenOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_ApplyNotWritten ==
    /\ phase = "Marked"
    /\ (for_launch = FALSE)

GuardEnabled_LaunchNotWritten ==
    /\ phase = "Marked"
    /\ for_launch

GuardEnabled_ApplyNotWrittenOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_ApplyNotWrittenOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_ApplyNotWrittenOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_ApplyNotWrittenOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_ApplyNotWrittenOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_ApplyNotWrittenOutOfOrderDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_ApplyNotWrittenOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_ApplyNotWrittenOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_ApplyOutcomeNotKnown ==
    /\ phase = "Marked"
    /\ (for_launch = FALSE)

GuardEnabled_LaunchOutcomeNotKnown ==
    /\ phase = "Marked"
    /\ for_launch

GuardEnabled_ApplyOutcomeNotKnownOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_ApplyOutcomeNotKnownOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_ApplyOutcomeNotKnownOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_ApplyOutcomeNotKnownOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_ApplyOutcomeNotKnownOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_ApplyOutcomeNotKnownOutOfOrderDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_ApplyOutcomeNotKnownOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_ApplyOutcomeNotKnownOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_SettleByACandidate ==
    /\ phase = "Candidate"

GuardEnabled_SettleRecordsKeepNothing ==
    /\ phase = "Idle"
    /\ (keeps_document = FALSE)

GuardEnabled_SettleOverUnreadable ==
    /\ phase = "Idle"
    /\ keeps_document
    /\ (record = "Unreadable")

GuardEnabled_SettleBeforeARead ==
    /\ phase = "Idle"
    /\ keeps_document
    /\ (record = "NotRead")

GuardEnabled_SettleNoSuchRow(row) ==
    /\ phase = "Idle"
    /\ keeps_document
    /\ (record = "Read")
    /\ ~((row \in withdrawn_set))

GuardEnabled_SettleHoldsOpenHalf(row, sending_graph, receiving_graph) ==
    /\ phase = "Idle"
    /\ keeps_document
    /\ (record = "Read")
    /\ (row \in withdrawn_set)
    /\ (IF (sending_graph = "HoldsOpen") THEN TRUE ELSE (receiving_graph = "HoldsOpen"))

GuardEnabled_SettleWithdrawn(row, sending_graph, receiving_graph) ==
    /\ phase = "Idle"
    /\ keeps_document
    /\ (record = "Read")
    /\ (row \in withdrawn_set)
    /\ ((sending_graph # "HoldsOpen") /\ (receiving_graph # "HoldsOpen"))

GuardEnabled_SettleWithdrawnOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_SettleWithdrawnOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_SettleWithdrawnOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_SettleWithdrawnOutOfOrderDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_SettleWithdrawnOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_SettleWithdrawnOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_SettleWithdrawnOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_SettleWritten ==
    /\ phase = "Settling"

GuardEnabled_SettleWrittenOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_SettleWrittenOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_SettleWrittenOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_SettleWrittenOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_SettleWrittenOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_SettleWrittenOutOfOrderDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_SettleWrittenOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_SettleWrittenOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_SettleNotSettled ==
    /\ phase = "Settling"

GuardEnabled_SettleNotSettledOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_SettleNotSettledOutOfOrderCandidate ==
    /\ phase = "Candidate"

GuardEnabled_SettleNotSettledOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_SettleNotSettledOutOfOrderIdle ==
    /\ phase = "Idle"

GuardEnabled_SettleNotSettledOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_SettleNotSettledOutOfOrderDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_SettleNotSettledOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_SettleNotSettledOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_MobLoadBeganIdle ==
    /\ phase = "Idle"

GuardEnabled_MobLoadBeganReading ==
    /\ phase = "Reading"

GuardEnabled_MobLoadBeganDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_MobLoadBeganMarked ==
    /\ phase = "Marked"

GuardEnabled_MobLoadBeganUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_MobLoadBeganSettling ==
    /\ phase = "Settling"

GuardEnabled_MobLoadBeganUnderACandidate ==
    /\ phase = "Candidate"

GuardEnabled_MobLoadBeganOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_MobLoadBeganOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_MobLoadedIdle ==
    /\ phase = "Idle"

GuardEnabled_MobLoadedReading ==
    /\ phase = "Reading"

GuardEnabled_MobLoadedDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_MobLoadedMarked ==
    /\ phase = "Marked"

GuardEnabled_MobLoadedUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_MobLoadedSettling ==
    /\ phase = "Settling"

GuardEnabled_MobLoadedUnderACandidate ==
    /\ phase = "Candidate"

GuardEnabled_MobLoadedOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_MobLoadedOutOfOrderRefused ==
    /\ phase = "Refused"

GuardEnabled_ClassifyRowNotOpenClosed ==
    /\ phase = "Closed"

GuardEnabled_ClassifyRowNotOpenRefused ==
    /\ phase = "Refused"

GuardEnabled_ClassifyRowWhileReading ==
    /\ phase = "Reading"

GuardEnabled_ClassifyRowUnderNoTableCandidate ==
    /\ phase = "Candidate"

GuardEnabled_ClassifyRowNotDeclaredIdle ==
    /\ phase = "Idle"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyRowNotDeclaredDeclaring ==
    /\ phase = "Declaring"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyRowNotDeclaredMarked ==
    /\ phase = "Marked"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyRowNotDeclaredUnresolved ==
    /\ phase = "Unresolved"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyRowNotDeclaredSettling ==
    /\ phase = "Settling"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyRowPendingIdle(row) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (row \in marked_rows)

GuardEnabled_ClassifyRowPendingDeclaring(row) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (row \in marked_rows)

GuardEnabled_ClassifyRowPendingMarked(row) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (row \in marked_rows)

GuardEnabled_ClassifyRowPendingUnresolved(row) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (row \in marked_rows)

GuardEnabled_ClassifyRowPendingSettling(row) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (row \in marked_rows)

GuardEnabled_ClassifyRowInForceIdle(row) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ (row \in in_force_set)

GuardEnabled_ClassifyRowInForceDeclaring(row) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ (row \in in_force_set)

GuardEnabled_ClassifyRowInForceMarked(row) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ (row \in in_force_set)

GuardEnabled_ClassifyRowInForceUnresolved(row) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ (row \in in_force_set)

GuardEnabled_ClassifyRowInForceSettling(row) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ (row \in in_force_set)

GuardEnabled_ClassifyRowNotInForceIdle(row) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ ~((row \in in_force_set))

GuardEnabled_ClassifyRowNotInForceDeclaring(row) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ ~((row \in in_force_set))

GuardEnabled_ClassifyRowNotInForceMarked(row) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ ~((row \in in_force_set))

GuardEnabled_ClassifyRowNotInForceUnresolved(row) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ ~((row \in in_force_set))

GuardEnabled_ClassifyRowNotInForceSettling(row) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ ~((row \in in_force_set))

GuardEnabled_ClassifyUseNotOpenClosed ==
    /\ phase = "Closed"

GuardEnabled_ClassifyUseNotOpenRefused ==
    /\ phase = "Refused"

GuardEnabled_ClassifyUseWhileReading ==
    /\ phase = "Reading"

GuardEnabled_ClassifyUseUnderNoTableCandidate ==
    /\ phase = "Candidate"

GuardEnabled_ClassifyUseNotDeclaredIdle ==
    /\ phase = "Idle"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyUseNotDeclaredDeclaring ==
    /\ phase = "Declaring"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyUseNotDeclaredMarked ==
    /\ phase = "Marked"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyUseNotDeclaredUnresolved ==
    /\ phase = "Unresolved"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyUseNotDeclaredSettling ==
    /\ phase = "Settling"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyUseOfNoRowInForceIdle(pair, row, generation) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (IF ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) # Some(row)) THEN TRUE ELSE ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) # Some(generation)))

GuardEnabled_ClassifyUseOfNoRowInForceDeclaring(pair, row, generation) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (IF ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) # Some(row)) THEN TRUE ELSE ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) # Some(generation)))

GuardEnabled_ClassifyUseOfNoRowInForceMarked(pair, row, generation) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (IF ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) # Some(row)) THEN TRUE ELSE ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) # Some(generation)))

GuardEnabled_ClassifyUseOfNoRowInForceUnresolved(pair, row, generation) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (IF ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) # Some(row)) THEN TRUE ELSE ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) # Some(generation)))

GuardEnabled_ClassifyUseOfNoRowInForceSettling(pair, row, generation) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (IF ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) # Some(row)) THEN TRUE ELSE ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) # Some(generation)))

GuardEnabled_ClassifyUseNotAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (IF ~(row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart)) THEN TRUE ELSE ((usage = "Offers") /\ (IF ((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) # Some(seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) # Some(member)) THEN TRUE ELSE (generation > pinned_revision))))))

GuardEnabled_ClassifyUseNotAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (IF ~(row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart)) THEN TRUE ELSE ((usage = "Offers") /\ (IF ((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) # Some(seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) # Some(member)) THEN TRUE ELSE (generation > pinned_revision))))))

GuardEnabled_ClassifyUseNotAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (IF ~(row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart)) THEN TRUE ELSE ((usage = "Offers") /\ (IF ((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) # Some(seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) # Some(member)) THEN TRUE ELSE (generation > pinned_revision))))))

GuardEnabled_ClassifyUseNotAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (IF ~(row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart)) THEN TRUE ELSE ((usage = "Offers") /\ (IF ((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) # Some(seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) # Some(member)) THEN TRUE ELSE (generation > pinned_revision))))))

GuardEnabled_ClassifyUseNotAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (IF ~(row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart)) THEN TRUE ELSE ((usage = "Offers") /\ (IF ((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) # Some(seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) # Some(member)) THEN TRUE ELSE (generation > pinned_revision))))))

GuardEnabled_ClassifyUseUndecidedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ (row \in marked_rows)

GuardEnabled_ClassifyUseUndecidedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ (row \in marked_rows)

GuardEnabled_ClassifyUseUndecidedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ (row \in marked_rows)

GuardEnabled_ClassifyUseUndecidedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ (row \in marked_rows)

GuardEnabled_ClassifyUseUndecidedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ (row \in marked_rows)

GuardEnabled_ClassifyUseAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ ~((row \in marked_rows))

GuardEnabled_ClassifyUseAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ ~((row \in marked_rows))

GuardEnabled_ClassifyUseAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ ~((row \in marked_rows))

GuardEnabled_ClassifyUseAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ ~((row \in marked_rows))

GuardEnabled_ClassifyUseAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ ~((row \in marked_rows))

GuardEnabled_ClassifyOfferNotOpenClosed ==
    /\ phase = "Closed"

GuardEnabled_ClassifyOfferNotOpenRefused ==
    /\ phase = "Refused"

GuardEnabled_ClassifyOfferWhileReading ==
    /\ phase = "Reading"

GuardEnabled_ClassifyOfferUnderNoTableCandidate ==
    /\ phase = "Candidate"

GuardEnabled_ClassifyOfferOverNoTableIdle ==
    /\ phase = "Idle"
    /\ (record # "Read")

GuardEnabled_ClassifyOfferOverNoTableDeclaring ==
    /\ phase = "Declaring"
    /\ (record # "Read")

GuardEnabled_ClassifyOfferOverNoTableMarked ==
    /\ phase = "Marked"
    /\ (record # "Read")

GuardEnabled_ClassifyOfferOverNoTableUnresolved ==
    /\ phase = "Unresolved"
    /\ (record # "Read")

GuardEnabled_ClassifyOfferOverNoTableSettling ==
    /\ phase = "Settling"
    /\ (record # "Read")

GuardEnabled_ClassifyOfferNotKnownIdle(mob) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ (mob \in naming_mobs)

GuardEnabled_ClassifyOfferNotKnownDeclaring(mob) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ (mob \in naming_mobs)

GuardEnabled_ClassifyOfferNotKnownMarked(mob) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ (mob \in naming_mobs)

GuardEnabled_ClassifyOfferNotKnownUnresolved(mob) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ (mob \in naming_mobs)

GuardEnabled_ClassifyOfferNotKnownSettling(mob) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ (mob \in naming_mobs)

GuardEnabled_ClassifyOfferMayBeNamedIdle(mob, member_ref) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ (member_ref \in naming)

GuardEnabled_ClassifyOfferMayBeNamedDeclaring(mob, member_ref) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ (member_ref \in naming)

GuardEnabled_ClassifyOfferMayBeNamedMarked(mob, member_ref) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ (member_ref \in naming)

GuardEnabled_ClassifyOfferMayBeNamedUnresolved(mob, member_ref) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ (member_ref \in naming)

GuardEnabled_ClassifyOfferMayBeNamedSettling(mob, member_ref) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ (member_ref \in naming)

GuardEnabled_ClassifyOfferNotDeclaredIdle(mob, name, member_ref) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name))

GuardEnabled_ClassifyOfferNotDeclaredDeclaring(mob, name, member_ref) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name))

GuardEnabled_ClassifyOfferNotDeclaredMarked(mob, name, member_ref) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name))

GuardEnabled_ClassifyOfferNotDeclaredUnresolved(mob, name, member_ref) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name))

GuardEnabled_ClassifyOfferNotDeclaredSettling(mob, name, member_ref) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name))

GuardEnabled_ClassifyOfferAppliedIdle(mob, name, member_ref) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)

GuardEnabled_ClassifyOfferAppliedDeclaring(mob, name, member_ref) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)

GuardEnabled_ClassifyOfferAppliedMarked(mob, name, member_ref) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)

GuardEnabled_ClassifyOfferAppliedUnresolved(mob, name, member_ref) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)

GuardEnabled_ClassifyOfferAppliedSettling(mob, name, member_ref) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)

GuardEnabled_ClassifyOfferPinnedUnderAnotherTableIdle(mob, name, member_ref) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyOfferPinnedUnderAnotherTableDeclaring(mob, name, member_ref) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyOfferPinnedUnderAnotherTableMarked(mob, name, member_ref) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyOfferPinnedUnderAnotherTableUnresolved(mob, name, member_ref) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyOfferPinnedUnderAnotherTableSettling(mob, name, member_ref) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyOfferNotAppliedIdle(mob, name, member_ref) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ (IF ~((member_ref \in DOMAIN accepting_seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) # Some(name)) THEN TRUE ELSE ~(pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name)))))

GuardEnabled_ClassifyOfferNotAppliedDeclaring(mob, name, member_ref) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ (IF ~((member_ref \in DOMAIN accepting_seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) # Some(name)) THEN TRUE ELSE ~(pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name)))))

GuardEnabled_ClassifyOfferNotAppliedMarked(mob, name, member_ref) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ (IF ~((member_ref \in DOMAIN accepting_seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) # Some(name)) THEN TRUE ELSE ~(pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name)))))

GuardEnabled_ClassifyOfferNotAppliedUnresolved(mob, name, member_ref) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ (IF ~((member_ref \in DOMAIN accepting_seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) # Some(name)) THEN TRUE ELSE ~(pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name)))))

GuardEnabled_ClassifyOfferNotAppliedSettling(mob, name, member_ref) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ (IF ~((member_ref \in DOMAIN accepting_seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) # Some(name)) THEN TRUE ELSE ~(pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name)))))

GuardEnabled_ClassifySeverNotOpenClosed ==
    /\ phase = "Closed"

GuardEnabled_ClassifySeverNotOpenRefused ==
    /\ phase = "Refused"

GuardEnabled_ClassifySeverWhileReading ==
    /\ phase = "Reading"

GuardEnabled_ClassifyChangeNotOpenClosed ==
    /\ phase = "Closed"

GuardEnabled_ClassifyChangeNotOpenRefused ==
    /\ phase = "Refused"

GuardEnabled_ClassifyChangeOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_ClassifyChangeOutOfOrderDeclaring ==
    /\ phase = "Declaring"

GuardEnabled_ClassifyChangeOutOfOrderMarked ==
    /\ phase = "Marked"

GuardEnabled_ClassifyChangeOutOfOrderSettling ==
    /\ phase = "Settling"

GuardEnabled_ClassifyChangeRouteNotServedCandidate(another_gateways_row) ==
    /\ phase = "Candidate"
    /\ another_gateways_row

GuardEnabled_ClassifyChangeRouteNotServedIdle(another_gateways_row) ==
    /\ phase = "Idle"
    /\ another_gateways_row

GuardEnabled_ClassifyChangeRouteNotServedUnresolved(another_gateways_row) ==
    /\ phase = "Unresolved"
    /\ another_gateways_row

GuardEnabled_ClassifyChangeByACandidate(another_gateways_row) ==
    /\ phase = "Candidate"
    /\ (another_gateways_row = FALSE)

GuardEnabled_ClassifyChangeRecordsKeepNothingIdle(another_gateways_row) ==
    /\ phase = "Idle"
    /\ (another_gateways_row = FALSE)
    /\ (keeps_document = FALSE)

GuardEnabled_ClassifyChangeRecordsKeepNothingUnresolved(another_gateways_row) ==
    /\ phase = "Unresolved"
    /\ (another_gateways_row = FALSE)
    /\ (keeps_document = FALSE)

GuardEnabled_ClassifyChangeMayBeginIdle(another_gateways_row) ==
    /\ phase = "Idle"
    /\ (another_gateways_row = FALSE)
    /\ keeps_document

GuardEnabled_ClassifyChangeMayBeginUnresolved(another_gateways_row) ==
    /\ phase = "Unresolved"
    /\ (another_gateways_row = FALSE)
    /\ keeps_document

GuardEnabled_ClassifySeverUnderNoTableCandidate ==
    /\ phase = "Candidate"

GuardEnabled_ClassifySeverMayBeAskedIdle(row, pair, generation) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ ~((row \in in_force_set))
    /\ (IF (row \in withdrawn_set) THEN TRUE ELSE settled_at_or_above(settled_generation, pair, generation))

GuardEnabled_ClassifySeverMayBeAskedDeclaring(row, pair, generation) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ ~((row \in in_force_set))
    /\ (IF (row \in withdrawn_set) THEN TRUE ELSE settled_at_or_above(settled_generation, pair, generation))

GuardEnabled_ClassifySeverMayBeAskedMarked(row, pair, generation) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ ~((row \in in_force_set))
    /\ (IF (row \in withdrawn_set) THEN TRUE ELSE settled_at_or_above(settled_generation, pair, generation))

GuardEnabled_ClassifySeverMayBeAskedUnresolved(row, pair, generation) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ ~((row \in in_force_set))
    /\ (IF (row \in withdrawn_set) THEN TRUE ELSE settled_at_or_above(settled_generation, pair, generation))

GuardEnabled_ClassifySeverMayBeAskedSettling(row, pair, generation) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ ~((row \in in_force_set))
    /\ (IF (row \in withdrawn_set) THEN TRUE ELSE settled_at_or_above(settled_generation, pair, generation))

GuardEnabled_ClassifySeverMustNotBeAskedIdle(row, pair, generation) ==
    /\ phase = "Idle"
    /\ (IF (record # "Read") THEN TRUE ELSE (IF (row \in in_force_set) THEN TRUE ELSE (~((row \in withdrawn_set)) /\ ~(settled_at_or_above(settled_generation, pair, generation)))))

GuardEnabled_ClassifySeverMustNotBeAskedDeclaring(row, pair, generation) ==
    /\ phase = "Declaring"
    /\ (IF (record # "Read") THEN TRUE ELSE (IF (row \in in_force_set) THEN TRUE ELSE (~((row \in withdrawn_set)) /\ ~(settled_at_or_above(settled_generation, pair, generation)))))

GuardEnabled_ClassifySeverMustNotBeAskedMarked(row, pair, generation) ==
    /\ phase = "Marked"
    /\ (IF (record # "Read") THEN TRUE ELSE (IF (row \in in_force_set) THEN TRUE ELSE (~((row \in withdrawn_set)) /\ ~(settled_at_or_above(settled_generation, pair, generation)))))

GuardEnabled_ClassifySeverMustNotBeAskedUnresolved(row, pair, generation) ==
    /\ phase = "Unresolved"
    /\ (IF (record # "Read") THEN TRUE ELSE (IF (row \in in_force_set) THEN TRUE ELSE (~((row \in withdrawn_set)) /\ ~(settled_at_or_above(settled_generation, pair, generation)))))

GuardEnabled_ClassifySeverMustNotBeAskedSettling(row, pair, generation) ==
    /\ phase = "Settling"
    /\ (IF (record # "Read") THEN TRUE ELSE (IF (row \in in_force_set) THEN TRUE ELSE (~((row \in withdrawn_set)) /\ ~(settled_at_or_above(settled_generation, pair, generation)))))

GuardEnabled_ClassifyTableNotOpenClosed ==
    /\ phase = "Closed"

GuardEnabled_ClassifyTableNotOpenRefused ==
    /\ phase = "Refused"

GuardEnabled_ClassifyTableWhileReading ==
    /\ phase = "Reading"

GuardEnabled_ClassifyTableUnderNoTableCandidate ==
    /\ phase = "Candidate"

GuardEnabled_ClassifyTableNotDeclaredIdle ==
    /\ phase = "Idle"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyTableNotDeclaredDeclaring ==
    /\ phase = "Declaring"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyTableNotDeclaredMarked ==
    /\ phase = "Marked"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyTableNotDeclaredUnresolved ==
    /\ phase = "Unresolved"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyTableNotDeclaredSettling ==
    /\ phase = "Settling"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))

GuardEnabled_ClassifyTableDeclaredIdle ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)

GuardEnabled_ClassifyTableDeclaredDeclaring ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)

GuardEnabled_ClassifyTableDeclaredMarked ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)

GuardEnabled_ClassifyTableDeclaredUnresolved ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)

GuardEnabled_ClassifyTableDeclaredSettling ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)

GuardEnabled_ClassifyLaunchNotOpenClosed ==
    /\ phase = "Closed"

GuardEnabled_ClassifyLaunchNotOpenRefused ==
    /\ phase = "Refused"

GuardEnabled_ClassifyLaunchWhileReading ==
    /\ phase = "Reading"

GuardEnabled_ClassifyLaunchUnderNoTableCandidate ==
    /\ phase = "Candidate"

GuardEnabled_ClassifyLaunchDoesNotStandIdle ==
    /\ phase = "Idle"
    /\ ~(launch_declaration_stands(record, launch, launch_revision, revision))

GuardEnabled_ClassifyLaunchDoesNotStandDeclaring ==
    /\ phase = "Declaring"
    /\ ~(launch_declaration_stands(record, launch, launch_revision, revision))

GuardEnabled_ClassifyLaunchDoesNotStandMarked ==
    /\ phase = "Marked"
    /\ ~(launch_declaration_stands(record, launch, launch_revision, revision))

GuardEnabled_ClassifyLaunchDoesNotStandUnresolved ==
    /\ phase = "Unresolved"
    /\ ~(launch_declaration_stands(record, launch, launch_revision, revision))

GuardEnabled_ClassifyLaunchDoesNotStandSettling ==
    /\ phase = "Settling"
    /\ ~(launch_declaration_stands(record, launch, launch_revision, revision))

GuardEnabled_ClassifyLaunchStandsIdle ==
    /\ phase = "Idle"
    /\ launch_declaration_stands(record, launch, launch_revision, revision)

GuardEnabled_ClassifyLaunchStandsDeclaring ==
    /\ phase = "Declaring"
    /\ launch_declaration_stands(record, launch, launch_revision, revision)

GuardEnabled_ClassifyLaunchStandsMarked ==
    /\ phase = "Marked"
    /\ launch_declaration_stands(record, launch, launch_revision, revision)

GuardEnabled_ClassifyLaunchStandsUnresolved ==
    /\ phase = "Unresolved"
    /\ launch_declaration_stands(record, launch, launch_revision, revision)

GuardEnabled_ClassifyLaunchStandsSettling ==
    /\ phase = "Settling"
    /\ launch_declaration_stands(record, launch, launch_revision, revision)

Checked_OpenSpeaking(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ GuardEnabled_OpenSpeaking(arg_speaks)
    /\ IF ((GuardEnabled_OpenCandidate(arg_speaks)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenSpeaking(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
            /\ ambiguous_transition' = FALSE

Checked_OpenCandidate(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ GuardEnabled_OpenCandidate(arg_speaks)
    /\ IF ((GuardEnabled_OpenSpeaking(arg_speaks)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenCandidate(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
            /\ ambiguous_transition' = FALSE

Checked_OpenAgainCandidate(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ OpenAgainCandidate(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainRefused(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ OpenAgainRefused(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainIdle(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ OpenAgainIdle(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainReading(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ OpenAgainReading(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainDeclaring(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ OpenAgainDeclaring(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainMarked(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ OpenAgainMarked(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainUnresolved(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ OpenAgainUnresolved(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainSettling(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ OpenAgainSettling(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadIdle ==
    /\ BeginRecordReadIdle
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadUnresolved ==
    /\ BeginRecordReadUnresolved
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadCandidate ==
    /\ GuardEnabled_BeginRecordReadCandidate
    /\ IF ((GuardEnabled_BeginRecordReadCandidateAgain))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginRecordReadCandidate
            /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadCandidateAgain ==
    /\ GuardEnabled_BeginRecordReadCandidateAgain
    /\ IF ((GuardEnabled_BeginRecordReadCandidate))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginRecordReadCandidateAgain
            /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadOutOfOrderClosed ==
    /\ BeginRecordReadOutOfOrderClosed
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadOutOfOrderRefused ==
    /\ BeginRecordReadOutOfOrderRefused
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadOutOfOrderReading ==
    /\ BeginRecordReadOutOfOrderReading
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadOutOfOrderDeclaring ==
    /\ BeginRecordReadOutOfOrderDeclaring
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadOutOfOrderMarked ==
    /\ BeginRecordReadOutOfOrderMarked
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadOutOfOrderSettling ==
    /\ BeginRecordReadOutOfOrderSettling
    /\ ambiguous_transition' = FALSE

Checked_AdoptRowInForce(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ GuardEnabled_AdoptRowInForce(row, pair, generation, standing)
    /\ IF ((GuardEnabled_AdoptRowWithdrawn(row, pair, generation, standing, withdrawn_at)) \/ (GuardEnabled_AdoptRowInForceMalformed(row, pair, generation, standing)) \/ (GuardEnabled_AdoptRowWithdrawnMalformed(row, pair, generation, standing, withdrawn_at)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdoptRowInForce(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
            /\ ambiguous_transition' = FALSE

Checked_AdoptRowWithdrawn(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ GuardEnabled_AdoptRowWithdrawn(row, pair, generation, standing, withdrawn_at)
    /\ IF ((GuardEnabled_AdoptRowInForce(row, pair, generation, standing)) \/ (GuardEnabled_AdoptRowInForceMalformed(row, pair, generation, standing)) \/ (GuardEnabled_AdoptRowWithdrawnMalformed(row, pair, generation, standing, withdrawn_at)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdoptRowWithdrawn(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
            /\ ambiguous_transition' = FALSE

Checked_AdoptRowInForceMalformed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ GuardEnabled_AdoptRowInForceMalformed(row, pair, generation, standing)
    /\ IF ((GuardEnabled_AdoptRowInForce(row, pair, generation, standing)) \/ (GuardEnabled_AdoptRowWithdrawn(row, pair, generation, standing, withdrawn_at)) \/ (GuardEnabled_AdoptRowWithdrawnMalformed(row, pair, generation, standing, withdrawn_at)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdoptRowInForceMalformed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
            /\ ambiguous_transition' = FALSE

Checked_AdoptRowWithdrawnMalformed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ GuardEnabled_AdoptRowWithdrawnMalformed(row, pair, generation, standing, withdrawn_at)
    /\ IF ((GuardEnabled_AdoptRowInForce(row, pair, generation, standing)) \/ (GuardEnabled_AdoptRowWithdrawn(row, pair, generation, standing, withdrawn_at)) \/ (GuardEnabled_AdoptRowInForceMalformed(row, pair, generation, standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdoptRowWithdrawnMalformed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
            /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderClosed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ AdoptRowOutOfOrderClosed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderCandidate(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ AdoptRowOutOfOrderCandidate(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderRefused(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ AdoptRowOutOfOrderRefused(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderIdle(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ AdoptRowOutOfOrderIdle(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderDeclaring(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ AdoptRowOutOfOrderDeclaring(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderMarked(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ AdoptRowOutOfOrderMarked(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderUnresolved(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ AdoptRowOutOfOrderUnresolved(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderSettling(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ AdoptRowOutOfOrderSettling(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    /\ ambiguous_transition' = FALSE

Checked_AdoptSettled(row, pair, generation) ==
    /\ GuardEnabled_AdoptSettled(row, pair, generation)
    /\ IF ((GuardEnabled_AdoptSettledMalformed(row, pair, generation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdoptSettled(row, pair, generation)
            /\ ambiguous_transition' = FALSE

Checked_AdoptSettledMalformed(row, pair, generation) ==
    /\ GuardEnabled_AdoptSettledMalformed(row, pair, generation)
    /\ IF ((GuardEnabled_AdoptSettled(row, pair, generation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdoptSettledMalformed(row, pair, generation)
            /\ ambiguous_transition' = FALSE

Checked_AdoptSettledOutOfOrderClosed(row, pair, generation) ==
    /\ AdoptSettledOutOfOrderClosed(row, pair, generation)
    /\ ambiguous_transition' = FALSE

Checked_AdoptSettledOutOfOrderCandidate(row, pair, generation) ==
    /\ AdoptSettledOutOfOrderCandidate(row, pair, generation)
    /\ ambiguous_transition' = FALSE

Checked_AdoptSettledOutOfOrderRefused(row, pair, generation) ==
    /\ AdoptSettledOutOfOrderRefused(row, pair, generation)
    /\ ambiguous_transition' = FALSE

Checked_AdoptSettledOutOfOrderIdle(row, pair, generation) ==
    /\ AdoptSettledOutOfOrderIdle(row, pair, generation)
    /\ ambiguous_transition' = FALSE

Checked_AdoptSettledOutOfOrderDeclaring(row, pair, generation) ==
    /\ AdoptSettledOutOfOrderDeclaring(row, pair, generation)
    /\ ambiguous_transition' = FALSE

Checked_AdoptSettledOutOfOrderMarked(row, pair, generation) ==
    /\ AdoptSettledOutOfOrderMarked(row, pair, generation)
    /\ ambiguous_transition' = FALSE

Checked_AdoptSettledOutOfOrderUnresolved(row, pair, generation) ==
    /\ AdoptSettledOutOfOrderUnresolved(row, pair, generation)
    /\ ambiguous_transition' = FALSE

Checked_AdoptSettledOutOfOrderSettling(row, pair, generation) ==
    /\ AdoptSettledOutOfOrderSettling(row, pair, generation)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordRead(arg_revision, readable) ==
    /\ GuardEnabled_EndRecordRead(arg_revision, readable)
    /\ IF ((GuardEnabled_EndRecordReadCandidate(arg_revision, readable)) \/ (GuardEnabled_EndRecordReadUnreadable(arg_revision, readable)) \/ (GuardEnabled_EndRecordReadUnreadableCandidate(arg_revision, readable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndRecordRead(arg_revision, readable)
            /\ ambiguous_transition' = FALSE

Checked_EndRecordReadCandidate(arg_revision, readable) ==
    /\ GuardEnabled_EndRecordReadCandidate(arg_revision, readable)
    /\ IF ((GuardEnabled_EndRecordRead(arg_revision, readable)) \/ (GuardEnabled_EndRecordReadUnreadable(arg_revision, readable)) \/ (GuardEnabled_EndRecordReadUnreadableCandidate(arg_revision, readable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndRecordReadCandidate(arg_revision, readable)
            /\ ambiguous_transition' = FALSE

Checked_EndRecordReadUnreadable(arg_revision, readable) ==
    /\ GuardEnabled_EndRecordReadUnreadable(arg_revision, readable)
    /\ IF ((GuardEnabled_EndRecordRead(arg_revision, readable)) \/ (GuardEnabled_EndRecordReadCandidate(arg_revision, readable)) \/ (GuardEnabled_EndRecordReadUnreadableCandidate(arg_revision, readable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndRecordReadUnreadable(arg_revision, readable)
            /\ ambiguous_transition' = FALSE

Checked_EndRecordReadUnreadableCandidate(arg_revision, readable) ==
    /\ GuardEnabled_EndRecordReadUnreadableCandidate(arg_revision, readable)
    /\ IF ((GuardEnabled_EndRecordRead(arg_revision, readable)) \/ (GuardEnabled_EndRecordReadCandidate(arg_revision, readable)) \/ (GuardEnabled_EndRecordReadUnreadable(arg_revision, readable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndRecordReadUnreadableCandidate(arg_revision, readable)
            /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderClosed(arg_revision, readable) ==
    /\ EndRecordReadOutOfOrderClosed(arg_revision, readable)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderCandidate(arg_revision, readable) ==
    /\ EndRecordReadOutOfOrderCandidate(arg_revision, readable)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderRefused(arg_revision, readable) ==
    /\ EndRecordReadOutOfOrderRefused(arg_revision, readable)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderIdle(arg_revision, readable) ==
    /\ EndRecordReadOutOfOrderIdle(arg_revision, readable)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderDeclaring(arg_revision, readable) ==
    /\ EndRecordReadOutOfOrderDeclaring(arg_revision, readable)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderMarked(arg_revision, readable) ==
    /\ EndRecordReadOutOfOrderMarked(arg_revision, readable)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderUnresolved(arg_revision, readable) ==
    /\ EndRecordReadOutOfOrderUnresolved(arg_revision, readable)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderSettling(arg_revision, readable) ==
    /\ EndRecordReadOutOfOrderSettling(arg_revision, readable)
    /\ ambiguous_transition' = FALSE

Checked_ApplyRouteNotServedCandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_ApplyRouteNotServedCandidate(arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyByACandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceCandidate(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServedCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchByACandidate(arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyRouteNotServedCandidate(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ApplyRouteNotServedIdle(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyRouteNotServedIdle(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ApplyByACandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_ApplyByACandidate(arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceCandidate(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServedCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchByACandidate(arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyByACandidate(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ApplyRecordsKeepNothing(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyRecordsKeepNothing(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ApplyOverUnreadable(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyOverUnreadable(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ApplyBeforeARead(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyBeforeARead(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_BeginApply(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginApply(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_LaunchTakenTwiceCandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_LaunchTakenTwiceCandidate(arg_for_launch)
    /\ IF ((GuardEnabled_ApplyRouteNotServedCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyByACandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchRouteNotServedCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchByACandidate(arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchTakenTwiceCandidate(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_LaunchTakenTwiceIdle(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)
    /\ IF ((GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchTakenTwiceIdle(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_LaunchRouteNotServedCandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_LaunchRouteNotServedCandidate(arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyByACandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceCandidate(arg_for_launch)) \/ (GuardEnabled_LaunchBeforeAReadCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchByACandidate(arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchRouteNotServedCandidate(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_LaunchRouteNotServed(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)) \/ (GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchRouteNotServed(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_LaunchBeforeAReadCandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_LaunchBeforeAReadCandidate(arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyByACandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceCandidate(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServedCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchByACandidate(arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchBeforeAReadCandidate(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_LaunchBeforeAReadIdle(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchBeforeAReadIdle(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_LaunchOverUnreadableCandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_LaunchOverUnreadableCandidate(arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyByACandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceCandidate(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServedCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchByACandidate(arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchOverUnreadableCandidate(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_LaunchOverUnreadableIdle(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchOverUnreadableIdle(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_LaunchByACandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_LaunchByACandidate(arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyByACandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceCandidate(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServedCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadCandidate(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableCandidate(arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchByACandidate(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ GuardEnabled_BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)
    /\ IF ((GuardEnabled_ApplyRouteNotServedIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRecordsKeepNothing(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyOverUnreadable(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyBeforeARead(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_ApplyRollback(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_BeginApply(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchTakenTwiceIdle(arg_for_launch)) \/ (GuardEnabled_LaunchRouteNotServed(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchBeforeAReadIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOverUnreadableIdle(arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row)) \/ (GuardEnabled_LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginLaunch(arg_revision, arg_for_launch, another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_BeginDeclarationOutOfOrderClosed(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ BeginDeclarationOutOfOrderClosed(arg_revision, arg_for_launch, another_gateways_row)
    /\ ambiguous_transition' = FALSE

Checked_BeginDeclarationOutOfOrderRefused(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ BeginDeclarationOutOfOrderRefused(arg_revision, arg_for_launch, another_gateways_row)
    /\ ambiguous_transition' = FALSE

Checked_BeginDeclarationOutOfOrderReading(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ BeginDeclarationOutOfOrderReading(arg_revision, arg_for_launch, another_gateways_row)
    /\ ambiguous_transition' = FALSE

Checked_BeginDeclarationOutOfOrderDeclaring(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ BeginDeclarationOutOfOrderDeclaring(arg_revision, arg_for_launch, another_gateways_row)
    /\ ambiguous_transition' = FALSE

Checked_BeginDeclarationOutOfOrderMarked(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ BeginDeclarationOutOfOrderMarked(arg_revision, arg_for_launch, another_gateways_row)
    /\ ambiguous_transition' = FALSE

Checked_BeginDeclarationOutOfOrderUnresolved(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ BeginDeclarationOutOfOrderUnresolved(arg_revision, arg_for_launch, another_gateways_row)
    /\ ambiguous_transition' = FALSE

Checked_BeginDeclarationOutOfOrderSettling(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ BeginDeclarationOutOfOrderSettling(arg_revision, arg_for_launch, another_gateways_row)
    /\ ambiguous_transition' = FALSE

Checked_DeclareRowTwice(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ GuardEnabled_DeclareRowTwice(pair)
    /\ IF ((GuardEnabled_DeclareRowAgainstAnotherRow(pair, row)) \/ (GuardEnabled_DeclareRowKept(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowStaged(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowStaleReference(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowDiffers(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareRowTwice(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
            /\ ambiguous_transition' = FALSE

Checked_DeclareRowAgainstAnotherRow(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ GuardEnabled_DeclareRowAgainstAnotherRow(pair, row)
    /\ IF ((GuardEnabled_DeclareRowTwice(pair)) \/ (GuardEnabled_DeclareRowKept(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowStaged(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowStaleReference(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowDiffers(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareRowAgainstAnotherRow(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
            /\ ambiguous_transition' = FALSE

Checked_DeclareRowKept(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ GuardEnabled_DeclareRowKept(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)
    /\ IF ((GuardEnabled_DeclareRowTwice(pair)) \/ (GuardEnabled_DeclareRowAgainstAnotherRow(pair, row)) \/ (GuardEnabled_DeclareRowStaged(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowStaleReference(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowDiffers(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareRowKept(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
            /\ ambiguous_transition' = FALSE

Checked_DeclareRowStaged(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ GuardEnabled_DeclareRowStaged(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)
    /\ IF ((GuardEnabled_DeclareRowTwice(pair)) \/ (GuardEnabled_DeclareRowAgainstAnotherRow(pair, row)) \/ (GuardEnabled_DeclareRowKept(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowStaleReference(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowDiffers(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareRowStaged(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
            /\ ambiguous_transition' = FALSE

Checked_DeclareRowStaleReference(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ GuardEnabled_DeclareRowStaleReference(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)
    /\ IF ((GuardEnabled_DeclareRowTwice(pair)) \/ (GuardEnabled_DeclareRowAgainstAnotherRow(pair, row)) \/ (GuardEnabled_DeclareRowKept(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowStaged(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowDiffers(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareRowStaleReference(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
            /\ ambiguous_transition' = FALSE

Checked_DeclareRowDiffers(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ GuardEnabled_DeclareRowDiffers(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)
    /\ IF ((GuardEnabled_DeclareRowTwice(pair)) \/ (GuardEnabled_DeclareRowAgainstAnotherRow(pair, row)) \/ (GuardEnabled_DeclareRowKept(pair, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowStaged(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)) \/ (GuardEnabled_DeclareRowStaleReference(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareRowDiffers(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
            /\ ambiguous_transition' = FALSE

Checked_DeclareRowOutOfOrderClosed(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ DeclareRowOutOfOrderClosed(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    /\ ambiguous_transition' = FALSE

Checked_DeclareRowOutOfOrderCandidate(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ DeclareRowOutOfOrderCandidate(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    /\ ambiguous_transition' = FALSE

Checked_DeclareRowOutOfOrderRefused(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ DeclareRowOutOfOrderRefused(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    /\ ambiguous_transition' = FALSE

Checked_DeclareRowOutOfOrderIdle(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ DeclareRowOutOfOrderIdle(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    /\ ambiguous_transition' = FALSE

Checked_DeclareRowOutOfOrderReading(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ DeclareRowOutOfOrderReading(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    /\ ambiguous_transition' = FALSE

Checked_DeclareRowOutOfOrderMarked(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ DeclareRowOutOfOrderMarked(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    /\ ambiguous_transition' = FALSE

Checked_DeclareRowOutOfOrderUnresolved(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ DeclareRowOutOfOrderUnresolved(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    /\ ambiguous_transition' = FALSE

Checked_DeclareRowOutOfOrderSettling(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ DeclareRowOutOfOrderSettling(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    /\ ambiguous_transition' = FALSE

Checked_JudgeUnchanged ==
    /\ GuardEnabled_JudgeUnchanged
    /\ IF ((GuardEnabled_JudgeConflict) \/ (GuardEnabled_JudgeTooManyWithdrawn) \/ (GuardEnabled_JudgeStep))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ JudgeUnchanged
            /\ ambiguous_transition' = FALSE

Checked_JudgeConflict ==
    /\ GuardEnabled_JudgeConflict
    /\ IF ((GuardEnabled_JudgeUnchanged) \/ (GuardEnabled_JudgeTooManyWithdrawn) \/ (GuardEnabled_JudgeStep))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ JudgeConflict
            /\ ambiguous_transition' = FALSE

Checked_JudgeTooManyWithdrawn ==
    /\ GuardEnabled_JudgeTooManyWithdrawn
    /\ IF ((GuardEnabled_JudgeUnchanged) \/ (GuardEnabled_JudgeConflict) \/ (GuardEnabled_JudgeStep))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ JudgeTooManyWithdrawn
            /\ ambiguous_transition' = FALSE

Checked_JudgeStep ==
    /\ GuardEnabled_JudgeStep
    /\ IF ((GuardEnabled_JudgeUnchanged) \/ (GuardEnabled_JudgeConflict) \/ (GuardEnabled_JudgeTooManyWithdrawn))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ JudgeStep
            /\ ambiguous_transition' = FALSE

Checked_JudgeDeclarationOutOfOrderClosed ==
    /\ JudgeDeclarationOutOfOrderClosed
    /\ ambiguous_transition' = FALSE

Checked_JudgeDeclarationOutOfOrderCandidate ==
    /\ JudgeDeclarationOutOfOrderCandidate
    /\ ambiguous_transition' = FALSE

Checked_JudgeDeclarationOutOfOrderRefused ==
    /\ JudgeDeclarationOutOfOrderRefused
    /\ ambiguous_transition' = FALSE

Checked_JudgeDeclarationOutOfOrderIdle ==
    /\ JudgeDeclarationOutOfOrderIdle
    /\ ambiguous_transition' = FALSE

Checked_JudgeDeclarationOutOfOrderReading ==
    /\ JudgeDeclarationOutOfOrderReading
    /\ ambiguous_transition' = FALSE

Checked_JudgeDeclarationOutOfOrderMarked ==
    /\ JudgeDeclarationOutOfOrderMarked
    /\ ambiguous_transition' = FALSE

Checked_JudgeDeclarationOutOfOrderUnresolved ==
    /\ JudgeDeclarationOutOfOrderUnresolved
    /\ ambiguous_transition' = FALSE

Checked_JudgeDeclarationOutOfOrderSettling ==
    /\ JudgeDeclarationOutOfOrderSettling
    /\ ambiguous_transition' = FALSE

Checked_AbandonDeclaration ==
    /\ GuardEnabled_AbandonDeclaration
    /\ IF ((GuardEnabled_AbandonLaunchDeclaration))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AbandonDeclaration
            /\ ambiguous_transition' = FALSE

Checked_AbandonLaunchDeclaration ==
    /\ GuardEnabled_AbandonLaunchDeclaration
    /\ IF ((GuardEnabled_AbandonDeclaration))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AbandonLaunchDeclaration
            /\ ambiguous_transition' = FALSE

Checked_AbandonDeclarationOutOfOrderClosed ==
    /\ AbandonDeclarationOutOfOrderClosed
    /\ ambiguous_transition' = FALSE

Checked_AbandonDeclarationOutOfOrderCandidate ==
    /\ AbandonDeclarationOutOfOrderCandidate
    /\ ambiguous_transition' = FALSE

Checked_AbandonDeclarationOutOfOrderRefused ==
    /\ AbandonDeclarationOutOfOrderRefused
    /\ ambiguous_transition' = FALSE

Checked_AbandonDeclarationOutOfOrderIdle ==
    /\ AbandonDeclarationOutOfOrderIdle
    /\ ambiguous_transition' = FALSE

Checked_AbandonDeclarationOutOfOrderReading ==
    /\ AbandonDeclarationOutOfOrderReading
    /\ ambiguous_transition' = FALSE

Checked_AbandonDeclarationOutOfOrderMarked ==
    /\ AbandonDeclarationOutOfOrderMarked
    /\ ambiguous_transition' = FALSE

Checked_AbandonDeclarationOutOfOrderUnresolved ==
    /\ AbandonDeclarationOutOfOrderUnresolved
    /\ ambiguous_transition' = FALSE

Checked_AbandonDeclarationOutOfOrderSettling ==
    /\ AbandonDeclarationOutOfOrderSettling
    /\ ambiguous_transition' = FALSE

Checked_MarkApply ==
    /\ GuardEnabled_MarkApply
    /\ IF ((GuardEnabled_MarkApplyAtTheAppliedRevision) \/ (GuardEnabled_MarkApplyOverTheLimit) \/ (GuardEnabled_MarkApplyForTheLaunch))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkApply
            /\ ambiguous_transition' = FALSE

Checked_MarkApplyAtTheAppliedRevision ==
    /\ GuardEnabled_MarkApplyAtTheAppliedRevision
    /\ IF ((GuardEnabled_MarkApply) \/ (GuardEnabled_MarkApplyOverTheLimit) \/ (GuardEnabled_MarkApplyForTheLaunch))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkApplyAtTheAppliedRevision
            /\ ambiguous_transition' = FALSE

Checked_MarkApplyOverTheLimit ==
    /\ GuardEnabled_MarkApplyOverTheLimit
    /\ IF ((GuardEnabled_MarkApply) \/ (GuardEnabled_MarkApplyAtTheAppliedRevision) \/ (GuardEnabled_MarkApplyForTheLaunch))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkApplyOverTheLimit
            /\ ambiguous_transition' = FALSE

Checked_MarkApplyForTheLaunch ==
    /\ GuardEnabled_MarkApplyForTheLaunch
    /\ IF ((GuardEnabled_MarkApply) \/ (GuardEnabled_MarkApplyAtTheAppliedRevision) \/ (GuardEnabled_MarkApplyOverTheLimit))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkApplyForTheLaunch
            /\ ambiguous_transition' = FALSE

Checked_MarkApplyOutOfOrderClosed ==
    /\ MarkApplyOutOfOrderClosed
    /\ ambiguous_transition' = FALSE

Checked_MarkApplyOutOfOrderCandidate ==
    /\ MarkApplyOutOfOrderCandidate
    /\ ambiguous_transition' = FALSE

Checked_MarkApplyOutOfOrderRefused ==
    /\ MarkApplyOutOfOrderRefused
    /\ ambiguous_transition' = FALSE

Checked_MarkApplyOutOfOrderIdle ==
    /\ MarkApplyOutOfOrderIdle
    /\ ambiguous_transition' = FALSE

Checked_MarkApplyOutOfOrderReading ==
    /\ MarkApplyOutOfOrderReading
    /\ ambiguous_transition' = FALSE

Checked_MarkApplyOutOfOrderMarked ==
    /\ MarkApplyOutOfOrderMarked
    /\ ambiguous_transition' = FALSE

Checked_MarkApplyOutOfOrderUnresolved ==
    /\ MarkApplyOutOfOrderUnresolved
    /\ ambiguous_transition' = FALSE

Checked_MarkApplyOutOfOrderSettling ==
    /\ MarkApplyOutOfOrderSettling
    /\ ambiguous_transition' = FALSE

Checked_PinUnchanged(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ GuardEnabled_PinUnchanged
    /\ IF ((GuardEnabled_PinUnchangedOverAnotherDeclaration) \/ (GuardEnabled_PinUnchangedForTheLaunch))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PinUnchanged(accepting, offering, member_mob, member_name, read_at, now)
            /\ ambiguous_transition' = FALSE

Checked_PinUnchangedOverAnotherDeclaration(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ GuardEnabled_PinUnchangedOverAnotherDeclaration
    /\ IF ((GuardEnabled_PinUnchanged) \/ (GuardEnabled_PinUnchangedForTheLaunch))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PinUnchangedOverAnotherDeclaration(accepting, offering, member_mob, member_name, read_at, now)
            /\ ambiguous_transition' = FALSE

Checked_PinUnchangedForTheLaunch(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ GuardEnabled_PinUnchangedForTheLaunch
    /\ IF ((GuardEnabled_PinUnchanged) \/ (GuardEnabled_PinUnchangedOverAnotherDeclaration))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PinUnchangedForTheLaunch(accepting, offering, member_mob, member_name, read_at, now)
            /\ ambiguous_transition' = FALSE

Checked_PinUnchangedOutOfOrderClosed(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ PinUnchangedOutOfOrderClosed(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_PinUnchangedOutOfOrderCandidate(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ PinUnchangedOutOfOrderCandidate(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_PinUnchangedOutOfOrderRefused(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ PinUnchangedOutOfOrderRefused(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_PinUnchangedOutOfOrderIdle(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ PinUnchangedOutOfOrderIdle(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_PinUnchangedOutOfOrderReading(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ PinUnchangedOutOfOrderReading(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_PinUnchangedOutOfOrderMarked(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ PinUnchangedOutOfOrderMarked(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_PinUnchangedOutOfOrderUnresolved(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ PinUnchangedOutOfOrderUnresolved(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_PinUnchangedOutOfOrderSettling(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ PinUnchangedOutOfOrderSettling(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_LaunchSameAsApplied ==
    /\ GuardEnabled_LaunchSameAsApplied
    /\ IF ((GuardEnabled_LaunchConflictsWithApplied) \/ (GuardEnabled_LaunchTooManyWithdrawn) \/ (GuardEnabled_LaunchMarked) \/ (GuardEnabled_ConcludeLaunchForAnApply))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchSameAsApplied
            /\ ambiguous_transition' = FALSE

Checked_LaunchConflictsWithApplied ==
    /\ GuardEnabled_LaunchConflictsWithApplied
    /\ IF ((GuardEnabled_LaunchSameAsApplied) \/ (GuardEnabled_LaunchTooManyWithdrawn) \/ (GuardEnabled_LaunchMarked) \/ (GuardEnabled_ConcludeLaunchForAnApply))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchConflictsWithApplied
            /\ ambiguous_transition' = FALSE

Checked_LaunchTooManyWithdrawn ==
    /\ GuardEnabled_LaunchTooManyWithdrawn
    /\ IF ((GuardEnabled_LaunchSameAsApplied) \/ (GuardEnabled_LaunchConflictsWithApplied) \/ (GuardEnabled_LaunchMarked) \/ (GuardEnabled_ConcludeLaunchForAnApply))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchTooManyWithdrawn
            /\ ambiguous_transition' = FALSE

Checked_LaunchMarked ==
    /\ GuardEnabled_LaunchMarked
    /\ IF ((GuardEnabled_LaunchSameAsApplied) \/ (GuardEnabled_LaunchConflictsWithApplied) \/ (GuardEnabled_LaunchTooManyWithdrawn) \/ (GuardEnabled_ConcludeLaunchForAnApply))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchMarked
            /\ ambiguous_transition' = FALSE

Checked_ConcludeLaunchForAnApply ==
    /\ GuardEnabled_ConcludeLaunchForAnApply
    /\ IF ((GuardEnabled_LaunchSameAsApplied) \/ (GuardEnabled_LaunchConflictsWithApplied) \/ (GuardEnabled_LaunchTooManyWithdrawn) \/ (GuardEnabled_LaunchMarked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConcludeLaunchForAnApply
            /\ ambiguous_transition' = FALSE

Checked_ConcludeLaunchOutOfOrderClosed ==
    /\ ConcludeLaunchOutOfOrderClosed
    /\ ambiguous_transition' = FALSE

Checked_ConcludeLaunchOutOfOrderCandidate ==
    /\ ConcludeLaunchOutOfOrderCandidate
    /\ ambiguous_transition' = FALSE

Checked_ConcludeLaunchOutOfOrderRefused ==
    /\ ConcludeLaunchOutOfOrderRefused
    /\ ambiguous_transition' = FALSE

Checked_ConcludeLaunchOutOfOrderIdle ==
    /\ ConcludeLaunchOutOfOrderIdle
    /\ ambiguous_transition' = FALSE

Checked_ConcludeLaunchOutOfOrderReading ==
    /\ ConcludeLaunchOutOfOrderReading
    /\ ambiguous_transition' = FALSE

Checked_ConcludeLaunchOutOfOrderMarked ==
    /\ ConcludeLaunchOutOfOrderMarked
    /\ ambiguous_transition' = FALSE

Checked_ConcludeLaunchOutOfOrderUnresolved ==
    /\ ConcludeLaunchOutOfOrderUnresolved
    /\ ambiguous_transition' = FALSE

Checked_ConcludeLaunchOutOfOrderSettling ==
    /\ ConcludeLaunchOutOfOrderSettling
    /\ ambiguous_transition' = FALSE

Checked_ApplyWritten(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ GuardEnabled_ApplyWritten
    /\ IF ((GuardEnabled_ApplyWrittenForTheLaunch))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyWritten(accepting, offering, member_mob, member_name, read_at, now)
            /\ ambiguous_transition' = FALSE

Checked_ApplyWrittenForTheLaunch(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ GuardEnabled_ApplyWrittenForTheLaunch
    /\ IF ((GuardEnabled_ApplyWritten))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyWrittenForTheLaunch(accepting, offering, member_mob, member_name, read_at, now)
            /\ ambiguous_transition' = FALSE

Checked_ApplyWrittenOutOfOrderClosed(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ ApplyWrittenOutOfOrderClosed(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_ApplyWrittenOutOfOrderCandidate(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ ApplyWrittenOutOfOrderCandidate(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_ApplyWrittenOutOfOrderRefused(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ ApplyWrittenOutOfOrderRefused(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_ApplyWrittenOutOfOrderIdle(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ ApplyWrittenOutOfOrderIdle(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_ApplyWrittenOutOfOrderReading(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ ApplyWrittenOutOfOrderReading(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_ApplyWrittenOutOfOrderDeclaring(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ ApplyWrittenOutOfOrderDeclaring(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_ApplyWrittenOutOfOrderUnresolved(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ ApplyWrittenOutOfOrderUnresolved(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_ApplyWrittenOutOfOrderSettling(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ ApplyWrittenOutOfOrderSettling(accepting, offering, member_mob, member_name, read_at, now)
    /\ ambiguous_transition' = FALSE

Checked_LaunchWritten ==
    /\ GuardEnabled_LaunchWritten
    /\ IF ((GuardEnabled_LaunchWrittenForAnApply))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchWritten
            /\ ambiguous_transition' = FALSE

Checked_LaunchWrittenForAnApply ==
    /\ GuardEnabled_LaunchWrittenForAnApply
    /\ IF ((GuardEnabled_LaunchWritten))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchWrittenForAnApply
            /\ ambiguous_transition' = FALSE

Checked_LaunchWrittenOutOfOrderClosed ==
    /\ LaunchWrittenOutOfOrderClosed
    /\ ambiguous_transition' = FALSE

Checked_LaunchWrittenOutOfOrderCandidate ==
    /\ LaunchWrittenOutOfOrderCandidate
    /\ ambiguous_transition' = FALSE

Checked_LaunchWrittenOutOfOrderRefused ==
    /\ LaunchWrittenOutOfOrderRefused
    /\ ambiguous_transition' = FALSE

Checked_LaunchWrittenOutOfOrderIdle ==
    /\ LaunchWrittenOutOfOrderIdle
    /\ ambiguous_transition' = FALSE

Checked_LaunchWrittenOutOfOrderReading ==
    /\ LaunchWrittenOutOfOrderReading
    /\ ambiguous_transition' = FALSE

Checked_LaunchWrittenOutOfOrderDeclaring ==
    /\ LaunchWrittenOutOfOrderDeclaring
    /\ ambiguous_transition' = FALSE

Checked_LaunchWrittenOutOfOrderUnresolved ==
    /\ LaunchWrittenOutOfOrderUnresolved
    /\ ambiguous_transition' = FALSE

Checked_LaunchWrittenOutOfOrderSettling ==
    /\ LaunchWrittenOutOfOrderSettling
    /\ ambiguous_transition' = FALSE

Checked_ApplyNotWritten ==
    /\ GuardEnabled_ApplyNotWritten
    /\ IF ((GuardEnabled_LaunchNotWritten))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyNotWritten
            /\ ambiguous_transition' = FALSE

Checked_LaunchNotWritten ==
    /\ GuardEnabled_LaunchNotWritten
    /\ IF ((GuardEnabled_ApplyNotWritten))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchNotWritten
            /\ ambiguous_transition' = FALSE

Checked_ApplyNotWrittenOutOfOrderClosed ==
    /\ ApplyNotWrittenOutOfOrderClosed
    /\ ambiguous_transition' = FALSE

Checked_ApplyNotWrittenOutOfOrderCandidate ==
    /\ ApplyNotWrittenOutOfOrderCandidate
    /\ ambiguous_transition' = FALSE

Checked_ApplyNotWrittenOutOfOrderRefused ==
    /\ ApplyNotWrittenOutOfOrderRefused
    /\ ambiguous_transition' = FALSE

Checked_ApplyNotWrittenOutOfOrderIdle ==
    /\ ApplyNotWrittenOutOfOrderIdle
    /\ ambiguous_transition' = FALSE

Checked_ApplyNotWrittenOutOfOrderReading ==
    /\ ApplyNotWrittenOutOfOrderReading
    /\ ambiguous_transition' = FALSE

Checked_ApplyNotWrittenOutOfOrderDeclaring ==
    /\ ApplyNotWrittenOutOfOrderDeclaring
    /\ ambiguous_transition' = FALSE

Checked_ApplyNotWrittenOutOfOrderUnresolved ==
    /\ ApplyNotWrittenOutOfOrderUnresolved
    /\ ambiguous_transition' = FALSE

Checked_ApplyNotWrittenOutOfOrderSettling ==
    /\ ApplyNotWrittenOutOfOrderSettling
    /\ ambiguous_transition' = FALSE

Checked_ApplyOutcomeNotKnown ==
    /\ GuardEnabled_ApplyOutcomeNotKnown
    /\ IF ((GuardEnabled_LaunchOutcomeNotKnown))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyOutcomeNotKnown
            /\ ambiguous_transition' = FALSE

Checked_LaunchOutcomeNotKnown ==
    /\ GuardEnabled_LaunchOutcomeNotKnown
    /\ IF ((GuardEnabled_ApplyOutcomeNotKnown))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LaunchOutcomeNotKnown
            /\ ambiguous_transition' = FALSE

Checked_ApplyOutcomeNotKnownOutOfOrderClosed ==
    /\ ApplyOutcomeNotKnownOutOfOrderClosed
    /\ ambiguous_transition' = FALSE

Checked_ApplyOutcomeNotKnownOutOfOrderCandidate ==
    /\ ApplyOutcomeNotKnownOutOfOrderCandidate
    /\ ambiguous_transition' = FALSE

Checked_ApplyOutcomeNotKnownOutOfOrderRefused ==
    /\ ApplyOutcomeNotKnownOutOfOrderRefused
    /\ ambiguous_transition' = FALSE

Checked_ApplyOutcomeNotKnownOutOfOrderIdle ==
    /\ ApplyOutcomeNotKnownOutOfOrderIdle
    /\ ambiguous_transition' = FALSE

Checked_ApplyOutcomeNotKnownOutOfOrderReading ==
    /\ ApplyOutcomeNotKnownOutOfOrderReading
    /\ ambiguous_transition' = FALSE

Checked_ApplyOutcomeNotKnownOutOfOrderDeclaring ==
    /\ ApplyOutcomeNotKnownOutOfOrderDeclaring
    /\ ambiguous_transition' = FALSE

Checked_ApplyOutcomeNotKnownOutOfOrderUnresolved ==
    /\ ApplyOutcomeNotKnownOutOfOrderUnresolved
    /\ ambiguous_transition' = FALSE

Checked_ApplyOutcomeNotKnownOutOfOrderSettling ==
    /\ ApplyOutcomeNotKnownOutOfOrderSettling
    /\ ambiguous_transition' = FALSE

Checked_SettleByACandidate(row, sending_graph, receiving_graph) ==
    /\ SettleByACandidate(row, sending_graph, receiving_graph)
    /\ ambiguous_transition' = FALSE

Checked_SettleRecordsKeepNothing(row, sending_graph, receiving_graph) ==
    /\ GuardEnabled_SettleRecordsKeepNothing
    /\ IF ((GuardEnabled_SettleOverUnreadable) \/ (GuardEnabled_SettleBeforeARead) \/ (GuardEnabled_SettleNoSuchRow(row)) \/ (GuardEnabled_SettleHoldsOpenHalf(row, sending_graph, receiving_graph)) \/ (GuardEnabled_SettleWithdrawn(row, sending_graph, receiving_graph)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleRecordsKeepNothing(row, sending_graph, receiving_graph)
            /\ ambiguous_transition' = FALSE

Checked_SettleOverUnreadable(row, sending_graph, receiving_graph) ==
    /\ GuardEnabled_SettleOverUnreadable
    /\ IF ((GuardEnabled_SettleRecordsKeepNothing) \/ (GuardEnabled_SettleBeforeARead) \/ (GuardEnabled_SettleNoSuchRow(row)) \/ (GuardEnabled_SettleHoldsOpenHalf(row, sending_graph, receiving_graph)) \/ (GuardEnabled_SettleWithdrawn(row, sending_graph, receiving_graph)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleOverUnreadable(row, sending_graph, receiving_graph)
            /\ ambiguous_transition' = FALSE

Checked_SettleBeforeARead(row, sending_graph, receiving_graph) ==
    /\ GuardEnabled_SettleBeforeARead
    /\ IF ((GuardEnabled_SettleRecordsKeepNothing) \/ (GuardEnabled_SettleOverUnreadable) \/ (GuardEnabled_SettleNoSuchRow(row)) \/ (GuardEnabled_SettleHoldsOpenHalf(row, sending_graph, receiving_graph)) \/ (GuardEnabled_SettleWithdrawn(row, sending_graph, receiving_graph)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleBeforeARead(row, sending_graph, receiving_graph)
            /\ ambiguous_transition' = FALSE

Checked_SettleNoSuchRow(row, sending_graph, receiving_graph) ==
    /\ GuardEnabled_SettleNoSuchRow(row)
    /\ IF ((GuardEnabled_SettleRecordsKeepNothing) \/ (GuardEnabled_SettleOverUnreadable) \/ (GuardEnabled_SettleBeforeARead) \/ (GuardEnabled_SettleHoldsOpenHalf(row, sending_graph, receiving_graph)) \/ (GuardEnabled_SettleWithdrawn(row, sending_graph, receiving_graph)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleNoSuchRow(row, sending_graph, receiving_graph)
            /\ ambiguous_transition' = FALSE

Checked_SettleHoldsOpenHalf(row, sending_graph, receiving_graph) ==
    /\ GuardEnabled_SettleHoldsOpenHalf(row, sending_graph, receiving_graph)
    /\ IF ((GuardEnabled_SettleRecordsKeepNothing) \/ (GuardEnabled_SettleOverUnreadable) \/ (GuardEnabled_SettleBeforeARead) \/ (GuardEnabled_SettleNoSuchRow(row)) \/ (GuardEnabled_SettleWithdrawn(row, sending_graph, receiving_graph)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleHoldsOpenHalf(row, sending_graph, receiving_graph)
            /\ ambiguous_transition' = FALSE

Checked_SettleWithdrawn(row, sending_graph, receiving_graph) ==
    /\ GuardEnabled_SettleWithdrawn(row, sending_graph, receiving_graph)
    /\ IF ((GuardEnabled_SettleRecordsKeepNothing) \/ (GuardEnabled_SettleOverUnreadable) \/ (GuardEnabled_SettleBeforeARead) \/ (GuardEnabled_SettleNoSuchRow(row)) \/ (GuardEnabled_SettleHoldsOpenHalf(row, sending_graph, receiving_graph)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleWithdrawn(row, sending_graph, receiving_graph)
            /\ ambiguous_transition' = FALSE

Checked_SettleWithdrawnOutOfOrderClosed(row, sending_graph, receiving_graph) ==
    /\ SettleWithdrawnOutOfOrderClosed(row, sending_graph, receiving_graph)
    /\ ambiguous_transition' = FALSE

Checked_SettleWithdrawnOutOfOrderRefused(row, sending_graph, receiving_graph) ==
    /\ SettleWithdrawnOutOfOrderRefused(row, sending_graph, receiving_graph)
    /\ ambiguous_transition' = FALSE

Checked_SettleWithdrawnOutOfOrderReading(row, sending_graph, receiving_graph) ==
    /\ SettleWithdrawnOutOfOrderReading(row, sending_graph, receiving_graph)
    /\ ambiguous_transition' = FALSE

Checked_SettleWithdrawnOutOfOrderDeclaring(row, sending_graph, receiving_graph) ==
    /\ SettleWithdrawnOutOfOrderDeclaring(row, sending_graph, receiving_graph)
    /\ ambiguous_transition' = FALSE

Checked_SettleWithdrawnOutOfOrderMarked(row, sending_graph, receiving_graph) ==
    /\ SettleWithdrawnOutOfOrderMarked(row, sending_graph, receiving_graph)
    /\ ambiguous_transition' = FALSE

Checked_SettleWithdrawnOutOfOrderUnresolved(row, sending_graph, receiving_graph) ==
    /\ SettleWithdrawnOutOfOrderUnresolved(row, sending_graph, receiving_graph)
    /\ ambiguous_transition' = FALSE

Checked_SettleWithdrawnOutOfOrderSettling(row, sending_graph, receiving_graph) ==
    /\ SettleWithdrawnOutOfOrderSettling(row, sending_graph, receiving_graph)
    /\ ambiguous_transition' = FALSE

Checked_SettleWritten ==
    /\ SettleWritten
    /\ ambiguous_transition' = FALSE

Checked_SettleWrittenOutOfOrderClosed ==
    /\ SettleWrittenOutOfOrderClosed
    /\ ambiguous_transition' = FALSE

Checked_SettleWrittenOutOfOrderCandidate ==
    /\ SettleWrittenOutOfOrderCandidate
    /\ ambiguous_transition' = FALSE

Checked_SettleWrittenOutOfOrderRefused ==
    /\ SettleWrittenOutOfOrderRefused
    /\ ambiguous_transition' = FALSE

Checked_SettleWrittenOutOfOrderIdle ==
    /\ SettleWrittenOutOfOrderIdle
    /\ ambiguous_transition' = FALSE

Checked_SettleWrittenOutOfOrderReading ==
    /\ SettleWrittenOutOfOrderReading
    /\ ambiguous_transition' = FALSE

Checked_SettleWrittenOutOfOrderDeclaring ==
    /\ SettleWrittenOutOfOrderDeclaring
    /\ ambiguous_transition' = FALSE

Checked_SettleWrittenOutOfOrderMarked ==
    /\ SettleWrittenOutOfOrderMarked
    /\ ambiguous_transition' = FALSE

Checked_SettleWrittenOutOfOrderUnresolved ==
    /\ SettleWrittenOutOfOrderUnresolved
    /\ ambiguous_transition' = FALSE

Checked_SettleNotSettled(end) ==
    /\ SettleNotSettled(end)
    /\ ambiguous_transition' = FALSE

Checked_SettleNotSettledOutOfOrderClosed(end) ==
    /\ SettleNotSettledOutOfOrderClosed(end)
    /\ ambiguous_transition' = FALSE

Checked_SettleNotSettledOutOfOrderCandidate(end) ==
    /\ SettleNotSettledOutOfOrderCandidate(end)
    /\ ambiguous_transition' = FALSE

Checked_SettleNotSettledOutOfOrderRefused(end) ==
    /\ SettleNotSettledOutOfOrderRefused(end)
    /\ ambiguous_transition' = FALSE

Checked_SettleNotSettledOutOfOrderIdle(end) ==
    /\ SettleNotSettledOutOfOrderIdle(end)
    /\ ambiguous_transition' = FALSE

Checked_SettleNotSettledOutOfOrderReading(end) ==
    /\ SettleNotSettledOutOfOrderReading(end)
    /\ ambiguous_transition' = FALSE

Checked_SettleNotSettledOutOfOrderDeclaring(end) ==
    /\ SettleNotSettledOutOfOrderDeclaring(end)
    /\ ambiguous_transition' = FALSE

Checked_SettleNotSettledOutOfOrderMarked(end) ==
    /\ SettleNotSettledOutOfOrderMarked(end)
    /\ ambiguous_transition' = FALSE

Checked_SettleNotSettledOutOfOrderUnresolved(end) ==
    /\ SettleNotSettledOutOfOrderUnresolved(end)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadBeganIdle(mob) ==
    /\ MobLoadBeganIdle(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadBeganReading(mob) ==
    /\ MobLoadBeganReading(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadBeganDeclaring(mob) ==
    /\ MobLoadBeganDeclaring(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadBeganMarked(mob) ==
    /\ MobLoadBeganMarked(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadBeganUnresolved(mob) ==
    /\ MobLoadBeganUnresolved(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadBeganSettling(mob) ==
    /\ MobLoadBeganSettling(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadBeganUnderACandidate(mob) ==
    /\ MobLoadBeganUnderACandidate(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadBeganOutOfOrderClosed(mob) ==
    /\ MobLoadBeganOutOfOrderClosed(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadBeganOutOfOrderRefused(mob) ==
    /\ MobLoadBeganOutOfOrderRefused(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadedIdle(mob) ==
    /\ MobLoadedIdle(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadedReading(mob) ==
    /\ MobLoadedReading(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadedDeclaring(mob) ==
    /\ MobLoadedDeclaring(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadedMarked(mob) ==
    /\ MobLoadedMarked(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadedUnresolved(mob) ==
    /\ MobLoadedUnresolved(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadedSettling(mob) ==
    /\ MobLoadedSettling(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadedUnderACandidate(mob) ==
    /\ MobLoadedUnderACandidate(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadedOutOfOrderClosed(mob) ==
    /\ MobLoadedOutOfOrderClosed(mob)
    /\ ambiguous_transition' = FALSE

Checked_MobLoadedOutOfOrderRefused(mob) ==
    /\ MobLoadedOutOfOrderRefused(mob)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRowNotOpenClosed(row) ==
    /\ ClassifyRowNotOpenClosed(row)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRowNotOpenRefused(row) ==
    /\ ClassifyRowNotOpenRefused(row)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRowWhileReading(row) ==
    /\ ClassifyRowWhileReading(row)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRowUnderNoTableCandidate(row) ==
    /\ ClassifyRowUnderNoTableCandidate(row)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRowNotDeclaredIdle(row) ==
    /\ GuardEnabled_ClassifyRowNotDeclaredIdle
    /\ IF ((GuardEnabled_ClassifyRowPendingIdle(row)) \/ (GuardEnabled_ClassifyRowInForceIdle(row)) \/ (GuardEnabled_ClassifyRowNotInForceIdle(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowNotDeclaredIdle(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowNotDeclaredDeclaring(row) ==
    /\ GuardEnabled_ClassifyRowNotDeclaredDeclaring
    /\ IF ((GuardEnabled_ClassifyRowPendingDeclaring(row)) \/ (GuardEnabled_ClassifyRowInForceDeclaring(row)) \/ (GuardEnabled_ClassifyRowNotInForceDeclaring(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowNotDeclaredDeclaring(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowNotDeclaredMarked(row) ==
    /\ GuardEnabled_ClassifyRowNotDeclaredMarked
    /\ IF ((GuardEnabled_ClassifyRowPendingMarked(row)) \/ (GuardEnabled_ClassifyRowInForceMarked(row)) \/ (GuardEnabled_ClassifyRowNotInForceMarked(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowNotDeclaredMarked(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowNotDeclaredUnresolved(row) ==
    /\ GuardEnabled_ClassifyRowNotDeclaredUnresolved
    /\ IF ((GuardEnabled_ClassifyRowPendingUnresolved(row)) \/ (GuardEnabled_ClassifyRowInForceUnresolved(row)) \/ (GuardEnabled_ClassifyRowNotInForceUnresolved(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowNotDeclaredUnresolved(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowNotDeclaredSettling(row) ==
    /\ GuardEnabled_ClassifyRowNotDeclaredSettling
    /\ IF ((GuardEnabled_ClassifyRowPendingSettling(row)) \/ (GuardEnabled_ClassifyRowInForceSettling(row)) \/ (GuardEnabled_ClassifyRowNotInForceSettling(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowNotDeclaredSettling(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowPendingIdle(row) ==
    /\ GuardEnabled_ClassifyRowPendingIdle(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredIdle) \/ (GuardEnabled_ClassifyRowInForceIdle(row)) \/ (GuardEnabled_ClassifyRowNotInForceIdle(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowPendingIdle(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowPendingDeclaring(row) ==
    /\ GuardEnabled_ClassifyRowPendingDeclaring(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredDeclaring) \/ (GuardEnabled_ClassifyRowInForceDeclaring(row)) \/ (GuardEnabled_ClassifyRowNotInForceDeclaring(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowPendingDeclaring(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowPendingMarked(row) ==
    /\ GuardEnabled_ClassifyRowPendingMarked(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredMarked) \/ (GuardEnabled_ClassifyRowInForceMarked(row)) \/ (GuardEnabled_ClassifyRowNotInForceMarked(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowPendingMarked(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowPendingUnresolved(row) ==
    /\ GuardEnabled_ClassifyRowPendingUnresolved(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredUnresolved) \/ (GuardEnabled_ClassifyRowInForceUnresolved(row)) \/ (GuardEnabled_ClassifyRowNotInForceUnresolved(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowPendingUnresolved(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowPendingSettling(row) ==
    /\ GuardEnabled_ClassifyRowPendingSettling(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredSettling) \/ (GuardEnabled_ClassifyRowInForceSettling(row)) \/ (GuardEnabled_ClassifyRowNotInForceSettling(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowPendingSettling(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowInForceIdle(row) ==
    /\ GuardEnabled_ClassifyRowInForceIdle(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredIdle) \/ (GuardEnabled_ClassifyRowPendingIdle(row)) \/ (GuardEnabled_ClassifyRowNotInForceIdle(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowInForceIdle(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowInForceDeclaring(row) ==
    /\ GuardEnabled_ClassifyRowInForceDeclaring(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredDeclaring) \/ (GuardEnabled_ClassifyRowPendingDeclaring(row)) \/ (GuardEnabled_ClassifyRowNotInForceDeclaring(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowInForceDeclaring(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowInForceMarked(row) ==
    /\ GuardEnabled_ClassifyRowInForceMarked(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredMarked) \/ (GuardEnabled_ClassifyRowPendingMarked(row)) \/ (GuardEnabled_ClassifyRowNotInForceMarked(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowInForceMarked(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowInForceUnresolved(row) ==
    /\ GuardEnabled_ClassifyRowInForceUnresolved(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredUnresolved) \/ (GuardEnabled_ClassifyRowPendingUnresolved(row)) \/ (GuardEnabled_ClassifyRowNotInForceUnresolved(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowInForceUnresolved(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowInForceSettling(row) ==
    /\ GuardEnabled_ClassifyRowInForceSettling(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredSettling) \/ (GuardEnabled_ClassifyRowPendingSettling(row)) \/ (GuardEnabled_ClassifyRowNotInForceSettling(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowInForceSettling(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowNotInForceIdle(row) ==
    /\ GuardEnabled_ClassifyRowNotInForceIdle(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredIdle) \/ (GuardEnabled_ClassifyRowPendingIdle(row)) \/ (GuardEnabled_ClassifyRowInForceIdle(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowNotInForceIdle(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowNotInForceDeclaring(row) ==
    /\ GuardEnabled_ClassifyRowNotInForceDeclaring(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredDeclaring) \/ (GuardEnabled_ClassifyRowPendingDeclaring(row)) \/ (GuardEnabled_ClassifyRowInForceDeclaring(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowNotInForceDeclaring(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowNotInForceMarked(row) ==
    /\ GuardEnabled_ClassifyRowNotInForceMarked(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredMarked) \/ (GuardEnabled_ClassifyRowPendingMarked(row)) \/ (GuardEnabled_ClassifyRowInForceMarked(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowNotInForceMarked(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowNotInForceUnresolved(row) ==
    /\ GuardEnabled_ClassifyRowNotInForceUnresolved(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredUnresolved) \/ (GuardEnabled_ClassifyRowPendingUnresolved(row)) \/ (GuardEnabled_ClassifyRowInForceUnresolved(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowNotInForceUnresolved(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRowNotInForceSettling(row) ==
    /\ GuardEnabled_ClassifyRowNotInForceSettling(row)
    /\ IF ((GuardEnabled_ClassifyRowNotDeclaredSettling) \/ (GuardEnabled_ClassifyRowPendingSettling(row)) \/ (GuardEnabled_ClassifyRowInForceSettling(row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRowNotInForceSettling(row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseNotOpenClosed(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ ClassifyUseNotOpenClosed(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyUseNotOpenRefused(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ ClassifyUseNotOpenRefused(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyUseWhileReading(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ ClassifyUseWhileReading(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyUseUnderNoTableCandidate(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ ClassifyUseUnderNoTableCandidate(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyUseNotDeclaredIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseNotDeclaredIdle
    /\ IF ((GuardEnabled_ClassifyUseOfNoRowInForceIdle(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseNotDeclaredIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseNotDeclaredDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseNotDeclaredDeclaring
    /\ IF ((GuardEnabled_ClassifyUseOfNoRowInForceDeclaring(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseNotDeclaredDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseNotDeclaredMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseNotDeclaredMarked
    /\ IF ((GuardEnabled_ClassifyUseOfNoRowInForceMarked(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseNotDeclaredMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseNotDeclaredUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseNotDeclaredUnresolved
    /\ IF ((GuardEnabled_ClassifyUseOfNoRowInForceUnresolved(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseNotDeclaredUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseNotDeclaredSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseNotDeclaredSettling
    /\ IF ((GuardEnabled_ClassifyUseOfNoRowInForceSettling(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseNotDeclaredSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseOfNoRowInForceIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseOfNoRowInForceIdle(pair, row, generation)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredIdle) \/ (GuardEnabled_ClassifyUseNotAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseOfNoRowInForceIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseOfNoRowInForceDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseOfNoRowInForceDeclaring(pair, row, generation)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredDeclaring) \/ (GuardEnabled_ClassifyUseNotAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseOfNoRowInForceDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseOfNoRowInForceMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseOfNoRowInForceMarked(pair, row, generation)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredMarked) \/ (GuardEnabled_ClassifyUseNotAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseOfNoRowInForceMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseOfNoRowInForceUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseOfNoRowInForceUnresolved(pair, row, generation)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredUnresolved) \/ (GuardEnabled_ClassifyUseNotAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseOfNoRowInForceUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseOfNoRowInForceSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseOfNoRowInForceSettling(pair, row, generation)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredSettling) \/ (GuardEnabled_ClassifyUseNotAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseOfNoRowInForceSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseNotAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseNotAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredIdle) \/ (GuardEnabled_ClassifyUseOfNoRowInForceIdle(pair, row, generation)) \/ (GuardEnabled_ClassifyUseUndecidedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseNotAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseNotAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseNotAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredDeclaring) \/ (GuardEnabled_ClassifyUseOfNoRowInForceDeclaring(pair, row, generation)) \/ (GuardEnabled_ClassifyUseUndecidedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseNotAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseNotAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseNotAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredMarked) \/ (GuardEnabled_ClassifyUseOfNoRowInForceMarked(pair, row, generation)) \/ (GuardEnabled_ClassifyUseUndecidedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseNotAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseNotAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseNotAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredUnresolved) \/ (GuardEnabled_ClassifyUseOfNoRowInForceUnresolved(pair, row, generation)) \/ (GuardEnabled_ClassifyUseUndecidedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseNotAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseNotAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseNotAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredSettling) \/ (GuardEnabled_ClassifyUseOfNoRowInForceSettling(pair, row, generation)) \/ (GuardEnabled_ClassifyUseUndecidedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseNotAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseUndecidedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseUndecidedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredIdle) \/ (GuardEnabled_ClassifyUseOfNoRowInForceIdle(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseUndecidedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseUndecidedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseUndecidedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredDeclaring) \/ (GuardEnabled_ClassifyUseOfNoRowInForceDeclaring(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseUndecidedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseUndecidedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseUndecidedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredMarked) \/ (GuardEnabled_ClassifyUseOfNoRowInForceMarked(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseUndecidedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseUndecidedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseUndecidedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredUnresolved) \/ (GuardEnabled_ClassifyUseOfNoRowInForceUnresolved(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseUndecidedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseUndecidedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseUndecidedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredSettling) \/ (GuardEnabled_ClassifyUseOfNoRowInForceSettling(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseUndecidedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredIdle) \/ (GuardEnabled_ClassifyUseOfNoRowInForceIdle(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredDeclaring) \/ (GuardEnabled_ClassifyUseOfNoRowInForceDeclaring(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredMarked) \/ (GuardEnabled_ClassifyUseOfNoRowInForceMarked(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredUnresolved) \/ (GuardEnabled_ClassifyUseOfNoRowInForceUnresolved(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyUseAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ GuardEnabled_ClassifyUseAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    /\ IF ((GuardEnabled_ClassifyUseNotDeclaredSettling) \/ (GuardEnabled_ClassifyUseOfNoRowInForceSettling(pair, row, generation)) \/ (GuardEnabled_ClassifyUseNotAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)) \/ (GuardEnabled_ClassifyUseUndecidedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyUseAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotOpenClosed(mob, name, member_ref) ==
    /\ ClassifyOfferNotOpenClosed(mob, name, member_ref)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotOpenRefused(mob, name, member_ref) ==
    /\ ClassifyOfferNotOpenRefused(mob, name, member_ref)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferWhileReading(mob, name, member_ref) ==
    /\ ClassifyOfferWhileReading(mob, name, member_ref)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferUnderNoTableCandidate(mob, name, member_ref) ==
    /\ ClassifyOfferUnderNoTableCandidate(mob, name, member_ref)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferOverNoTableIdle(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferOverNoTableIdle
    /\ IF ((GuardEnabled_ClassifyOfferNotKnownIdle(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedIdle(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedIdle(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferOverNoTableIdle(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferOverNoTableDeclaring(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferOverNoTableDeclaring
    /\ IF ((GuardEnabled_ClassifyOfferNotKnownDeclaring(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedDeclaring(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedDeclaring(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferOverNoTableDeclaring(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferOverNoTableMarked(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferOverNoTableMarked
    /\ IF ((GuardEnabled_ClassifyOfferNotKnownMarked(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedMarked(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedMarked(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferOverNoTableMarked(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferOverNoTableUnresolved(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferOverNoTableUnresolved
    /\ IF ((GuardEnabled_ClassifyOfferNotKnownUnresolved(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedUnresolved(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedUnresolved(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferOverNoTableUnresolved(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferOverNoTableSettling(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferOverNoTableSettling
    /\ IF ((GuardEnabled_ClassifyOfferNotKnownSettling(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedSettling(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedSettling(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferOverNoTableSettling(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotKnownIdle(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotKnownIdle(mob)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableIdle) \/ (GuardEnabled_ClassifyOfferMayBeNamedIdle(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedIdle(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotKnownIdle(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotKnownDeclaring(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotKnownDeclaring(mob)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableDeclaring) \/ (GuardEnabled_ClassifyOfferMayBeNamedDeclaring(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedDeclaring(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotKnownDeclaring(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotKnownMarked(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotKnownMarked(mob)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableMarked) \/ (GuardEnabled_ClassifyOfferMayBeNamedMarked(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedMarked(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotKnownMarked(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotKnownUnresolved(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotKnownUnresolved(mob)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableUnresolved) \/ (GuardEnabled_ClassifyOfferMayBeNamedUnresolved(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedUnresolved(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotKnownUnresolved(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotKnownSettling(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotKnownSettling(mob)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableSettling) \/ (GuardEnabled_ClassifyOfferMayBeNamedSettling(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedSettling(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotKnownSettling(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferMayBeNamedIdle(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferMayBeNamedIdle(mob, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableIdle) \/ (GuardEnabled_ClassifyOfferNotKnownIdle(mob)) \/ (GuardEnabled_ClassifyOfferNotDeclaredIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedIdle(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferMayBeNamedIdle(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferMayBeNamedDeclaring(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferMayBeNamedDeclaring(mob, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableDeclaring) \/ (GuardEnabled_ClassifyOfferNotKnownDeclaring(mob)) \/ (GuardEnabled_ClassifyOfferNotDeclaredDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedDeclaring(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferMayBeNamedDeclaring(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferMayBeNamedMarked(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferMayBeNamedMarked(mob, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableMarked) \/ (GuardEnabled_ClassifyOfferNotKnownMarked(mob)) \/ (GuardEnabled_ClassifyOfferNotDeclaredMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedMarked(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferMayBeNamedMarked(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferMayBeNamedUnresolved(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferMayBeNamedUnresolved(mob, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableUnresolved) \/ (GuardEnabled_ClassifyOfferNotKnownUnresolved(mob)) \/ (GuardEnabled_ClassifyOfferNotDeclaredUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedUnresolved(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferMayBeNamedUnresolved(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferMayBeNamedSettling(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferMayBeNamedSettling(mob, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableSettling) \/ (GuardEnabled_ClassifyOfferNotKnownSettling(mob)) \/ (GuardEnabled_ClassifyOfferNotDeclaredSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedSettling(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferMayBeNamedSettling(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotDeclaredIdle(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotDeclaredIdle(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableIdle) \/ (GuardEnabled_ClassifyOfferNotKnownIdle(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedIdle(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedIdle(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotDeclaredIdle(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotDeclaredDeclaring(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotDeclaredDeclaring(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableDeclaring) \/ (GuardEnabled_ClassifyOfferNotKnownDeclaring(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedDeclaring(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedDeclaring(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotDeclaredDeclaring(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotDeclaredMarked(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotDeclaredMarked(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableMarked) \/ (GuardEnabled_ClassifyOfferNotKnownMarked(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedMarked(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedMarked(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotDeclaredMarked(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotDeclaredUnresolved(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotDeclaredUnresolved(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableUnresolved) \/ (GuardEnabled_ClassifyOfferNotKnownUnresolved(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedUnresolved(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedUnresolved(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotDeclaredUnresolved(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotDeclaredSettling(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotDeclaredSettling(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableSettling) \/ (GuardEnabled_ClassifyOfferNotKnownSettling(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedSettling(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedSettling(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotDeclaredSettling(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferAppliedIdle(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferAppliedIdle(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableIdle) \/ (GuardEnabled_ClassifyOfferNotKnownIdle(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedIdle(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedIdle(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferAppliedIdle(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferAppliedDeclaring(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferAppliedDeclaring(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableDeclaring) \/ (GuardEnabled_ClassifyOfferNotKnownDeclaring(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedDeclaring(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedDeclaring(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferAppliedDeclaring(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferAppliedMarked(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferAppliedMarked(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableMarked) \/ (GuardEnabled_ClassifyOfferNotKnownMarked(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedMarked(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedMarked(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferAppliedMarked(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferAppliedUnresolved(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferAppliedUnresolved(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableUnresolved) \/ (GuardEnabled_ClassifyOfferNotKnownUnresolved(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedUnresolved(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedUnresolved(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferAppliedUnresolved(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferAppliedSettling(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferAppliedSettling(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableSettling) \/ (GuardEnabled_ClassifyOfferNotKnownSettling(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedSettling(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedSettling(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferAppliedSettling(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferPinnedUnderAnotherTableIdle(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferPinnedUnderAnotherTableIdle(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableIdle) \/ (GuardEnabled_ClassifyOfferNotKnownIdle(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedIdle(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedIdle(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferPinnedUnderAnotherTableIdle(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferPinnedUnderAnotherTableDeclaring(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferPinnedUnderAnotherTableDeclaring(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableDeclaring) \/ (GuardEnabled_ClassifyOfferNotKnownDeclaring(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedDeclaring(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedDeclaring(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferPinnedUnderAnotherTableDeclaring(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferPinnedUnderAnotherTableMarked(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferPinnedUnderAnotherTableMarked(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableMarked) \/ (GuardEnabled_ClassifyOfferNotKnownMarked(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedMarked(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedMarked(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferPinnedUnderAnotherTableMarked(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferPinnedUnderAnotherTableUnresolved(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferPinnedUnderAnotherTableUnresolved(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableUnresolved) \/ (GuardEnabled_ClassifyOfferNotKnownUnresolved(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedUnresolved(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedUnresolved(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferPinnedUnderAnotherTableUnresolved(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferPinnedUnderAnotherTableSettling(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferPinnedUnderAnotherTableSettling(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableSettling) \/ (GuardEnabled_ClassifyOfferNotKnownSettling(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedSettling(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferNotAppliedSettling(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferPinnedUnderAnotherTableSettling(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotAppliedIdle(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotAppliedIdle(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableIdle) \/ (GuardEnabled_ClassifyOfferNotKnownIdle(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedIdle(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedIdle(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableIdle(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotAppliedIdle(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotAppliedDeclaring(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotAppliedDeclaring(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableDeclaring) \/ (GuardEnabled_ClassifyOfferNotKnownDeclaring(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedDeclaring(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedDeclaring(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableDeclaring(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotAppliedDeclaring(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotAppliedMarked(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotAppliedMarked(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableMarked) \/ (GuardEnabled_ClassifyOfferNotKnownMarked(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedMarked(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedMarked(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableMarked(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotAppliedMarked(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotAppliedUnresolved(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotAppliedUnresolved(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableUnresolved) \/ (GuardEnabled_ClassifyOfferNotKnownUnresolved(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedUnresolved(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedUnresolved(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableUnresolved(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotAppliedUnresolved(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyOfferNotAppliedSettling(mob, name, member_ref) ==
    /\ GuardEnabled_ClassifyOfferNotAppliedSettling(mob, name, member_ref)
    /\ IF ((GuardEnabled_ClassifyOfferOverNoTableSettling) \/ (GuardEnabled_ClassifyOfferNotKnownSettling(mob)) \/ (GuardEnabled_ClassifyOfferMayBeNamedSettling(mob, member_ref)) \/ (GuardEnabled_ClassifyOfferNotDeclaredSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferAppliedSettling(mob, name, member_ref)) \/ (GuardEnabled_ClassifyOfferPinnedUnderAnotherTableSettling(mob, name, member_ref)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyOfferNotAppliedSettling(mob, name, member_ref)
            /\ ambiguous_transition' = FALSE

Checked_ClassifySeverNotOpenClosed(row, pair, generation) ==
    /\ ClassifySeverNotOpenClosed(row, pair, generation)
    /\ ambiguous_transition' = FALSE

Checked_ClassifySeverNotOpenRefused(row, pair, generation) ==
    /\ ClassifySeverNotOpenRefused(row, pair, generation)
    /\ ambiguous_transition' = FALSE

Checked_ClassifySeverWhileReading(row, pair, generation) ==
    /\ ClassifySeverWhileReading(row, pair, generation)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeNotOpenClosed(another_gateways_row) ==
    /\ ClassifyChangeNotOpenClosed(another_gateways_row)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeNotOpenRefused(another_gateways_row) ==
    /\ ClassifyChangeNotOpenRefused(another_gateways_row)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeOutOfOrderReading(another_gateways_row) ==
    /\ ClassifyChangeOutOfOrderReading(another_gateways_row)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeOutOfOrderDeclaring(another_gateways_row) ==
    /\ ClassifyChangeOutOfOrderDeclaring(another_gateways_row)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeOutOfOrderMarked(another_gateways_row) ==
    /\ ClassifyChangeOutOfOrderMarked(another_gateways_row)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeOutOfOrderSettling(another_gateways_row) ==
    /\ ClassifyChangeOutOfOrderSettling(another_gateways_row)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeRouteNotServedCandidate(another_gateways_row) ==
    /\ GuardEnabled_ClassifyChangeRouteNotServedCandidate(another_gateways_row)
    /\ IF ((GuardEnabled_ClassifyChangeByACandidate(another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyChangeRouteNotServedCandidate(another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeRouteNotServedIdle(another_gateways_row) ==
    /\ GuardEnabled_ClassifyChangeRouteNotServedIdle(another_gateways_row)
    /\ IF ((GuardEnabled_ClassifyChangeRecordsKeepNothingIdle(another_gateways_row)) \/ (GuardEnabled_ClassifyChangeMayBeginIdle(another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyChangeRouteNotServedIdle(another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeRouteNotServedUnresolved(another_gateways_row) ==
    /\ GuardEnabled_ClassifyChangeRouteNotServedUnresolved(another_gateways_row)
    /\ IF ((GuardEnabled_ClassifyChangeRecordsKeepNothingUnresolved(another_gateways_row)) \/ (GuardEnabled_ClassifyChangeMayBeginUnresolved(another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyChangeRouteNotServedUnresolved(another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeByACandidate(another_gateways_row) ==
    /\ GuardEnabled_ClassifyChangeByACandidate(another_gateways_row)
    /\ IF ((GuardEnabled_ClassifyChangeRouteNotServedCandidate(another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyChangeByACandidate(another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeRecordsKeepNothingIdle(another_gateways_row) ==
    /\ GuardEnabled_ClassifyChangeRecordsKeepNothingIdle(another_gateways_row)
    /\ IF ((GuardEnabled_ClassifyChangeRouteNotServedIdle(another_gateways_row)) \/ (GuardEnabled_ClassifyChangeMayBeginIdle(another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyChangeRecordsKeepNothingIdle(another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeRecordsKeepNothingUnresolved(another_gateways_row) ==
    /\ GuardEnabled_ClassifyChangeRecordsKeepNothingUnresolved(another_gateways_row)
    /\ IF ((GuardEnabled_ClassifyChangeRouteNotServedUnresolved(another_gateways_row)) \/ (GuardEnabled_ClassifyChangeMayBeginUnresolved(another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyChangeRecordsKeepNothingUnresolved(another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeMayBeginIdle(another_gateways_row) ==
    /\ GuardEnabled_ClassifyChangeMayBeginIdle(another_gateways_row)
    /\ IF ((GuardEnabled_ClassifyChangeRouteNotServedIdle(another_gateways_row)) \/ (GuardEnabled_ClassifyChangeRecordsKeepNothingIdle(another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyChangeMayBeginIdle(another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyChangeMayBeginUnresolved(another_gateways_row) ==
    /\ GuardEnabled_ClassifyChangeMayBeginUnresolved(another_gateways_row)
    /\ IF ((GuardEnabled_ClassifyChangeRouteNotServedUnresolved(another_gateways_row)) \/ (GuardEnabled_ClassifyChangeRecordsKeepNothingUnresolved(another_gateways_row)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyChangeMayBeginUnresolved(another_gateways_row)
            /\ ambiguous_transition' = FALSE

Checked_ClassifySeverUnderNoTableCandidate(row, pair, generation) ==
    /\ ClassifySeverUnderNoTableCandidate(row, pair, generation)
    /\ ambiguous_transition' = FALSE

Checked_ClassifySeverMayBeAskedIdle(row, pair, generation) ==
    /\ GuardEnabled_ClassifySeverMayBeAskedIdle(row, pair, generation)
    /\ IF ((GuardEnabled_ClassifySeverMustNotBeAskedIdle(row, pair, generation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifySeverMayBeAskedIdle(row, pair, generation)
            /\ ambiguous_transition' = FALSE

Checked_ClassifySeverMayBeAskedDeclaring(row, pair, generation) ==
    /\ GuardEnabled_ClassifySeverMayBeAskedDeclaring(row, pair, generation)
    /\ IF ((GuardEnabled_ClassifySeverMustNotBeAskedDeclaring(row, pair, generation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifySeverMayBeAskedDeclaring(row, pair, generation)
            /\ ambiguous_transition' = FALSE

Checked_ClassifySeverMayBeAskedMarked(row, pair, generation) ==
    /\ GuardEnabled_ClassifySeverMayBeAskedMarked(row, pair, generation)
    /\ IF ((GuardEnabled_ClassifySeverMustNotBeAskedMarked(row, pair, generation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifySeverMayBeAskedMarked(row, pair, generation)
            /\ ambiguous_transition' = FALSE

Checked_ClassifySeverMayBeAskedUnresolved(row, pair, generation) ==
    /\ GuardEnabled_ClassifySeverMayBeAskedUnresolved(row, pair, generation)
    /\ IF ((GuardEnabled_ClassifySeverMustNotBeAskedUnresolved(row, pair, generation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifySeverMayBeAskedUnresolved(row, pair, generation)
            /\ ambiguous_transition' = FALSE

Checked_ClassifySeverMayBeAskedSettling(row, pair, generation) ==
    /\ GuardEnabled_ClassifySeverMayBeAskedSettling(row, pair, generation)
    /\ IF ((GuardEnabled_ClassifySeverMustNotBeAskedSettling(row, pair, generation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifySeverMayBeAskedSettling(row, pair, generation)
            /\ ambiguous_transition' = FALSE

Checked_ClassifySeverMustNotBeAskedIdle(row, pair, generation) ==
    /\ GuardEnabled_ClassifySeverMustNotBeAskedIdle(row, pair, generation)
    /\ IF ((GuardEnabled_ClassifySeverMayBeAskedIdle(row, pair, generation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifySeverMustNotBeAskedIdle(row, pair, generation)
            /\ ambiguous_transition' = FALSE

Checked_ClassifySeverMustNotBeAskedDeclaring(row, pair, generation) ==
    /\ GuardEnabled_ClassifySeverMustNotBeAskedDeclaring(row, pair, generation)
    /\ IF ((GuardEnabled_ClassifySeverMayBeAskedDeclaring(row, pair, generation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifySeverMustNotBeAskedDeclaring(row, pair, generation)
            /\ ambiguous_transition' = FALSE

Checked_ClassifySeverMustNotBeAskedMarked(row, pair, generation) ==
    /\ GuardEnabled_ClassifySeverMustNotBeAskedMarked(row, pair, generation)
    /\ IF ((GuardEnabled_ClassifySeverMayBeAskedMarked(row, pair, generation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifySeverMustNotBeAskedMarked(row, pair, generation)
            /\ ambiguous_transition' = FALSE

Checked_ClassifySeverMustNotBeAskedUnresolved(row, pair, generation) ==
    /\ GuardEnabled_ClassifySeverMustNotBeAskedUnresolved(row, pair, generation)
    /\ IF ((GuardEnabled_ClassifySeverMayBeAskedUnresolved(row, pair, generation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifySeverMustNotBeAskedUnresolved(row, pair, generation)
            /\ ambiguous_transition' = FALSE

Checked_ClassifySeverMustNotBeAskedSettling(row, pair, generation) ==
    /\ GuardEnabled_ClassifySeverMustNotBeAskedSettling(row, pair, generation)
    /\ IF ((GuardEnabled_ClassifySeverMayBeAskedSettling(row, pair, generation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifySeverMustNotBeAskedSettling(row, pair, generation)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTableNotOpenClosed ==
    /\ ClassifyTableNotOpenClosed
    /\ ambiguous_transition' = FALSE

Checked_ClassifyTableNotOpenRefused ==
    /\ ClassifyTableNotOpenRefused
    /\ ambiguous_transition' = FALSE

Checked_ClassifyTableWhileReading ==
    /\ ClassifyTableWhileReading
    /\ ambiguous_transition' = FALSE

Checked_ClassifyTableUnderNoTableCandidate ==
    /\ ClassifyTableUnderNoTableCandidate
    /\ ambiguous_transition' = FALSE

Checked_ClassifyTableNotDeclaredIdle ==
    /\ GuardEnabled_ClassifyTableNotDeclaredIdle
    /\ IF ((GuardEnabled_ClassifyTableDeclaredIdle))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTableNotDeclaredIdle
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTableNotDeclaredDeclaring ==
    /\ GuardEnabled_ClassifyTableNotDeclaredDeclaring
    /\ IF ((GuardEnabled_ClassifyTableDeclaredDeclaring))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTableNotDeclaredDeclaring
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTableNotDeclaredMarked ==
    /\ GuardEnabled_ClassifyTableNotDeclaredMarked
    /\ IF ((GuardEnabled_ClassifyTableDeclaredMarked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTableNotDeclaredMarked
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTableNotDeclaredUnresolved ==
    /\ GuardEnabled_ClassifyTableNotDeclaredUnresolved
    /\ IF ((GuardEnabled_ClassifyTableDeclaredUnresolved))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTableNotDeclaredUnresolved
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTableNotDeclaredSettling ==
    /\ GuardEnabled_ClassifyTableNotDeclaredSettling
    /\ IF ((GuardEnabled_ClassifyTableDeclaredSettling))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTableNotDeclaredSettling
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTableDeclaredIdle ==
    /\ GuardEnabled_ClassifyTableDeclaredIdle
    /\ IF ((GuardEnabled_ClassifyTableNotDeclaredIdle))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTableDeclaredIdle
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTableDeclaredDeclaring ==
    /\ GuardEnabled_ClassifyTableDeclaredDeclaring
    /\ IF ((GuardEnabled_ClassifyTableNotDeclaredDeclaring))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTableDeclaredDeclaring
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTableDeclaredMarked ==
    /\ GuardEnabled_ClassifyTableDeclaredMarked
    /\ IF ((GuardEnabled_ClassifyTableNotDeclaredMarked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTableDeclaredMarked
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTableDeclaredUnresolved ==
    /\ GuardEnabled_ClassifyTableDeclaredUnresolved
    /\ IF ((GuardEnabled_ClassifyTableNotDeclaredUnresolved))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTableDeclaredUnresolved
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTableDeclaredSettling ==
    /\ GuardEnabled_ClassifyTableDeclaredSettling
    /\ IF ((GuardEnabled_ClassifyTableNotDeclaredSettling))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTableDeclaredSettling
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchNotOpenClosed ==
    /\ ClassifyLaunchNotOpenClosed
    /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchNotOpenRefused ==
    /\ ClassifyLaunchNotOpenRefused
    /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchWhileReading ==
    /\ ClassifyLaunchWhileReading
    /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchUnderNoTableCandidate ==
    /\ ClassifyLaunchUnderNoTableCandidate
    /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchDoesNotStandIdle ==
    /\ GuardEnabled_ClassifyLaunchDoesNotStandIdle
    /\ IF ((GuardEnabled_ClassifyLaunchStandsIdle))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLaunchDoesNotStandIdle
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchDoesNotStandDeclaring ==
    /\ GuardEnabled_ClassifyLaunchDoesNotStandDeclaring
    /\ IF ((GuardEnabled_ClassifyLaunchStandsDeclaring))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLaunchDoesNotStandDeclaring
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchDoesNotStandMarked ==
    /\ GuardEnabled_ClassifyLaunchDoesNotStandMarked
    /\ IF ((GuardEnabled_ClassifyLaunchStandsMarked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLaunchDoesNotStandMarked
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchDoesNotStandUnresolved ==
    /\ GuardEnabled_ClassifyLaunchDoesNotStandUnresolved
    /\ IF ((GuardEnabled_ClassifyLaunchStandsUnresolved))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLaunchDoesNotStandUnresolved
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchDoesNotStandSettling ==
    /\ GuardEnabled_ClassifyLaunchDoesNotStandSettling
    /\ IF ((GuardEnabled_ClassifyLaunchStandsSettling))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLaunchDoesNotStandSettling
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchStandsIdle ==
    /\ GuardEnabled_ClassifyLaunchStandsIdle
    /\ IF ((GuardEnabled_ClassifyLaunchDoesNotStandIdle))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLaunchStandsIdle
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchStandsDeclaring ==
    /\ GuardEnabled_ClassifyLaunchStandsDeclaring
    /\ IF ((GuardEnabled_ClassifyLaunchDoesNotStandDeclaring))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLaunchStandsDeclaring
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchStandsMarked ==
    /\ GuardEnabled_ClassifyLaunchStandsMarked
    /\ IF ((GuardEnabled_ClassifyLaunchDoesNotStandMarked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLaunchStandsMarked
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchStandsUnresolved ==
    /\ GuardEnabled_ClassifyLaunchStandsUnresolved
    /\ IF ((GuardEnabled_ClassifyLaunchDoesNotStandUnresolved))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLaunchStandsUnresolved
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLaunchStandsSettling ==
    /\ GuardEnabled_ClassifyLaunchStandsSettling
    /\ IF ((GuardEnabled_ClassifyLaunchDoesNotStandSettling))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLaunchStandsSettling
            /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Closed") /\ \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : Checked_OpenSpeaking(TRUE, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Closed") /\ \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : Checked_OpenCandidate(FALSE, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Candidate") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : Checked_OpenAgainCandidate(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Refused") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : Checked_OpenAgainRefused(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Idle") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : Checked_OpenAgainIdle(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Reading") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : Checked_OpenAgainReading(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Declaring") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : Checked_OpenAgainDeclaring(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Marked") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : Checked_OpenAgainMarked(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Unresolved") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : Checked_OpenAgainUnresolved(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Settling") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : Checked_OpenAgainSettling(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ Checked_BeginRecordReadIdle
    \/ Checked_BeginRecordReadUnresolved
    \/ Checked_BeginRecordReadCandidate
    \/ Checked_BeginRecordReadCandidateAgain
    \/ Checked_BeginRecordReadOutOfOrderClosed
    \/ Checked_BeginRecordReadOutOfOrderRefused
    \/ Checked_BeginRecordReadOutOfOrderReading
    \/ Checked_BeginRecordReadOutOfOrderDeclaring
    \/ Checked_BeginRecordReadOutOfOrderMarked
    \/ Checked_BeginRecordReadOutOfOrderSettling
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : Checked_AdoptRowInForce(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : Checked_AdoptRowWithdrawn(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : Checked_AdoptRowInForceMalformed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : Checked_AdoptRowWithdrawnMalformed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : Checked_AdoptRowOutOfOrderClosed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Candidate") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : Checked_AdoptRowOutOfOrderCandidate(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Refused") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : Checked_AdoptRowOutOfOrderRefused(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : Checked_AdoptRowOutOfOrderIdle(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Declaring") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : Checked_AdoptRowOutOfOrderDeclaring(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Marked") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : Checked_AdoptRowOutOfOrderMarked(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : Checked_AdoptRowOutOfOrderUnresolved(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Settling") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : Checked_AdoptRowOutOfOrderSettling(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_AdoptSettled(row, pair, generation)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_AdoptSettledMalformed(row, pair, generation)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_AdoptSettledOutOfOrderClosed(row, pair, generation)
    \/ (phase = "Candidate") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_AdoptSettledOutOfOrderCandidate(row, pair, generation)
    \/ (phase = "Refused") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_AdoptSettledOutOfOrderRefused(row, pair, generation)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_AdoptSettledOutOfOrderIdle(row, pair, generation)
    \/ (phase = "Declaring") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_AdoptSettledOutOfOrderDeclaring(row, pair, generation)
    \/ (phase = "Marked") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_AdoptSettledOutOfOrderMarked(row, pair, generation)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_AdoptSettledOutOfOrderUnresolved(row, pair, generation)
    \/ (phase = "Settling") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_AdoptSettledOutOfOrderSettling(row, pair, generation)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : Checked_EndRecordRead(arg_revision, TRUE)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : Checked_EndRecordReadCandidate(arg_revision, TRUE)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : Checked_EndRecordReadUnreadable(arg_revision, readable)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : Checked_EndRecordReadUnreadableCandidate(arg_revision, readable)
    \/ (phase = "Closed") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : Checked_EndRecordReadOutOfOrderClosed(arg_revision, readable)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : Checked_EndRecordReadOutOfOrderCandidate(arg_revision, readable)
    \/ (phase = "Refused") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : Checked_EndRecordReadOutOfOrderRefused(arg_revision, readable)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : Checked_EndRecordReadOutOfOrderIdle(arg_revision, readable)
    \/ (phase = "Declaring") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : Checked_EndRecordReadOutOfOrderDeclaring(arg_revision, readable)
    \/ (phase = "Marked") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : Checked_EndRecordReadOutOfOrderMarked(arg_revision, readable)
    \/ (phase = "Unresolved") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : Checked_EndRecordReadOutOfOrderUnresolved(arg_revision, readable)
    \/ (phase = "Settling") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : Checked_EndRecordReadOutOfOrderSettling(arg_revision, readable)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : Checked_ApplyRouteNotServedCandidate(arg_revision, FALSE, TRUE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : Checked_ApplyRouteNotServedIdle(arg_revision, FALSE, TRUE)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : Checked_ApplyByACandidate(arg_revision, FALSE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : Checked_ApplyRecordsKeepNothing(arg_revision, FALSE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : Checked_ApplyOverUnreadable(arg_revision, FALSE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : Checked_ApplyBeforeARead(arg_revision, FALSE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : Checked_ApplyWithoutRevision(arg_revision, FALSE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : Checked_ApplyRollback(arg_revision, FALSE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : Checked_BeginApply(arg_revision, FALSE, FALSE)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : \E another_gateways_row \in BOOLEAN : Checked_LaunchTakenTwiceCandidate(arg_revision, TRUE, another_gateways_row)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : \E another_gateways_row \in BOOLEAN : Checked_LaunchTakenTwiceIdle(arg_revision, TRUE, another_gateways_row)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : Checked_LaunchRouteNotServedCandidate(arg_revision, TRUE, TRUE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : Checked_LaunchRouteNotServed(arg_revision, TRUE, TRUE)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : Checked_LaunchBeforeAReadCandidate(arg_revision, TRUE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : Checked_LaunchBeforeAReadIdle(arg_revision, TRUE, FALSE)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : Checked_LaunchOverUnreadableCandidate(arg_revision, TRUE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : Checked_LaunchOverUnreadableIdle(arg_revision, TRUE, FALSE)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : Checked_LaunchByACandidate(arg_revision, TRUE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : Checked_LaunchWithoutRevision(arg_revision, TRUE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : Checked_LaunchOlderThanApplied(arg_revision, TRUE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : Checked_BeginLaunch(arg_revision, TRUE, FALSE)
    \/ (phase = "Closed") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : Checked_BeginDeclarationOutOfOrderClosed(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Refused") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : Checked_BeginDeclarationOutOfOrderRefused(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : Checked_BeginDeclarationOutOfOrderReading(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Declaring") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : Checked_BeginDeclarationOutOfOrderDeclaring(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Marked") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : Checked_BeginDeclarationOutOfOrderMarked(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Unresolved") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : Checked_BeginDeclarationOutOfOrderUnresolved(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Settling") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : Checked_BeginDeclarationOutOfOrderSettling(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowTwice(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowAgainstAnotherRow(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowKept(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowStaged(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowStaleReference(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowDiffers(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Closed") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowOutOfOrderClosed(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Candidate") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowOutOfOrderCandidate(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Refused") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowOutOfOrderRefused(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Idle") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowOutOfOrderIdle(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Reading") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowOutOfOrderReading(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Marked") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowOutOfOrderMarked(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Unresolved") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowOutOfOrderUnresolved(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Settling") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : Checked_DeclareRowOutOfOrderSettling(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ Checked_JudgeUnchanged
    \/ Checked_JudgeConflict
    \/ Checked_JudgeTooManyWithdrawn
    \/ Checked_JudgeStep
    \/ Checked_JudgeDeclarationOutOfOrderClosed
    \/ Checked_JudgeDeclarationOutOfOrderCandidate
    \/ Checked_JudgeDeclarationOutOfOrderRefused
    \/ Checked_JudgeDeclarationOutOfOrderIdle
    \/ Checked_JudgeDeclarationOutOfOrderReading
    \/ Checked_JudgeDeclarationOutOfOrderMarked
    \/ Checked_JudgeDeclarationOutOfOrderUnresolved
    \/ Checked_JudgeDeclarationOutOfOrderSettling
    \/ Checked_AbandonDeclaration
    \/ Checked_AbandonLaunchDeclaration
    \/ Checked_AbandonDeclarationOutOfOrderClosed
    \/ Checked_AbandonDeclarationOutOfOrderCandidate
    \/ Checked_AbandonDeclarationOutOfOrderRefused
    \/ Checked_AbandonDeclarationOutOfOrderIdle
    \/ Checked_AbandonDeclarationOutOfOrderReading
    \/ Checked_AbandonDeclarationOutOfOrderMarked
    \/ Checked_AbandonDeclarationOutOfOrderUnresolved
    \/ Checked_AbandonDeclarationOutOfOrderSettling
    \/ Checked_MarkApply
    \/ Checked_MarkApplyAtTheAppliedRevision
    \/ Checked_MarkApplyOverTheLimit
    \/ Checked_MarkApplyForTheLaunch
    \/ Checked_MarkApplyOutOfOrderClosed
    \/ Checked_MarkApplyOutOfOrderCandidate
    \/ Checked_MarkApplyOutOfOrderRefused
    \/ Checked_MarkApplyOutOfOrderIdle
    \/ Checked_MarkApplyOutOfOrderReading
    \/ Checked_MarkApplyOutOfOrderMarked
    \/ Checked_MarkApplyOutOfOrderUnresolved
    \/ Checked_MarkApplyOutOfOrderSettling
    \/ (phase = "Declaring") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_PinUnchanged(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Declaring") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_PinUnchangedOverAnotherDeclaration(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Declaring") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_PinUnchangedForTheLaunch(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Closed") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_PinUnchangedOutOfOrderClosed(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Candidate") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_PinUnchangedOutOfOrderCandidate(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Refused") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_PinUnchangedOutOfOrderRefused(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Idle") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_PinUnchangedOutOfOrderIdle(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Reading") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_PinUnchangedOutOfOrderReading(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Marked") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_PinUnchangedOutOfOrderMarked(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Unresolved") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_PinUnchangedOutOfOrderUnresolved(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Settling") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_PinUnchangedOutOfOrderSettling(accepting, offering, member_mob, member_name, read_at, now)
    \/ Checked_LaunchSameAsApplied
    \/ Checked_LaunchConflictsWithApplied
    \/ Checked_LaunchTooManyWithdrawn
    \/ Checked_LaunchMarked
    \/ Checked_ConcludeLaunchForAnApply
    \/ Checked_ConcludeLaunchOutOfOrderClosed
    \/ Checked_ConcludeLaunchOutOfOrderCandidate
    \/ Checked_ConcludeLaunchOutOfOrderRefused
    \/ Checked_ConcludeLaunchOutOfOrderIdle
    \/ Checked_ConcludeLaunchOutOfOrderReading
    \/ Checked_ConcludeLaunchOutOfOrderMarked
    \/ Checked_ConcludeLaunchOutOfOrderUnresolved
    \/ Checked_ConcludeLaunchOutOfOrderSettling
    \/ (phase = "Marked") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_ApplyWritten(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Marked") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_ApplyWrittenForTheLaunch(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Closed") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_ApplyWrittenOutOfOrderClosed(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Candidate") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_ApplyWrittenOutOfOrderCandidate(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Refused") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_ApplyWrittenOutOfOrderRefused(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Idle") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_ApplyWrittenOutOfOrderIdle(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Reading") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_ApplyWrittenOutOfOrderReading(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Declaring") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_ApplyWrittenOutOfOrderDeclaring(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Unresolved") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_ApplyWrittenOutOfOrderUnresolved(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Settling") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : Checked_ApplyWrittenOutOfOrderSettling(accepting, offering, member_mob, member_name, read_at, now)
    \/ Checked_LaunchWritten
    \/ Checked_LaunchWrittenForAnApply
    \/ Checked_LaunchWrittenOutOfOrderClosed
    \/ Checked_LaunchWrittenOutOfOrderCandidate
    \/ Checked_LaunchWrittenOutOfOrderRefused
    \/ Checked_LaunchWrittenOutOfOrderIdle
    \/ Checked_LaunchWrittenOutOfOrderReading
    \/ Checked_LaunchWrittenOutOfOrderDeclaring
    \/ Checked_LaunchWrittenOutOfOrderUnresolved
    \/ Checked_LaunchWrittenOutOfOrderSettling
    \/ Checked_ApplyNotWritten
    \/ Checked_LaunchNotWritten
    \/ Checked_ApplyNotWrittenOutOfOrderClosed
    \/ Checked_ApplyNotWrittenOutOfOrderCandidate
    \/ Checked_ApplyNotWrittenOutOfOrderRefused
    \/ Checked_ApplyNotWrittenOutOfOrderIdle
    \/ Checked_ApplyNotWrittenOutOfOrderReading
    \/ Checked_ApplyNotWrittenOutOfOrderDeclaring
    \/ Checked_ApplyNotWrittenOutOfOrderUnresolved
    \/ Checked_ApplyNotWrittenOutOfOrderSettling
    \/ Checked_ApplyOutcomeNotKnown
    \/ Checked_LaunchOutcomeNotKnown
    \/ Checked_ApplyOutcomeNotKnownOutOfOrderClosed
    \/ Checked_ApplyOutcomeNotKnownOutOfOrderCandidate
    \/ Checked_ApplyOutcomeNotKnownOutOfOrderRefused
    \/ Checked_ApplyOutcomeNotKnownOutOfOrderIdle
    \/ Checked_ApplyOutcomeNotKnownOutOfOrderReading
    \/ Checked_ApplyOutcomeNotKnownOutOfOrderDeclaring
    \/ Checked_ApplyOutcomeNotKnownOutOfOrderUnresolved
    \/ Checked_ApplyOutcomeNotKnownOutOfOrderSettling
    \/ (phase = "Candidate") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleByACandidate(row, sending_graph, receiving_graph)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleRecordsKeepNothing(row, sending_graph, receiving_graph)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleOverUnreadable(row, sending_graph, receiving_graph)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleBeforeARead(row, sending_graph, receiving_graph)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleNoSuchRow(row, sending_graph, receiving_graph)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleHoldsOpenHalf(row, sending_graph, receiving_graph)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleWithdrawn(row, sending_graph, receiving_graph)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleWithdrawnOutOfOrderClosed(row, sending_graph, receiving_graph)
    \/ (phase = "Refused") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleWithdrawnOutOfOrderRefused(row, sending_graph, receiving_graph)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleWithdrawnOutOfOrderReading(row, sending_graph, receiving_graph)
    \/ (phase = "Declaring") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleWithdrawnOutOfOrderDeclaring(row, sending_graph, receiving_graph)
    \/ (phase = "Marked") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleWithdrawnOutOfOrderMarked(row, sending_graph, receiving_graph)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleWithdrawnOutOfOrderUnresolved(row, sending_graph, receiving_graph)
    \/ (phase = "Settling") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : Checked_SettleWithdrawnOutOfOrderSettling(row, sending_graph, receiving_graph)
    \/ Checked_SettleWritten
    \/ Checked_SettleWrittenOutOfOrderClosed
    \/ Checked_SettleWrittenOutOfOrderCandidate
    \/ Checked_SettleWrittenOutOfOrderRefused
    \/ Checked_SettleWrittenOutOfOrderIdle
    \/ Checked_SettleWrittenOutOfOrderReading
    \/ Checked_SettleWrittenOutOfOrderDeclaring
    \/ Checked_SettleWrittenOutOfOrderMarked
    \/ Checked_SettleWrittenOutOfOrderUnresolved
    \/ (phase = "Settling") /\ \E end \in WorkExchangeWriteEndValues : Checked_SettleNotSettled(end)
    \/ (phase = "Closed") /\ \E end \in WorkExchangeWriteEndValues : Checked_SettleNotSettledOutOfOrderClosed(end)
    \/ (phase = "Candidate") /\ \E end \in WorkExchangeWriteEndValues : Checked_SettleNotSettledOutOfOrderCandidate(end)
    \/ (phase = "Refused") /\ \E end \in WorkExchangeWriteEndValues : Checked_SettleNotSettledOutOfOrderRefused(end)
    \/ (phase = "Idle") /\ \E end \in WorkExchangeWriteEndValues : Checked_SettleNotSettledOutOfOrderIdle(end)
    \/ (phase = "Reading") /\ \E end \in WorkExchangeWriteEndValues : Checked_SettleNotSettledOutOfOrderReading(end)
    \/ (phase = "Declaring") /\ \E end \in WorkExchangeWriteEndValues : Checked_SettleNotSettledOutOfOrderDeclaring(end)
    \/ (phase = "Marked") /\ \E end \in WorkExchangeWriteEndValues : Checked_SettleNotSettledOutOfOrderMarked(end)
    \/ (phase = "Unresolved") /\ \E end \in WorkExchangeWriteEndValues : Checked_SettleNotSettledOutOfOrderUnresolved(end)
    \/ (phase = "Idle") /\ \E mob \in StringValues : Checked_MobLoadBeganIdle(mob)
    \/ (phase = "Reading") /\ \E mob \in StringValues : Checked_MobLoadBeganReading(mob)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : Checked_MobLoadBeganDeclaring(mob)
    \/ (phase = "Marked") /\ \E mob \in StringValues : Checked_MobLoadBeganMarked(mob)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : Checked_MobLoadBeganUnresolved(mob)
    \/ (phase = "Settling") /\ \E mob \in StringValues : Checked_MobLoadBeganSettling(mob)
    \/ (phase = "Candidate") /\ \E mob \in StringValues : Checked_MobLoadBeganUnderACandidate(mob)
    \/ (phase = "Closed") /\ \E mob \in StringValues : Checked_MobLoadBeganOutOfOrderClosed(mob)
    \/ (phase = "Refused") /\ \E mob \in StringValues : Checked_MobLoadBeganOutOfOrderRefused(mob)
    \/ (phase = "Idle") /\ \E mob \in StringValues : Checked_MobLoadedIdle(mob)
    \/ (phase = "Reading") /\ \E mob \in StringValues : Checked_MobLoadedReading(mob)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : Checked_MobLoadedDeclaring(mob)
    \/ (phase = "Marked") /\ \E mob \in StringValues : Checked_MobLoadedMarked(mob)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : Checked_MobLoadedUnresolved(mob)
    \/ (phase = "Settling") /\ \E mob \in StringValues : Checked_MobLoadedSettling(mob)
    \/ (phase = "Candidate") /\ \E mob \in StringValues : Checked_MobLoadedUnderACandidate(mob)
    \/ (phase = "Closed") /\ \E mob \in StringValues : Checked_MobLoadedOutOfOrderClosed(mob)
    \/ (phase = "Refused") /\ \E mob \in StringValues : Checked_MobLoadedOutOfOrderRefused(mob)
    \/ (phase = "Closed") /\ \E row \in StringValues : Checked_ClassifyRowNotOpenClosed(row)
    \/ (phase = "Refused") /\ \E row \in StringValues : Checked_ClassifyRowNotOpenRefused(row)
    \/ (phase = "Reading") /\ \E row \in StringValues : Checked_ClassifyRowWhileReading(row)
    \/ (phase = "Candidate") /\ \E row \in StringValues : Checked_ClassifyRowUnderNoTableCandidate(row)
    \/ (phase = "Idle") /\ \E row \in StringValues : Checked_ClassifyRowNotDeclaredIdle(row)
    \/ (phase = "Declaring") /\ \E row \in StringValues : Checked_ClassifyRowNotDeclaredDeclaring(row)
    \/ (phase = "Marked") /\ \E row \in StringValues : Checked_ClassifyRowNotDeclaredMarked(row)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : Checked_ClassifyRowNotDeclaredUnresolved(row)
    \/ (phase = "Settling") /\ \E row \in StringValues : Checked_ClassifyRowNotDeclaredSettling(row)
    \/ (phase = "Idle") /\ \E row \in StringValues : Checked_ClassifyRowPendingIdle(row)
    \/ (phase = "Declaring") /\ \E row \in StringValues : Checked_ClassifyRowPendingDeclaring(row)
    \/ (phase = "Marked") /\ \E row \in StringValues : Checked_ClassifyRowPendingMarked(row)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : Checked_ClassifyRowPendingUnresolved(row)
    \/ (phase = "Settling") /\ \E row \in StringValues : Checked_ClassifyRowPendingSettling(row)
    \/ (phase = "Idle") /\ \E row \in StringValues : Checked_ClassifyRowInForceIdle(row)
    \/ (phase = "Declaring") /\ \E row \in StringValues : Checked_ClassifyRowInForceDeclaring(row)
    \/ (phase = "Marked") /\ \E row \in StringValues : Checked_ClassifyRowInForceMarked(row)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : Checked_ClassifyRowInForceUnresolved(row)
    \/ (phase = "Settling") /\ \E row \in StringValues : Checked_ClassifyRowInForceSettling(row)
    \/ (phase = "Idle") /\ \E row \in StringValues : Checked_ClassifyRowNotInForceIdle(row)
    \/ (phase = "Declaring") /\ \E row \in StringValues : Checked_ClassifyRowNotInForceDeclaring(row)
    \/ (phase = "Marked") /\ \E row \in StringValues : Checked_ClassifyRowNotInForceMarked(row)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : Checked_ClassifyRowNotInForceUnresolved(row)
    \/ (phase = "Settling") /\ \E row \in StringValues : Checked_ClassifyRowNotInForceSettling(row)
    \/ (phase = "Closed") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseNotOpenClosed(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Refused") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseNotOpenRefused(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Reading") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseWhileReading(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Candidate") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseUnderNoTableCandidate(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Idle") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseNotDeclaredIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseNotDeclaredDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Marked") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseNotDeclaredMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Unresolved") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseNotDeclaredUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Settling") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseNotDeclaredSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Idle") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseOfNoRowInForceIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseOfNoRowInForceDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Marked") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseOfNoRowInForceMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Unresolved") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseOfNoRowInForceUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Settling") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseOfNoRowInForceSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Idle") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseNotAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseNotAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Marked") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseNotAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Unresolved") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseNotAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Settling") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseNotAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Idle") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseUndecidedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseUndecidedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Marked") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseUndecidedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Unresolved") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseUndecidedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Settling") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseUndecidedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Idle") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Marked") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Unresolved") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Settling") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : Checked_ClassifyUseAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Closed") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotOpenClosed(mob, name, member_ref)
    \/ (phase = "Refused") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotOpenRefused(mob, name, member_ref)
    \/ (phase = "Reading") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferWhileReading(mob, name, member_ref)
    \/ (phase = "Candidate") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferUnderNoTableCandidate(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferOverNoTableIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferOverNoTableDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferOverNoTableMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferOverNoTableUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferOverNoTableSettling(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotKnownIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotKnownDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotKnownMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotKnownUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotKnownSettling(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferMayBeNamedIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferMayBeNamedDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferMayBeNamedMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferMayBeNamedUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferMayBeNamedSettling(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotDeclaredIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotDeclaredDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotDeclaredMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotDeclaredUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotDeclaredSettling(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferAppliedIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferAppliedDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferAppliedMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferAppliedUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferAppliedSettling(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferPinnedUnderAnotherTableIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferPinnedUnderAnotherTableDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferPinnedUnderAnotherTableMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferPinnedUnderAnotherTableUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferPinnedUnderAnotherTableSettling(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotAppliedIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotAppliedDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotAppliedMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotAppliedUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : Checked_ClassifyOfferNotAppliedSettling(mob, name, member_ref)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverNotOpenClosed(row, pair, generation)
    \/ (phase = "Refused") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverNotOpenRefused(row, pair, generation)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverWhileReading(row, pair, generation)
    \/ (phase = "Closed") /\ \E another_gateways_row \in BOOLEAN : Checked_ClassifyChangeNotOpenClosed(another_gateways_row)
    \/ (phase = "Refused") /\ \E another_gateways_row \in BOOLEAN : Checked_ClassifyChangeNotOpenRefused(another_gateways_row)
    \/ (phase = "Reading") /\ \E another_gateways_row \in BOOLEAN : Checked_ClassifyChangeOutOfOrderReading(another_gateways_row)
    \/ (phase = "Declaring") /\ \E another_gateways_row \in BOOLEAN : Checked_ClassifyChangeOutOfOrderDeclaring(another_gateways_row)
    \/ (phase = "Marked") /\ \E another_gateways_row \in BOOLEAN : Checked_ClassifyChangeOutOfOrderMarked(another_gateways_row)
    \/ (phase = "Settling") /\ \E another_gateways_row \in BOOLEAN : Checked_ClassifyChangeOutOfOrderSettling(another_gateways_row)
    \/ Checked_ClassifyChangeRouteNotServedCandidate(TRUE)
    \/ Checked_ClassifyChangeRouteNotServedIdle(TRUE)
    \/ Checked_ClassifyChangeRouteNotServedUnresolved(TRUE)
    \/ Checked_ClassifyChangeByACandidate(FALSE)
    \/ Checked_ClassifyChangeRecordsKeepNothingIdle(FALSE)
    \/ Checked_ClassifyChangeRecordsKeepNothingUnresolved(FALSE)
    \/ Checked_ClassifyChangeMayBeginIdle(FALSE)
    \/ Checked_ClassifyChangeMayBeginUnresolved(FALSE)
    \/ (phase = "Candidate") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverUnderNoTableCandidate(row, pair, generation)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverMayBeAskedIdle(row, pair, generation)
    \/ (phase = "Declaring") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverMayBeAskedDeclaring(row, pair, generation)
    \/ (phase = "Marked") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverMayBeAskedMarked(row, pair, generation)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverMayBeAskedUnresolved(row, pair, generation)
    \/ (phase = "Settling") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverMayBeAskedSettling(row, pair, generation)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverMustNotBeAskedIdle(row, pair, generation)
    \/ (phase = "Declaring") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverMustNotBeAskedDeclaring(row, pair, generation)
    \/ (phase = "Marked") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverMustNotBeAskedMarked(row, pair, generation)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverMustNotBeAskedUnresolved(row, pair, generation)
    \/ (phase = "Settling") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : Checked_ClassifySeverMustNotBeAskedSettling(row, pair, generation)
    \/ Checked_ClassifyTableNotOpenClosed
    \/ Checked_ClassifyTableNotOpenRefused
    \/ Checked_ClassifyTableWhileReading
    \/ Checked_ClassifyTableUnderNoTableCandidate
    \/ Checked_ClassifyTableNotDeclaredIdle
    \/ Checked_ClassifyTableNotDeclaredDeclaring
    \/ Checked_ClassifyTableNotDeclaredMarked
    \/ Checked_ClassifyTableNotDeclaredUnresolved
    \/ Checked_ClassifyTableNotDeclaredSettling
    \/ Checked_ClassifyTableDeclaredIdle
    \/ Checked_ClassifyTableDeclaredDeclaring
    \/ Checked_ClassifyTableDeclaredMarked
    \/ Checked_ClassifyTableDeclaredUnresolved
    \/ Checked_ClassifyTableDeclaredSettling
    \/ Checked_ClassifyLaunchNotOpenClosed
    \/ Checked_ClassifyLaunchNotOpenRefused
    \/ Checked_ClassifyLaunchWhileReading
    \/ Checked_ClassifyLaunchUnderNoTableCandidate
    \/ Checked_ClassifyLaunchDoesNotStandIdle
    \/ Checked_ClassifyLaunchDoesNotStandDeclaring
    \/ Checked_ClassifyLaunchDoesNotStandMarked
    \/ Checked_ClassifyLaunchDoesNotStandUnresolved
    \/ Checked_ClassifyLaunchDoesNotStandSettling
    \/ Checked_ClassifyLaunchStandsIdle
    \/ Checked_ClassifyLaunchStandsDeclaring
    \/ Checked_ClassifyLaunchStandsMarked
    \/ Checked_ClassifyLaunchStandsUnresolved
    \/ Checked_ClassifyLaunchStandsSettling
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
