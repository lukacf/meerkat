---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Open " \o IF ((BOOLEAN) # {} /\ (InputSamples_Open_row_limit) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:BeginRecordRead " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AdoptRow " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (StringValues) # {} /\ (WorkDeclaredRowKindValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:EndRecordRead " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (WorkDeclaredSpeakingValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Declare " \o IF ((BOOLEAN) # {} /\ (StringValues) # {} /\ (WorkDeclaredEarlierSeatValues) # {} /\ (WorkDeclaredRowKindValues) # {} /\ (WorkDeclaredSeatNowValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Withdraw " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:UseRow " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReleaseWithMob " \o IF ((StringValues) # {} /\ (WorkDeclaredMobEndedValues) # {} /\ (WorkDeclaredMobNowValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:WriteWritten " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:WriteNotWritten " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:WriteOutcomeNotKnown " \o IF (TRUE) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_OpenRun ==
    /\ phase = "Closed"

GuardEnabled_OpenAgainNotRead ==
    /\ phase = "NotRead"

GuardEnabled_OpenAgainReading ==
    /\ phase = "Reading"

GuardEnabled_OpenAgainRead ==
    /\ phase = "Read"

GuardEnabled_OpenAgainNotReadable ==
    /\ phase = "NotReadable"

GuardEnabled_OpenAgainWriting ==
    /\ phase = "Writing"

GuardEnabled_OpenAgainUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_BeginRecordReadNotRead ==
    /\ phase = "NotRead"

GuardEnabled_BeginRecordReadNotReadable ==
    /\ phase = "NotReadable"

GuardEnabled_BeginRecordReadRead ==
    /\ phase = "Read"

GuardEnabled_BeginRecordReadUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_BeginRecordReadWriting ==
    /\ phase = "Writing"

GuardEnabled_BeginRecordReadOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_BeginRecordReadOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_AdoptRow(row, slot, kind, generation, used) ==
    /\ phase = "Reading"
    /\ (~((row \in DOMAIN row_slot)) /\ ~((slot \in DOMAIN slot_row)) /\ (generation >= 1) /\ (IF (used = FALSE) THEN TRUE ELSE (kind = "Succession")))

GuardEnabled_AdoptRowMalformed(row, slot, kind, generation, used) ==
    /\ phase = "Reading"
    /\ (IF (row \in DOMAIN row_slot) THEN TRUE ELSE (IF (slot \in DOMAIN slot_row) THEN TRUE ELSE (IF (generation < 1) THEN TRUE ELSE (used /\ (kind # "Succession")))))

GuardEnabled_AdoptRowOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_AdoptRowOutOfOrderNotRead ==
    /\ phase = "NotRead"

GuardEnabled_AdoptRowOutOfOrderRead ==
    /\ phase = "Read"

GuardEnabled_AdoptRowOutOfOrderNotReadable ==
    /\ phase = "NotReadable"

GuardEnabled_AdoptRowOutOfOrderWriting ==
    /\ phase = "Writing"

GuardEnabled_AdoptRowOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_EndRecordRead(arg_revision, readable, arg_speaking) ==
    /\ phase = "Reading"
    /\ (arg_speaking = "Speaks")
    /\ (readable /\ (read_malformed = FALSE) /\ rows_within(row_generation, arg_revision) /\ (arg_revision >= highest_revision))

GuardEnabled_EndRecordReadByACandidate(arg_revision, readable, arg_speaking) ==
    /\ phase = "Reading"
    /\ (arg_speaking = "DoesNotSpeak")
    /\ (readable /\ (read_malformed = FALSE) /\ rows_within(row_generation, arg_revision) /\ (arg_revision >= highest_revision))

GuardEnabled_EndRecordReadSpeakingNotRead(arg_revision, readable, arg_speaking) ==
    /\ phase = "Reading"
    /\ (arg_speaking = "NotRead")
    /\ (readable /\ (read_malformed = FALSE) /\ rows_within(row_generation, arg_revision) /\ (arg_revision >= highest_revision))

GuardEnabled_EndRecordReadNotReadable(arg_revision, readable) ==
    /\ phase = "Reading"
    /\ (IF (readable = FALSE) THEN TRUE ELSE (IF read_malformed THEN TRUE ELSE (IF ~(rows_within(row_generation, arg_revision)) THEN TRUE ELSE (arg_revision < highest_revision))))

GuardEnabled_EndRecordReadOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_EndRecordReadOutOfOrderNotRead ==
    /\ phase = "NotRead"

GuardEnabled_EndRecordReadOutOfOrderRead ==
    /\ phase = "Read"

GuardEnabled_EndRecordReadOutOfOrderNotReadable ==
    /\ phase = "NotReadable"

GuardEnabled_EndRecordReadOutOfOrderWriting ==
    /\ phase = "Writing"

GuardEnabled_EndRecordReadOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_DeclareByACandidate ==
    /\ phase = "Read"
    /\ (speaking = "DoesNotSpeak")

GuardEnabled_DeclareSpeakingNotRead ==
    /\ phase = "Read"
    /\ (speaking = "NotRead")

GuardEnabled_DeclareRecordsKeepNothing ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ (keeps_document = FALSE)

GuardEnabled_DeclareMemberNotSeated(seat_now) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "NotSeated")

GuardEnabled_DeclareSeatNotKnown(seat_now) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "NotKnown")

GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ (rests_on_seat_end /\ (earlier_seat = "NotEnded"))

GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ (rests_on_seat_end /\ (earlier_seat = "NotKnown"))

GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ (slot_holds_authority(slot_row, row_authority, slot, authority) /\ ~(slot_row_is_used(slot_row, used_rows, slot)))
    /\ ~(slot_row_is_owed(slot_row, release_owed, slot))

GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ (slot_holds_authority(slot_row, row_authority, slot, authority) /\ ~(slot_row_is_used(slot_row, used_rows, slot)))
    /\ slot_row_is_owed(slot_row, release_owed, slot)

GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ ((slot \in DOMAIN slot_row) /\ ~(slot_row_is_used(slot_row, used_rows, slot)) /\ ~(slot_holds_authority(slot_row, row_authority, slot, authority)) /\ (slot_seat_ended = FALSE))

GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ replaces_the_slots_row(slot_row, row_authority, used_rows, slot, authority, slot_seat_ended)
    /\ ~((row \in DOMAIN row_slot))

GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ ~((slot \in DOMAIN slot_row))
    /\ kind_is_full(grant_rows, succession_rows, row_limit, kind)

GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ ~((slot \in DOMAIN slot_row))
    /\ ~(kind_is_full(grant_rows, succession_rows, row_limit, kind))
    /\ ~((row \in DOMAIN row_slot))

GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ (IF replaces_the_slots_row(slot_row, row_authority, used_rows, slot, authority, slot_seat_ended) THEN TRUE ELSE (~((slot \in DOMAIN slot_row)) /\ ~(kind_is_full(grant_rows, succession_rows, row_limit, kind))))
    /\ (row \in DOMAIN row_slot)

GuardEnabled_DeclareOverNoRecord ==
    /\ phase = "NotReadable"

GuardEnabled_DeclareOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_DeclareOutOfOrderNotRead ==
    /\ phase = "NotRead"

GuardEnabled_DeclareOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_DeclareOutOfOrderWriting ==
    /\ phase = "Writing"

GuardEnabled_DeclareOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_WithdrawByACandidate ==
    /\ phase = "Read"
    /\ (speaking = "DoesNotSpeak")

GuardEnabled_WithdrawSpeakingNotRead ==
    /\ phase = "Read"
    /\ (speaking = "NotRead")

GuardEnabled_WithdrawRecordsKeepNothing ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ (keeps_document = FALSE)

GuardEnabled_WithdrawNothing(slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ~((slot \in DOMAIN slot_row))

GuardEnabled_WithdrawRow(slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (slot \in DOMAIN slot_row)

GuardEnabled_WithdrawOverNoRecord ==
    /\ phase = "NotReadable"

GuardEnabled_WithdrawOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_WithdrawOutOfOrderNotRead ==
    /\ phase = "NotRead"

GuardEnabled_WithdrawOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_WithdrawOutOfOrderWriting ==
    /\ phase = "Writing"

GuardEnabled_WithdrawOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_UseByACandidate ==
    /\ phase = "Read"
    /\ (speaking = "DoesNotSpeak")

GuardEnabled_UseSpeakingNotRead ==
    /\ phase = "Read"
    /\ (speaking = "NotRead")

GuardEnabled_UseRecordsKeepNothing ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ (keeps_document = FALSE)

GuardEnabled_UseNoSuchRow(row, slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ((IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) # Some(row))

GuardEnabled_UseNotASuccession(row, slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ((IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) = Some(row))
    /\ ~((row \in succession_rows))

GuardEnabled_UseAlreadyUsed(row, slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ((IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) = Some(row))
    /\ (row \in succession_rows)
    /\ (row \in used_rows)

GuardEnabled_UseReleaseOwed(row, slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ((IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) = Some(row))
    /\ (row \in succession_rows)
    /\ ~((row \in used_rows))
    /\ (row \in release_owed)

GuardEnabled_UseRow(row, slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ((IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) = Some(row))
    /\ (row \in succession_rows)
    /\ ~((row \in used_rows))
    /\ ~((row \in release_owed))

GuardEnabled_UseOverNoRecord ==
    /\ phase = "NotReadable"

GuardEnabled_UseOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_UseOutOfOrderNotRead ==
    /\ phase = "NotRead"

GuardEnabled_UseOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_UseOutOfOrderWriting ==
    /\ phase = "Writing"

GuardEnabled_UseOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_ReleaseByACandidate ==
    /\ phase = "Read"
    /\ (speaking = "DoesNotSpeak")

GuardEnabled_ReleaseSpeakingNotRead ==
    /\ phase = "Read"
    /\ (speaking = "NotRead")

GuardEnabled_ReleaseRecordsKeepNothing ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ (keeps_document = FALSE)

GuardEnabled_ReleaseNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ~(a_row_is_released(declared_set, row_mob, row_incarnation, mob, ended, ended_incarnation, mob_now, standing_incarnation))
    /\ (IF (mob_now # "NotKnown") THEN TRUE ELSE ~(a_row_is_named(declared_set, row_mob, row_incarnation, mob, ended, ended_incarnation)))

GuardEnabled_ReleaseOwed(mob, ended, ended_incarnation, mob_now) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (mob_now = "NotKnown")
    /\ a_row_is_named(declared_set, row_mob, row_incarnation, mob, ended, ended_incarnation)

GuardEnabled_ReleaseRows(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ a_row_is_released(declared_set, row_mob, row_incarnation, mob, ended, ended_incarnation, mob_now, standing_incarnation)

GuardEnabled_ReleaseOverNoRecord ==
    /\ phase = "NotReadable"

GuardEnabled_ReleaseOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_ReleaseOutOfOrderNotRead ==
    /\ phase = "NotRead"

GuardEnabled_ReleaseOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_ReleaseOutOfOrderWriting ==
    /\ phase = "Writing"

GuardEnabled_ReleaseOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_WriteWritten ==
    /\ phase = "Writing"

GuardEnabled_WriteWrittenOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_WriteWrittenOutOfOrderNotRead ==
    /\ phase = "NotRead"

GuardEnabled_WriteWrittenOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_WriteWrittenOutOfOrderRead ==
    /\ phase = "Read"

GuardEnabled_WriteWrittenOutOfOrderNotReadable ==
    /\ phase = "NotReadable"

GuardEnabled_WriteWrittenOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_WriteNotWritten ==
    /\ phase = "Writing"

GuardEnabled_WriteNotWrittenOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_WriteNotWrittenOutOfOrderNotRead ==
    /\ phase = "NotRead"

GuardEnabled_WriteNotWrittenOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_WriteNotWrittenOutOfOrderRead ==
    /\ phase = "Read"

GuardEnabled_WriteNotWrittenOutOfOrderNotReadable ==
    /\ phase = "NotReadable"

GuardEnabled_WriteNotWrittenOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

GuardEnabled_WriteOutcomeNotKnown ==
    /\ phase = "Writing"

GuardEnabled_WriteOutcomeNotKnownOutOfOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_WriteOutcomeNotKnownOutOfOrderNotRead ==
    /\ phase = "NotRead"

GuardEnabled_WriteOutcomeNotKnownOutOfOrderReading ==
    /\ phase = "Reading"

GuardEnabled_WriteOutcomeNotKnownOutOfOrderRead ==
    /\ phase = "Read"

GuardEnabled_WriteOutcomeNotKnownOutOfOrderNotReadable ==
    /\ phase = "NotReadable"

GuardEnabled_WriteOutcomeNotKnownOutOfOrderUnresolved ==
    /\ phase = "Unresolved"

Checked_OpenRun(arg_keeps_document, arg_row_limit) ==
    /\ OpenRun(arg_keeps_document, arg_row_limit)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainNotRead(arg_keeps_document, arg_row_limit) ==
    /\ OpenAgainNotRead(arg_keeps_document, arg_row_limit)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainReading(arg_keeps_document, arg_row_limit) ==
    /\ OpenAgainReading(arg_keeps_document, arg_row_limit)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainRead(arg_keeps_document, arg_row_limit) ==
    /\ OpenAgainRead(arg_keeps_document, arg_row_limit)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainNotReadable(arg_keeps_document, arg_row_limit) ==
    /\ OpenAgainNotReadable(arg_keeps_document, arg_row_limit)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainWriting(arg_keeps_document, arg_row_limit) ==
    /\ OpenAgainWriting(arg_keeps_document, arg_row_limit)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainUnresolved(arg_keeps_document, arg_row_limit) ==
    /\ OpenAgainUnresolved(arg_keeps_document, arg_row_limit)
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadNotRead ==
    /\ BeginRecordReadNotRead
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadNotReadable ==
    /\ BeginRecordReadNotReadable
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadRead ==
    /\ BeginRecordReadRead
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadUnresolved ==
    /\ BeginRecordReadUnresolved
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadWriting ==
    /\ BeginRecordReadWriting
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadOutOfOrderClosed ==
    /\ BeginRecordReadOutOfOrderClosed
    /\ ambiguous_transition' = FALSE

Checked_BeginRecordReadOutOfOrderReading ==
    /\ BeginRecordReadOutOfOrderReading
    /\ ambiguous_transition' = FALSE

Checked_AdoptRow(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ GuardEnabled_AdoptRow(row, slot, kind, generation, used)
    /\ IF ((GuardEnabled_AdoptRowMalformed(row, slot, kind, generation, used)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdoptRow(row, slot, kind, mob, incarnation, authority, generation, used)
            /\ ambiguous_transition' = FALSE

Checked_AdoptRowMalformed(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ GuardEnabled_AdoptRowMalformed(row, slot, kind, generation, used)
    /\ IF ((GuardEnabled_AdoptRow(row, slot, kind, generation, used)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdoptRowMalformed(row, slot, kind, mob, incarnation, authority, generation, used)
            /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderClosed(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ AdoptRowOutOfOrderClosed(row, slot, kind, mob, incarnation, authority, generation, used)
    /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderNotRead(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ AdoptRowOutOfOrderNotRead(row, slot, kind, mob, incarnation, authority, generation, used)
    /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderRead(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ AdoptRowOutOfOrderRead(row, slot, kind, mob, incarnation, authority, generation, used)
    /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderNotReadable(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ AdoptRowOutOfOrderNotReadable(row, slot, kind, mob, incarnation, authority, generation, used)
    /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderWriting(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ AdoptRowOutOfOrderWriting(row, slot, kind, mob, incarnation, authority, generation, used)
    /\ ambiguous_transition' = FALSE

Checked_AdoptRowOutOfOrderUnresolved(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ AdoptRowOutOfOrderUnresolved(row, slot, kind, mob, incarnation, authority, generation, used)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordRead(arg_revision, readable, arg_speaking) ==
    /\ GuardEnabled_EndRecordRead(arg_revision, readable, arg_speaking)
    /\ IF ((GuardEnabled_EndRecordReadByACandidate(arg_revision, readable, arg_speaking)) \/ (GuardEnabled_EndRecordReadSpeakingNotRead(arg_revision, readable, arg_speaking)) \/ (GuardEnabled_EndRecordReadNotReadable(arg_revision, readable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndRecordRead(arg_revision, readable, arg_speaking)
            /\ ambiguous_transition' = FALSE

Checked_EndRecordReadByACandidate(arg_revision, readable, arg_speaking) ==
    /\ GuardEnabled_EndRecordReadByACandidate(arg_revision, readable, arg_speaking)
    /\ IF ((GuardEnabled_EndRecordRead(arg_revision, readable, arg_speaking)) \/ (GuardEnabled_EndRecordReadSpeakingNotRead(arg_revision, readable, arg_speaking)) \/ (GuardEnabled_EndRecordReadNotReadable(arg_revision, readable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndRecordReadByACandidate(arg_revision, readable, arg_speaking)
            /\ ambiguous_transition' = FALSE

Checked_EndRecordReadSpeakingNotRead(arg_revision, readable, arg_speaking) ==
    /\ GuardEnabled_EndRecordReadSpeakingNotRead(arg_revision, readable, arg_speaking)
    /\ IF ((GuardEnabled_EndRecordRead(arg_revision, readable, arg_speaking)) \/ (GuardEnabled_EndRecordReadByACandidate(arg_revision, readable, arg_speaking)) \/ (GuardEnabled_EndRecordReadNotReadable(arg_revision, readable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndRecordReadSpeakingNotRead(arg_revision, readable, arg_speaking)
            /\ ambiguous_transition' = FALSE

Checked_EndRecordReadNotReadable(arg_revision, readable, arg_speaking) ==
    /\ GuardEnabled_EndRecordReadNotReadable(arg_revision, readable)
    /\ IF ((GuardEnabled_EndRecordRead(arg_revision, readable, arg_speaking)) \/ (GuardEnabled_EndRecordReadByACandidate(arg_revision, readable, arg_speaking)) \/ (GuardEnabled_EndRecordReadSpeakingNotRead(arg_revision, readable, arg_speaking)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndRecordReadNotReadable(arg_revision, readable, arg_speaking)
            /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderClosed(arg_revision, readable, arg_speaking) ==
    /\ EndRecordReadOutOfOrderClosed(arg_revision, readable, arg_speaking)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderNotRead(arg_revision, readable, arg_speaking) ==
    /\ EndRecordReadOutOfOrderNotRead(arg_revision, readable, arg_speaking)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderRead(arg_revision, readable, arg_speaking) ==
    /\ EndRecordReadOutOfOrderRead(arg_revision, readable, arg_speaking)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderNotReadable(arg_revision, readable, arg_speaking) ==
    /\ EndRecordReadOutOfOrderNotReadable(arg_revision, readable, arg_speaking)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderWriting(arg_revision, readable, arg_speaking) ==
    /\ EndRecordReadOutOfOrderWriting(arg_revision, readable, arg_speaking)
    /\ ambiguous_transition' = FALSE

Checked_EndRecordReadOutOfOrderUnresolved(arg_revision, readable, arg_speaking) ==
    /\ EndRecordReadOutOfOrderUnresolved(arg_revision, readable, arg_speaking)
    /\ ambiguous_transition' = FALSE

Checked_DeclareByACandidate(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareByACandidate
    /\ IF ((GuardEnabled_DeclareSpeakingNotRead) \/ (GuardEnabled_DeclareRecordsKeepNothing) \/ (GuardEnabled_DeclareMemberNotSeated(seat_now)) \/ (GuardEnabled_DeclareSeatNotKnown(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareByACandidate(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareSpeakingNotRead(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareSpeakingNotRead
    /\ IF ((GuardEnabled_DeclareByACandidate) \/ (GuardEnabled_DeclareRecordsKeepNothing) \/ (GuardEnabled_DeclareMemberNotSeated(seat_now)) \/ (GuardEnabled_DeclareSeatNotKnown(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareSpeakingNotRead(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareRecordsKeepNothing(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareRecordsKeepNothing
    /\ IF ((GuardEnabled_DeclareByACandidate) \/ (GuardEnabled_DeclareSpeakingNotRead) \/ (GuardEnabled_DeclareMemberNotSeated(seat_now)) \/ (GuardEnabled_DeclareSeatNotKnown(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareRecordsKeepNothing(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareMemberNotSeated(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareMemberNotSeated(seat_now)
    /\ IF ((GuardEnabled_DeclareByACandidate) \/ (GuardEnabled_DeclareSpeakingNotRead) \/ (GuardEnabled_DeclareRecordsKeepNothing) \/ (GuardEnabled_DeclareSeatNotKnown(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareMemberNotSeated(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareSeatNotKnown(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareSeatNotKnown(seat_now)
    /\ IF ((GuardEnabled_DeclareByACandidate) \/ (GuardEnabled_DeclareSpeakingNotRead) \/ (GuardEnabled_DeclareRecordsKeepNothing) \/ (GuardEnabled_DeclareMemberNotSeated(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareSeatNotKnown(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareEarlierSeatNotEnded(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)
    /\ IF ((GuardEnabled_DeclareByACandidate) \/ (GuardEnabled_DeclareSpeakingNotRead) \/ (GuardEnabled_DeclareRecordsKeepNothing) \/ (GuardEnabled_DeclareMemberNotSeated(seat_now)) \/ (GuardEnabled_DeclareSeatNotKnown(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareEarlierSeatNotEnded(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareEarlierSeatNotKnown(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)
    /\ IF ((GuardEnabled_DeclareByACandidate) \/ (GuardEnabled_DeclareSpeakingNotRead) \/ (GuardEnabled_DeclareRecordsKeepNothing) \/ (GuardEnabled_DeclareMemberNotSeated(seat_now)) \/ (GuardEnabled_DeclareSeatNotKnown(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareEarlierSeatNotKnown(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareUnchanged(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)
    /\ IF ((GuardEnabled_DeclareByACandidate) \/ (GuardEnabled_DeclareSpeakingNotRead) \/ (GuardEnabled_DeclareRecordsKeepNothing) \/ (GuardEnabled_DeclareMemberNotSeated(seat_now)) \/ (GuardEnabled_DeclareSeatNotKnown(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareUnchanged(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareReleaseOwed(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)
    /\ IF ((GuardEnabled_DeclareByACandidate) \/ (GuardEnabled_DeclareSpeakingNotRead) \/ (GuardEnabled_DeclareRecordsKeepNothing) \/ (GuardEnabled_DeclareMemberNotSeated(seat_now)) \/ (GuardEnabled_DeclareSeatNotKnown(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareReleaseOwed(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareNameInUse(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    /\ IF ((GuardEnabled_DeclareByACandidate) \/ (GuardEnabled_DeclareSpeakingNotRead) \/ (GuardEnabled_DeclareRecordsKeepNothing) \/ (GuardEnabled_DeclareMemberNotSeated(seat_now)) \/ (GuardEnabled_DeclareSeatNotKnown(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareNameInUse(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareReplacing(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    /\ IF ((GuardEnabled_DeclareByACandidate) \/ (GuardEnabled_DeclareSpeakingNotRead) \/ (GuardEnabled_DeclareRecordsKeepNothing) \/ (GuardEnabled_DeclareMemberNotSeated(seat_now)) \/ (GuardEnabled_DeclareSeatNotKnown(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareReplacing(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareTooManyRows(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)
    /\ IF ((GuardEnabled_DeclareByACandidate) \/ (GuardEnabled_DeclareSpeakingNotRead) \/ (GuardEnabled_DeclareRecordsKeepNothing) \/ (GuardEnabled_DeclareMemberNotSeated(seat_now)) \/ (GuardEnabled_DeclareSeatNotKnown(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareTooManyRows(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareNew(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)
    /\ IF ((GuardEnabled_DeclareByACandidate) \/ (GuardEnabled_DeclareSpeakingNotRead) \/ (GuardEnabled_DeclareRecordsKeepNothing) \/ (GuardEnabled_DeclareMemberNotSeated(seat_now)) \/ (GuardEnabled_DeclareSeatNotKnown(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareNew(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareRowReference(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ GuardEnabled_DeclareRowReference(row, slot, kind, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    /\ IF ((GuardEnabled_DeclareByACandidate) \/ (GuardEnabled_DeclareSpeakingNotRead) \/ (GuardEnabled_DeclareRecordsKeepNothing) \/ (GuardEnabled_DeclareMemberNotSeated(seat_now)) \/ (GuardEnabled_DeclareSeatNotKnown(seat_now)) \/ (GuardEnabled_DeclareEarlierSeatNotEnded(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareEarlierSeatNotKnown(seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareUnchanged(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReleaseOwed(slot, authority, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNameInUse(slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareReplacing(row, slot, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareTooManyRows(slot, kind, seat_now, rests_on_seat_end, earlier_seat)) \/ (GuardEnabled_DeclareNew(row, slot, kind, seat_now, rests_on_seat_end, earlier_seat)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareRowReference(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
            /\ ambiguous_transition' = FALSE

Checked_DeclareOverNoRecord(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ DeclareOverNoRecord(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    /\ ambiguous_transition' = FALSE

Checked_DeclareOutOfOrderClosed(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ DeclareOutOfOrderClosed(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    /\ ambiguous_transition' = FALSE

Checked_DeclareOutOfOrderNotRead(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ DeclareOutOfOrderNotRead(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    /\ ambiguous_transition' = FALSE

Checked_DeclareOutOfOrderReading(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ DeclareOutOfOrderReading(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    /\ ambiguous_transition' = FALSE

Checked_DeclareOutOfOrderWriting(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ DeclareOutOfOrderWriting(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    /\ ambiguous_transition' = FALSE

Checked_DeclareOutOfOrderUnresolved(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ DeclareOutOfOrderUnresolved(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    /\ ambiguous_transition' = FALSE

Checked_WithdrawByACandidate(slot) ==
    /\ GuardEnabled_WithdrawByACandidate
    /\ IF ((GuardEnabled_WithdrawSpeakingNotRead) \/ (GuardEnabled_WithdrawRecordsKeepNothing) \/ (GuardEnabled_WithdrawNothing(slot)) \/ (GuardEnabled_WithdrawRow(slot)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawByACandidate(slot)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawSpeakingNotRead(slot) ==
    /\ GuardEnabled_WithdrawSpeakingNotRead
    /\ IF ((GuardEnabled_WithdrawByACandidate) \/ (GuardEnabled_WithdrawRecordsKeepNothing) \/ (GuardEnabled_WithdrawNothing(slot)) \/ (GuardEnabled_WithdrawRow(slot)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawSpeakingNotRead(slot)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawRecordsKeepNothing(slot) ==
    /\ GuardEnabled_WithdrawRecordsKeepNothing
    /\ IF ((GuardEnabled_WithdrawByACandidate) \/ (GuardEnabled_WithdrawSpeakingNotRead) \/ (GuardEnabled_WithdrawNothing(slot)) \/ (GuardEnabled_WithdrawRow(slot)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawRecordsKeepNothing(slot)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNothing(slot) ==
    /\ GuardEnabled_WithdrawNothing(slot)
    /\ IF ((GuardEnabled_WithdrawByACandidate) \/ (GuardEnabled_WithdrawSpeakingNotRead) \/ (GuardEnabled_WithdrawRecordsKeepNothing) \/ (GuardEnabled_WithdrawRow(slot)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNothing(slot)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawRow(slot) ==
    /\ GuardEnabled_WithdrawRow(slot)
    /\ IF ((GuardEnabled_WithdrawByACandidate) \/ (GuardEnabled_WithdrawSpeakingNotRead) \/ (GuardEnabled_WithdrawRecordsKeepNothing) \/ (GuardEnabled_WithdrawNothing(slot)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawRow(slot)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawOverNoRecord(slot) ==
    /\ WithdrawOverNoRecord(slot)
    /\ ambiguous_transition' = FALSE

Checked_WithdrawOutOfOrderClosed(slot) ==
    /\ WithdrawOutOfOrderClosed(slot)
    /\ ambiguous_transition' = FALSE

Checked_WithdrawOutOfOrderNotRead(slot) ==
    /\ WithdrawOutOfOrderNotRead(slot)
    /\ ambiguous_transition' = FALSE

Checked_WithdrawOutOfOrderReading(slot) ==
    /\ WithdrawOutOfOrderReading(slot)
    /\ ambiguous_transition' = FALSE

Checked_WithdrawOutOfOrderWriting(slot) ==
    /\ WithdrawOutOfOrderWriting(slot)
    /\ ambiguous_transition' = FALSE

Checked_WithdrawOutOfOrderUnresolved(slot) ==
    /\ WithdrawOutOfOrderUnresolved(slot)
    /\ ambiguous_transition' = FALSE

Checked_UseByACandidate(row, slot) ==
    /\ GuardEnabled_UseByACandidate
    /\ IF ((GuardEnabled_UseSpeakingNotRead) \/ (GuardEnabled_UseRecordsKeepNothing) \/ (GuardEnabled_UseNoSuchRow(row, slot)) \/ (GuardEnabled_UseNotASuccession(row, slot)) \/ (GuardEnabled_UseAlreadyUsed(row, slot)) \/ (GuardEnabled_UseReleaseOwed(row, slot)) \/ (GuardEnabled_UseRow(row, slot)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ UseByACandidate(row, slot)
            /\ ambiguous_transition' = FALSE

Checked_UseSpeakingNotRead(row, slot) ==
    /\ GuardEnabled_UseSpeakingNotRead
    /\ IF ((GuardEnabled_UseByACandidate) \/ (GuardEnabled_UseRecordsKeepNothing) \/ (GuardEnabled_UseNoSuchRow(row, slot)) \/ (GuardEnabled_UseNotASuccession(row, slot)) \/ (GuardEnabled_UseAlreadyUsed(row, slot)) \/ (GuardEnabled_UseReleaseOwed(row, slot)) \/ (GuardEnabled_UseRow(row, slot)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ UseSpeakingNotRead(row, slot)
            /\ ambiguous_transition' = FALSE

Checked_UseRecordsKeepNothing(row, slot) ==
    /\ GuardEnabled_UseRecordsKeepNothing
    /\ IF ((GuardEnabled_UseByACandidate) \/ (GuardEnabled_UseSpeakingNotRead) \/ (GuardEnabled_UseNoSuchRow(row, slot)) \/ (GuardEnabled_UseNotASuccession(row, slot)) \/ (GuardEnabled_UseAlreadyUsed(row, slot)) \/ (GuardEnabled_UseReleaseOwed(row, slot)) \/ (GuardEnabled_UseRow(row, slot)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ UseRecordsKeepNothing(row, slot)
            /\ ambiguous_transition' = FALSE

Checked_UseNoSuchRow(row, slot) ==
    /\ GuardEnabled_UseNoSuchRow(row, slot)
    /\ IF ((GuardEnabled_UseByACandidate) \/ (GuardEnabled_UseSpeakingNotRead) \/ (GuardEnabled_UseRecordsKeepNothing) \/ (GuardEnabled_UseNotASuccession(row, slot)) \/ (GuardEnabled_UseAlreadyUsed(row, slot)) \/ (GuardEnabled_UseReleaseOwed(row, slot)) \/ (GuardEnabled_UseRow(row, slot)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ UseNoSuchRow(row, slot)
            /\ ambiguous_transition' = FALSE

Checked_UseNotASuccession(row, slot) ==
    /\ GuardEnabled_UseNotASuccession(row, slot)
    /\ IF ((GuardEnabled_UseByACandidate) \/ (GuardEnabled_UseSpeakingNotRead) \/ (GuardEnabled_UseRecordsKeepNothing) \/ (GuardEnabled_UseNoSuchRow(row, slot)) \/ (GuardEnabled_UseAlreadyUsed(row, slot)) \/ (GuardEnabled_UseReleaseOwed(row, slot)) \/ (GuardEnabled_UseRow(row, slot)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ UseNotASuccession(row, slot)
            /\ ambiguous_transition' = FALSE

Checked_UseAlreadyUsed(row, slot) ==
    /\ GuardEnabled_UseAlreadyUsed(row, slot)
    /\ IF ((GuardEnabled_UseByACandidate) \/ (GuardEnabled_UseSpeakingNotRead) \/ (GuardEnabled_UseRecordsKeepNothing) \/ (GuardEnabled_UseNoSuchRow(row, slot)) \/ (GuardEnabled_UseNotASuccession(row, slot)) \/ (GuardEnabled_UseReleaseOwed(row, slot)) \/ (GuardEnabled_UseRow(row, slot)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ UseAlreadyUsed(row, slot)
            /\ ambiguous_transition' = FALSE

Checked_UseReleaseOwed(row, slot) ==
    /\ GuardEnabled_UseReleaseOwed(row, slot)
    /\ IF ((GuardEnabled_UseByACandidate) \/ (GuardEnabled_UseSpeakingNotRead) \/ (GuardEnabled_UseRecordsKeepNothing) \/ (GuardEnabled_UseNoSuchRow(row, slot)) \/ (GuardEnabled_UseNotASuccession(row, slot)) \/ (GuardEnabled_UseAlreadyUsed(row, slot)) \/ (GuardEnabled_UseRow(row, slot)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ UseReleaseOwed(row, slot)
            /\ ambiguous_transition' = FALSE

Checked_UseRow(row, slot) ==
    /\ GuardEnabled_UseRow(row, slot)
    /\ IF ((GuardEnabled_UseByACandidate) \/ (GuardEnabled_UseSpeakingNotRead) \/ (GuardEnabled_UseRecordsKeepNothing) \/ (GuardEnabled_UseNoSuchRow(row, slot)) \/ (GuardEnabled_UseNotASuccession(row, slot)) \/ (GuardEnabled_UseAlreadyUsed(row, slot)) \/ (GuardEnabled_UseReleaseOwed(row, slot)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ UseRow(row, slot)
            /\ ambiguous_transition' = FALSE

Checked_UseOverNoRecord(row, slot) ==
    /\ UseOverNoRecord(row, slot)
    /\ ambiguous_transition' = FALSE

Checked_UseOutOfOrderClosed(row, slot) ==
    /\ UseOutOfOrderClosed(row, slot)
    /\ ambiguous_transition' = FALSE

Checked_UseOutOfOrderNotRead(row, slot) ==
    /\ UseOutOfOrderNotRead(row, slot)
    /\ ambiguous_transition' = FALSE

Checked_UseOutOfOrderReading(row, slot) ==
    /\ UseOutOfOrderReading(row, slot)
    /\ ambiguous_transition' = FALSE

Checked_UseOutOfOrderWriting(row, slot) ==
    /\ UseOutOfOrderWriting(row, slot)
    /\ ambiguous_transition' = FALSE

Checked_UseOutOfOrderUnresolved(row, slot) ==
    /\ UseOutOfOrderUnresolved(row, slot)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseByACandidate(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ GuardEnabled_ReleaseByACandidate
    /\ IF ((GuardEnabled_ReleaseSpeakingNotRead) \/ (GuardEnabled_ReleaseRecordsKeepNothing) \/ (GuardEnabled_ReleaseNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation)) \/ (GuardEnabled_ReleaseOwed(mob, ended, ended_incarnation, mob_now)) \/ (GuardEnabled_ReleaseRows(mob, ended, ended_incarnation, mob_now, standing_incarnation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseByACandidate(mob, ended, ended_incarnation, mob_now, standing_incarnation)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseSpeakingNotRead(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ GuardEnabled_ReleaseSpeakingNotRead
    /\ IF ((GuardEnabled_ReleaseByACandidate) \/ (GuardEnabled_ReleaseRecordsKeepNothing) \/ (GuardEnabled_ReleaseNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation)) \/ (GuardEnabled_ReleaseOwed(mob, ended, ended_incarnation, mob_now)) \/ (GuardEnabled_ReleaseRows(mob, ended, ended_incarnation, mob_now, standing_incarnation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseSpeakingNotRead(mob, ended, ended_incarnation, mob_now, standing_incarnation)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseRecordsKeepNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ GuardEnabled_ReleaseRecordsKeepNothing
    /\ IF ((GuardEnabled_ReleaseByACandidate) \/ (GuardEnabled_ReleaseSpeakingNotRead) \/ (GuardEnabled_ReleaseNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation)) \/ (GuardEnabled_ReleaseOwed(mob, ended, ended_incarnation, mob_now)) \/ (GuardEnabled_ReleaseRows(mob, ended, ended_incarnation, mob_now, standing_incarnation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseRecordsKeepNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ GuardEnabled_ReleaseNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    /\ IF ((GuardEnabled_ReleaseByACandidate) \/ (GuardEnabled_ReleaseSpeakingNotRead) \/ (GuardEnabled_ReleaseRecordsKeepNothing) \/ (GuardEnabled_ReleaseOwed(mob, ended, ended_incarnation, mob_now)) \/ (GuardEnabled_ReleaseRows(mob, ended, ended_incarnation, mob_now, standing_incarnation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseOwed(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ GuardEnabled_ReleaseOwed(mob, ended, ended_incarnation, mob_now)
    /\ IF ((GuardEnabled_ReleaseByACandidate) \/ (GuardEnabled_ReleaseSpeakingNotRead) \/ (GuardEnabled_ReleaseRecordsKeepNothing) \/ (GuardEnabled_ReleaseNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation)) \/ (GuardEnabled_ReleaseRows(mob, ended, ended_incarnation, mob_now, standing_incarnation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseOwed(mob, ended, ended_incarnation, mob_now, standing_incarnation)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseRows(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ GuardEnabled_ReleaseRows(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    /\ IF ((GuardEnabled_ReleaseByACandidate) \/ (GuardEnabled_ReleaseSpeakingNotRead) \/ (GuardEnabled_ReleaseRecordsKeepNothing) \/ (GuardEnabled_ReleaseNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation)) \/ (GuardEnabled_ReleaseOwed(mob, ended, ended_incarnation, mob_now)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseRows(mob, ended, ended_incarnation, mob_now, standing_incarnation)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseOverNoRecord(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ ReleaseOverNoRecord(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseOutOfOrderClosed(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ ReleaseOutOfOrderClosed(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseOutOfOrderNotRead(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ ReleaseOutOfOrderNotRead(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseOutOfOrderReading(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ ReleaseOutOfOrderReading(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseOutOfOrderWriting(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ ReleaseOutOfOrderWriting(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseOutOfOrderUnresolved(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ ReleaseOutOfOrderUnresolved(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    /\ ambiguous_transition' = FALSE

Checked_WriteWritten ==
    /\ WriteWritten
    /\ ambiguous_transition' = FALSE

Checked_WriteWrittenOutOfOrderClosed ==
    /\ WriteWrittenOutOfOrderClosed
    /\ ambiguous_transition' = FALSE

Checked_WriteWrittenOutOfOrderNotRead ==
    /\ WriteWrittenOutOfOrderNotRead
    /\ ambiguous_transition' = FALSE

Checked_WriteWrittenOutOfOrderReading ==
    /\ WriteWrittenOutOfOrderReading
    /\ ambiguous_transition' = FALSE

Checked_WriteWrittenOutOfOrderRead ==
    /\ WriteWrittenOutOfOrderRead
    /\ ambiguous_transition' = FALSE

Checked_WriteWrittenOutOfOrderNotReadable ==
    /\ WriteWrittenOutOfOrderNotReadable
    /\ ambiguous_transition' = FALSE

Checked_WriteWrittenOutOfOrderUnresolved ==
    /\ WriteWrittenOutOfOrderUnresolved
    /\ ambiguous_transition' = FALSE

Checked_WriteNotWritten ==
    /\ WriteNotWritten
    /\ ambiguous_transition' = FALSE

Checked_WriteNotWrittenOutOfOrderClosed ==
    /\ WriteNotWrittenOutOfOrderClosed
    /\ ambiguous_transition' = FALSE

Checked_WriteNotWrittenOutOfOrderNotRead ==
    /\ WriteNotWrittenOutOfOrderNotRead
    /\ ambiguous_transition' = FALSE

Checked_WriteNotWrittenOutOfOrderReading ==
    /\ WriteNotWrittenOutOfOrderReading
    /\ ambiguous_transition' = FALSE

Checked_WriteNotWrittenOutOfOrderRead ==
    /\ WriteNotWrittenOutOfOrderRead
    /\ ambiguous_transition' = FALSE

Checked_WriteNotWrittenOutOfOrderNotReadable ==
    /\ WriteNotWrittenOutOfOrderNotReadable
    /\ ambiguous_transition' = FALSE

Checked_WriteNotWrittenOutOfOrderUnresolved ==
    /\ WriteNotWrittenOutOfOrderUnresolved
    /\ ambiguous_transition' = FALSE

Checked_WriteOutcomeNotKnown ==
    /\ WriteOutcomeNotKnown
    /\ ambiguous_transition' = FALSE

Checked_WriteOutcomeNotKnownOutOfOrderClosed ==
    /\ WriteOutcomeNotKnownOutOfOrderClosed
    /\ ambiguous_transition' = FALSE

Checked_WriteOutcomeNotKnownOutOfOrderNotRead ==
    /\ WriteOutcomeNotKnownOutOfOrderNotRead
    /\ ambiguous_transition' = FALSE

Checked_WriteOutcomeNotKnownOutOfOrderReading ==
    /\ WriteOutcomeNotKnownOutOfOrderReading
    /\ ambiguous_transition' = FALSE

Checked_WriteOutcomeNotKnownOutOfOrderRead ==
    /\ WriteOutcomeNotKnownOutOfOrderRead
    /\ ambiguous_transition' = FALSE

Checked_WriteOutcomeNotKnownOutOfOrderNotReadable ==
    /\ WriteOutcomeNotKnownOutOfOrderNotReadable
    /\ ambiguous_transition' = FALSE

Checked_WriteOutcomeNotKnownOutOfOrderUnresolved ==
    /\ WriteOutcomeNotKnownOutOfOrderUnresolved
    /\ ambiguous_transition' = FALSE

ExclusivityNext ==
    \/ (phase = "Closed") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : Checked_OpenRun(arg_keeps_document, arg_row_limit)
    \/ (phase = "NotRead") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : Checked_OpenAgainNotRead(arg_keeps_document, arg_row_limit)
    \/ (phase = "Reading") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : Checked_OpenAgainReading(arg_keeps_document, arg_row_limit)
    \/ (phase = "Read") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : Checked_OpenAgainRead(arg_keeps_document, arg_row_limit)
    \/ (phase = "NotReadable") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : Checked_OpenAgainNotReadable(arg_keeps_document, arg_row_limit)
    \/ (phase = "Writing") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : Checked_OpenAgainWriting(arg_keeps_document, arg_row_limit)
    \/ (phase = "Unresolved") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : Checked_OpenAgainUnresolved(arg_keeps_document, arg_row_limit)
    \/ Checked_BeginRecordReadNotRead
    \/ Checked_BeginRecordReadNotReadable
    \/ Checked_BeginRecordReadRead
    \/ Checked_BeginRecordReadUnresolved
    \/ Checked_BeginRecordReadWriting
    \/ Checked_BeginRecordReadOutOfOrderClosed
    \/ Checked_BeginRecordReadOutOfOrderReading
    \/ (phase = "Reading") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : Checked_AdoptRow(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : Checked_AdoptRowMalformed(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : Checked_AdoptRowOutOfOrderClosed(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "NotRead") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : Checked_AdoptRowOutOfOrderNotRead(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : Checked_AdoptRowOutOfOrderRead(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "NotReadable") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : Checked_AdoptRowOutOfOrderNotReadable(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "Writing") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : Checked_AdoptRowOutOfOrderWriting(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : Checked_AdoptRowOutOfOrderUnresolved(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E arg_speaking \in WorkDeclaredSpeakingValues : Checked_EndRecordRead(arg_revision, TRUE, arg_speaking)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E arg_speaking \in WorkDeclaredSpeakingValues : Checked_EndRecordReadByACandidate(arg_revision, TRUE, arg_speaking)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E arg_speaking \in WorkDeclaredSpeakingValues : Checked_EndRecordReadSpeakingNotRead(arg_revision, TRUE, arg_speaking)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : Checked_EndRecordReadNotReadable(arg_revision, readable, arg_speaking)
    \/ (phase = "Closed") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : Checked_EndRecordReadOutOfOrderClosed(arg_revision, readable, arg_speaking)
    \/ (phase = "NotRead") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : Checked_EndRecordReadOutOfOrderNotRead(arg_revision, readable, arg_speaking)
    \/ (phase = "Read") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : Checked_EndRecordReadOutOfOrderRead(arg_revision, readable, arg_speaking)
    \/ (phase = "NotReadable") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : Checked_EndRecordReadOutOfOrderNotReadable(arg_revision, readable, arg_speaking)
    \/ (phase = "Writing") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : Checked_EndRecordReadOutOfOrderWriting(arg_revision, readable, arg_speaking)
    \/ (phase = "Unresolved") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : Checked_EndRecordReadOutOfOrderUnresolved(arg_revision, readable, arg_speaking)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareByACandidate(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareSpeakingNotRead(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareRecordsKeepNothing(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareMemberNotSeated(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareSeatNotKnown(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareEarlierSeatNotEnded(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, TRUE, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareEarlierSeatNotKnown(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, TRUE, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareUnchanged(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareReleaseOwed(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareNameInUse(row, slot, kind, mob, incarnation, authority, seat_now, FALSE, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareReplacing(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareTooManyRows(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareNew(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareRowReference(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "NotReadable") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareOverNoRecord(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareOutOfOrderClosed(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "NotRead") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareOutOfOrderNotRead(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareOutOfOrderReading(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Writing") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareOutOfOrderWriting(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : Checked_DeclareOutOfOrderUnresolved(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E slot \in StringValues : Checked_WithdrawByACandidate(slot)
    \/ (phase = "Read") /\ \E slot \in StringValues : Checked_WithdrawSpeakingNotRead(slot)
    \/ (phase = "Read") /\ \E slot \in StringValues : Checked_WithdrawRecordsKeepNothing(slot)
    \/ (phase = "Read") /\ \E slot \in StringValues : Checked_WithdrawNothing(slot)
    \/ (phase = "Read") /\ \E slot \in StringValues : Checked_WithdrawRow(slot)
    \/ (phase = "NotReadable") /\ \E slot \in StringValues : Checked_WithdrawOverNoRecord(slot)
    \/ (phase = "Closed") /\ \E slot \in StringValues : Checked_WithdrawOutOfOrderClosed(slot)
    \/ (phase = "NotRead") /\ \E slot \in StringValues : Checked_WithdrawOutOfOrderNotRead(slot)
    \/ (phase = "Reading") /\ \E slot \in StringValues : Checked_WithdrawOutOfOrderReading(slot)
    \/ (phase = "Writing") /\ \E slot \in StringValues : Checked_WithdrawOutOfOrderWriting(slot)
    \/ (phase = "Unresolved") /\ \E slot \in StringValues : Checked_WithdrawOutOfOrderUnresolved(slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseByACandidate(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseSpeakingNotRead(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseRecordsKeepNothing(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseNoSuchRow(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseNotASuccession(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseAlreadyUsed(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseReleaseOwed(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseRow(row, slot)
    \/ (phase = "NotReadable") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseOverNoRecord(row, slot)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseOutOfOrderClosed(row, slot)
    \/ (phase = "NotRead") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseOutOfOrderNotRead(row, slot)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseOutOfOrderReading(row, slot)
    \/ (phase = "Writing") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseOutOfOrderWriting(row, slot)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E slot \in StringValues : Checked_UseOutOfOrderUnresolved(row, slot)
    \/ (phase = "Read") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : Checked_ReleaseByACandidate(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Read") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : Checked_ReleaseSpeakingNotRead(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Read") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : Checked_ReleaseRecordsKeepNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Read") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : Checked_ReleaseNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Read") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : Checked_ReleaseOwed(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Read") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : Checked_ReleaseRows(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "NotReadable") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : Checked_ReleaseOverNoRecord(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Closed") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : Checked_ReleaseOutOfOrderClosed(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "NotRead") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : Checked_ReleaseOutOfOrderNotRead(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Reading") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : Checked_ReleaseOutOfOrderReading(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Writing") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : Checked_ReleaseOutOfOrderWriting(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : Checked_ReleaseOutOfOrderUnresolved(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ Checked_WriteWritten
    \/ Checked_WriteWrittenOutOfOrderClosed
    \/ Checked_WriteWrittenOutOfOrderNotRead
    \/ Checked_WriteWrittenOutOfOrderReading
    \/ Checked_WriteWrittenOutOfOrderRead
    \/ Checked_WriteWrittenOutOfOrderNotReadable
    \/ Checked_WriteWrittenOutOfOrderUnresolved
    \/ Checked_WriteNotWritten
    \/ Checked_WriteNotWrittenOutOfOrderClosed
    \/ Checked_WriteNotWrittenOutOfOrderNotRead
    \/ Checked_WriteNotWrittenOutOfOrderReading
    \/ Checked_WriteNotWrittenOutOfOrderRead
    \/ Checked_WriteNotWrittenOutOfOrderNotReadable
    \/ Checked_WriteNotWrittenOutOfOrderUnresolved
    \/ Checked_WriteOutcomeNotKnown
    \/ Checked_WriteOutcomeNotKnownOutOfOrderClosed
    \/ Checked_WriteOutcomeNotKnownOutOfOrderNotRead
    \/ Checked_WriteOutcomeNotKnownOutOfOrderReading
    \/ Checked_WriteOutcomeNotKnownOutOfOrderRead
    \/ Checked_WriteOutcomeNotKnownOutOfOrderNotReadable
    \/ Checked_WriteOutcomeNotKnownOutOfOrderUnresolved

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
