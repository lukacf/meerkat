---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkDeclaredRowsLifecycleMachine.

CONSTANTS BooleanValues, NatValues, SetOfStringValues, StringValues, WorkDeclaredEarlierSeatValues, WorkDeclaredMobEndedValues, WorkDeclaredMobNowValues, WorkDeclaredRowKindValues, WorkDeclaredRowsLifecycleInvalidValues, WorkDeclaredRowsLifecycleRefusalValues, WorkDeclaredSeatNowValues, WorkDeclaredSpeakingValues, InputSamples_Open_row_limit

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

MapStringStringValues == {[x \in {} |-> None]} \cup { [x \in {k} |-> v] : k \in StringValues, v \in StringValues }
MapStringU64Values == {[x \in {} |-> None]} \cup { [x \in {k} |-> v] : k \in StringValues, v \in NatValues }
MapStringWorkDeclaredRowKindValues == {[x \in {} |-> None]} \cup { [x \in {k} |-> v] : k \in StringValues, v \in WorkDeclaredRowKindValues }

MapLookup(map, key) == IF key \in DOMAIN map THEN map[key] ELSE None
MapSet(map, key, value) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN value ELSE map[x]]
MapIncrement(map, key, amount) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN (IF key \in DOMAIN map THEN map[key] ELSE 0) + amount ELSE map[x]]
MapDecrement(map, key, amount) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN (IF key \in DOMAIN map THEN map[key] ELSE 0) - amount ELSE map[x]]
MapRemove(map, key) == [x \in DOMAIN map \ {key} |-> map[x]]
StartsWith(seq, prefix) == /\ Len(prefix) <= Len(seq) /\ SubSeq(seq, 1, Len(prefix)) = prefix
SeqElements(seq) == {seq[i] : i \in 1..Len(seq)}
Count(seq, value) == Cardinality({i \in DOMAIN seq : seq[i] = value})
RECURSIVE SeqRemove(_, _)
SeqRemove(seq, value) == IF Len(seq) = 0 THEN <<>> ELSE IF Head(seq) = value THEN SeqRemove(Tail(seq), value) ELSE <<Head(seq)>> \o SeqRemove(Tail(seq), value)
RECURSIVE SeqRemoveAll(_, _)
SeqRemoveAll(seq, values) == IF Len(values) = 0 THEN seq ELSE SeqRemoveAll(SeqRemove(seq, Head(values)), Tail(values))

VARIABLES phase, model_step_count, keeps_document, row_limit, speaking, read_malformed, revision, highest_revision, row_slot, row_kind, row_mob, row_incarnation, row_authority, row_generation, declared_set, grant_rows, succession_rows, slot_row, used_rows, staged_revision, open_declared, open_withdrawn, open_used, release_owed, image_known, image

vars == << phase, model_step_count, keeps_document, row_limit, speaking, read_malformed, revision, highest_revision, row_slot, row_kind, row_mob, row_incarnation, row_authority, row_generation, declared_set, grant_rows, succession_rows, slot_row, used_rows, staged_revision, open_declared, open_withdrawn, open_used, release_owed, image_known, image >>

