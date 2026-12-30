---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for FileUploadLifecycleMachine.

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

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

VARIABLES phase, model_step_count

vars == << phase, model_step_count >>

Init ==
    /\ phase = "New"
    /\ model_step_count = 0

BeginUpload ==
    /\ phase = "New"
    /\ phase' = "Staging"
    /\ model_step_count' = model_step_count + 1


ReplayReservationStaging ==
    /\ phase = "Staging"
    /\ phase' = "Staging"
    /\ model_step_count' = model_step_count + 1


ReplayReservationVerifying ==
    /\ phase = "Verifying"
    /\ phase' = "Verifying"
    /\ model_step_count' = model_step_count + 1


ReplayReservationCommitted ==
    /\ phase = "Committed"
    /\ phase' = "Committed"
    /\ model_step_count' = model_step_count + 1


ReplayReservationCancelled ==
    /\ phase = "Cancelled"
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1


ReplayReservationExpired ==
    /\ phase = "Expired"
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1


ReplayReservationDeleted ==
    /\ phase = "Deleted"
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1


AppendChunk ==
    /\ phase = "Staging"
    /\ phase' = "Staging"
    /\ model_step_count' = model_step_count + 1


RestartUpload ==
    /\ phase = "Staging"
    /\ phase' = "Staging"
    /\ model_step_count' = model_step_count + 1


BeginVerification ==
    /\ phase = "Staging"
    /\ phase' = "Verifying"
    /\ model_step_count' = model_step_count + 1


ResumeVerification ==
    /\ phase = "Verifying"
    /\ phase' = "Verifying"
    /\ model_step_count' = model_step_count + 1


PublishRevision ==
    /\ phase = "Verifying"
    /\ phase' = "Committed"
    /\ model_step_count' = model_step_count + 1


ReplayReceipt ==
    /\ phase = "Committed"
    /\ phase' = "Committed"
    /\ model_step_count' = model_step_count + 1


CancelStaging ==
    /\ phase = "Staging"
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1


CancelVerifying ==
    /\ phase = "Verifying"
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1


ReplayCancellation ==
    /\ phase = "Cancelled"
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1


RejectVerification ==
    /\ phase = "Verifying"
    /\ phase' = "Cancelled"
    /\ model_step_count' = model_step_count + 1


ExpireStaging ==
    /\ phase = "Staging"
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1


ExpireVerifying ==
    /\ phase = "Verifying"
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1


ExpireCommitted ==
    /\ phase = "Committed"
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1


DeleteRevision ==
    /\ phase = "Committed"
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1


Next ==
    \/ BeginUpload
    \/ ReplayReservationStaging
    \/ ReplayReservationVerifying
    \/ ReplayReservationCommitted
    \/ ReplayReservationCancelled
    \/ ReplayReservationExpired
    \/ ReplayReservationDeleted
    \/ AppendChunk
    \/ RestartUpload
    \/ BeginVerification
    \/ ResumeVerification
    \/ PublishRevision
    \/ ReplayReceipt
    \/ CancelStaging
    \/ CancelVerifying
    \/ ReplayCancellation
    \/ RejectVerification
    \/ ExpireStaging
    \/ ExpireVerifying
    \/ ExpireCommitted
    \/ DeleteRevision


CiStateConstraint == /\ model_step_count <= 5
DeepStateConstraint == /\ model_step_count <= 8

Spec == Init /\ [][Next]_vars


=============================================================================
