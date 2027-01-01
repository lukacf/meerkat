---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CheckDeliveryAddress " \o IF ((0..2) # {} /\ (OptionStringValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CheckDeliveryRecipientRoute " \o IF ((0..2) # {} /\ (OptionStringValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:BindDeliveryRecipients " \o IF ((0..2) # {} /\ (MapStringStringValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SettleDeliveryRecipient " \o IF ((0..2) # {} /\ (DeliveryRecipientOutcomeValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:FinishDeliveryRecipients " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CommitDelivery " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:MarkDeliveryApplied " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AcknowledgeDelivery " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AdvanceAcknowledgedPrefix " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SettleRefusedDelivery " \o IF ((0..2) # {} /\ (DeliveryRefusalReasonValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyDeliveryStatus " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_CommitNewDelivery(delivery_id, source_sequence) ==
    /\ phase = "Active"
    /\ (((delivery_id \in delivery_ids) = FALSE) /\ (source_sequence > 0) /\ (next_sequence < RustU64Max))

GuardEnabled_ReuseCommittedDelivery(delivery_id, source_sequence) ==
    /\ phase = "Active"
    /\ ((IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_source_sequences)) /\ ((delivery_id \in delivery_ids) /\ ((delivery_source_sequences)[delivery_id] = source_sequence)))