named_by_release(mobs, incarnations, row, mob, ended, ended_incarnation) == (((IF (row \in DOMAIN mobs) THEN Some((IF row \in DOMAIN mobs THEN mobs[row] ELSE "None")) ELSE None) = Some(mob)) /\ (IF (ended = "NotKnown") THEN TRUE ELSE ((IF (row \in DOMAIN incarnations) THEN Some((IF row \in DOMAIN incarnations THEN incarnations[row] ELSE "None")) ELSE None) = Some(ended_incarnation))))
holds(rows, row) == (row \in rows)
rows_within(generations, arg_revision) == (\A known \in DOMAIN generations : ((IF "value" \in DOMAIN (IF (known \in DOMAIN generations) THEN Some((IF known \in DOMAIN generations THEN generations[known] ELSE 0)) ELSE None) THEN (IF (known \in DOMAIN generations) THEN Some((IF known \in DOMAIN generations THEN generations[known] ELSE 0)) ELSE None)["value"] ELSE None) <= arg_revision))
kind_is_full(grants, successions, limit, kind) == (IF ((kind = "Grant") /\ (Cardinality(grants) >= limit)) THEN TRUE ELSE ((kind = "Succession") /\ (Cardinality(successions) >= limit)))
basis_holds(rests_on_seat_end, earlier_seat) == (IF (rests_on_seat_end = FALSE) THEN TRUE ELSE (earlier_seat = "Ended"))
slot_row_is_owed(slot_rows, owed, slot) == ((slot \in DOMAIN slot_rows) /\ ((IF "value" \in DOMAIN (IF (slot \in DOMAIN slot_rows) THEN Some((IF slot \in DOMAIN slot_rows THEN slot_rows[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN slot_rows) THEN Some((IF slot \in DOMAIN slot_rows THEN slot_rows[slot] ELSE "None")) ELSE None)["value"] ELSE None) \in owed))
slot_row_is_used(slot_rows, used, slot) == ((slot \in DOMAIN slot_rows) /\ ((IF "value" \in DOMAIN (IF (slot \in DOMAIN slot_rows) THEN Some((IF slot \in DOMAIN slot_rows THEN slot_rows[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN slot_rows) THEN Some((IF slot \in DOMAIN slot_rows THEN slot_rows[slot] ELSE "None")) ELSE None)["value"] ELSE None) \in used))
slot_holds_authority(slot_rows, authorities, slot, authority) == ((slot \in DOMAIN slot_rows) /\ ((IF ((IF "value" \in DOMAIN (IF (slot \in DOMAIN slot_rows) THEN Some((IF slot \in DOMAIN slot_rows THEN slot_rows[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN slot_rows) THEN Some((IF slot \in DOMAIN slot_rows THEN slot_rows[slot] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN authorities) THEN Some((IF (IF "value" \in DOMAIN (IF (slot \in DOMAIN slot_rows) THEN Some((IF slot \in DOMAIN slot_rows THEN slot_rows[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN slot_rows) THEN Some((IF slot \in DOMAIN slot_rows THEN slot_rows[slot] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN authorities THEN authorities[(IF "value" \in DOMAIN (IF (slot \in DOMAIN slot_rows) THEN Some((IF slot \in DOMAIN slot_rows THEN slot_rows[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN slot_rows) THEN Some((IF slot \in DOMAIN slot_rows THEN slot_rows[slot] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE "None")) ELSE None) = Some(authority)))
work_used_generation(reading, observed, requested) == ((reading = "Used") /\ (observed = requested))
work_row_choice(kind, prior_unknown, reading) == (IF (reading = "InForce") THEN "Select" ELSE (IF (reading = "Unknown") THEN (IF (kind = "Grant") THEN "StopUnknown" ELSE "RememberUnknown") ELSE (IF ((kind = "Succession") /\ (reading = "Used") /\ (prior_unknown = FALSE)) THEN "RememberUsed" ELSE "Skip")))
work_grant_read(seat, conflict, deadline_reached) == (IF (seat # "InForce") THEN seat ELSE (IF conflict THEN "Unknown" ELSE (IF deadline_reached THEN "Expired" ELSE "InForce")))
work_grants_conflict(restricted, other_restricted, same_name, same_holder, same_work, overlap) == ((IF restricted THEN TRUE ELSE other_restricted) /\ (same_name = FALSE) /\ same_holder /\ same_work /\ overlap)
work_row_read(speaks, seated, same_seat, other_incarnation, ended, end_unknown, place) == (IF (speaks = FALSE) THEN "CandidateLaunch" ELSE (IF (IF ended THEN TRUE ELSE other_incarnation) THEN "SeatEnded" ELSE (IF (place = "NoImage") THEN "Unknown" ELSE (IF (place = "Used") THEN "Used" ELSE (IF (same_seat /\ (place = "Present")) THEN "InForce" ELSE (IF (IF seated THEN TRUE ELSE (IF end_unknown THEN TRUE ELSE (place = "Omitted"))) THEN "Unknown" ELSE "MemberNotSeated"))))))
owed_and_named(owed, mobs, incarnations, row, mob, ended, ended_incarnation) == ((row \in owed) /\ named_by_release(mobs, incarnations, row, mob, ended, ended_incarnation))
released_with_mob(mobs, incarnations, row, mob, ended, ended_incarnation, mob_now, standing_incarnation) == (named_by_release(mobs, incarnations, row, mob, ended, ended_incarnation) /\ (IF (mob_now = "NoMob") THEN TRUE ELSE ((mob_now = "Stands") /\ ((IF (row \in DOMAIN incarnations) THEN Some((IF row \in DOMAIN incarnations THEN incarnations[row] ELSE "None")) ELSE None) # Some(standing_incarnation)))))
a_row_is_named(declared, mobs, incarnations, mob, ended, ended_incarnation) == (\E known \in declared : named_by_release(mobs, incarnations, known, mob, ended, ended_incarnation))
replaces_the_slots_row(slot_rows, authorities, used, slot, authority, slot_seat_ended) == ((slot \in DOMAIN slot_rows) /\ (IF slot_row_is_used(slot_rows, used, slot) THEN TRUE ELSE (~(slot_holds_authority(slot_rows, authorities, slot, authority)) /\ slot_seat_ended)))
owed_named_and_kept(owed, mobs, incarnations, row, mob, ended, ended_incarnation, mob_now, standing_incarnation) == (owed_and_named(owed, mobs, incarnations, row, mob, ended, ended_incarnation) /\ ~(released_with_mob(mobs, incarnations, row, mob, ended, ended_incarnation, mob_now, standing_incarnation)))
a_row_is_released(declared, mobs, incarnations, mob, ended, ended_incarnation, mob_now, standing_incarnation) == (\E known \in declared : released_with_mob(mobs, incarnations, known, mob, ended, ended_incarnation, mob_now, standing_incarnation))

Init ==
    /\ phase = "Closed"
    /\ model_step_count = 0
    /\ keeps_document = FALSE
    /\ row_limit = 0
    /\ speaking = "NotRead"
    /\ read_malformed = FALSE
    /\ revision = 0
    /\ highest_revision = 0
    /\ row_slot = [x \in {} |-> None]
    /\ row_kind = [x \in {} |-> None]
    /\ row_mob = [x \in {} |-> None]
    /\ row_incarnation = [x \in {} |-> None]
    /\ row_authority = [x \in {} |-> None]
    /\ row_generation = [x \in {} |-> None]
    /\ declared_set = {}
    /\ grant_rows = {}
    /\ succession_rows = {}
    /\ slot_row = [x \in {} |-> None]
    /\ used_rows = {}
    /\ staged_revision = 0
    /\ open_declared = {}
    /\ open_withdrawn = {}
    /\ open_used = {}
    /\ release_owed = {}
    /\ image_known = FALSE
    /\ image = {}

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_07756310c840bf7b == UNCHANGED << keeps_document, row_limit, speaking, read_malformed, revision, highest_revision, declared_set, grant_rows, succession_rows, slot_row, used_rows, open_used, release_owed, image_known >>
UnchangedFrame_0ecbb912d85acab9 == UNCHANGED << keeps_document, row_limit, highest_revision, staged_revision, open_declared, open_withdrawn, open_used, release_owed >>
UnchangedFrame_104cb91f884323f0 == UNCHANGED << keeps_document, row_limit, speaking, read_malformed, revision, highest_revision, row_slot, row_kind, row_mob, row_incarnation, row_authority, row_generation, declared_set, grant_rows, succession_rows, slot_row, used_rows, open_declared, open_used, image_known >>
UnchangedFrame_2c24c3940675708b == UNCHANGED << speaking, read_malformed, revision, highest_revision, row_slot, row_kind, row_mob, row_incarnation, row_authority, row_generation, declared_set, grant_rows, succession_rows, slot_row, used_rows, staged_revision, open_declared, open_withdrawn, open_used, release_owed, image_known, image >>
UnchangedFrame_36467fe19881f875 == UNCHANGED << keeps_document, row_limit, speaking, read_malformed, revision, highest_revision, row_slot, row_kind, row_mob, row_incarnation, row_authority, row_generation, declared_set, grant_rows, succession_rows, slot_row, used_rows, staged_revision, open_declared, open_withdrawn, open_used, release_owed, image_known, image >>
UnchangedFrame_39300ecf8c777ef4 == UNCHANGED << keeps_document, row_limit, speaking, read_malformed, revision, highest_revision, row_slot, row_kind, row_mob, row_incarnation, row_authority, row_generation, declared_set, grant_rows, succession_rows, slot_row, used_rows, open_declared, open_withdrawn, release_owed, image_known >>
UnchangedFrame_3f3c879c800ea5de == UNCHANGED << keeps_document, row_limit, speaking, read_malformed, row_slot, row_kind, row_mob, row_incarnation, row_authority, row_generation, declared_set, grant_rows, succession_rows, slot_row, used_rows, staged_revision, open_declared, open_withdrawn, open_used, image_known >>
UnchangedFrame_4061fff1cccc5b6d == UNCHANGED << keeps_document, row_limit, speaking, highest_revision, staged_revision, open_declared, open_withdrawn, open_used, release_owed, image_known, image >>
UnchangedFrame_873ee29bf6f92a9d == UNCHANGED << keeps_document, row_limit, speaking, read_malformed, revision, highest_revision, declared_set, grant_rows, succession_rows, slot_row, used_rows, release_owed, image_known >>
UnchangedFrame_a0cc252dcbf8b381 == UNCHANGED << keeps_document, row_limit, speaking, read_malformed, revision, highest_revision, declared_set, grant_rows, succession_rows, slot_row, used_rows, open_withdrawn, open_used, release_owed, image_known, image >>
UnchangedFrame_b9981652123fe3ca == UNCHANGED << keeps_document, row_limit, speaking, read_malformed, revision, highest_revision, staged_revision, open_declared, open_withdrawn, open_used, release_owed, image_known, image >>
UnchangedFrame_c3fef1e965110e6b == UNCHANGED << keeps_document, row_limit, speaking, read_malformed, revision, highest_revision, row_slot, row_kind, row_mob, row_incarnation, row_authority, row_generation, declared_set, grant_rows, succession_rows, slot_row, used_rows, staged_revision, open_declared, open_withdrawn, open_used, image_known >>
UnchangedFrame_ccae47c0e3a50993 == UNCHANGED << keeps_document, row_limit, speaking, read_malformed, image_known >>
UnchangedFrame_d2a74212b8ead3b9 == UNCHANGED << keeps_document, row_limit, read_malformed, row_slot, row_kind, row_mob, row_incarnation, row_authority, row_generation, declared_set, grant_rows, succession_rows, slot_row, used_rows, staged_revision, open_declared, open_withdrawn, open_used >>
UnchangedFrame_e689180445c331c3 == UNCHANGED << keeps_document, row_limit, highest_revision, release_owed >>
UnchangedFrame_ff2548a63f95e983 == UNCHANGED << keeps_document, row_limit, speaking, revision, highest_revision, row_slot, row_kind, row_mob, row_incarnation, row_authority, row_generation, declared_set, grant_rows, succession_rows, slot_row, used_rows, staged_revision, open_declared, open_withdrawn, open_used, release_owed, image_known, image >>
UnchangedFrame_ffa5c0dd5a197b11 == UNCHANGED << keeps_document, row_limit, speaking, read_malformed, revision, highest_revision, row_slot, row_kind, row_mob, row_incarnation, row_authority, row_generation, declared_set, grant_rows, succession_rows, slot_row, used_rows, open_declared, open_used, release_owed, image_known >>

RECURSIVE EndRecordRead_ForEach0_image(_, _)
EndRecordRead_ForEach0_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET known == item IN LET next_acc == IF holds(release_owed, known) THEN (acc \cup {known}) ELSE acc IN EndRecordRead_ForEach0_image(next_acc, remaining \ {item})

RECURSIVE EndRecordRead_ForEach1_image(_, _)
EndRecordRead_ForEach1_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET owed == item IN LET next_acc == (acc \ {owed}) IN EndRecordRead_ForEach1_image(next_acc, remaining \ {item})

RECURSIVE EndRecordRead_ForEach2_image(_, _)
EndRecordRead_ForEach2_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET used == item IN LET next_acc == (acc \ {used}) IN EndRecordRead_ForEach2_image(next_acc, remaining \ {item})

RECURSIVE EndRecordReadByACandidate_ForEach3_image(_, _)
EndRecordReadByACandidate_ForEach3_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET known == item IN LET next_acc == IF holds(release_owed, known) THEN (acc \cup {known}) ELSE acc IN EndRecordReadByACandidate_ForEach3_image(next_acc, remaining \ {item})

RECURSIVE EndRecordReadSpeakingNotRead_ForEach4_image(_, _)
EndRecordReadSpeakingNotRead_ForEach4_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET known == item IN LET next_acc == IF holds(release_owed, known) THEN (acc \cup {known}) ELSE acc IN EndRecordReadSpeakingNotRead_ForEach4_image(next_acc, remaining \ {item})

RECURSIVE ReleaseNothing_ForEach5_release_owed(_, _, _, _, _)
ReleaseNothing_ForEach5_release_owed(acc, remaining, outer_ended, outer_ended_incarnation, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET known == item IN LET next_acc == IF owed_and_named(acc, row_mob, row_incarnation, known, outer_mob, outer_ended, outer_ended_incarnation) THEN (acc \ {known}) ELSE acc IN ReleaseNothing_ForEach5_release_owed(next_acc, remaining \ {item}, outer_ended, outer_ended_incarnation, outer_mob)

RECURSIVE ReleaseNothing_ForEach6_image(_, _)
ReleaseNothing_ForEach6_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET owed == item IN LET next_acc == (acc \ {owed}) IN ReleaseNothing_ForEach6_image(next_acc, remaining \ {item})

RECURSIVE ReleaseNothing_ForEach7_image(_, _)
ReleaseNothing_ForEach7_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET used == item IN LET next_acc == (acc \ {used}) IN ReleaseNothing_ForEach7_image(next_acc, remaining \ {item})

RECURSIVE ReleaseOwed_ForEach8_image(_, _, _, _, _)
ReleaseOwed_ForEach8_image(acc, remaining, outer_ended, outer_ended_incarnation, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET known == item IN LET next_acc == IF named_by_release(row_mob, row_incarnation, known, outer_mob, outer_ended, outer_ended_incarnation) THEN (acc \ {known}) ELSE acc IN ReleaseOwed_ForEach8_image(next_acc, remaining \ {item}, outer_ended, outer_ended_incarnation, outer_mob)

RECURSIVE ReleaseOwed_ForEach8_release_owed(_, _, _, _, _)
ReleaseOwed_ForEach8_release_owed(acc, remaining, outer_ended, outer_ended_incarnation, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET known == item IN LET next_acc == IF named_by_release(row_mob, row_incarnation, known, outer_mob, outer_ended, outer_ended_incarnation) THEN (acc \cup {known}) ELSE acc IN ReleaseOwed_ForEach8_release_owed(next_acc, remaining \ {item}, outer_ended, outer_ended_incarnation, outer_mob)

RECURSIVE ReleaseRows_ForEach9_open_withdrawn(_, _, _, _, _, _, _)
ReleaseRows_ForEach9_open_withdrawn(acc, remaining, outer_ended, outer_ended_incarnation, outer_mob, outer_mob_now, outer_standing_incarnation) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET known == item IN LET next_acc == IF released_with_mob(row_mob, row_incarnation, known, outer_mob, outer_ended, outer_ended_incarnation, outer_mob_now, outer_standing_incarnation) THEN (acc \cup {known}) ELSE acc IN ReleaseRows_ForEach9_open_withdrawn(next_acc, remaining \ {item}, outer_ended, outer_ended_incarnation, outer_mob, outer_mob_now, outer_standing_incarnation)

RECURSIVE ReleaseRows_ForEach10_release_owed(_, _, _, _, _, _, _)
ReleaseRows_ForEach10_release_owed(acc, remaining, outer_ended, outer_ended_incarnation, outer_mob, outer_mob_now, outer_standing_incarnation) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET known == item IN LET next_acc == IF owed_named_and_kept(acc, row_mob, row_incarnation, known, outer_mob, outer_ended, outer_ended_incarnation, outer_mob_now, outer_standing_incarnation) THEN (acc \ {known}) ELSE acc IN ReleaseRows_ForEach10_release_owed(next_acc, remaining \ {item}, outer_ended, outer_ended_incarnation, outer_mob, outer_mob_now, outer_standing_incarnation)

RECURSIVE ReleaseRows_ForEach11_image(_, _)
ReleaseRows_ForEach11_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET gone == item IN LET next_acc == (acc \ {gone}) IN ReleaseRows_ForEach11_image(next_acc, remaining \ {item})

RECURSIVE ReleaseRows_ForEach12_image(_, _)
ReleaseRows_ForEach12_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET owed == item IN LET next_acc == (acc \ {owed}) IN ReleaseRows_ForEach12_image(next_acc, remaining \ {item})

RECURSIVE ReleaseRows_ForEach13_image(_, _)
ReleaseRows_ForEach13_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET used == item IN LET next_acc == (acc \ {used}) IN ReleaseRows_ForEach13_image(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach14_declared_set(_, _)
WriteWritten_ForEach14_declared_set(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET gone == item IN LET next_acc == (acc \ {gone}) IN WriteWritten_ForEach14_declared_set(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach14_grant_rows(_, _)
WriteWritten_ForEach14_grant_rows(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET gone == item IN LET next_acc == (acc \ {gone}) IN WriteWritten_ForEach14_grant_rows(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach14_release_owed(_, _)
WriteWritten_ForEach14_release_owed(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET gone == item IN LET next_acc == (acc \ {gone}) IN WriteWritten_ForEach14_release_owed(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach14_row_authority(_, _)
WriteWritten_ForEach14_row_authority(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET gone == item IN LET next_acc == MapRemove(acc, gone) IN WriteWritten_ForEach14_row_authority(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach14_row_generation(_, _)
WriteWritten_ForEach14_row_generation(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET gone == item IN LET next_acc == MapRemove(acc, gone) IN WriteWritten_ForEach14_row_generation(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach14_row_incarnation(_, _)
WriteWritten_ForEach14_row_incarnation(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET gone == item IN LET next_acc == MapRemove(acc, gone) IN WriteWritten_ForEach14_row_incarnation(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach14_row_kind(_, _)
WriteWritten_ForEach14_row_kind(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET gone == item IN LET next_acc == MapRemove(acc, gone) IN WriteWritten_ForEach14_row_kind(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach14_row_mob(_, _)
WriteWritten_ForEach14_row_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET gone == item IN LET next_acc == MapRemove(acc, gone) IN WriteWritten_ForEach14_row_mob(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach14_row_slot(_, _)
WriteWritten_ForEach14_row_slot(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET gone == item IN LET next_acc == MapRemove(acc, gone) IN WriteWritten_ForEach14_row_slot(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach14_slot_row(_, _)
WriteWritten_ForEach14_slot_row(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET gone == item IN LET next_acc == MapRemove(acc, (IF "value" \in DOMAIN (IF (gone \in DOMAIN row_slot) THEN Some((IF gone \in DOMAIN row_slot THEN row_slot[gone] ELSE "None")) ELSE None) THEN (IF (gone \in DOMAIN row_slot) THEN Some((IF gone \in DOMAIN row_slot THEN row_slot[gone] ELSE "None")) ELSE None)["value"] ELSE None)) IN WriteWritten_ForEach14_slot_row(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach14_succession_rows(_, _)
WriteWritten_ForEach14_succession_rows(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET gone == item IN LET next_acc == (acc \ {gone}) IN WriteWritten_ForEach14_succession_rows(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach14_used_rows(_, _)
WriteWritten_ForEach14_used_rows(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET gone == item IN LET next_acc == (acc \ {gone}) IN WriteWritten_ForEach14_used_rows(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach15_declared_set(_, _, _, _)
WriteWritten_ForEach15_declared_set(acc, remaining, captured_row_kind, captured_row_slot) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET made == item IN LET next_acc == (acc \cup {made}) IN WriteWritten_ForEach15_declared_set(next_acc, remaining \ {item}, captured_row_kind, captured_row_slot)

RECURSIVE WriteWritten_ForEach15_grant_rows(_, _, _, _)
WriteWritten_ForEach15_grant_rows(acc, remaining, captured_row_kind, captured_row_slot) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET made == item IN LET next_acc == IF ((IF (made \in DOMAIN captured_row_kind) THEN Some((IF made \in DOMAIN captured_row_kind THEN captured_row_kind[made] ELSE "None")) ELSE None) = Some("Grant")) THEN (acc \cup {made}) ELSE acc IN WriteWritten_ForEach15_grant_rows(next_acc, remaining \ {item}, captured_row_kind, captured_row_slot)

RECURSIVE WriteWritten_ForEach15_slot_row(_, _, _, _)
WriteWritten_ForEach15_slot_row(acc, remaining, captured_row_kind, captured_row_slot) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET made == item IN LET next_acc == MapSet(acc, (IF "value" \in DOMAIN (IF (made \in DOMAIN captured_row_slot) THEN Some((IF made \in DOMAIN captured_row_slot THEN captured_row_slot[made] ELSE "None")) ELSE None) THEN (IF (made \in DOMAIN captured_row_slot) THEN Some((IF made \in DOMAIN captured_row_slot THEN captured_row_slot[made] ELSE "None")) ELSE None)["value"] ELSE None), made) IN WriteWritten_ForEach15_slot_row(next_acc, remaining \ {item}, captured_row_kind, captured_row_slot)

RECURSIVE WriteWritten_ForEach15_succession_rows(_, _, _, _)
WriteWritten_ForEach15_succession_rows(acc, remaining, captured_row_kind, captured_row_slot) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET made == item IN LET next_acc == IF ((IF (made \in DOMAIN captured_row_kind) THEN Some((IF made \in DOMAIN captured_row_kind THEN captured_row_kind[made] ELSE "None")) ELSE None) = Some("Succession")) THEN (acc \cup {made}) ELSE acc IN WriteWritten_ForEach15_succession_rows(next_acc, remaining \ {item}, captured_row_kind, captured_row_slot)

RECURSIVE WriteWritten_ForEach16_used_rows(_, _)
WriteWritten_ForEach16_used_rows(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET spent == item IN LET next_acc == (acc \cup {spent}) IN WriteWritten_ForEach16_used_rows(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach17_image(_, _)
WriteWritten_ForEach17_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET owed == item IN LET next_acc == (acc \ {owed}) IN WriteWritten_ForEach17_image(next_acc, remaining \ {item})

RECURSIVE WriteWritten_ForEach18_image(_, _)
WriteWritten_ForEach18_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET used == item IN LET next_acc == (acc \ {used}) IN WriteWritten_ForEach18_image(next_acc, remaining \ {item})

RECURSIVE WriteNotWritten_ForEach19_row_authority(_, _)
WriteNotWritten_ForEach19_row_authority(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET made == item IN LET next_acc == MapRemove(acc, made) IN WriteNotWritten_ForEach19_row_authority(next_acc, remaining \ {item})

RECURSIVE WriteNotWritten_ForEach19_row_generation(_, _)
WriteNotWritten_ForEach19_row_generation(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET made == item IN LET next_acc == MapRemove(acc, made) IN WriteNotWritten_ForEach19_row_generation(next_acc, remaining \ {item})

RECURSIVE WriteNotWritten_ForEach19_row_incarnation(_, _)
WriteNotWritten_ForEach19_row_incarnation(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET made == item IN LET next_acc == MapRemove(acc, made) IN WriteNotWritten_ForEach19_row_incarnation(next_acc, remaining \ {item})

RECURSIVE WriteNotWritten_ForEach19_row_kind(_, _)
WriteNotWritten_ForEach19_row_kind(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET made == item IN LET next_acc == MapRemove(acc, made) IN WriteNotWritten_ForEach19_row_kind(next_acc, remaining \ {item})

RECURSIVE WriteNotWritten_ForEach19_row_mob(_, _)
WriteNotWritten_ForEach19_row_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET made == item IN LET next_acc == MapRemove(acc, made) IN WriteNotWritten_ForEach19_row_mob(next_acc, remaining \ {item})

RECURSIVE WriteNotWritten_ForEach19_row_slot(_, _)
WriteNotWritten_ForEach19_row_slot(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET made == item IN LET next_acc == MapRemove(acc, made) IN WriteNotWritten_ForEach19_row_slot(next_acc, remaining \ {item})

RECURSIVE WriteNotWritten_ForEach20_image(_, _)
WriteNotWritten_ForEach20_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET owed == item IN LET next_acc == (acc \ {owed}) IN WriteNotWritten_ForEach20_image(next_acc, remaining \ {item})

RECURSIVE WriteNotWritten_ForEach21_image(_, _)
WriteNotWritten_ForEach21_image(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET used == item IN LET next_acc == (acc \ {used}) IN WriteNotWritten_ForEach21_image(next_acc, remaining \ {item})

OpenRun(arg_keeps_document, arg_row_limit) ==
    /\ phase = "Closed"
    /\ phase' = "NotRead"
    /\ model_step_count' = model_step_count + 1
    /\ keeps_document' = arg_keeps_document
    /\ row_limit' = arg_row_limit
    /\ UnchangedFrame_2c24c3940675708b


OpenAgainNotRead(arg_keeps_document, arg_row_limit) ==
    /\ phase = "NotRead"
    /\ phase' = "NotRead"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


OpenAgainReading(arg_keeps_document, arg_row_limit) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


OpenAgainRead(arg_keeps_document, arg_row_limit) ==
    /\ phase = "Read"
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


OpenAgainNotReadable(arg_keeps_document, arg_row_limit) ==
    /\ phase = "NotReadable"
    /\ phase' = "NotReadable"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


OpenAgainWriting(arg_keeps_document, arg_row_limit) ==
    /\ phase = "Writing"
    /\ phase' = "Writing"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


OpenAgainUnresolved(arg_keeps_document, arg_row_limit) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


BeginRecordReadNotRead ==
    /\ phase = "NotRead"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ read_malformed' = FALSE
    /\ UnchangedFrame_ff2548a63f95e983


BeginRecordReadNotReadable ==
    /\ phase = "NotReadable"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ read_malformed' = FALSE
    /\ UnchangedFrame_ff2548a63f95e983


BeginRecordReadRead ==
    /\ phase = "Read"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ speaking' = "NotRead"
    /\ read_malformed' = FALSE
    /\ revision' = 0
    /\ row_slot' = [x \in {} |-> None]
    /\ row_kind' = [x \in {} |-> None]
    /\ row_mob' = [x \in {} |-> None]
    /\ row_incarnation' = [x \in {} |-> None]
    /\ row_authority' = [x \in {} |-> None]
    /\ row_generation' = [x \in {} |-> None]
    /\ declared_set' = {}
    /\ grant_rows' = {}
    /\ succession_rows' = {}
    /\ slot_row' = [x \in {} |-> None]
    /\ used_rows' = {}
    /\ image_known' = FALSE
    /\ image' = {}
    /\ UnchangedFrame_0ecbb912d85acab9


BeginRecordReadUnresolved ==
    /\ phase = "Unresolved"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ speaking' = "NotRead"
    /\ read_malformed' = FALSE
    /\ revision' = 0
    /\ row_slot' = [x \in {} |-> None]
    /\ row_kind' = [x \in {} |-> None]
    /\ row_mob' = [x \in {} |-> None]
    /\ row_incarnation' = [x \in {} |-> None]
    /\ row_authority' = [x \in {} |-> None]
    /\ row_generation' = [x \in {} |-> None]
    /\ declared_set' = {}
    /\ grant_rows' = {}
    /\ succession_rows' = {}
    /\ slot_row' = [x \in {} |-> None]
    /\ used_rows' = {}
    /\ staged_revision' = 0
    /\ open_declared' = {}
    /\ open_withdrawn' = {}
    /\ open_used' = {}
    /\ image_known' = FALSE
    /\ image' = {}
    /\ UnchangedFrame_e689180445c331c3


BeginRecordReadWriting ==
    /\ phase = "Writing"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ speaking' = "NotRead"
    /\ read_malformed' = FALSE
    /\ revision' = 0
    /\ row_slot' = [x \in {} |-> None]
    /\ row_kind' = [x \in {} |-> None]
    /\ row_mob' = [x \in {} |-> None]
    /\ row_incarnation' = [x \in {} |-> None]
    /\ row_authority' = [x \in {} |-> None]
    /\ row_generation' = [x \in {} |-> None]
    /\ declared_set' = {}
    /\ grant_rows' = {}
    /\ succession_rows' = {}
    /\ slot_row' = [x \in {} |-> None]
    /\ used_rows' = {}
    /\ staged_revision' = 0
    /\ open_declared' = {}
    /\ open_withdrawn' = {}
    /\ open_used' = {}
    /\ image_known' = FALSE
    /\ image' = {}
    /\ UnchangedFrame_e689180445c331c3


BeginRecordReadOutOfOrderClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


BeginRecordReadOutOfOrderReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


AdoptRow(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ phase = "Reading"
    /\ (~((row \in DOMAIN row_slot)) /\ ~((slot \in DOMAIN slot_row)) /\ (generation >= 1) /\ (IF (used = FALSE) THEN TRUE ELSE (kind = "Succession")))
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ row_slot' = MapSet(row_slot, row, slot)
    /\ row_kind' = MapSet(row_kind, row, kind)
    /\ row_mob' = MapSet(row_mob, row, mob)
    /\ row_incarnation' = MapSet(row_incarnation, row, incarnation)
    /\ row_authority' = MapSet(row_authority, row, authority)
    /\ row_generation' = MapSet(row_generation, row, generation)
    /\ declared_set' = (declared_set \cup {row})
    /\ grant_rows' = IF (kind = "Grant") THEN (grant_rows \cup {row}) ELSE grant_rows
    /\ succession_rows' = IF (kind = "Succession") THEN (succession_rows \cup {row}) ELSE succession_rows
    /\ slot_row' = MapSet(slot_row, slot, row)
    /\ used_rows' = IF (used = TRUE) THEN (used_rows \cup {row}) ELSE used_rows
    /\ UnchangedFrame_b9981652123fe3ca


AdoptRowMalformed(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ phase = "Reading"
    /\ (IF (row \in DOMAIN row_slot) THEN TRUE ELSE (IF (slot \in DOMAIN slot_row) THEN TRUE ELSE (IF (generation < 1) THEN TRUE ELSE (used /\ (kind # "Succession")))))
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ read_malformed' = TRUE
    /\ UnchangedFrame_ff2548a63f95e983


AdoptRowOutOfOrderClosed(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


AdoptRowOutOfOrderNotRead(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ phase = "NotRead"
    /\ phase' = "NotRead"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


AdoptRowOutOfOrderRead(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ phase = "Read"
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


AdoptRowOutOfOrderNotReadable(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ phase = "NotReadable"
    /\ phase' = "NotReadable"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


AdoptRowOutOfOrderWriting(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ phase = "Writing"
    /\ phase' = "Writing"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


AdoptRowOutOfOrderUnresolved(row, slot, kind, mob, incarnation, authority, generation, used) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


EndRecordRead(arg_revision, readable, arg_speaking) ==
    /\ phase = "Reading"
    /\ (arg_speaking = "Speaks")
    /\ (readable /\ (read_malformed = FALSE) /\ rows_within(row_generation, arg_revision) /\ (arg_revision >= highest_revision))
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ speaking' = arg_speaking
    /\ revision' = arg_revision
    /\ highest_revision' = arg_revision
    /\ release_owed' = EndRecordRead_ForEach0_image({}, declared_set)
    /\ image_known' = TRUE
    /\ image' = EndRecordRead_ForEach2_image(EndRecordRead_ForEach1_image(declared_set, EndRecordRead_ForEach0_image({}, declared_set)), used_rows)
    /\ UnchangedFrame_d2a74212b8ead3b9


EndRecordReadByACandidate(arg_revision, readable, arg_speaking) ==
    /\ phase = "Reading"
    /\ (arg_speaking = "DoesNotSpeak")
    /\ (readable /\ (read_malformed = FALSE) /\ rows_within(row_generation, arg_revision) /\ (arg_revision >= highest_revision))
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ speaking' = arg_speaking
    /\ revision' = arg_revision
    /\ highest_revision' = arg_revision
    /\ release_owed' = EndRecordReadByACandidate_ForEach3_image({}, declared_set)
    /\ image_known' = TRUE
    /\ image' = {}
    /\ UnchangedFrame_d2a74212b8ead3b9


EndRecordReadSpeakingNotRead(arg_revision, readable, arg_speaking) ==
    /\ phase = "Reading"
    /\ (arg_speaking = "NotRead")
    /\ (readable /\ (read_malformed = FALSE) /\ rows_within(row_generation, arg_revision) /\ (arg_revision >= highest_revision))
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = arg_revision
    /\ highest_revision' = arg_revision
    /\ release_owed' = EndRecordReadSpeakingNotRead_ForEach4_image({}, declared_set)
    /\ image' = {}
    /\ UnchangedFrame_3f3c879c800ea5de


EndRecordReadNotReadable(arg_revision, readable, arg_speaking) ==
    /\ phase = "Reading"
    /\ (IF (readable = FALSE) THEN TRUE ELSE (IF read_malformed THEN TRUE ELSE (IF ~(rows_within(row_generation, arg_revision)) THEN TRUE ELSE (arg_revision < highest_revision))))
    /\ phase' = "NotReadable"
    /\ model_step_count' = model_step_count + 1
    /\ read_malformed' = FALSE
    /\ revision' = 0
    /\ row_slot' = [x \in {} |-> None]
    /\ row_kind' = [x \in {} |-> None]
    /\ row_mob' = [x \in {} |-> None]
    /\ row_incarnation' = [x \in {} |-> None]
    /\ row_authority' = [x \in {} |-> None]
    /\ row_generation' = [x \in {} |-> None]
    /\ declared_set' = {}
    /\ grant_rows' = {}
    /\ succession_rows' = {}
    /\ slot_row' = [x \in {} |-> None]
    /\ used_rows' = {}
    /\ UnchangedFrame_4061fff1cccc5b6d


EndRecordReadOutOfOrderClosed(arg_revision, readable, arg_speaking) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


EndRecordReadOutOfOrderNotRead(arg_revision, readable, arg_speaking) ==
    /\ phase = "NotRead"
    /\ phase' = "NotRead"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


EndRecordReadOutOfOrderRead(arg_revision, readable, arg_speaking) ==
    /\ phase = "Read"
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


EndRecordReadOutOfOrderNotReadable(arg_revision, readable, arg_speaking) ==
    /\ phase = "NotReadable"
    /\ phase' = "NotReadable"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


EndRecordReadOutOfOrderWriting(arg_revision, readable, arg_speaking) ==
    /\ phase = "Writing"
    /\ phase' = "Writing"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


EndRecordReadOutOfOrderUnresolved(arg_revision, readable, arg_speaking) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareByACandidate(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "DoesNotSpeak")
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareSpeakingNotRead(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "NotRead")
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareRecordsKeepNothing(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ (keeps_document = FALSE)
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareMemberNotSeated(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "NotSeated")
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareSeatNotKnown(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "NotKnown")
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareEarlierSeatNotEnded(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ (rests_on_seat_end /\ (earlier_seat = "NotEnded"))
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareEarlierSeatNotKnown(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ (rests_on_seat_end /\ (earlier_seat = "NotKnown"))
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareUnchanged(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ (slot_holds_authority(slot_row, row_authority, slot, authority) /\ ~(slot_row_is_used(slot_row, used_rows, slot)))
    /\ ~(slot_row_is_owed(slot_row, release_owed, slot))
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareReleaseOwed(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ (slot_holds_authority(slot_row, row_authority, slot, authority) /\ ~(slot_row_is_used(slot_row, used_rows, slot)))
    /\ slot_row_is_owed(slot_row, release_owed, slot)
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareNameInUse(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ ((slot \in DOMAIN slot_row) /\ ~(slot_row_is_used(slot_row, used_rows, slot)) /\ ~(slot_holds_authority(slot_row, row_authority, slot, authority)) /\ (slot_seat_ended = FALSE))
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareReplacing(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ replaces_the_slots_row(slot_row, row_authority, used_rows, slot, authority, slot_seat_ended)
    /\ ~((row \in DOMAIN row_slot))
    /\ phase' = "Writing"
    /\ model_step_count' = model_step_count + 1
    /\ row_slot' = MapSet(row_slot, row, slot)
    /\ row_kind' = MapSet(row_kind, row, kind)
    /\ row_mob' = MapSet(row_mob, row, mob)
    /\ row_incarnation' = MapSet(row_incarnation, row, incarnation)
    /\ row_authority' = MapSet(row_authority, row, authority)
    /\ row_generation' = MapSet(row_generation, row, (revision + 1))
    /\ staged_revision' = (revision + 1)
    /\ open_declared' = (open_declared \cup {row})
    /\ open_withdrawn' = (open_withdrawn \cup {(IF "value" \in DOMAIN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None)["value"] ELSE None)})
    /\ image' = (image \ {(IF "value" \in DOMAIN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None)["value"] ELSE None)})
    /\ UnchangedFrame_07756310c840bf7b


DeclareTooManyRows(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ ~((slot \in DOMAIN slot_row))
    /\ kind_is_full(grant_rows, succession_rows, row_limit, kind)
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareNew(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ ~((slot \in DOMAIN slot_row))
    /\ ~(kind_is_full(grant_rows, succession_rows, row_limit, kind))
    /\ ~((row \in DOMAIN row_slot))
    /\ phase' = "Writing"
    /\ model_step_count' = model_step_count + 1
    /\ row_slot' = MapSet(row_slot, row, slot)
    /\ row_kind' = MapSet(row_kind, row, kind)
    /\ row_mob' = MapSet(row_mob, row, mob)
    /\ row_incarnation' = MapSet(row_incarnation, row, incarnation)
    /\ row_authority' = MapSet(row_authority, row, authority)
    /\ row_generation' = MapSet(row_generation, row, (revision + 1))
    /\ staged_revision' = (revision + 1)
    /\ open_declared' = (open_declared \cup {row})
    /\ UnchangedFrame_a0cc252dcbf8b381


DeclareRowReference(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (seat_now = "Seated")
    /\ basis_holds(rests_on_seat_end, earlier_seat)
    /\ (IF replaces_the_slots_row(slot_row, row_authority, used_rows, slot, authority, slot_seat_ended) THEN TRUE ELSE (~((slot \in DOMAIN slot_row)) /\ ~(kind_is_full(grant_rows, succession_rows, row_limit, kind))))
    /\ (row \in DOMAIN row_slot)
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareOverNoRecord(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "NotReadable"
    /\ phase' = "NotReadable"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareOutOfOrderClosed(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareOutOfOrderNotRead(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "NotRead"
    /\ phase' = "NotRead"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareOutOfOrderReading(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareOutOfOrderWriting(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Writing"
    /\ phase' = "Writing"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


DeclareOutOfOrderUnresolved(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WithdrawByACandidate(slot) ==
    /\ phase = "Read"
    /\ (speaking = "DoesNotSpeak")
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WithdrawSpeakingNotRead(slot) ==
    /\ phase = "Read"
    /\ (speaking = "NotRead")
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WithdrawRecordsKeepNothing(slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ (keeps_document = FALSE)
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WithdrawNothing(slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ~((slot \in DOMAIN slot_row))
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WithdrawRow(slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (slot \in DOMAIN slot_row)
    /\ phase' = "Writing"
    /\ model_step_count' = model_step_count + 1
    /\ staged_revision' = (revision + 1)
    /\ open_withdrawn' = (open_withdrawn \cup {(IF "value" \in DOMAIN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None)["value"] ELSE None)})
    /\ image' = (image \ {(IF "value" \in DOMAIN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None)["value"] ELSE None)})
    /\ UnchangedFrame_ffa5c0dd5a197b11


WithdrawOverNoRecord(slot) ==
    /\ phase = "NotReadable"
    /\ phase' = "NotReadable"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WithdrawOutOfOrderClosed(slot) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WithdrawOutOfOrderNotRead(slot) ==
    /\ phase = "NotRead"
    /\ phase' = "NotRead"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WithdrawOutOfOrderReading(slot) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WithdrawOutOfOrderWriting(slot) ==
    /\ phase = "Writing"
    /\ phase' = "Writing"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WithdrawOutOfOrderUnresolved(slot) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


UseByACandidate(row, slot) ==
    /\ phase = "Read"
    /\ (speaking = "DoesNotSpeak")
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


UseSpeakingNotRead(row, slot) ==
    /\ phase = "Read"
    /\ (speaking = "NotRead")
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


UseRecordsKeepNothing(row, slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ (keeps_document = FALSE)
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


UseNoSuchRow(row, slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ((IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) # Some(row))
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


UseNotASuccession(row, slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ((IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) = Some(row))
    /\ ~((row \in succession_rows))
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


UseAlreadyUsed(row, slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ((IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) = Some(row))
    /\ (row \in succession_rows)
    /\ (row \in used_rows)
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


UseReleaseOwed(row, slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ((IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) = Some(row))
    /\ (row \in succession_rows)
    /\ ~((row \in used_rows))
    /\ (row \in release_owed)
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


UseRow(row, slot) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ((IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) = Some(row))
    /\ (row \in succession_rows)
    /\ ~((row \in used_rows))
    /\ ~((row \in release_owed))
    /\ phase' = "Writing"
    /\ model_step_count' = model_step_count + 1
    /\ staged_revision' = (revision + 1)
    /\ open_used' = (open_used \cup {row})
    /\ image' = (image \ {row})
    /\ UnchangedFrame_39300ecf8c777ef4


UseOverNoRecord(row, slot) ==
    /\ phase = "NotReadable"
    /\ phase' = "NotReadable"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


UseOutOfOrderClosed(row, slot) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


UseOutOfOrderNotRead(row, slot) ==
    /\ phase = "NotRead"
    /\ phase' = "NotRead"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


UseOutOfOrderReading(row, slot) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


UseOutOfOrderWriting(row, slot) ==
    /\ phase = "Writing"
    /\ phase' = "Writing"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


UseOutOfOrderUnresolved(row, slot) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


ReleaseByACandidate(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "Read"
    /\ (speaking = "DoesNotSpeak")
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


ReleaseSpeakingNotRead(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "Read"
    /\ (speaking = "NotRead")
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


ReleaseRecordsKeepNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ (keeps_document = FALSE)
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


ReleaseNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ ~(a_row_is_released(declared_set, row_mob, row_incarnation, mob, ended, ended_incarnation, mob_now, standing_incarnation))
    /\ (IF (mob_now # "NotKnown") THEN TRUE ELSE ~(a_row_is_named(declared_set, row_mob, row_incarnation, mob, ended, ended_incarnation)))
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ release_owed' = ReleaseNothing_ForEach5_release_owed(release_owed, declared_set, ended, ended_incarnation, mob)
    /\ image' = ReleaseNothing_ForEach7_image(ReleaseNothing_ForEach6_image(declared_set, ReleaseNothing_ForEach5_release_owed(release_owed, declared_set, ended, ended_incarnation, mob)), used_rows)
    /\ UnchangedFrame_c3fef1e965110e6b


ReleaseOwed(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ (mob_now = "NotKnown")
    /\ a_row_is_named(declared_set, row_mob, row_incarnation, mob, ended, ended_incarnation)
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ release_owed' = ReleaseOwed_ForEach8_release_owed(release_owed, declared_set, ended, ended_incarnation, mob)
    /\ image' = ReleaseOwed_ForEach8_image(image, declared_set, ended, ended_incarnation, mob)
    /\ UnchangedFrame_c3fef1e965110e6b


ReleaseRows(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "Read"
    /\ (speaking = "Speaks")
    /\ keeps_document
    /\ a_row_is_released(declared_set, row_mob, row_incarnation, mob, ended, ended_incarnation, mob_now, standing_incarnation)
    /\ phase' = "Writing"
    /\ model_step_count' = model_step_count + 1
    /\ staged_revision' = (revision + 1)
    /\ open_withdrawn' = ReleaseRows_ForEach9_open_withdrawn(open_withdrawn, declared_set, ended, ended_incarnation, mob, mob_now, standing_incarnation)
    /\ release_owed' = ReleaseRows_ForEach10_release_owed(release_owed, declared_set, ended, ended_incarnation, mob, mob_now, standing_incarnation)
    /\ image' = ReleaseRows_ForEach13_image(ReleaseRows_ForEach12_image(ReleaseRows_ForEach11_image(declared_set, ReleaseRows_ForEach9_open_withdrawn(open_withdrawn, declared_set, ended, ended_incarnation, mob, mob_now, standing_incarnation)), ReleaseRows_ForEach10_release_owed(release_owed, declared_set, ended, ended_incarnation, mob, mob_now, standing_incarnation)), used_rows)
    /\ UnchangedFrame_104cb91f884323f0


ReleaseOverNoRecord(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "NotReadable"
    /\ phase' = "NotReadable"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


ReleaseOutOfOrderClosed(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


ReleaseOutOfOrderNotRead(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "NotRead"
    /\ phase' = "NotRead"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


ReleaseOutOfOrderReading(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


ReleaseOutOfOrderWriting(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "Writing"
    /\ phase' = "Writing"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


ReleaseOutOfOrderUnresolved(mob, ended, ended_incarnation, mob_now, standing_incarnation) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteWritten ==
    /\ phase = "Writing"
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = staged_revision
    /\ highest_revision' = staged_revision
    /\ row_slot' = WriteWritten_ForEach14_row_slot(row_slot, open_withdrawn)
    /\ row_kind' = WriteWritten_ForEach14_row_kind(row_kind, open_withdrawn)
    /\ row_mob' = WriteWritten_ForEach14_row_mob(row_mob, open_withdrawn)
    /\ row_incarnation' = WriteWritten_ForEach14_row_incarnation(row_incarnation, open_withdrawn)
    /\ row_authority' = WriteWritten_ForEach14_row_authority(row_authority, open_withdrawn)
    /\ row_generation' = WriteWritten_ForEach14_row_generation(row_generation, open_withdrawn)
    /\ declared_set' = WriteWritten_ForEach15_declared_set(WriteWritten_ForEach14_declared_set(declared_set, open_withdrawn), open_declared, WriteWritten_ForEach14_row_kind(row_kind, open_withdrawn), WriteWritten_ForEach14_row_slot(row_slot, open_withdrawn))
    /\ grant_rows' = WriteWritten_ForEach15_grant_rows(WriteWritten_ForEach14_grant_rows(grant_rows, open_withdrawn), open_declared, WriteWritten_ForEach14_row_kind(row_kind, open_withdrawn), WriteWritten_ForEach14_row_slot(row_slot, open_withdrawn))
    /\ succession_rows' = WriteWritten_ForEach15_succession_rows(WriteWritten_ForEach14_succession_rows(succession_rows, open_withdrawn), open_declared, WriteWritten_ForEach14_row_kind(row_kind, open_withdrawn), WriteWritten_ForEach14_row_slot(row_slot, open_withdrawn))
    /\ slot_row' = WriteWritten_ForEach15_slot_row(WriteWritten_ForEach14_slot_row(slot_row, open_withdrawn), open_declared, WriteWritten_ForEach14_row_kind(row_kind, open_withdrawn), WriteWritten_ForEach14_row_slot(row_slot, open_withdrawn))
    /\ used_rows' = WriteWritten_ForEach16_used_rows(WriteWritten_ForEach14_used_rows(used_rows, open_withdrawn), open_used)
    /\ staged_revision' = 0
    /\ open_declared' = {}
    /\ open_withdrawn' = {}
    /\ open_used' = {}
    /\ release_owed' = WriteWritten_ForEach14_release_owed(release_owed, open_withdrawn)
    /\ image' = WriteWritten_ForEach18_image(WriteWritten_ForEach17_image(WriteWritten_ForEach15_declared_set(WriteWritten_ForEach14_declared_set(declared_set, open_withdrawn), open_declared, WriteWritten_ForEach14_row_kind(row_kind, open_withdrawn), WriteWritten_ForEach14_row_slot(row_slot, open_withdrawn)), WriteWritten_ForEach14_release_owed(release_owed, open_withdrawn)), WriteWritten_ForEach16_used_rows(WriteWritten_ForEach14_used_rows(used_rows, open_withdrawn), open_used))
    /\ UnchangedFrame_ccae47c0e3a50993


WriteWrittenOutOfOrderClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteWrittenOutOfOrderNotRead ==
    /\ phase = "NotRead"
    /\ phase' = "NotRead"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteWrittenOutOfOrderReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteWrittenOutOfOrderRead ==
    /\ phase = "Read"
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteWrittenOutOfOrderNotReadable ==
    /\ phase = "NotReadable"
    /\ phase' = "NotReadable"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteWrittenOutOfOrderUnresolved ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteNotWritten ==
    /\ phase = "Writing"
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ row_slot' = WriteNotWritten_ForEach19_row_slot(row_slot, open_declared)
    /\ row_kind' = WriteNotWritten_ForEach19_row_kind(row_kind, open_declared)
    /\ row_mob' = WriteNotWritten_ForEach19_row_mob(row_mob, open_declared)
    /\ row_incarnation' = WriteNotWritten_ForEach19_row_incarnation(row_incarnation, open_declared)
    /\ row_authority' = WriteNotWritten_ForEach19_row_authority(row_authority, open_declared)
    /\ row_generation' = WriteNotWritten_ForEach19_row_generation(row_generation, open_declared)
    /\ staged_revision' = 0
    /\ open_declared' = {}
    /\ open_withdrawn' = {}
    /\ open_used' = {}
    /\ image' = WriteNotWritten_ForEach21_image(WriteNotWritten_ForEach20_image(declared_set, release_owed), used_rows)
    /\ UnchangedFrame_873ee29bf6f92a9d


WriteNotWrittenOutOfOrderClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteNotWrittenOutOfOrderNotRead ==
    /\ phase = "NotRead"
    /\ phase' = "NotRead"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteNotWrittenOutOfOrderReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteNotWrittenOutOfOrderRead ==
    /\ phase = "Read"
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteNotWrittenOutOfOrderNotReadable ==
    /\ phase = "NotReadable"
    /\ phase' = "NotReadable"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteNotWrittenOutOfOrderUnresolved ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteOutcomeNotKnown ==
    /\ phase = "Writing"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteOutcomeNotKnownOutOfOrderClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteOutcomeNotKnownOutOfOrderNotRead ==
    /\ phase = "NotRead"
    /\ phase' = "NotRead"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteOutcomeNotKnownOutOfOrderReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteOutcomeNotKnownOutOfOrderRead ==
    /\ phase = "Read"
    /\ phase' = "Read"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteOutcomeNotKnownOutOfOrderNotReadable ==
    /\ phase = "NotReadable"
    /\ phase' = "NotReadable"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


WriteOutcomeNotKnownOutOfOrderUnresolved ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_36467fe19881f875


Next ==
    \/ (phase = "Closed") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : OpenRun(arg_keeps_document, arg_row_limit)
    \/ (phase = "NotRead") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : OpenAgainNotRead(arg_keeps_document, arg_row_limit)
    \/ (phase = "Reading") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : OpenAgainReading(arg_keeps_document, arg_row_limit)
    \/ (phase = "Read") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : OpenAgainRead(arg_keeps_document, arg_row_limit)
    \/ (phase = "NotReadable") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : OpenAgainNotReadable(arg_keeps_document, arg_row_limit)
    \/ (phase = "Writing") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : OpenAgainWriting(arg_keeps_document, arg_row_limit)
    \/ (phase = "Unresolved") /\ \E arg_keeps_document \in BOOLEAN : \E arg_row_limit \in InputSamples_Open_row_limit : OpenAgainUnresolved(arg_keeps_document, arg_row_limit)
    \/ BeginRecordReadNotRead
    \/ BeginRecordReadNotReadable
    \/ BeginRecordReadRead
    \/ BeginRecordReadUnresolved
    \/ BeginRecordReadWriting
    \/ BeginRecordReadOutOfOrderClosed
    \/ BeginRecordReadOutOfOrderReading
    \/ (phase = "Reading") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : AdoptRow(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : AdoptRowMalformed(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : AdoptRowOutOfOrderClosed(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "NotRead") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : AdoptRowOutOfOrderNotRead(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : AdoptRowOutOfOrderRead(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "NotReadable") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : AdoptRowOutOfOrderNotReadable(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "Writing") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : AdoptRowOutOfOrderWriting(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E generation \in 0..2 : \E used \in BOOLEAN : AdoptRowOutOfOrderUnresolved(row, slot, kind, mob, incarnation, authority, generation, used)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E arg_speaking \in WorkDeclaredSpeakingValues : EndRecordRead(arg_revision, TRUE, arg_speaking)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E arg_speaking \in WorkDeclaredSpeakingValues : EndRecordReadByACandidate(arg_revision, TRUE, arg_speaking)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E arg_speaking \in WorkDeclaredSpeakingValues : EndRecordReadSpeakingNotRead(arg_revision, TRUE, arg_speaking)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : EndRecordReadNotReadable(arg_revision, readable, arg_speaking)
    \/ (phase = "Closed") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : EndRecordReadOutOfOrderClosed(arg_revision, readable, arg_speaking)
    \/ (phase = "NotRead") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : EndRecordReadOutOfOrderNotRead(arg_revision, readable, arg_speaking)
    \/ (phase = "Read") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : EndRecordReadOutOfOrderRead(arg_revision, readable, arg_speaking)
    \/ (phase = "NotReadable") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : EndRecordReadOutOfOrderNotReadable(arg_revision, readable, arg_speaking)
    \/ (phase = "Writing") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : EndRecordReadOutOfOrderWriting(arg_revision, readable, arg_speaking)
    \/ (phase = "Unresolved") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : \E arg_speaking \in WorkDeclaredSpeakingValues : EndRecordReadOutOfOrderUnresolved(arg_revision, readable, arg_speaking)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareByACandidate(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareSpeakingNotRead(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareRecordsKeepNothing(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareMemberNotSeated(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareSeatNotKnown(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareEarlierSeatNotEnded(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, TRUE, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareEarlierSeatNotKnown(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, TRUE, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareUnchanged(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareReleaseOwed(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareNameInUse(row, slot, kind, mob, incarnation, authority, seat_now, FALSE, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareReplacing(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareTooManyRows(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareNew(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareRowReference(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "NotReadable") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareOverNoRecord(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareOutOfOrderClosed(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "NotRead") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareOutOfOrderNotRead(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareOutOfOrderReading(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Writing") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareOutOfOrderWriting(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E slot \in StringValues : \E kind \in WorkDeclaredRowKindValues : \E mob \in StringValues : \E incarnation \in StringValues : \E authority \in StringValues : \E seat_now \in WorkDeclaredSeatNowValues : \E slot_seat_ended \in BOOLEAN : \E rests_on_seat_end \in BOOLEAN : \E earlier_seat \in WorkDeclaredEarlierSeatValues : DeclareOutOfOrderUnresolved(row, slot, kind, mob, incarnation, authority, seat_now, slot_seat_ended, rests_on_seat_end, earlier_seat)
    \/ (phase = "Read") /\ \E slot \in StringValues : WithdrawByACandidate(slot)
    \/ (phase = "Read") /\ \E slot \in StringValues : WithdrawSpeakingNotRead(slot)
    \/ (phase = "Read") /\ \E slot \in StringValues : WithdrawRecordsKeepNothing(slot)
    \/ (phase = "Read") /\ \E slot \in StringValues : WithdrawNothing(slot)
    \/ (phase = "Read") /\ \E slot \in StringValues : WithdrawRow(slot)
    \/ (phase = "NotReadable") /\ \E slot \in StringValues : WithdrawOverNoRecord(slot)
    \/ (phase = "Closed") /\ \E slot \in StringValues : WithdrawOutOfOrderClosed(slot)
    \/ (phase = "NotRead") /\ \E slot \in StringValues : WithdrawOutOfOrderNotRead(slot)
    \/ (phase = "Reading") /\ \E slot \in StringValues : WithdrawOutOfOrderReading(slot)
    \/ (phase = "Writing") /\ \E slot \in StringValues : WithdrawOutOfOrderWriting(slot)
    \/ (phase = "Unresolved") /\ \E slot \in StringValues : WithdrawOutOfOrderUnresolved(slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : UseByACandidate(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : UseSpeakingNotRead(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : UseRecordsKeepNothing(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : UseNoSuchRow(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : UseNotASuccession(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : UseAlreadyUsed(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : UseReleaseOwed(row, slot)
    \/ (phase = "Read") /\ \E row \in StringValues : \E slot \in StringValues : UseRow(row, slot)
    \/ (phase = "NotReadable") /\ \E row \in StringValues : \E slot \in StringValues : UseOverNoRecord(row, slot)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E slot \in StringValues : UseOutOfOrderClosed(row, slot)
    \/ (phase = "NotRead") /\ \E row \in StringValues : \E slot \in StringValues : UseOutOfOrderNotRead(row, slot)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E slot \in StringValues : UseOutOfOrderReading(row, slot)
    \/ (phase = "Writing") /\ \E row \in StringValues : \E slot \in StringValues : UseOutOfOrderWriting(row, slot)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E slot \in StringValues : UseOutOfOrderUnresolved(row, slot)
    \/ (phase = "Read") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : ReleaseByACandidate(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Read") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : ReleaseSpeakingNotRead(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Read") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : ReleaseRecordsKeepNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Read") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : ReleaseNothing(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Read") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : ReleaseOwed(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Read") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : ReleaseRows(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "NotReadable") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : ReleaseOverNoRecord(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Closed") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : ReleaseOutOfOrderClosed(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "NotRead") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : ReleaseOutOfOrderNotRead(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Reading") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : ReleaseOutOfOrderReading(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Writing") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : ReleaseOutOfOrderWriting(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E ended \in WorkDeclaredMobEndedValues : \E ended_incarnation \in StringValues : \E mob_now \in WorkDeclaredMobNowValues : \E standing_incarnation \in StringValues : ReleaseOutOfOrderUnresolved(mob, ended, ended_incarnation, mob_now, standing_incarnation)
    \/ WriteWritten
    \/ WriteWrittenOutOfOrderClosed
    \/ WriteWrittenOutOfOrderNotRead
    \/ WriteWrittenOutOfOrderReading
    \/ WriteWrittenOutOfOrderRead
    \/ WriteWrittenOutOfOrderNotReadable
    \/ WriteWrittenOutOfOrderUnresolved
    \/ WriteNotWritten
    \/ WriteNotWrittenOutOfOrderClosed
    \/ WriteNotWrittenOutOfOrderNotRead
    \/ WriteNotWrittenOutOfOrderReading
    \/ WriteNotWrittenOutOfOrderRead
    \/ WriteNotWrittenOutOfOrderNotReadable
    \/ WriteNotWrittenOutOfOrderUnresolved
    \/ WriteOutcomeNotKnown
    \/ WriteOutcomeNotKnownOutOfOrderClosed
    \/ WriteOutcomeNotKnownOutOfOrderNotRead
    \/ WriteOutcomeNotKnownOutOfOrderReading
    \/ WriteOutcomeNotKnownOutOfOrderRead
    \/ WriteOutcomeNotKnownOutOfOrderNotReadable
    \/ WriteOutcomeNotKnownOutOfOrderUnresolved

a_row_is_whole == ((DOMAIN row_slot = DOMAIN row_kind) /\ (DOMAIN row_slot = DOMAIN row_mob) /\ (DOMAIN row_slot = DOMAIN row_incarnation) /\ (DOMAIN row_slot = DOMAIN row_authority) /\ (DOMAIN row_slot = DOMAIN row_generation))
a_row_stands_in_one_place == ((\A row \in DOMAIN row_slot : (IF (row \in declared_set) THEN TRUE ELSE (row \in open_declared))) /\ (\A row \in declared_set : ((row \in DOMAIN row_slot) /\ ~((row \in open_declared)))) /\ (\A row \in open_declared : (row \in DOMAIN row_slot)))
one_row_for_a_slot == ((\A slot \in DOMAIN slot_row : (((IF "value" \in DOMAIN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None)["value"] ELSE None) \in declared_set) /\ ((IF ((IF "value" \in DOMAIN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN row_slot) THEN Some((IF (IF "value" \in DOMAIN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN row_slot THEN row_slot[(IF "value" \in DOMAIN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN slot_row) THEN Some((IF slot \in DOMAIN slot_row THEN slot_row[slot] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE "None")) ELSE None) = Some(slot)))) /\ (\A row \in declared_set : ((IF ((IF "value" \in DOMAIN (IF (row \in DOMAIN row_slot) THEN Some((IF row \in DOMAIN row_slot THEN row_slot[row] ELSE "None")) ELSE None) THEN (IF (row \in DOMAIN row_slot) THEN Some((IF row \in DOMAIN row_slot THEN row_slot[row] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN slot_row) THEN Some((IF (IF "value" \in DOMAIN (IF (row \in DOMAIN row_slot) THEN Some((IF row \in DOMAIN row_slot THEN row_slot[row] ELSE "None")) ELSE None) THEN (IF (row \in DOMAIN row_slot) THEN Some((IF row \in DOMAIN row_slot THEN row_slot[row] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN slot_row THEN slot_row[(IF "value" \in DOMAIN (IF (row \in DOMAIN row_slot) THEN Some((IF row \in DOMAIN row_slot THEN row_slot[row] ELSE "None")) ELSE None) THEN (IF (row \in DOMAIN row_slot) THEN Some((IF row \in DOMAIN row_slot THEN row_slot[row] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE "None")) ELSE None) = Some(row))))
a_row_is_counted_under_its_kind == ((\A row \in declared_set : (IF (((IF (row \in DOMAIN row_kind) THEN Some((IF row \in DOMAIN row_kind THEN row_kind[row] ELSE "None")) ELSE None) = Some("Grant")) /\ (row \in grant_rows) /\ ~((row \in succession_rows))) THEN TRUE ELSE (((IF (row \in DOMAIN row_kind) THEN Some((IF row \in DOMAIN row_kind THEN row_kind[row] ELSE "None")) ELSE None) = Some("Succession")) /\ (row \in succession_rows) /\ ~((row \in grant_rows))))) /\ (\A row \in grant_rows : (row \in declared_set)) /\ (\A row \in succession_rows : (row \in declared_set)))
generations_stand_within_the_revision == (IF (phase = "Reading") THEN TRUE ELSE ((\A row \in declared_set : (((IF "value" \in DOMAIN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) THEN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None)["value"] ELSE None) >= 1) /\ ((IF "value" \in DOMAIN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) THEN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None)["value"] ELSE None) <= revision))) /\ (\A row \in open_declared : ((IF "value" \in DOMAIN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) THEN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None)["value"] ELSE None) = staged_revision))))
a_record_does_not_go_back == ((revision <= highest_revision) /\ (IF ((phase # "Read") /\ (phase # "Writing") /\ (phase # "Unresolved")) THEN TRUE ELSE (revision = highest_revision)))
rows_are_open_only_under_a_write == (IF ((IF (phase = "Writing") THEN TRUE ELSE (phase = "Unresolved")) /\ (staged_revision = (revision + 1)) /\ (IF (Cardinality(open_declared) > 0) THEN TRUE ELSE (IF (Cardinality(open_withdrawn) > 0) THEN TRUE ELSE (Cardinality(open_used) > 0)))) THEN TRUE ELSE ((phase # "Writing") /\ (phase # "Unresolved") /\ (staged_revision = 0) /\ (Cardinality(open_declared) = 0) /\ (Cardinality(open_withdrawn) = 0) /\ (Cardinality(open_used) = 0)))
a_write_changes_rows_of_the_record == ((Cardinality(open_declared) <= 1) /\ (Cardinality(open_used) <= 1) /\ (\A row \in open_withdrawn : (row \in declared_set)) /\ (IF (Cardinality(open_used) = 0) THEN TRUE ELSE ((Cardinality(open_declared) = 0) /\ (Cardinality(open_withdrawn) = 0))))
the_image_is_the_record_without_its_open_rows == ((\A row \in image : ((row \in declared_set) /\ ~((row \in open_withdrawn)) /\ ~((row \in open_used)) /\ ~((row \in used_rows)) /\ ~((row \in release_owed)))) /\ (IF (image_known = FALSE) THEN TRUE ELSE (IF (speaking # "Speaks") THEN TRUE ELSE (\A row \in declared_set : (IF (row \in open_withdrawn) THEN TRUE ELSE (IF (row \in open_used) THEN TRUE ELSE (IF (row \in used_rows) THEN TRUE ELSE (IF (row \in release_owed) THEN TRUE ELSE (row \in image)))))))))
no_image_while_the_record_is_not_read == (IF (image_known /\ (speaking # "NotRead") /\ (IF (phase = "Read") THEN TRUE ELSE (IF (phase = "Writing") THEN TRUE ELSE (phase = "Unresolved")))) THEN TRUE ELSE ((image_known = FALSE) /\ (Cardinality(image) = 0) /\ (IF (speaking = "NotRead") THEN TRUE ELSE ((phase # "Read") /\ (phase # "Writing") /\ (phase # "Unresolved")))))
a_candidate_changes_nothing == (IF (speaking = "Speaks") THEN TRUE ELSE ((Cardinality(image) = 0) /\ (phase # "Writing") /\ (phase # "Unresolved")))
no_speaking_is_held_over_a_read == (IF ((phase # "Closed") /\ (phase # "NotRead") /\ (phase # "Reading") /\ (phase # "NotReadable")) THEN TRUE ELSE (speaking = "NotRead"))
no_row_without_a_read_record == (IF ((phase # "Closed") /\ (phase # "NotRead") /\ (phase # "NotReadable")) THEN TRUE ELSE ((Cardinality(DOMAIN row_slot) = 0) /\ (Cardinality(DOMAIN slot_row) = 0) /\ (Cardinality(declared_set) = 0) /\ (Cardinality(grant_rows) = 0) /\ (Cardinality(succession_rows) = 0) /\ (Cardinality(used_rows) = 0) /\ (revision = 0)))
a_use_is_recorded_once == ((\A row \in used_rows : (row \in succession_rows)) /\ (\A row \in open_used : ((row \in succession_rows) /\ ~((row \in used_rows)) /\ ~((row \in release_owed)))))
no_image_states_a_row_whose_release_is_owed == ((\A row \in release_owed : ~((row \in image))) /\ (IF ((phase # "Read") /\ (phase # "Writing") /\ (phase # "Unresolved")) THEN TRUE ELSE (\A row \in release_owed : (row \in declared_set))))

CiStateConstraint == /\ model_step_count <= 6 /\ Cardinality(DOMAIN row_slot) <= 1 /\ Cardinality(DOMAIN row_kind) <= 1 /\ Cardinality(DOMAIN row_mob) <= 1 /\ Cardinality(DOMAIN row_incarnation) <= 1 /\ Cardinality(DOMAIN row_authority) <= 1 /\ Cardinality(DOMAIN row_generation) <= 1 /\ Cardinality(declared_set) <= 1 /\ Cardinality(grant_rows) <= 1 /\ Cardinality(succession_rows) <= 1 /\ Cardinality(DOMAIN slot_row) <= 1 /\ Cardinality(used_rows) <= 1 /\ Cardinality(open_declared) <= 1 /\ Cardinality(open_withdrawn) <= 1 /\ Cardinality(open_used) <= 1 /\ Cardinality(release_owed) <= 1 /\ Cardinality(image) <= 1
DeepStateConstraint == /\ model_step_count <= 8 /\ Cardinality(DOMAIN row_slot) <= 2 /\ Cardinality(DOMAIN row_kind) <= 2 /\ Cardinality(DOMAIN row_mob) <= 2 /\ Cardinality(DOMAIN row_incarnation) <= 2 /\ Cardinality(DOMAIN row_authority) <= 2 /\ Cardinality(DOMAIN row_generation) <= 2 /\ Cardinality(declared_set) <= 2 /\ Cardinality(grant_rows) <= 2 /\ Cardinality(succession_rows) <= 2 /\ Cardinality(DOMAIN slot_row) <= 2 /\ Cardinality(used_rows) <= 2 /\ Cardinality(open_declared) <= 2 /\ Cardinality(open_withdrawn) <= 2 /\ Cardinality(open_used) <= 2 /\ Cardinality(release_owed) <= 2 /\ Cardinality(image) <= 2

Spec == Init /\ [][Next]_vars

THEOREM Spec => []a_row_is_whole
THEOREM Spec => []a_row_stands_in_one_place
THEOREM Spec => []one_row_for_a_slot
THEOREM Spec => []a_row_is_counted_under_its_kind
THEOREM Spec => []generations_stand_within_the_revision
THEOREM Spec => []a_record_does_not_go_back
THEOREM Spec => []rows_are_open_only_under_a_write
THEOREM Spec => []a_write_changes_rows_of_the_record
THEOREM Spec => []the_image_is_the_record_without_its_open_rows
THEOREM Spec => []no_image_while_the_record_is_not_read
THEOREM Spec => []a_candidate_changes_nothing
THEOREM Spec => []no_speaking_is_held_over_a_read
THEOREM Spec => []no_row_without_a_read_record
THEOREM Spec => []a_use_is_recorded_once
THEOREM Spec => []no_image_states_a_row_whose_release_is_owed

=============================================================================
