---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Enroll " \o IF ((OptionAttentionLedgerIdentityValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Reseat " \o IF ((0..2) # {} /\ (OptionAttentionLedgerIdentityValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SettleStart " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (OptionAttentionLedgerIdentityValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Observe " \o IF ((0..2) # {} /\ (OptionAttentionLedgerIdentityValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Describe " \o IF ((OptionAttentionLedgerIdentityValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:IntendStart " \o IF ((0..2) # {} /\ (AttentionAttemptBindingValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:StartCommitted " \o IF ((0..2) # {} /\ (AttentionAttemptBindingValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:StartNotCommitted " \o IF ((0..2) # {} /\ (AttentionAttemptBindingValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:IntendResolution " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolutionCommitted " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolutionNotCommitted " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_EnrollNew(arg_store_identity) ==
    /\ phase = "Absent"
    /\ (arg_store_identity # None)

GuardEnabled_EnrollOverACutCreation(arg_store_identity) ==
    /\ phase = "Seated"
    /\ (arg_store_identity # None)
    /\ witness_at_zero(epoch, starts, resolutions_intended, pending_start_count)

GuardEnabled_ReseatWhereNoWitnessWas(arg_store_identity) ==
    /\ phase = "Absent"
    /\ (arg_store_identity # None)

GuardEnabled_ReseatASeatedWitness(arg_store_identity) ==
    /\ phase = "Seated"
    /\ (arg_store_identity # None)

GuardEnabled_ReseatAnUnseatedWitness(arg_store_identity) ==
    /\ phase = "Unseated"
    /\ (arg_store_identity # None)

GuardEnabled_SettleStartRolledForward(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (pending_start # None)
    /\ pending_start_is_recorded(row_known, row_starts, pending_start_count, starts, ledger_starts)

GuardEnabled_SettleStartRolledBack(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (pending_start # None)
    /\ (pending_start_is_recorded(row_known, row_starts, pending_start_count, starts, ledger_starts) = FALSE)
    /\ pending_start_is_not_recorded(row_known, row_starts, pending_start_count, starts, ledger_starts)

GuardEnabled_SettleStartLeft(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (pending_start # None)
    /\ (pending_start_is_recorded(row_known, row_starts, pending_start_count, starts, ledger_starts) = FALSE)
    /\ (pending_start_is_not_recorded(row_known, row_starts, pending_start_count, starts, ledger_starts) = FALSE)

GuardEnabled_SettleStartNothingPending(ledger_identity, ledger_epoch) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (pending_start = None)

GuardEnabled_SettleStartAnotherEpoch(ledger_identity, ledger_epoch) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch # ledger_epoch)

GuardEnabled_SettleStartAnotherLedger(ledger_identity) ==
    /\ phase = "Seated"
    /\ (store_identity # ledger_identity)

GuardEnabled_SettleStartNotSeatedAbsent ==
    /\ phase = "Absent"

GuardEnabled_SettleStartNotSeatedUnseated ==
    /\ phase = "Unseated"

GuardEnabled_ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (resolutions_intended = ledger_resolutions)
    /\ (starts = ledger_starts)
    /\ (pending_start = None)

GuardEnabled_ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (resolutions_intended = ledger_resolutions)
    /\ (starts = ledger_starts)
    /\ (pending_start # None)

GuardEnabled_ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (ledger_resolutions < resolutions_intended)

GuardEnabled_ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (resolutions_intended < ledger_resolutions)

GuardEnabled_ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (resolutions_intended = ledger_resolutions)
    /\ (ledger_starts < starts)

GuardEnabled_ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch = ledger_epoch)
    /\ (resolutions_intended = ledger_resolutions)
    /\ (starts < ledger_starts)

GuardEnabled_ObserveAnotherEpoch(ledger_identity, ledger_epoch) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (epoch # ledger_epoch)

GuardEnabled_ObserveAnotherLedger(ledger_identity) ==
    /\ phase = "Seated"
    /\ (store_identity # ledger_identity)

GuardEnabled_ObserveUnseated ==
    /\ phase = "Unseated"

GuardEnabled_ObserveAbsent ==
    /\ phase = "Absent"

GuardEnabled_DescribeNames(ledger_identity) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (resolutions_intended = resolutions)

GuardEnabled_DescribeAnAnnouncementOutstanding(ledger_identity) ==
    /\ phase = "Seated"
    /\ (store_identity = ledger_identity)
    /\ (resolutions < resolutions_intended)

GuardEnabled_DescribeAnotherLedgerSeated(ledger_identity) ==
    /\ phase = "Seated"
    /\ (store_identity # ledger_identity)

GuardEnabled_DescribeAnotherLedgerUnseated(ledger_identity) ==
    /\ phase = "Unseated"
    /\ (store_identity # ledger_identity)

GuardEnabled_DescribeUnseated(ledger_identity) ==
    /\ phase = "Unseated"
    /\ (store_identity = ledger_identity)

GuardEnabled_DescribeAbsent ==
    /\ phase = "Absent"

GuardEnabled_IntendStartAnnounced(attempt_count, ledger_starts_after) ==
    /\ phase = "Seated"
    /\ (starts < ledger_starts_after)
    /\ (pending_start = None)
    /\ (attempt_count > 0)
    /\ ((starts + 1) = ledger_starts_after)

GuardEnabled_IntendStartPutBack(ledger_starts_after) ==
    /\ phase = "Seated"
    /\ (ledger_starts_after <= starts)

GuardEnabled_StartCommittedCounted(binding, attempt_count, ledger_starts_after) ==
    /\ phase = "Seated"
    /\ (pending_start = Some(binding))
    /\ (pending_start_count = attempt_count)
    /\ ((starts + 1) = ledger_starts_after)

GuardEnabled_StartCommittedAlreadyCounted(binding, attempt_count, ledger_starts_after) ==
    /\ phase = "Seated"
    /\ (IF (pending_start # Some(binding)) THEN TRUE ELSE (pending_start_count # attempt_count))
    /\ (ledger_starts_after <= starts)

GuardEnabled_StartNotCommittedWithdrawn(binding, attempt_count) ==
    /\ phase = "Seated"
    /\ (pending_start = Some(binding))
    /\ (pending_start_count = attempt_count)

GuardEnabled_StartNotCommittedNothingToWithdraw(binding, attempt_count) ==
    /\ phase = "Seated"
    /\ (IF (pending_start # Some(binding)) THEN TRUE ELSE (pending_start_count # attempt_count))

GuardEnabled_IntendResolutionAnnounced(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (resolutions_intended < ledger_resolutions_after)

GuardEnabled_IntendResolutionPutBack(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (ledger_resolutions_after <= resolutions_intended)

GuardEnabled_IntendResolutionPassedByAbsent ==
    /\ phase = "Absent"

GuardEnabled_IntendResolutionPassedByUnseated ==
    /\ phase = "Unseated"

GuardEnabled_ResolutionCommittedCounted(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (resolutions < ledger_resolutions_after)
    /\ (ledger_resolutions_after <= resolutions_intended)

GuardEnabled_ResolutionCommittedRefusedAsNeverAnnounced(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (resolutions < ledger_resolutions_after)
    /\ (resolutions_intended < ledger_resolutions_after)

GuardEnabled_ResolutionCommittedAlreadyCounted(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (ledger_resolutions_after <= resolutions)

GuardEnabled_ResolutionCommittedPassedByAbsent ==
    /\ phase = "Absent"

GuardEnabled_ResolutionCommittedPassedByUnseated ==
    /\ phase = "Unseated"

GuardEnabled_ResolutionNotCommittedWithdrawn(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (resolutions_intended = ledger_resolutions_after)
    /\ (resolutions < ledger_resolutions_after)

GuardEnabled_ResolutionNotCommittedNothingToWithdraw(ledger_resolutions_after) ==
    /\ phase = "Seated"
    /\ (IF (resolutions_intended # ledger_resolutions_after) THEN TRUE ELSE (ledger_resolutions_after <= resolutions))

GuardEnabled_ResolutionNotCommittedPassedByAbsent ==
    /\ phase = "Absent"

GuardEnabled_ResolutionNotCommittedPassedByUnseated ==
    /\ phase = "Unseated"

Checked_EnrollNew(arg_store_identity) ==
    /\ EnrollNew(arg_store_identity)
    /\ ambiguous_transition' = FALSE

Checked_EnrollOverACutCreation(arg_store_identity) ==
    /\ EnrollOverACutCreation(arg_store_identity)
    /\ ambiguous_transition' = FALSE

Checked_ReseatWhereNoWitnessWas(arg_store_identity, arg_epoch, arg_starts, arg_resolutions) ==
    /\ ReseatWhereNoWitnessWas(arg_store_identity, arg_epoch, arg_starts, arg_resolutions)
    /\ ambiguous_transition' = FALSE

Checked_ReseatASeatedWitness(arg_store_identity, arg_epoch, arg_starts, arg_resolutions) ==
    /\ ReseatASeatedWitness(arg_store_identity, arg_epoch, arg_starts, arg_resolutions)
    /\ ambiguous_transition' = FALSE

Checked_ReseatAnUnseatedWitness(arg_store_identity, arg_epoch, arg_starts, arg_resolutions) ==
    /\ ReseatAnUnseatedWitness(arg_store_identity, arg_epoch, arg_starts, arg_resolutions)
    /\ ambiguous_transition' = FALSE

Checked_SettleStartRolledForward(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ GuardEnabled_SettleStartRolledForward(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    /\ IF ((GuardEnabled_SettleStartRolledBack(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartLeft(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartNothingPending(ledger_identity, ledger_epoch)) \/ (GuardEnabled_SettleStartAnotherEpoch(ledger_identity, ledger_epoch)) \/ (GuardEnabled_SettleStartAnotherLedger(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleStartRolledForward(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
            /\ ambiguous_transition' = FALSE

Checked_SettleStartRolledBack(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ GuardEnabled_SettleStartRolledBack(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    /\ IF ((GuardEnabled_SettleStartRolledForward(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartLeft(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartNothingPending(ledger_identity, ledger_epoch)) \/ (GuardEnabled_SettleStartAnotherEpoch(ledger_identity, ledger_epoch)) \/ (GuardEnabled_SettleStartAnotherLedger(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleStartRolledBack(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
            /\ ambiguous_transition' = FALSE

Checked_SettleStartLeft(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ GuardEnabled_SettleStartLeft(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    /\ IF ((GuardEnabled_SettleStartRolledForward(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartRolledBack(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartNothingPending(ledger_identity, ledger_epoch)) \/ (GuardEnabled_SettleStartAnotherEpoch(ledger_identity, ledger_epoch)) \/ (GuardEnabled_SettleStartAnotherLedger(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleStartLeft(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
            /\ ambiguous_transition' = FALSE

Checked_SettleStartNothingPending(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ GuardEnabled_SettleStartNothingPending(ledger_identity, ledger_epoch)
    /\ IF ((GuardEnabled_SettleStartRolledForward(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartRolledBack(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartLeft(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartAnotherEpoch(ledger_identity, ledger_epoch)) \/ (GuardEnabled_SettleStartAnotherLedger(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleStartNothingPending(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
            /\ ambiguous_transition' = FALSE

Checked_SettleStartAnotherEpoch(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ GuardEnabled_SettleStartAnotherEpoch(ledger_identity, ledger_epoch)
    /\ IF ((GuardEnabled_SettleStartRolledForward(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartRolledBack(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartLeft(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartNothingPending(ledger_identity, ledger_epoch)) \/ (GuardEnabled_SettleStartAnotherLedger(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleStartAnotherEpoch(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
            /\ ambiguous_transition' = FALSE

Checked_SettleStartAnotherLedger(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ GuardEnabled_SettleStartAnotherLedger(ledger_identity)
    /\ IF ((GuardEnabled_SettleStartRolledForward(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartRolledBack(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartLeft(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)) \/ (GuardEnabled_SettleStartNothingPending(ledger_identity, ledger_epoch)) \/ (GuardEnabled_SettleStartAnotherEpoch(ledger_identity, ledger_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleStartAnotherLedger(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
            /\ ambiguous_transition' = FALSE

Checked_SettleStartNotSeatedAbsent(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ SettleStartNotSeatedAbsent(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    /\ ambiguous_transition' = FALSE

Checked_SettleStartNotSeatedUnseated(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts) ==
    /\ SettleStartNotSeatedUnseated(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    /\ ambiguous_transition' = FALSE

Checked_ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ GuardEnabled_ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    /\ IF ((GuardEnabled_ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveAnotherEpoch(ledger_identity, ledger_epoch)) \/ (GuardEnabled_ObserveAnotherLedger(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
            /\ ambiguous_transition' = FALSE

Checked_ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ GuardEnabled_ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    /\ IF ((GuardEnabled_ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveAnotherEpoch(ledger_identity, ledger_epoch)) \/ (GuardEnabled_ObserveAnotherLedger(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
            /\ ambiguous_transition' = FALSE

Checked_ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ GuardEnabled_ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_resolutions)
    /\ IF ((GuardEnabled_ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveAnotherEpoch(ledger_identity, ledger_epoch)) \/ (GuardEnabled_ObserveAnotherLedger(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
            /\ ambiguous_transition' = FALSE

Checked_ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ GuardEnabled_ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_resolutions)
    /\ IF ((GuardEnabled_ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveAnotherEpoch(ledger_identity, ledger_epoch)) \/ (GuardEnabled_ObserveAnotherLedger(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
            /\ ambiguous_transition' = FALSE

Checked_ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ GuardEnabled_ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    /\ IF ((GuardEnabled_ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveAnotherEpoch(ledger_identity, ledger_epoch)) \/ (GuardEnabled_ObserveAnotherLedger(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
            /\ ambiguous_transition' = FALSE

Checked_ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ GuardEnabled_ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    /\ IF ((GuardEnabled_ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveAnotherEpoch(ledger_identity, ledger_epoch)) \/ (GuardEnabled_ObserveAnotherLedger(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
            /\ ambiguous_transition' = FALSE

Checked_ObserveAnotherEpoch(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ GuardEnabled_ObserveAnotherEpoch(ledger_identity, ledger_epoch)
    /\ IF ((GuardEnabled_ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveAnotherLedger(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveAnotherEpoch(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
            /\ ambiguous_transition' = FALSE

Checked_ObserveAnotherLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ GuardEnabled_ObserveAnotherLedger(ledger_identity)
    /\ IF ((GuardEnabled_ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)) \/ (GuardEnabled_ObserveAnotherEpoch(ledger_identity, ledger_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveAnotherLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
            /\ ambiguous_transition' = FALSE

Checked_ObserveUnseated(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ ObserveUnseated(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    /\ ambiguous_transition' = FALSE

Checked_ObserveAbsent(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions) ==
    /\ ObserveAbsent(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    /\ ambiguous_transition' = FALSE

Checked_DescribeNames(ledger_identity) ==
    /\ GuardEnabled_DescribeNames(ledger_identity)
    /\ IF ((GuardEnabled_DescribeAnAnnouncementOutstanding(ledger_identity)) \/ (GuardEnabled_DescribeAnotherLedgerSeated(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DescribeNames(ledger_identity)
            /\ ambiguous_transition' = FALSE

Checked_DescribeAnAnnouncementOutstanding(ledger_identity) ==
    /\ GuardEnabled_DescribeAnAnnouncementOutstanding(ledger_identity)
    /\ IF ((GuardEnabled_DescribeNames(ledger_identity)) \/ (GuardEnabled_DescribeAnotherLedgerSeated(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DescribeAnAnnouncementOutstanding(ledger_identity)
            /\ ambiguous_transition' = FALSE

Checked_DescribeAnotherLedgerSeated(ledger_identity) ==
    /\ GuardEnabled_DescribeAnotherLedgerSeated(ledger_identity)
    /\ IF ((GuardEnabled_DescribeNames(ledger_identity)) \/ (GuardEnabled_DescribeAnAnnouncementOutstanding(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DescribeAnotherLedgerSeated(ledger_identity)
            /\ ambiguous_transition' = FALSE

Checked_DescribeAnotherLedgerUnseated(ledger_identity) ==
    /\ GuardEnabled_DescribeAnotherLedgerUnseated(ledger_identity)
    /\ IF ((GuardEnabled_DescribeUnseated(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DescribeAnotherLedgerUnseated(ledger_identity)
            /\ ambiguous_transition' = FALSE

Checked_DescribeUnseated(ledger_identity) ==
    /\ GuardEnabled_DescribeUnseated(ledger_identity)
    /\ IF ((GuardEnabled_DescribeAnotherLedgerUnseated(ledger_identity)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DescribeUnseated(ledger_identity)
            /\ ambiguous_transition' = FALSE

Checked_DescribeAbsent(ledger_identity) ==
    /\ DescribeAbsent(ledger_identity)
    /\ ambiguous_transition' = FALSE

Checked_IntendStartAnnounced(binding, attempt_count, ledger_starts_after) ==
    /\ GuardEnabled_IntendStartAnnounced(attempt_count, ledger_starts_after)
    /\ IF ((GuardEnabled_IntendStartPutBack(ledger_starts_after)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ IntendStartAnnounced(binding, attempt_count, ledger_starts_after)
            /\ ambiguous_transition' = FALSE

Checked_IntendStartPutBack(binding, attempt_count, ledger_starts_after) ==
    /\ GuardEnabled_IntendStartPutBack(ledger_starts_after)
    /\ IF ((GuardEnabled_IntendStartAnnounced(attempt_count, ledger_starts_after)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ IntendStartPutBack(binding, attempt_count, ledger_starts_after)
            /\ ambiguous_transition' = FALSE

Checked_StartCommittedCounted(binding, attempt_count, ledger_starts_after) ==
    /\ GuardEnabled_StartCommittedCounted(binding, attempt_count, ledger_starts_after)
    /\ IF ((GuardEnabled_StartCommittedAlreadyCounted(binding, attempt_count, ledger_starts_after)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartCommittedCounted(binding, attempt_count, ledger_starts_after)
            /\ ambiguous_transition' = FALSE

Checked_StartCommittedAlreadyCounted(binding, attempt_count, ledger_starts_after) ==
    /\ GuardEnabled_StartCommittedAlreadyCounted(binding, attempt_count, ledger_starts_after)
    /\ IF ((GuardEnabled_StartCommittedCounted(binding, attempt_count, ledger_starts_after)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartCommittedAlreadyCounted(binding, attempt_count, ledger_starts_after)
            /\ ambiguous_transition' = FALSE

Checked_StartNotCommittedWithdrawn(binding, attempt_count) ==
    /\ GuardEnabled_StartNotCommittedWithdrawn(binding, attempt_count)
    /\ IF ((GuardEnabled_StartNotCommittedNothingToWithdraw(binding, attempt_count)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartNotCommittedWithdrawn(binding, attempt_count)
            /\ ambiguous_transition' = FALSE

Checked_StartNotCommittedNothingToWithdraw(binding, attempt_count) ==
    /\ GuardEnabled_StartNotCommittedNothingToWithdraw(binding, attempt_count)
    /\ IF ((GuardEnabled_StartNotCommittedWithdrawn(binding, attempt_count)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartNotCommittedNothingToWithdraw(binding, attempt_count)
            /\ ambiguous_transition' = FALSE

Checked_IntendResolutionAnnounced(ledger_resolutions_after) ==
    /\ GuardEnabled_IntendResolutionAnnounced(ledger_resolutions_after)
    /\ IF ((GuardEnabled_IntendResolutionPutBack(ledger_resolutions_after)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ IntendResolutionAnnounced(ledger_resolutions_after)
            /\ ambiguous_transition' = FALSE

Checked_IntendResolutionPutBack(ledger_resolutions_after) ==
    /\ GuardEnabled_IntendResolutionPutBack(ledger_resolutions_after)
    /\ IF ((GuardEnabled_IntendResolutionAnnounced(ledger_resolutions_after)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ IntendResolutionPutBack(ledger_resolutions_after)
            /\ ambiguous_transition' = FALSE

Checked_IntendResolutionPassedByAbsent(ledger_resolutions_after) ==
    /\ IntendResolutionPassedByAbsent(ledger_resolutions_after)
    /\ ambiguous_transition' = FALSE

Checked_IntendResolutionPassedByUnseated(ledger_resolutions_after) ==
    /\ IntendResolutionPassedByUnseated(ledger_resolutions_after)
    /\ ambiguous_transition' = FALSE

Checked_ResolutionCommittedCounted(ledger_resolutions_after) ==
    /\ GuardEnabled_ResolutionCommittedCounted(ledger_resolutions_after)
    /\ IF ((GuardEnabled_ResolutionCommittedRefusedAsNeverAnnounced(ledger_resolutions_after)) \/ (GuardEnabled_ResolutionCommittedAlreadyCounted(ledger_resolutions_after)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolutionCommittedCounted(ledger_resolutions_after)
            /\ ambiguous_transition' = FALSE

Checked_ResolutionCommittedRefusedAsNeverAnnounced(ledger_resolutions_after) ==
    /\ GuardEnabled_ResolutionCommittedRefusedAsNeverAnnounced(ledger_resolutions_after)
    /\ IF ((GuardEnabled_ResolutionCommittedCounted(ledger_resolutions_after)) \/ (GuardEnabled_ResolutionCommittedAlreadyCounted(ledger_resolutions_after)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolutionCommittedRefusedAsNeverAnnounced(ledger_resolutions_after)
            /\ ambiguous_transition' = FALSE

Checked_ResolutionCommittedAlreadyCounted(ledger_resolutions_after) ==
    /\ GuardEnabled_ResolutionCommittedAlreadyCounted(ledger_resolutions_after)
    /\ IF ((GuardEnabled_ResolutionCommittedCounted(ledger_resolutions_after)) \/ (GuardEnabled_ResolutionCommittedRefusedAsNeverAnnounced(ledger_resolutions_after)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolutionCommittedAlreadyCounted(ledger_resolutions_after)
            /\ ambiguous_transition' = FALSE

Checked_ResolutionCommittedPassedByAbsent(ledger_resolutions_after) ==
    /\ ResolutionCommittedPassedByAbsent(ledger_resolutions_after)
    /\ ambiguous_transition' = FALSE

Checked_ResolutionCommittedPassedByUnseated(ledger_resolutions_after) ==
    /\ ResolutionCommittedPassedByUnseated(ledger_resolutions_after)
    /\ ambiguous_transition' = FALSE

Checked_ResolutionNotCommittedWithdrawn(ledger_resolutions_after) ==
    /\ GuardEnabled_ResolutionNotCommittedWithdrawn(ledger_resolutions_after)
    /\ IF ((GuardEnabled_ResolutionNotCommittedNothingToWithdraw(ledger_resolutions_after)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolutionNotCommittedWithdrawn(ledger_resolutions_after)
            /\ ambiguous_transition' = FALSE

Checked_ResolutionNotCommittedNothingToWithdraw(ledger_resolutions_after) ==
    /\ GuardEnabled_ResolutionNotCommittedNothingToWithdraw(ledger_resolutions_after)
    /\ IF ((GuardEnabled_ResolutionNotCommittedWithdrawn(ledger_resolutions_after)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolutionNotCommittedNothingToWithdraw(ledger_resolutions_after)
            /\ ambiguous_transition' = FALSE

Checked_ResolutionNotCommittedPassedByAbsent(ledger_resolutions_after) ==
    /\ ResolutionNotCommittedPassedByAbsent(ledger_resolutions_after)
    /\ ambiguous_transition' = FALSE

Checked_ResolutionNotCommittedPassedByUnseated(ledger_resolutions_after) ==
    /\ ResolutionNotCommittedPassedByUnseated(ledger_resolutions_after)
    /\ ambiguous_transition' = FALSE

ExclusivityNext ==
    \/ (phase = "Absent") /\ \E arg_store_identity \in OptionAttentionLedgerIdentityValues : Checked_EnrollNew(arg_store_identity)
    \/ (phase = "Seated") /\ \E arg_store_identity \in OptionAttentionLedgerIdentityValues : Checked_EnrollOverACutCreation(arg_store_identity)
    \/ (phase = "Absent") /\ \E arg_store_identity \in OptionAttentionLedgerIdentityValues : \E arg_epoch \in 0..2 : \E arg_starts \in 0..2 : \E arg_resolutions \in 0..2 : Checked_ReseatWhereNoWitnessWas(arg_store_identity, arg_epoch, arg_starts, arg_resolutions)
    \/ (phase = "Seated") /\ \E arg_store_identity \in OptionAttentionLedgerIdentityValues : \E arg_epoch \in 0..2 : \E arg_starts \in 0..2 : \E arg_resolutions \in 0..2 : Checked_ReseatASeatedWitness(arg_store_identity, arg_epoch, arg_starts, arg_resolutions)
    \/ (phase = "Unseated") /\ \E arg_store_identity \in OptionAttentionLedgerIdentityValues : \E arg_epoch \in 0..2 : \E arg_starts \in 0..2 : \E arg_resolutions \in 0..2 : Checked_ReseatAnUnseatedWitness(arg_store_identity, arg_epoch, arg_starts, arg_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : Checked_SettleStartRolledForward(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : Checked_SettleStartRolledBack(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : Checked_SettleStartLeft(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : Checked_SettleStartNothingPending(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : Checked_SettleStartAnotherEpoch(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : Checked_SettleStartAnotherLedger(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Absent") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : Checked_SettleStartNotSeatedAbsent(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Unseated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E row_known \in BOOLEAN : \E row_starts \in 0..2 : Checked_SettleStartNotSeatedUnseated(ledger_identity, ledger_epoch, ledger_starts, row_known, row_starts)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : Checked_ObserveCountsTheLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : Checked_ObserveUnseatsOnAStartLeftPending(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : Checked_ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : Checked_ObserveUnseatsOnAResolutionNeverAnnounced(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : Checked_ObserveUnseatsOnStartsTheLedgerLacks(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : Checked_ObserveUnseatsOnAStartNeverCounted(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : Checked_ObserveAnotherEpoch(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : Checked_ObserveAnotherLedger(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Unseated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : Checked_ObserveUnseated(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Absent") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : \E ledger_epoch \in 0..2 : \E ledger_starts \in 0..2 : \E ledger_resolutions \in 0..2 : Checked_ObserveAbsent(ledger_identity, ledger_epoch, ledger_starts, ledger_resolutions)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : Checked_DescribeNames(ledger_identity)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : Checked_DescribeAnAnnouncementOutstanding(ledger_identity)
    \/ (phase = "Seated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : Checked_DescribeAnotherLedgerSeated(ledger_identity)
    \/ (phase = "Unseated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : Checked_DescribeAnotherLedgerUnseated(ledger_identity)
    \/ (phase = "Unseated") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : Checked_DescribeUnseated(ledger_identity)
    \/ (phase = "Absent") /\ \E ledger_identity \in OptionAttentionLedgerIdentityValues : Checked_DescribeAbsent(ledger_identity)
    \/ (phase = "Seated") /\ \E binding \in AttentionAttemptBindingValues : \E attempt_count \in 0..2 : \E ledger_starts_after \in 0..2 : Checked_IntendStartAnnounced(binding, attempt_count, ledger_starts_after)
    \/ (phase = "Seated") /\ \E binding \in AttentionAttemptBindingValues : \E attempt_count \in 0..2 : \E ledger_starts_after \in 0..2 : Checked_IntendStartPutBack(binding, attempt_count, ledger_starts_after)
    \/ (phase = "Seated") /\ \E binding \in AttentionAttemptBindingValues : \E attempt_count \in 0..2 : \E ledger_starts_after \in 0..2 : Checked_StartCommittedCounted(binding, attempt_count, ledger_starts_after)
    \/ (phase = "Seated") /\ \E binding \in AttentionAttemptBindingValues : \E attempt_count \in 0..2 : \E ledger_starts_after \in 0..2 : Checked_StartCommittedAlreadyCounted(binding, attempt_count, ledger_starts_after)
    \/ (phase = "Seated") /\ \E binding \in AttentionAttemptBindingValues : \E attempt_count \in 0..2 : Checked_StartNotCommittedWithdrawn(binding, attempt_count)
    \/ (phase = "Seated") /\ \E binding \in AttentionAttemptBindingValues : \E attempt_count \in 0..2 : Checked_StartNotCommittedNothingToWithdraw(binding, attempt_count)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : Checked_IntendResolutionAnnounced(ledger_resolutions_after)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : Checked_IntendResolutionPutBack(ledger_resolutions_after)
    \/ (phase = "Absent") /\ \E ledger_resolutions_after \in 0..2 : Checked_IntendResolutionPassedByAbsent(ledger_resolutions_after)
    \/ (phase = "Unseated") /\ \E ledger_resolutions_after \in 0..2 : Checked_IntendResolutionPassedByUnseated(ledger_resolutions_after)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : Checked_ResolutionCommittedCounted(ledger_resolutions_after)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : Checked_ResolutionCommittedRefusedAsNeverAnnounced(ledger_resolutions_after)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : Checked_ResolutionCommittedAlreadyCounted(ledger_resolutions_after)
    \/ (phase = "Absent") /\ \E ledger_resolutions_after \in 0..2 : Checked_ResolutionCommittedPassedByAbsent(ledger_resolutions_after)
    \/ (phase = "Unseated") /\ \E ledger_resolutions_after \in 0..2 : Checked_ResolutionCommittedPassedByUnseated(ledger_resolutions_after)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : Checked_ResolutionNotCommittedWithdrawn(ledger_resolutions_after)
    \/ (phase = "Seated") /\ \E ledger_resolutions_after \in 0..2 : Checked_ResolutionNotCommittedNothingToWithdraw(ledger_resolutions_after)
    \/ (phase = "Absent") /\ \E ledger_resolutions_after \in 0..2 : Checked_ResolutionNotCommittedPassedByAbsent(ledger_resolutions_after)
    \/ (phase = "Unseated") /\ \E ledger_resolutions_after \in 0..2 : Checked_ResolutionNotCommittedPassedByUnseated(ledger_resolutions_after)

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