GuardEnabled_RejectSourceSequenceConflict(delivery_id, source_sequence) ==
    /\ phase = "Active"
    /\ ((IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_source_sequences)) /\ ((delivery_id \in delivery_ids) /\ ((delivery_source_sequences)[delivery_id] # source_sequence)))

GuardEnabled_ApplyNextDelivery(delivery_id, delivery_sequence) ==
    /\ phase = "Active"
    /\ ((IF ~(((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE)) THEN TRUE ELSE (IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences))) /\ (((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE) /\ (delivery_id \in delivery_ids) /\ ((delivery_sequences)[delivery_id] = delivery_sequence) /\ (delivery_sequence > applied_cursor) /\ ((delivery_sequence - 1) = applied_cursor)))

GuardEnabled_ObserveAlreadyAppliedDelivery(delivery_id, delivery_sequence) ==
    /\ phase = "Active"
    /\ ((IF ~(((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE)) THEN TRUE ELSE (IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences))) /\ (((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE) /\ (delivery_id \in delivery_ids) /\ ((delivery_sequences)[delivery_id] = delivery_sequence) /\ (delivery_sequence <= applied_cursor) /\ ((delivery_id \in DOMAIN refused_deliveries) = FALSE)))

GuardEnabled_AcknowledgeNextDelivery(delivery_id, delivery_sequence) ==
    /\ phase = "Active"
    /\ ((IF ~(((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE)) THEN TRUE ELSE (IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences))) /\ (((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE) /\ (delivery_id \in delivery_ids) /\ ((delivery_sequences)[delivery_id] = delivery_sequence) /\ (delivery_sequence > applied_cursor) /\ ((delivery_sequence - 1) = applied_cursor)))

GuardEnabled_AcknowledgeAheadOfCursor(delivery_id, delivery_sequence) ==
    /\ phase = "Active"
    /\ ((IF ~(((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE)) THEN TRUE ELSE (IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences))) /\ (((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE) /\ (delivery_id \in delivery_ids) /\ ((delivery_sequences)[delivery_id] = delivery_sequence) /\ (delivery_sequence > applied_cursor) /\ ((delivery_sequence - 1) > applied_cursor)))

GuardEnabled_ObserveAlreadyAppliedAcknowledgement(delivery_id, delivery_sequence) ==
    /\ phase = "Active"
    /\ ((IF ~(((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE)) THEN TRUE ELSE (IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences))) /\ (((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE) /\ (delivery_id \in delivery_ids) /\ ((delivery_sequences)[delivery_id] = delivery_sequence) /\ (delivery_sequence <= applied_cursor) /\ ((delivery_id \in DOMAIN refused_deliveries) = FALSE)))

GuardEnabled_AdvanceOverAcknowledgedDelivery ==
    /\ phase = "Active"
    /\ ((applied_cursor < next_sequence) /\ ((applied_cursor + 1) \in acknowledged_sequences))

GuardEnabled_AdvanceAcknowledgedPrefixNothingParked ==
    /\ phase = "Active"
    /\ (IF (applied_cursor >= next_sequence) THEN TRUE ELSE ~(((applied_cursor + 1) \in acknowledged_sequences)))

GuardEnabled_SettleRefusedDeliveryAtCursor(delivery_id, delivery_sequence) ==
    /\ phase = "Active"
    /\ ((IF ~(((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE)) THEN TRUE ELSE (IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences))) /\ (((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE) /\ (delivery_id \in delivery_ids) /\ ((delivery_sequences)[delivery_id] = delivery_sequence) /\ (delivery_sequence > applied_cursor) /\ ((delivery_sequence - 1) = applied_cursor) /\ ((delivery_sequence \in acknowledged_sequences) = FALSE)))

GuardEnabled_ObserveAlreadyRefusedDelivery(delivery_id, delivery_sequence, reason) ==
    /\ phase = "Active"
    /\ ((IF ~(((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE)) THEN TRUE ELSE (IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE ((delivery_id \in DOMAIN delivery_sequences) /\ (IF ~(((delivery_sequences)[delivery_id] = delivery_sequence)) THEN TRUE ELSE (IF ~((delivery_id \in DOMAIN refused_deliveries)) THEN TRUE ELSE (delivery_id \in DOMAIN refused_deliveries)))))) /\ (((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE) /\ (delivery_id \in delivery_ids) /\ ((delivery_sequences)[delivery_id] = delivery_sequence) /\ (delivery_id \in DOMAIN refused_deliveries) /\ ((refused_deliveries)[delivery_id] = reason)))

GuardEnabled_ClassifyNotCommitted(delivery_id) ==
    /\ phase = "Active"
    /\ ((delivery_id \in delivery_ids) = FALSE)

GuardEnabled_ClassifyRefused(delivery_id) ==
    /\ phase = "Active"
    /\ ((IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (IF (delivery_id \in DOMAIN refused_deliveries) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences))) /\ ((delivery_id \in delivery_ids) /\ (IF (delivery_id \in DOMAIN refused_deliveries) THEN TRUE ELSE (((delivery_sequences)[delivery_id] <= applied_cursor) /\ (IF ((IF (delivery_id \in DOMAIN recipient_group_outcomes) THEN Some((IF delivery_id \in DOMAIN recipient_group_outcomes THEN recipient_group_outcomes[delivery_id] ELSE "None")) ELSE None) = Some("AllRefused")) THEN TRUE ELSE ((IF (delivery_id \in DOMAIN recipient_group_outcomes) THEN Some((IF delivery_id \in DOMAIN recipient_group_outcomes THEN recipient_group_outcomes[delivery_id] ELSE "None")) ELSE None) = Some("AllAuthorizationUnavailable")))))))

GuardEnabled_ClassifyApplied(delivery_id) ==
    /\ phase = "Active"
    /\ ((IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (IF ~(((delivery_id \in DOMAIN refused_deliveries) = FALSE)) THEN TRUE ELSE (IF ~((IF ((delivery_id \in DOMAIN recipient_group_outcomes) = FALSE) THEN TRUE ELSE ((IF (delivery_id \in DOMAIN recipient_group_outcomes) THEN Some((IF delivery_id \in DOMAIN recipient_group_outcomes THEN recipient_group_outcomes[delivery_id] ELSE "None")) ELSE None) = Some("AllApplied")))) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences)))) /\ ((delivery_id \in delivery_ids) /\ ((delivery_id \in DOMAIN refused_deliveries) = FALSE) /\ (IF ((delivery_id \in DOMAIN recipient_group_outcomes) = FALSE) THEN TRUE ELSE ((IF (delivery_id \in DOMAIN recipient_group_outcomes) THEN Some((IF delivery_id \in DOMAIN recipient_group_outcomes THEN recipient_group_outcomes[delivery_id] ELSE "None")) ELSE None) = Some("AllApplied"))) /\ ((delivery_sequences)[delivery_id] <= applied_cursor)))

GuardEnabled_ClassifyAcknowledgedAhead(delivery_id) ==
    /\ phase = "Active"
    /\ ((IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (IF ~(((delivery_id \in DOMAIN refused_deliveries) = FALSE)) THEN TRUE ELSE ((IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences)) /\ (IF ~((((delivery_id \in delivery_ids) /\ ((delivery_sequences)[delivery_id] <= applied_cursor)) = FALSE)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences))))) /\ ((delivery_id \in delivery_ids) /\ ((delivery_id \in DOMAIN refused_deliveries) = FALSE) /\ (((delivery_id \in delivery_ids) /\ ((delivery_sequences)[delivery_id] <= applied_cursor)) = FALSE) /\ ((delivery_sequences)[delivery_id] \in acknowledged_sequences)))

GuardEnabled_ClassifyPending(delivery_id) ==
    /\ phase = "Active"
    /\ ((IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (IF ~(((delivery_id \in DOMAIN refused_deliveries) = FALSE)) THEN TRUE ELSE ((IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences)) /\ (IF ~((((delivery_id \in delivery_ids) /\ ((delivery_sequences)[delivery_id] <= applied_cursor)) = FALSE)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences))))) /\ ((delivery_id \in delivery_ids) /\ ((delivery_id \in DOMAIN refused_deliveries) = FALSE) /\ (((delivery_id \in delivery_ids) /\ ((delivery_sequences)[delivery_id] <= applied_cursor)) = FALSE) /\ (((delivery_sequences)[delivery_id] \in acknowledged_sequences) = FALSE)))

GuardEnabled_ClassifyMixed(delivery_id) ==
    /\ phase = "Active"
    /\ ((IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (IF ~(((delivery_id \in DOMAIN refused_deliveries) = FALSE)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences))) /\ ((delivery_id \in delivery_ids) /\ ((delivery_id \in DOMAIN refused_deliveries) = FALSE) /\ ((delivery_sequences)[delivery_id] <= applied_cursor) /\ ((IF (delivery_id \in DOMAIN recipient_group_outcomes) THEN Some((IF delivery_id \in DOMAIN recipient_group_outcomes THEN recipient_group_outcomes[delivery_id] ELSE "None")) ELSE None) = Some("Mixed"))))

GuardEnabled_PrepareDeliveryAddress(delivery_id, delivery_sequence, address_session, current_session) ==
    /\ phase = "Active"
    /\ (((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence)) /\ (address_session = Some(current_session)))

GuardEnabled_HoldDeliveryAddress(delivery_id, delivery_sequence, address_session, current_session) ==
    /\ phase = "Active"
    /\ (((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence)) /\ (address_session # Some(current_session)))

GuardEnabled_AdmitDeliveryRecipientRoute(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding) ==
    /\ phase = "Active"
    /\ ((IF ~(((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence))) THEN TRUE ELSE (IF ~((delivery_sequence > applied_cursor)) THEN TRUE ELSE (IF ~(((delivery_sequence - 1) = applied_cursor)) THEN TRUE ELSE (IF ~((delivery_id \in DOMAIN delivery_recipient_bindings)) THEN TRUE ELSE ((delivery_id \in DOMAIN delivery_recipient_bindings) /\ (IF ~(((IF (recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id]) THEN Some((IF recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id] THEN (delivery_recipient_bindings)[delivery_id][recipient_id] ELSE None)) ELSE None) = Some(target_binding))) THEN TRUE ELSE (delivery_id \in DOMAIN recipient_outcomes))))))) /\ (((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence)) /\ (delivery_sequence > applied_cursor) /\ ((delivery_sequence - 1) = applied_cursor) /\ (delivery_id \in DOMAIN delivery_recipient_bindings) /\ ((IF (recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id]) THEN Some((IF recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id] THEN (delivery_recipient_bindings)[delivery_id][recipient_id] ELSE None)) ELSE None) = Some(target_binding)) /\ ((recipient_id \in DOMAIN (recipient_outcomes)[delivery_id]) = FALSE) /\ (legacy_binding # Some(target_binding)) /\ (target_binding = routed_binding) /\ (routed_binding = current_binding)))

GuardEnabled_HoldLegacyDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding) ==
    /\ phase = "Active"
    /\ ((IF ~(((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence))) THEN TRUE ELSE (IF ~((delivery_sequence > applied_cursor)) THEN TRUE ELSE (IF ~(((delivery_sequence - 1) = applied_cursor)) THEN TRUE ELSE (IF ~((delivery_id \in DOMAIN delivery_recipient_bindings)) THEN TRUE ELSE ((delivery_id \in DOMAIN delivery_recipient_bindings) /\ (IF ~(((IF (recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id]) THEN Some((IF recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id] THEN (delivery_recipient_bindings)[delivery_id][recipient_id] ELSE None)) ELSE None) = Some(target_binding))) THEN TRUE ELSE (delivery_id \in DOMAIN recipient_outcomes))))))) /\ (((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence)) /\ (delivery_sequence > applied_cursor) /\ ((delivery_sequence - 1) = applied_cursor) /\ (delivery_id \in DOMAIN delivery_recipient_bindings) /\ ((IF (recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id]) THEN Some((IF recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id] THEN (delivery_recipient_bindings)[delivery_id][recipient_id] ELSE None)) ELSE None) = Some(target_binding)) /\ ((recipient_id \in DOMAIN (recipient_outcomes)[delivery_id]) = FALSE) /\ (legacy_binding = Some(target_binding))))

GuardEnabled_HoldRepointedDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding) ==
    /\ phase = "Active"
    /\ ((IF ~(((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence))) THEN TRUE ELSE (IF ~((delivery_sequence > applied_cursor)) THEN TRUE ELSE (IF ~(((delivery_sequence - 1) = applied_cursor)) THEN TRUE ELSE (IF ~((delivery_id \in DOMAIN delivery_recipient_bindings)) THEN TRUE ELSE ((delivery_id \in DOMAIN delivery_recipient_bindings) /\ (IF ~(((IF (recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id]) THEN Some((IF recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id] THEN (delivery_recipient_bindings)[delivery_id][recipient_id] ELSE None)) ELSE None) = Some(target_binding))) THEN TRUE ELSE (delivery_id \in DOMAIN recipient_outcomes))))))) /\ (((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence)) /\ (delivery_sequence > applied_cursor) /\ ((delivery_sequence - 1) = applied_cursor) /\ (delivery_id \in DOMAIN delivery_recipient_bindings) /\ ((IF (recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id]) THEN Some((IF recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id] THEN (delivery_recipient_bindings)[delivery_id][recipient_id] ELSE None)) ELSE None) = Some(target_binding)) /\ ((recipient_id \in DOMAIN (recipient_outcomes)[delivery_id]) = FALSE) /\ (legacy_binding # Some(target_binding)) /\ (IF (target_binding # routed_binding) THEN TRUE ELSE (routed_binding # current_binding))))

GuardEnabled_BindNewDeliveryRecipients(delivery_id, delivery_sequence) ==
    /\ phase = "Active"
    /\ ((IF ~((delivery_id \in delivery_ids)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_sequences)) /\ ((delivery_id \in delivery_ids) /\ ((delivery_sequences)[delivery_id] = delivery_sequence) /\ (delivery_sequence > applied_cursor) /\ ((delivery_sequence - 1) = applied_cursor) /\ ((delivery_sequence \in acknowledged_sequences) = FALSE) /\ ((delivery_id \in DOMAIN delivery_recipient_bindings) = FALSE)))

GuardEnabled_ObserveBoundDeliveryRecipients(delivery_id, delivery_sequence, recipients) ==
    /\ phase = "Active"
    /\ (((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence)) /\ (delivery_id \in DOMAIN delivery_recipient_bindings) /\ ((IF (delivery_id \in DOMAIN delivery_recipient_bindings) THEN Some((IF delivery_id \in DOMAIN delivery_recipient_bindings THEN delivery_recipient_bindings[delivery_id] ELSE [x \in {} |-> None])) ELSE None) = Some(recipients)))

GuardEnabled_SettlePendingDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding) ==
    /\ phase = "Active"
    /\ ((IF ~(((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence))) THEN TRUE ELSE (IF ~((delivery_sequence > applied_cursor)) THEN TRUE ELSE (IF ~(((delivery_sequence - 1) = applied_cursor)) THEN TRUE ELSE (IF ~((delivery_id \in DOMAIN delivery_recipient_bindings)) THEN TRUE ELSE ((delivery_id \in DOMAIN delivery_recipient_bindings) /\ (IF ~(((IF (recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id]) THEN Some((IF recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id] THEN (delivery_recipient_bindings)[delivery_id][recipient_id] ELSE None)) ELSE None) = Some(target_binding))) THEN TRUE ELSE (delivery_id \in DOMAIN recipient_outcomes))))))) /\ (((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence)) /\ (delivery_sequence > applied_cursor) /\ ((delivery_sequence - 1) = applied_cursor) /\ (delivery_id \in DOMAIN delivery_recipient_bindings) /\ ((IF (recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id]) THEN Some((IF recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id] THEN (delivery_recipient_bindings)[delivery_id][recipient_id] ELSE None)) ELSE None) = Some(target_binding)) /\ ((recipient_id \in DOMAIN (recipient_outcomes)[delivery_id]) = FALSE)))

