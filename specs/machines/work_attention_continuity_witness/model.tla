---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkAttentionContinuityWitnessMachine.

CONSTANTS AttentionAttemptBindingValues, AttentionLedgerIdentityValues, AttentionWitnessConditionValues, AttentionWitnessStartSettlementValues, BooleanValues, NatValues

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

AttentionAttemptBindingValuesCi == {"alpha", "beta"}
AttentionLedgerIdentityValuesCi == {"alpha", "beta"}

AttentionAttemptBindingValuesDeep == {"alpha", "beta"}
AttentionLedgerIdentityValuesDeep == {"alpha", "beta"}

OptionAttentionAttemptBindingValues == {None} \cup {Some(x) : x \in AttentionAttemptBindingValues}
OptionAttentionLedgerIdentityValues == {None} \cup {Some(x) : x \in AttentionLedgerIdentityValues}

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

VARIABLES phase, model_step_count, store_identity, epoch, starts, resolutions, resolutions_intended, pending_start, pending_start_count

vars == << phase, model_step_count, store_identity, epoch, starts, resolutions, resolutions_intended, pending_start, pending_start_count >>

pending_start_is_not_recorded(row_known, row_starts, arg_pending_start_count, arg_starts, ledger_starts) == (IF (arg_starts = ledger_starts) THEN (IF (row_known = FALSE) THEN TRUE ELSE (row_starts < arg_pending_start_count)) ELSE FALSE)
pending_start_is_recorded(row_known, row_starts, arg_pending_start_count, arg_starts, ledger_starts) == (IF (row_known = TRUE) THEN ((row_starts = arg_pending_start_count) /\ ((arg_starts + 1) = ledger_starts)) ELSE FALSE)
witness_at_zero(arg_epoch, arg_starts, arg_resolutions_intended, arg_pending_start_count) == (IF (arg_epoch = 1) THEN ((arg_starts = 0) /\ (arg_resolutions_intended = 0) /\ (arg_pending_start_count = 0)) ELSE FALSE)

Init ==
    /\ phase = "Absent"
    /\ model_step_count = 0
    /\ store_identity = None
    /\ epoch = 0
    /\ starts = 0
    /\ resolutions = 0
    /\ resolutions_intended = 0
    /\ pending_start = None
    /\ pending_start_count = 0

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_264f78cba054302b == UNCHANGED << starts, resolutions, resolutions_intended, pending_start, pending_start_count >>
UnchangedFrame_29a41818102e3a7e == UNCHANGED << store_identity, epoch, starts, resolutions, resolutions_intended >>
UnchangedFrame_717c9bb01368e77a == UNCHANGED << epoch, starts, resolutions, resolutions_intended, pending_start, pending_start_count >>
UnchangedFrame_74c3612ceaf95983 == UNCHANGED << store_identity, epoch, starts, resolutions, pending_start, pending_start_count >>
UnchangedFrame_801fe8adcdcac883 == UNCHANGED << store_identity, epoch, starts, resolutions_intended, pending_start, pending_start_count >>
UnchangedFrame_9716235f0d2bf26a == UNCHANGED << store_identity, epoch, starts, resolutions, resolutions_intended, pending_start, pending_start_count >>
UnchangedFrame_dddfee68c9ea74fb == UNCHANGED << store_identity, epoch, resolutions, resolutions_intended >>