GuardEnabled_ObserveSettledDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, outcome) ==
    /\ phase = "Active"
    /\ ((IF ~(((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence))) THEN TRUE ELSE (IF ~((delivery_id \in DOMAIN delivery_recipient_bindings)) THEN TRUE ELSE ((delivery_id \in DOMAIN delivery_recipient_bindings) /\ (IF ~(((IF (recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id]) THEN Some((IF recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id] THEN (delivery_recipient_bindings)[delivery_id][recipient_id] ELSE None)) ELSE None) = Some(target_binding))) THEN TRUE ELSE (delivery_id \in DOMAIN recipient_outcomes))))) /\ (((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence)) /\ (delivery_id \in DOMAIN delivery_recipient_bindings) /\ ((IF (recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id]) THEN Some((IF recipient_id \in DOMAIN (delivery_recipient_bindings)[delivery_id] THEN (delivery_recipient_bindings)[delivery_id][recipient_id] ELSE None)) ELSE None) = Some(target_binding)) /\ ((IF (recipient_id \in DOMAIN (recipient_outcomes)[delivery_id]) THEN Some((IF recipient_id \in DOMAIN (recipient_outcomes)[delivery_id] THEN (recipient_outcomes)[delivery_id][recipient_id] ELSE None)) ELSE None) = Some(outcome))))

GuardEnabled_FinishSettledDeliveryRecipients(delivery_id, delivery_sequence) ==
    /\ phase = "Active"
    /\ ((IF ~(((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence))) THEN TRUE ELSE (IF ~((delivery_sequence > applied_cursor)) THEN TRUE ELSE (IF ~(((delivery_sequence - 1) = applied_cursor)) THEN TRUE ELSE (IF ~((delivery_id \in DOMAIN delivery_recipient_bindings)) THEN TRUE ELSE (delivery_id \in DOMAIN delivery_recipient_bindings))))) /\ (((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence)) /\ (delivery_sequence > applied_cursor) /\ ((delivery_sequence - 1) = applied_cursor) /\ (delivery_id \in DOMAIN delivery_recipient_bindings) /\ (\A recipient \in DOMAIN (delivery_recipient_bindings)[delivery_id] : (recipient \in DOMAIN (IF "value" \in DOMAIN (IF (delivery_id \in DOMAIN recipient_outcomes) THEN Some((IF delivery_id \in DOMAIN recipient_outcomes THEN recipient_outcomes[delivery_id] ELSE [x \in {} |-> None])) ELSE None) THEN (IF (delivery_id \in DOMAIN recipient_outcomes) THEN Some((IF delivery_id \in DOMAIN recipient_outcomes THEN recipient_outcomes[delivery_id] ELSE [x \in {} |-> None])) ELSE None)["value"] ELSE None)))))