EnrollNew(arg_store_identity) ==
    /\ phase = "Absent"
    /\ (arg_store_identity # None)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ store_identity' = arg_store_identity
    /\ epoch' = 1
    /\ UnchangedFrame_264f78cba054302b


EnrollOverACutCreation(arg_store_identity) ==
    /\ phase = "Seated"
    /\ (arg_store_identity # None)
    /\ witness_at_zero(epoch, starts, resolutions_intended, pending_start_count)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ store_identity' = arg_store_identity
    /\ UnchangedFrame_717c9bb01368e77a


ReseatWhereNoWitnessWas(arg_store_identity, arg_epoch, arg_starts, arg_resolutions) ==
    /\ phase = "Absent"
    /\ (arg_store_identity # None)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ store_identity' = arg_store_identity
    /\ epoch' = arg_epoch
    /\ starts' = arg_starts
    /\ resolutions' = arg_resolutions
    /\ resolutions_intended' = arg_resolutions
    /\ pending_start' = None
    /\ pending_start_count' = 0


ReseatASeatedWitness(arg_store_identity, arg_epoch, arg_starts, arg_resolutions) ==
    /\ phase = "Seated"
    /\ (arg_store_identity # None)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ store_identity' = arg_store_identity
    /\ epoch' = arg_epoch
    /\ starts' = arg_starts
    /\ resolutions' = arg_resolutions
    /\ resolutions_intended' = arg_resolutions
    /\ pending_start' = None
    /\ pending_start_count' = 0


ReseatAnUnseatedWitness(arg_store_identity, arg_epoch, arg_starts, arg_resolutions) ==
    /\ phase = "Unseated"
    /\ (arg_store_identity # None)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ store_identity' = arg_store_identity
    /\ epoch' = arg_epoch
    /\ starts' = arg_starts
    /\ resolutions' = arg_resolutions
    /\ resolutions_intended' = arg_resolutions
    /\ pending_start' = None
    /\ pending_start_count' = 0


SettleStartRolledForward(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (pending_start # None)
    /\ pending_start_is_recorded(row_known, row_starts, pending_start_count, starts, ledger_starts)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ starts' = ledger_starts
    /\ pending_start' = None
    /\ pending_start_count' = 0
    /\ UnchangedFrame_dddfee68c9ea74fb


SettleStartRolledBack(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (pending_start # None)
    /\ (pending_start_is_recorded(row_known, row_starts, pending_start_count, starts, ledger_starts) = FALSE)
    /\ pending_start_is_not_recorded(row_known, row_starts, pending_start_count, starts, ledger_starts)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ pending_start' = None
    /\ pending_start_count' = 0
    /\ UnchangedFrame_29a41818102e3a7e


SettleStartLeft(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (pending_start # None)
    /\ (pending_start_is_recorded(row_known, row_starts, pending_start_count, starts, ledger_starts) = FALSE)
    /\ (pending_start_is_not_recorded(row_known, row_starts, pending_start_count, starts, ledger_starts) = FALSE)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


SettleStartNothingPending(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (pending_start = None)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


SettleStartAnotherEpoch(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch # ledger_epoch)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


SettleStartAnotherLedger(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ phase = "Seated"
    /\ (store_identity # ledger_identity)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


SettleStartNotSeatedAbsent(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


SettleStartNotSeatedUnseated(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ phase = "Unseated"
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (resolutions_intended = ledger_resolutions)
    /\ (starts = ledger_starts)
    /\ (pending_start = None)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ resolutions' = ledger_resolutions
    /\ UnchangedFrame_801fe8adcdcac883


ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (resolutions_intended = ledger_resolutions)
    /\ (starts = ledger_starts)
    /\ (pending_start # None)
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ resolutions' = ledger_resolutions
    /\ UnchangedFrame_801fe8adcdcac883


ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (ledger_resolutions < resolutions_intended)
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (resolutions_intended < ledger_resolutions)
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (resolutions_intended = ledger_resolutions)
    /\ (ledger_starts < starts)
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ resolutions' = ledger_resolutions
    /\ UnchangedFrame_801fe8adcdcac883


ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (resolutions_intended = ledger_resolutions)
    /\ (starts < ledger_starts)
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ resolutions' = ledger_resolutions
    /\ UnchangedFrame_801fe8adcdcac883


ObserveAnotherEpoch(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch # ledger_epoch)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


ObserveAnotherLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity # ledger_identity)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


ObserveUnseated(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Unseated"
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


ObserveAbsent(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


DescribeNames(ledger_identity) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (resolutions_intended = resolutions)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


DescribeAnAnnouncementOutstanding(ledger_identity) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (resolutions < resolutions_intended)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


DescribeAnotherLedgerSeated(ledger_identity) ==
    /\ phase = "Seated"
    /\ (store_identity # ledger_identity)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


DescribeAnotherLedgerUnseated(ledger_identity) ==
    /\ phase = "Unseated"
    /\ (store_identity # ledger_identity)
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


DescribeUnseated(ledger_identity) ==
    /\ phase = "Unseated"
    /\ (store_identity = ledger_identity)
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


DescribeAbsent(ledger_identity) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


IntendStartAnnounced(binding, attempt_count, ledger_starts_after) ==
    /\ phase = "Seated"
    /\ (starts < ledger_starts_after)
    /\ (pending_start = None)
    /\ (attempt_count > 0)
    /\ ((starts + 1) = ledger_starts_after)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ pending_start' = Some(binding)
    /\ pending_start_count' = attempt_count
    /\ UnchangedFrame_29a41818102e3a7e


IntendStartPutBack(binding, attempt_count, ledger_starts_after) ==
    /\ phase = "Seated"
    /\ (ledger_starts_after <= starts)
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


StartCommittedCounted(binding, attempt_count, ledger_starts_after) ==
    /\ phase = "Seated"
    /\ (pending_start = Some(binding))
    /\ (pending_start_count = attempt_count)
    /\ ((starts + 1) = ledger_starts_after)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ starts' = ledger_starts_after
    /\ pending_start' = None
    /\ pending_start_count' = 0
    /\ UnchangedFrame_dddfee68c9ea74fb


StartCommittedAlreadyCounted(binding, attempt_count, ledger_starts_after) ==
    /\ phase = "Seated"
    /\ (IF (pending_start # Some(binding)) THEN TRUE ELSE (pending_start_count # attempt_count))
    /\ (ledger_starts_after <= starts)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


StartNotCommittedWithdrawn(binding, attempt_count) ==
    /\ phase = "Seated"
    /\ (pending_start = Some(binding))
    /\ (pending_start_count = attempt_count)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ pending_start' = None
    /\ pending_start_count' = 0
    /\ UnchangedFrame_29a41818102e3a7e


StartNotCommittedNothingToWithdraw(binding, attempt_count) ==
    /\ phase = "Seated"
    /\ (IF (pending_start # Some(binding)) THEN TRUE ELSE (pending_start_count # attempt_count))
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


IntendResolutionAnnounced(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (resolutions_intended < ledger_resolutions_after)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ resolutions_intended' = ledger_resolutions_after
    /\ UnchangedFrame_74c3612ceaf95983


IntendResolutionPutBack(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (ledger_resolutions_after <= resolutions_intended)
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


IntendResolutionPassedByAbsent(ledger_resolutions_after) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


IntendResolutionPassedByUnseated(ledger_resolutions_after) ==
    /\ phase = "Unseated"
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


ResolutionCommittedCounted(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (resolutions < ledger_resolutions_after)
    /\ (ledger_resolutions_after <= resolutions_intended)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ resolutions' = ledger_resolutions_after
    /\ UnchangedFrame_801fe8adcdcac883


ResolutionCommittedRefusedAsNeverAnnounced(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (resolutions < ledger_resolutions_after)
    /\ (resolutions_intended < ledger_resolutions_after)
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


ResolutionCommittedAlreadyCounted(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (ledger_resolutions_after <= resolutions)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


ResolutionCommittedPassedByAbsent(ledger_resolutions_after) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


ResolutionCommittedPassedByUnseated(ledger_resolutions_after) ==
    /\ phase = "Unseated"
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


ResolutionNotCommittedWithdrawn(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (resolutions_intended = ledger_resolutions_after)
    /\ (resolutions < ledger_resolutions_after)
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ resolutions_intended' = (ledger_resolutions_after - 1)
    /\ UnchangedFrame_74c3612ceaf95983


ResolutionNotCommittedNothingToWithdraw(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (IF (resolutions_intended # ledger_resolutions_after) THEN TRUE ELSE (ledger_resolutions_after <= resolutions))
    /\ phase' = "Seated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


ResolutionNotCommittedPassedByAbsent(ledger_resolutions_after) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


ResolutionNotCommittedPassedByUnseated(ledger_resolutions_after) ==
    /\ phase = "Unseated"
    /\ phase' = "Unseated"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9716235f0d2bf26a


Next ==
    \/ (phase = "Absent") /\ \E arg_store_identity \in OptionAttentionLedgerIdentityValues : EnrollNew(arg_store_identity)
    \/ (phase = "Seated") /\ \E arg_store_identity \in OptionAttentionLedgerIdentityValues : EnrollOverACutCreation(arg_store_identity)
    \/ (phase = "Absent") /\ \E arg_store_identity \in OptionAttentionLedgerIdentityValues : \E arg_epoch \in 0..2 : \E arg_starts \in 0..2 : \E arg_resolutions \in 0..2 : ReseatWhereNoWitnessWas(arg_store_identity, arg_epoch, arg_starts, arg_resolutions)
    \/ (phase = "Seated") /\ \E arg_store_identity \in OptionAttentionLedgerIdentityValues : \E arg_epoch \in 0..2 : \E arg_starts \in 0..2 : \E arg_resolutions \in 0..2 : ReseatASeatedWitness(arg_store_identity, arg_epoch, arg_starts, arg_resolutions)
    \/ (phase = "Unseated") /\ \E arg_store_identity \in OptionAttentionLedgerIdentityValues : \E arg_epoch \in 0..2 : \E arg_starts \in 0..2 : \E arg_resolutions \in 0..2 : ReseatAnUnseatedWitness(arg_store_identity, arg_epoch, arg_starts, arg_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : SettleStartRolledForward(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : SettleStartRolledBack(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : SettleStartLeft(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : SettleStartNothingPending(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : SettleStartAnotherEpoch(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : SettleStartAnotherLedger(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Absent") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : SettleStartNotSeatedAbsent(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Unseated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : SettleStartNotSeatedUnseated(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveAnotherEpoch(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveAnotherLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Unseated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveUnseated(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Absent") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : ObserveAbsent(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : DescribeNames(ledger_identity)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : DescribeAnAnnouncementOutstanding(ledger_identity)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : DescribeAnotherLedgerSeated(ledger_identity)
    \/ (phase = "Unseated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : DescribeAnotherLedgerUnseated(ledger_identity)
    \/ (phase = "Unseated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : DescribeUnseated(ledger_identity)
    \/ (phase = "Absent") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : DescribeAbsent(ledger_identity)
    \/ (phase = "Seated") /\ \E binding \in AttentionAttemptBindingValues : \E attempt_count \in 0..2 : \E ledger_starts_after \in 0..2 : IntendStartAnnounced(binding, attempt_count, ledger_starts_after)
    \/ (phase = "Seated") /\ \E binding \in AttentionAttemptBindingValues : \E attempt_count \in 0..2 : \E ledger_starts_after \in 0..2 : IntendStartPutBack(binding, attempt_count, ledger_starts_after)
    \/ (phase = "Seated") /\ \E binding \in AttentionAttemptBindingValues : \E attempt_count \in 0..2 : \E ledger_starts_after \in 0..2 : StartCommittedCounted(binding, attempt_count, ledger_starts_after)
    \/ (phase = "Seated") /\ \E binding \in AttentionAttemptBindingValues : \E attempt_count \in 0..2 : \E ledger_starts_after \in 0..2 : StartCommittedAlreadyCounted(binding, attempt_count, ledger_starts_after)
    \/ (phase = "Seated") /\ \E binding \in AttentionAttemptBindingValues : \E attempt_count \in 0..2 : StartNotCommittedWithdrawn(binding, attempt_count)
    \/ (phase = "Seated") /\ \E binding \in AttentionAttemptBindingValues : \E attempt_count \in 0..2 : StartNotCommittedNothingToWithdraw(binding, attempt_count)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : IntendResolutionAnnounced(ledger_resolutions_after)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : IntendResolutionPutBack(ledger_resolutions_after)
    \/ (phase = "Absent") /\ \E ledger_resolutions_after \in 0..2 : IntendResolutionPassedByAbsent(ledger_resolutions_after)
    \/ (phase = "Unseated") /\ \E ledger_resolutions_after \in 0..2 : IntendResolutionPassedByUnseated(ledger_resolutions_after)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : ResolutionCommittedCounted(ledger_resolutions_after)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : ResolutionCommittedRefusedAsNeverAnnounced(ledger_resolutions_after)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : ResolutionCommittedAlreadyCounted(ledger_resolutions_after)
    \/ (phase = "Absent") /\ \E ledger_resolutions_after \in 0..2 : ResolutionCommittedPassedByAbsent(ledger_resolutions_after)
    \/ (phase = "Unseated") /\ \E ledger_resolutions_after \in 0..2 : ResolutionCommittedPassedByUnseated(ledger_resolutions_after)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : ResolutionNotCommittedWithdrawn(ledger_resolutions_after)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : ResolutionNotCommittedNothingToWithdraw(ledger_resolutions_after)
    \/ (phase = "Absent") /\ \E ledger_resolutions_after \in 0..2 : ResolutionNotCommittedPassedByAbsent(ledger_resolutions_after)
    \/ (phase = "Unseated") /\ \E ledger_resolutions_after \in 0..2 : ResolutionNotCommittedPassedByUnseated(ledger_resolutions_after)

absent_holds_nothing == (IF (phase # "Absent") THEN TRUE ELSE ((store_identity = None) /\ (epoch = 0) /\ (starts = 0) /\ (resolutions = 0) /\ (resolutions_intended = 0) /\ (pending_start = None) /\ (pending_start_count = 0)))
written_witness_names_a_ledger == (IF (phase = "Absent") THEN TRUE ELSE (store_identity # None))
announced_resolutions_cover_the_counted == (resolutions <= resolutions_intended)
pending_start_names_a_start == (IF ((pending_start = None) /\ (pending_start_count = 0)) THEN TRUE ELSE ((pending_start # None) /\ (pending_start_count > 0)))

CiStateConstraint == /\ model_step_count <= 4
DeepStateConstraint == /\ model_step_count <= 8

Spec == Init /\ [][Next]_vars

THEOREM Spec => []absent_holds_nothing
THEOREM Spec => []written_witness_names_a_ledger
THEOREM Spec => []announced_resolutions_cover_the_counted
THEOREM Spec => []pending_start_names_a_start

=============================================================================