GuardEnabled_ObserveFinishedDeliveryRecipients(delivery_id, delivery_sequence) ==
    /\ phase = "Active"
    /\ (((IF (delivery_id \in DOMAIN delivery_sequences) THEN Some((IF delivery_id \in DOMAIN delivery_sequences THEN delivery_sequences[delivery_id] ELSE 0)) ELSE None) = Some(delivery_sequence)) /\ (delivery_id \in DOMAIN recipient_group_outcomes))

Checked_CommitNewDelivery(delivery_id, source_sequence) ==
    /\ GuardEnabled_CommitNewDelivery(delivery_id, source_sequence)
    /\ IF ((GuardEnabled_ReuseCommittedDelivery(delivery_id, source_sequence)) \/ (GuardEnabled_RejectSourceSequenceConflict(delivery_id, source_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CommitNewDelivery(delivery_id, source_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ReuseCommittedDelivery(delivery_id, source_sequence) ==
    /\ GuardEnabled_ReuseCommittedDelivery(delivery_id, source_sequence)
    /\ IF ((GuardEnabled_CommitNewDelivery(delivery_id, source_sequence)) \/ (GuardEnabled_RejectSourceSequenceConflict(delivery_id, source_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReuseCommittedDelivery(delivery_id, source_sequence)
            /\ ambiguous_transition' = FALSE

Checked_RejectSourceSequenceConflict(delivery_id, source_sequence) ==
    /\ GuardEnabled_RejectSourceSequenceConflict(delivery_id, source_sequence)
    /\ IF ((GuardEnabled_CommitNewDelivery(delivery_id, source_sequence)) \/ (GuardEnabled_ReuseCommittedDelivery(delivery_id, source_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RejectSourceSequenceConflict(delivery_id, source_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplyNextDelivery(delivery_id, delivery_sequence) ==
    /\ GuardEnabled_ApplyNextDelivery(delivery_id, delivery_sequence)
    /\ IF ((GuardEnabled_ObserveAlreadyAppliedDelivery(delivery_id, delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyNextDelivery(delivery_id, delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveAlreadyAppliedDelivery(delivery_id, delivery_sequence) ==
    /\ GuardEnabled_ObserveAlreadyAppliedDelivery(delivery_id, delivery_sequence)
    /\ IF ((GuardEnabled_ApplyNextDelivery(delivery_id, delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveAlreadyAppliedDelivery(delivery_id, delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeNextDelivery(delivery_id, delivery_sequence) ==
    /\ GuardEnabled_AcknowledgeNextDelivery(delivery_id, delivery_sequence)
    /\ IF ((GuardEnabled_AcknowledgeAheadOfCursor(delivery_id, delivery_sequence)) \/ (GuardEnabled_ObserveAlreadyAppliedAcknowledgement(delivery_id, delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeNextDelivery(delivery_id, delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_AcknowledgeAheadOfCursor(delivery_id, delivery_sequence) ==
    /\ GuardEnabled_AcknowledgeAheadOfCursor(delivery_id, delivery_sequence)
    /\ IF ((GuardEnabled_AcknowledgeNextDelivery(delivery_id, delivery_sequence)) \/ (GuardEnabled_ObserveAlreadyAppliedAcknowledgement(delivery_id, delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcknowledgeAheadOfCursor(delivery_id, delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveAlreadyAppliedAcknowledgement(delivery_id, delivery_sequence) ==
    /\ GuardEnabled_ObserveAlreadyAppliedAcknowledgement(delivery_id, delivery_sequence)
    /\ IF ((GuardEnabled_AcknowledgeNextDelivery(delivery_id, delivery_sequence)) \/ (GuardEnabled_AcknowledgeAheadOfCursor(delivery_id, delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveAlreadyAppliedAcknowledgement(delivery_id, delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_AdvanceOverAcknowledgedDelivery ==
    /\ GuardEnabled_AdvanceOverAcknowledgedDelivery
    /\ IF ((GuardEnabled_AdvanceAcknowledgedPrefixNothingParked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdvanceOverAcknowledgedDelivery
            /\ ambiguous_transition' = FALSE

Checked_AdvanceAcknowledgedPrefixNothingParked ==
    /\ GuardEnabled_AdvanceAcknowledgedPrefixNothingParked
    /\ IF ((GuardEnabled_AdvanceOverAcknowledgedDelivery))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdvanceAcknowledgedPrefixNothingParked
            /\ ambiguous_transition' = FALSE

Checked_SettleRefusedDeliveryAtCursor(delivery_id, delivery_sequence, reason) ==
    /\ GuardEnabled_SettleRefusedDeliveryAtCursor(delivery_id, delivery_sequence)
    /\ IF ((GuardEnabled_ObserveAlreadyRefusedDelivery(delivery_id, delivery_sequence, reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleRefusedDeliveryAtCursor(delivery_id, delivery_sequence, reason)
            /\ ambiguous_transition' = FALSE

Checked_ObserveAlreadyRefusedDelivery(delivery_id, delivery_sequence, reason) ==
    /\ GuardEnabled_ObserveAlreadyRefusedDelivery(delivery_id, delivery_sequence, reason)
    /\ IF ((GuardEnabled_SettleRefusedDeliveryAtCursor(delivery_id, delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveAlreadyRefusedDelivery(delivery_id, delivery_sequence, reason)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyNotCommitted(delivery_id) ==
    /\ GuardEnabled_ClassifyNotCommitted(delivery_id)
    /\ IF ((GuardEnabled_ClassifyRefused(delivery_id)) \/ (GuardEnabled_ClassifyApplied(delivery_id)) \/ (GuardEnabled_ClassifyAcknowledgedAhead(delivery_id)) \/ (GuardEnabled_ClassifyPending(delivery_id)) \/ (GuardEnabled_ClassifyMixed(delivery_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyNotCommitted(delivery_id)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyRefused(delivery_id) ==
    /\ GuardEnabled_ClassifyRefused(delivery_id)
    /\ IF ((GuardEnabled_ClassifyNotCommitted(delivery_id)) \/ (GuardEnabled_ClassifyApplied(delivery_id)) \/ (GuardEnabled_ClassifyAcknowledgedAhead(delivery_id)) \/ (GuardEnabled_ClassifyPending(delivery_id)) \/ (GuardEnabled_ClassifyMixed(delivery_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyRefused(delivery_id)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyApplied(delivery_id) ==
    /\ GuardEnabled_ClassifyApplied(delivery_id)
    /\ IF ((GuardEnabled_ClassifyNotCommitted(delivery_id)) \/ (GuardEnabled_ClassifyRefused(delivery_id)) \/ (GuardEnabled_ClassifyAcknowledgedAhead(delivery_id)) \/ (GuardEnabled_ClassifyPending(delivery_id)) \/ (GuardEnabled_ClassifyMixed(delivery_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyApplied(delivery_id)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyAcknowledgedAhead(delivery_id) ==
    /\ GuardEnabled_ClassifyAcknowledgedAhead(delivery_id)
    /\ IF ((GuardEnabled_ClassifyNotCommitted(delivery_id)) \/ (GuardEnabled_ClassifyRefused(delivery_id)) \/ (GuardEnabled_ClassifyApplied(delivery_id)) \/ (GuardEnabled_ClassifyPending(delivery_id)) \/ (GuardEnabled_ClassifyMixed(delivery_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyAcknowledgedAhead(delivery_id)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPending(delivery_id) ==
    /\ GuardEnabled_ClassifyPending(delivery_id)
    /\ IF ((GuardEnabled_ClassifyNotCommitted(delivery_id)) \/ (GuardEnabled_ClassifyRefused(delivery_id)) \/ (GuardEnabled_ClassifyApplied(delivery_id)) \/ (GuardEnabled_ClassifyAcknowledgedAhead(delivery_id)) \/ (GuardEnabled_ClassifyMixed(delivery_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPending(delivery_id)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyMixed(delivery_id) ==
    /\ GuardEnabled_ClassifyMixed(delivery_id)
    /\ IF ((GuardEnabled_ClassifyNotCommitted(delivery_id)) \/ (GuardEnabled_ClassifyRefused(delivery_id)) \/ (GuardEnabled_ClassifyApplied(delivery_id)) \/ (GuardEnabled_ClassifyAcknowledgedAhead(delivery_id)) \/ (GuardEnabled_ClassifyPending(delivery_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyMixed(delivery_id)
            /\ ambiguous_transition' = FALSE

Checked_PrepareDeliveryAddress(delivery_id, delivery_sequence, address_session, current_session) ==
    /\ GuardEnabled_PrepareDeliveryAddress(delivery_id, delivery_sequence, address_session, current_session)
    /\ IF ((GuardEnabled_HoldDeliveryAddress(delivery_id, delivery_sequence, address_session, current_session)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PrepareDeliveryAddress(delivery_id, delivery_sequence, address_session, current_session)
            /\ ambiguous_transition' = FALSE

Checked_HoldDeliveryAddress(delivery_id, delivery_sequence, address_session, current_session) ==
    /\ GuardEnabled_HoldDeliveryAddress(delivery_id, delivery_sequence, address_session, current_session)
    /\ IF ((GuardEnabled_PrepareDeliveryAddress(delivery_id, delivery_sequence, address_session, current_session)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldDeliveryAddress(delivery_id, delivery_sequence, address_session, current_session)
            /\ ambiguous_transition' = FALSE

Checked_AdmitDeliveryRecipientRoute(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding) ==
    /\ GuardEnabled_AdmitDeliveryRecipientRoute(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding)
    /\ IF ((GuardEnabled_HoldLegacyDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding)) \/ (GuardEnabled_HoldRepointedDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdmitDeliveryRecipientRoute(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding)
            /\ ambiguous_transition' = FALSE

Checked_HoldLegacyDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding) ==
    /\ GuardEnabled_HoldLegacyDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding)
    /\ IF ((GuardEnabled_AdmitDeliveryRecipientRoute(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding)) \/ (GuardEnabled_HoldRepointedDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldLegacyDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding)
            /\ ambiguous_transition' = FALSE

Checked_HoldRepointedDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding) ==
    /\ GuardEnabled_HoldRepointedDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding)
    /\ IF ((GuardEnabled_AdmitDeliveryRecipientRoute(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding)) \/ (GuardEnabled_HoldLegacyDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HoldRepointedDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding)
            /\ ambiguous_transition' = FALSE

Checked_BindNewDeliveryRecipients(delivery_id, delivery_sequence, recipients) ==
    /\ GuardEnabled_BindNewDeliveryRecipients(delivery_id, delivery_sequence)
    /\ IF ((GuardEnabled_ObserveBoundDeliveryRecipients(delivery_id, delivery_sequence, recipients)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindNewDeliveryRecipients(delivery_id, delivery_sequence, recipients)
            /\ ambiguous_transition' = FALSE

Checked_ObserveBoundDeliveryRecipients(delivery_id, delivery_sequence, recipients) ==
    /\ GuardEnabled_ObserveBoundDeliveryRecipients(delivery_id, delivery_sequence, recipients)
    /\ IF ((GuardEnabled_BindNewDeliveryRecipients(delivery_id, delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveBoundDeliveryRecipients(delivery_id, delivery_sequence, recipients)
            /\ ambiguous_transition' = FALSE

Checked_SettlePendingDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, outcome) ==
    /\ GuardEnabled_SettlePendingDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding)
    /\ IF ((GuardEnabled_ObserveSettledDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettlePendingDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, outcome)
            /\ ambiguous_transition' = FALSE

Checked_ObserveSettledDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, outcome) ==
    /\ GuardEnabled_ObserveSettledDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, outcome)
    /\ IF ((GuardEnabled_SettlePendingDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveSettledDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, outcome)
            /\ ambiguous_transition' = FALSE

Checked_FinishSettledDeliveryRecipients(delivery_id, delivery_sequence) ==
    /\ GuardEnabled_FinishSettledDeliveryRecipients(delivery_id, delivery_sequence)
    /\ IF ((GuardEnabled_ObserveFinishedDeliveryRecipients(delivery_id, delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishSettledDeliveryRecipients(delivery_id, delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveFinishedDeliveryRecipients(delivery_id, delivery_sequence) ==
    /\ GuardEnabled_ObserveFinishedDeliveryRecipients(delivery_id, delivery_sequence)
    /\ IF ((GuardEnabled_FinishSettledDeliveryRecipients(delivery_id, delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveFinishedDeliveryRecipients(delivery_id, delivery_sequence)
            /\ ambiguous_transition' = FALSE

ExclusivityNext ==
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E source_sequence \in 0..2 : Checked_CommitNewDelivery(delivery_id, source_sequence)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E source_sequence \in 0..2 : Checked_ReuseCommittedDelivery(delivery_id, source_sequence)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E source_sequence \in 0..2 : Checked_RejectSourceSequenceConflict(delivery_id, source_sequence)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : Checked_ApplyNextDelivery(delivery_id, delivery_sequence)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : Checked_ObserveAlreadyAppliedDelivery(delivery_id, delivery_sequence)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : Checked_AcknowledgeNextDelivery(delivery_id, delivery_sequence)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : Checked_AcknowledgeAheadOfCursor(delivery_id, delivery_sequence)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : Checked_ObserveAlreadyAppliedAcknowledgement(delivery_id, delivery_sequence)
    \/ Checked_AdvanceOverAcknowledgedDelivery
    \/ Checked_AdvanceAcknowledgedPrefixNothingParked
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : \E reason \in DeliveryRefusalReasonValues : Checked_SettleRefusedDeliveryAtCursor(delivery_id, delivery_sequence, reason)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : \E reason \in DeliveryRefusalReasonValues : Checked_ObserveAlreadyRefusedDelivery(delivery_id, delivery_sequence, reason)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : Checked_ClassifyNotCommitted(delivery_id)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : Checked_ClassifyRefused(delivery_id)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : Checked_ClassifyApplied(delivery_id)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : Checked_ClassifyAcknowledgedAhead(delivery_id)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : Checked_ClassifyPending(delivery_id)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : Checked_ClassifyMixed(delivery_id)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : \E address_session \in OptionStringValues : \E current_session \in StringValues : Checked_PrepareDeliveryAddress(delivery_id, delivery_sequence, address_session, current_session)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : \E address_session \in OptionStringValues : \E current_session \in StringValues : Checked_HoldDeliveryAddress(delivery_id, delivery_sequence, address_session, current_session)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : \E recipient_id \in StringValues : \E target_binding \in StringValues : \E legacy_binding \in OptionStringValues : \E routed_binding \in StringValues : \E current_binding \in StringValues : Checked_AdmitDeliveryRecipientRoute(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : \E recipient_id \in StringValues : \E target_binding \in StringValues : \E legacy_binding \in OptionStringValues : \E routed_binding \in StringValues : \E current_binding \in StringValues : Checked_HoldLegacyDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : \E recipient_id \in StringValues : \E target_binding \in StringValues : \E legacy_binding \in OptionStringValues : \E routed_binding \in StringValues : \E current_binding \in StringValues : Checked_HoldRepointedDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, legacy_binding, routed_binding, current_binding)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : \E recipients \in MapStringStringValues : Checked_BindNewDeliveryRecipients(delivery_id, delivery_sequence, recipients)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : \E recipients \in MapStringStringValues : Checked_ObserveBoundDeliveryRecipients(delivery_id, delivery_sequence, recipients)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : \E recipient_id \in StringValues : \E target_binding \in StringValues : \E outcome \in DeliveryRecipientOutcomeValues : Checked_SettlePendingDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, outcome)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : \E recipient_id \in StringValues : \E target_binding \in StringValues : \E outcome \in DeliveryRecipientOutcomeValues : Checked_ObserveSettledDeliveryRecipient(delivery_id, delivery_sequence, recipient_id, target_binding, outcome)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : Checked_FinishSettledDeliveryRecipients(delivery_id, delivery_sequence)
    \/ (phase = "Active") /\ \E delivery_id \in StringValues : \E delivery_sequence \in 0..2 : Checked_ObserveFinishedDeliveryRecipients(delivery_id, delivery_sequence)

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
