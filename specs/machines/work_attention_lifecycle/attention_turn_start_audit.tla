---- MODULE attention_turn_start_audit ----
\* Hand-written bounded audit of the decision whether an owed attention turn
\* may start, over the generated WorkAttentionLifecycleMachine model.
\*
\* A binding's weighing record says whether a turn is owed for its item's
\* revision (weighing_record, weighed_item_revision), which claim the record
\* is bound to (bound_claimed_at_utc_ms, 0 = never bound) and how many turn
\* starts were committed for the binding (weighing_starts). The machine is
\* handed three raw observations with every input that takes them: the
\* claimed_at of the item's claim when the item is claimed under the binding's
\* target owner key (else 0), that claim's lease end (0 = none) and the
\* store's clock. It owns what they mean:
\*
\*   - the claim is live when it is in the target's key and its lease has not
\*     ended by the clock;
\*   - the record's claim stands when the record was never bound and there is
\*     no live claim, or when it is bound to the very claim that is live;
\*   - a start commits only while the claim stands, only for the item's
\*     current revision, only when a turn is owed and only under the count
\*     the hand-over was offered under;
\*   - a record at Started is never owed, at any revision and under any
\*     count, and it leaves Started only by the completion of that start: an
\*     attempt whose completion never comes is started again by nothing;
\*   - a mark reopens nothing: it is refused on a started record and on a
\*     record baselined or weighed at the item's revision (it carries no actor
\*     and no reason); with no record, on a never weighed record and once the
\*     item has moved it marks as before;
\*   - a completion counts only for the revision its turn was started at, and
\*     never moves the count.
\*
\* The generated model can say none of this about where the three values come
\* from: it draws each of them freely. This audit keeps the generated model
\* unchanged and states the item and the clock itself: one item whose
\* revision only rises, which is unclaimed, claimed under the target's key
\* (each such claim with its own claimed_at and a lease end of none or
\* AuditLeaseEnd) or claimed under another key, and a clock that only moves
\* forward. Every observation handed to a generated arm is read from them.
\* The audit states "the claim stands" in its own words below, not through
\* the generated helper, so a wrong helper is refused.
\*
\* Steps explored: the item's steps (a claim under the target's key, a
\* release, a claim under another key, a write, a tick of the clock) and the
\* machine's (the unweighed mark, the claim binding, the start under any
\* offered count and a projection at or one behind the item, the completion
\* for any revision and offered count, a pause, a resume and a supersede).
\* The start and the completion are offered in every state, whatever a shell
\* would have asked first: the properties are the machine's own. A claim's
\* own bump of the item's revision is the separate write step.
\*
\* The eleven generated classification arms (nine in the catalog, one of them
\* for each of three phases) never change state, so the audit takes no
\* classification step: it asks in every state which of them are enabled for
\* the current observation (ENABLED). What an arm ANSWERS is an effect, and
\* the generated model has no effects: that a record started and behind the
\* item answers Started, not owed, is held by the meerkat-workgraph rows'
\* AlreadyStarted answers, not by a property here.
\*
\* Properties:
\*
\*   AuditStartOnlyWhileTheClaimStands (action): a step that raises
\*     weighing_starts is taken while the item's claim, as this module states
\*     it, stands for the record.
\*   AuditOneStartPerOfferedCount (action): such a step raises the count by
\*     exactly one, from the count it was offered under.
\*   AuditVerdictExactlyOne (invariant): for the current observation exactly
\*     one classification arm is enabled.
\*   AuditNoStartWhenNotActive (action): such a step is taken only from
\*     Active.
\*   AuditCompletionNeverMovesTheCount (action): a step that takes the record
\*     from Started to Weighed leaves the count.
\*   AuditCompletionOnlyOfTheStartedRevision (action): such a step carries
\*     the revision the record was started at.
\*   AuditStartOnlyWhenOwed (action): a step that raises weighing_starts is
\*     taken from a record that is never weighed, or baselined or weighed
\*     behind the item's revision, in this module's own words. No arm writes
\*     Baselined at this commit, so that half is unreachable here and is kept
\*     for the record value.
\*   AuditStartOnlyForTheCurrentProjection (action): such a step carried a
\*     projection equal to the item's revision.
\*   AuditStartedLeavesOnlyByItsCompletion (action): a step that takes the
\*     record out of Started takes it to Weighed and leaves its revision.
\*   AuditNoSecondStartAtARevision (action): the revision such a step weighs
\*     was never started before. It is per binding: a superseding binding's
\*     first start is not in the model.
\*   AuditNoMarkAtAnUnchangedRevision (action): a step that takes the record
\*     to never weighed is taken from no record, or from a record baselined
\*     or weighed behind the item's revision. As worded it also refuses a
\*     mark from a started record. The audit hands the mark the item's true
\*     revision; a wrong one is the shell's part (the row
\*     attention_mark_is_refused_by_the_machine_on_a_started_or_up_to_date_record
\*     sends the store's reading).
\*
\* AuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous. The runner's
\* --mutants mode seeds fourteen defects, each into a copy of the generated
\* model, and requires TLC to refuse each with the one property it names.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* attention_turn_start_audit.sh. Run a deeper bound by hand with:
\*   specs/machines/work_attention_lifecycle/attention_turn_start_audit.sh 6
\*
\* Scope limits: where a store reads the three values (one lock or one
\* transaction with the start) is the shell's part and outside the model; the
\* meerkat-workgraph rows attention_turn_start_commits_under_a_live_claim_in_the_targets_key,
\* attention_turn_start_is_refused_when_the_claims_lease_has_lapsed,
\* attention_turn_start_is_refused_when_the_claim_is_held_under_another_key,
\* attention_turn_start_offered_twice_under_one_count_starts_once,
\* attention_turn_start_of_an_unclaimed_item_stands_unbound,
\* attention_turn_start_weighs_only_the_current_revision,
\* attention_turn_start_is_refused_by_the_machine_whatever_the_caller_asked_first
\* and attention_mark_is_refused_by_the_machine_on_a_started_or_up_to_date_record
\* cover the memory store's. Whether a started turn runs, and what a write
\* does to the record, are not modelled: no arm of this machine dispatches a
\* turn, and nothing here resolves an attempt whose completion never comes.
EXTENDS model

CONSTANT AuditMaxSteps

VARIABLES
    audit_item_revision,   \* the item's revision
    audit_item_claim,      \* "none", "target" (the target's key) or "other"
    audit_claimed_at,      \* claimed_at of the claim under the target's key, else 0
    audit_lease,           \* that claim's lease end, 0 = none
    audit_clock,           \* the store's clock
    audit_claims_made,     \* claims made under the target's key so far
    audit_offered,         \* the count the last start was offered under
    audit_completed,       \* the revision the last completion carried
    audit_started_under,   \* "none", or what the last start was taken under
    audit_projected,       \* the projection the last start carried
    audit_started_revisions \* the item revisions a start was committed for

itemVars == <<audit_item_revision, audit_item_claim, audit_claimed_at, audit_lease,
              audit_clock, audit_claims_made>>
historyVars == <<audit_offered, audit_completed, audit_started_under, audit_projected,
                 audit_started_revisions>>
auditVars == <<itemVars, historyVars>>

AuditBindingKey == "workattentionbindingkey_1"
AuditItemRevisions == 1..3
AuditOfferedCounts == 0..2
AuditClockMax == 6
AuditLeaseEnd == 4
AuditMaxClaims == 2

\* The observation a store hands the machine, read from the item.
ObsClaimedAt == IF audit_item_claim = "target" THEN audit_claimed_at ELSE 0
ObsLease == IF audit_item_claim = "target" THEN audit_lease ELSE 0

\* The claim's meaning in this module's own words.
AuditClaimLive ==
    /\ audit_item_claim = "target"
    /\ (audit_lease = 0 \/ audit_lease > audit_clock)

AuditClaimStands ==
    \/ (bound_claimed_at_utc_ms = 0 /\ ~AuditClaimLive)
    \/ /\ bound_claimed_at_utc_ms # 0
       /\ AuditClaimLive
       /\ bound_claimed_at_utc_ms = audit_claimed_at

\* The item's steps. None of them is a machine step.

\* A claim under the target's key, with no lease or one that ends later than
\* the clock. Each such claim has its own claimed_at.
AuditClaimUnderTheTargetsKey ==
    /\ audit_item_claim = "none"
    /\ audit_claims_made < AuditMaxClaims
    /\ \E lease \in {0, AuditLeaseEnd} :
         /\ (lease = 0 \/ lease > audit_clock)
         /\ audit_lease' = lease
    /\ audit_item_claim' = "target"
    /\ audit_claimed_at' = audit_claims_made + 1
    /\ audit_claims_made' = audit_claims_made + 1
    /\ UNCHANGED <<audit_item_revision, audit_clock>>

\* A release: nobody holds the item.
AuditRelease ==
    /\ audit_item_claim # "none"
    /\ audit_item_claim' = "none"
    /\ audit_claimed_at' = 0
    /\ audit_lease' = 0
    /\ UNCHANGED <<audit_item_revision, audit_clock, audit_claims_made>>

\* A claim under another owner key.
AuditClaimUnderAnotherKey ==
    /\ audit_item_claim = "none"
    /\ audit_item_claim' = "other"
    /\ UNCHANGED <<audit_item_revision, audit_claimed_at, audit_lease, audit_clock,
                   audit_claims_made>>

\* A write: the item's revision rises.
AuditItemWrite ==
    /\ (audit_item_revision + 1) \in AuditItemRevisions
    /\ audit_item_revision' = audit_item_revision + 1
    /\ UNCHANGED <<audit_item_claim, audit_claimed_at, audit_lease, audit_clock,
                   audit_claims_made>>

\* The clock moves forward. A lease can lapse with no write.
AuditTick ==
    /\ audit_clock < AuditClockMax
    /\ audit_clock' = audit_clock + 1
    /\ UNCHANGED <<audit_item_revision, audit_item_claim, audit_claimed_at, audit_lease,
                   audit_claims_made>>

AuditItemStep ==
    /\ UNCHANGED vars
    /\ UNCHANGED historyVars
    /\ \/ AuditClaimUnderTheTargetsKey
       \/ AuditRelease
       \/ AuditClaimUnderAnotherKey
       \/ AuditItemWrite
       \/ AuditTick

\* The machine's steps, each handed the observation read from the item.

\* The unweighed mark, handed the item's revision as a store reads it.
AuditMark ==
    /\ \/ MarkUnweighedClaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock)
       \/ MarkUnweighedUnclaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease,
                                 audit_clock)
    /\ UNCHANGED historyVars

\* The claim binding.
AuditBind ==
    /\ BindClaimActive(ObsClaimedAt, ObsLease, audit_clock)
    /\ UNCHANGED historyVars

\* The committed start, under any offered count, for a projection at or one
\* behind the item.
AuditStart ==
    /\ \E offered \in AuditOfferedCounts :
         \E projected \in {audit_item_revision, audit_item_revision - 1} :
           /\ TurnStartFirst(revision, projected, audit_item_revision, offered,
                             ObsClaimedAt, ObsLease, audit_clock)
           /\ audit_offered' = offered
           /\ audit_projected' = projected
    /\ audit_started_under' = IF AuditClaimLive THEN "live" ELSE "unclaimed"
    /\ audit_started_revisions' = audit_started_revisions \cup {audit_item_revision}
    /\ UNCHANGED audit_completed

\* The completion, for any revision and offered count.
AuditComplete ==
    /\ \E completed \in AuditItemRevisions :
         \E offered \in AuditOfferedCounts :
           /\ TurnCompletedActive(revision, completed, offered)
           /\ audit_completed' = completed
    /\ UNCHANGED <<audit_offered, audit_started_under, audit_projected,
                   audit_started_revisions>>

\* The binding's own lifecycle.
AuditLifecycle ==
    /\ \/ PauseActive(revision, None)
       \/ ResumePaused(revision)
       \/ SupersedeActive(revision, AuditBindingKey, audit_clock)
    /\ UNCHANGED historyVars

AuditMachineStep ==
    /\ UNCHANGED itemVars
    /\ \/ AuditMark
       \/ AuditBind
       \/ AuditStart
       \/ AuditComplete
       \/ AuditLifecycle

AuditNext ==
    \/ AuditItemStep
    \/ AuditMachineStep

AuditInit ==
    /\ Init
    /\ audit_item_revision = 1
    /\ audit_item_claim = "none"
    /\ audit_claimed_at = 0
    /\ audit_lease = 0
    /\ audit_clock = 1
    /\ audit_claims_made = 0
    /\ audit_offered = 0
    /\ audit_completed = 0
    /\ audit_started_under = "none"
    /\ audit_projected = 0
    /\ audit_started_revisions = {}

AuditSpec == AuditInit /\ [][AuditNext]_<<vars, auditVars>>

AuditStateConstraint == model_step_count <= AuditMaxSteps

\* A step that commits a start, and a step that completes a started turn.
AuditStartStep == weighing_starts' # weighing_starts
AuditCompletionStep == weighing_record = "Started" /\ weighing_record' = "Weighed"

\* A record stands behind the item, and a turn is owed, in this module's own
\* words.
AuditStandsBehindTheItem ==
    /\ weighing_record \in {"Baselined", "Weighed"}
    /\ weighed_item_revision < audit_item_revision
AuditOwed == weighing_record = "NeverWeighed" \/ AuditStandsBehindTheItem

AuditStartOnlyWhileTheClaimStands ==
    [][AuditStartStep => AuditClaimStands]_<<vars, auditVars>>

AuditOneStartPerOfferedCount ==
    [][AuditStartStep =>
         /\ weighing_starts' = weighing_starts + 1
         /\ audit_offered' = weighing_starts]_<<vars, auditVars>>

AuditNoStartWhenNotActive ==
    [][AuditStartStep => phase = "Active"]_<<vars, auditVars>>

AuditCompletionNeverMovesTheCount ==
    [][AuditCompletionStep => weighing_starts' = weighing_starts]_<<vars, auditVars>>

AuditCompletionOnlyOfTheStartedRevision ==
    [][AuditCompletionStep => audit_completed' = weighed_item_revision]_<<vars, auditVars>>

AuditStartOnlyWhenOwed ==
    [][AuditStartStep => AuditOwed]_<<vars, auditVars>>

AuditStartOnlyForTheCurrentProjection ==
    [][AuditStartStep => audit_projected' = audit_item_revision]_<<vars, auditVars>>

AuditStartedLeavesOnlyByItsCompletion ==
    [][(weighing_record = "Started" /\ weighing_record' # "Started") =>
         /\ weighing_record' = "Weighed"
         /\ weighed_item_revision' = weighed_item_revision]_<<vars, auditVars>>

AuditNoSecondStartAtARevision ==
    [][AuditStartStep => audit_item_revision \notin audit_started_revisions]_<<vars, auditVars>>

AuditNoMarkAtAnUnchangedRevision ==
    [][(weighing_record # "NeverWeighed" /\ weighing_record' = "NeverWeighed") =>
         (weighing_record = "NoRecord" \/ AuditStandsBehindTheItem)]_<<vars, auditVars>>

\* How many classification arms are enabled for the current observation.
AuditEnabledClassifications ==
    (IF ENABLED ClassifyWeighingNoRecord(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock)
       THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingClaimLost(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingClaimChanged(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingNeverWeighed(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingStartedBehind(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingStartedCurrent(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingBehind(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingCurrent(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingNotActivePaused(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingNotActiveSuperseded(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingNotActiveStopped(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock)
         THEN 1 ELSE 0)

AuditVerdictExactlyOne == AuditEnabledClassifications = 1

\* The verdict for the current observation is ClaimLost.
AuditReadsClaimLost ==
    ENABLED ClassifyWeighingClaimLost(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock)

\* A start at the item's revision under `offered` is enabled now.
AuditStartEnabledUnder(offered) ==
    ENABLED TurnStartFirst(revision, audit_item_revision, audit_item_revision, offered,
                           ObsClaimedAt, ObsLease, audit_clock)

\* A mark is enabled now, by either arm.
AuditMarkEnabled ==
    \/ ENABLED MarkUnweighedClaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease,
                                    audit_clock)
    \/ ENABLED MarkUnweighedUnclaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease,
                                      audit_clock)

\* Reachability goals, each checked as an expected violation of its negation.
\* A start commits under a live claim in the target's key.
AuditWitnessStartUnderALiveClaim == audit_started_under = "live"
\* The lease of the bound claim lapses with no write, and the verdict is
\* ClaimLost.
AuditWitnessLapsedLeaseReadAsClaimLost ==
    /\ audit_item_claim = "target"
    /\ audit_lease # 0
    /\ audit_lease <= audit_clock
    /\ AuditReadsClaimLost
\* The bound claim is released and nobody holds the item: ClaimLost.
AuditWitnessReleasedClaimReadAsClaimLost ==
    /\ audit_item_claim = "none"
    /\ AuditReadsClaimLost
\* The item is held under another owner key: ClaimLost.
AuditWitnessClaimUnderAnotherKeyReadAsClaimLost ==
    /\ audit_item_claim = "other"
    /\ AuditReadsClaimLost
\* A record owed again after its completion, the count at 1: an offer under
\* the passed count starts nothing, the offer under the current count would.
AuditWitnessPassedCountStartsNothing ==
    /\ weighing_starts = 1
    /\ weighing_record = "Weighed"
    /\ weighed_item_revision < audit_item_revision
    /\ ~AuditStartEnabledUnder(0)
    /\ AuditStartEnabledUnder(1)
\* A start is outstanding and the item moved, on an Active binding whose
\* claim stands: no start is enabled under any offered count.
AuditWitnessStartOutstandingStartsNothing ==
    /\ weighing_starts = 1
    /\ weighing_record = "Started"
    /\ weighed_item_revision < audit_item_revision
    /\ phase = "Active"
    /\ AuditClaimStands
    /\ \A offered \in AuditOfferedCounts : ~AuditStartEnabledUnder(offered)
\* A record weighed at the item's revision, on an Active binding: no mark is
\* enabled.
AuditWitnessMarkAtAnUnchangedRevisionRefused ==
    /\ weighing_record = "Weighed"
    /\ weighed_item_revision = audit_item_revision
    /\ phase = "Active"
    /\ ~AuditMarkEnabled
\* A record marked after the item moved: never weighed with the count kept
\* (a record with a count of 1 or more is never weighed only by such a mark).
AuditWitnessMarkAfterTheItemMovedAccepted ==
    /\ weighing_record = "NeverWeighed"
    /\ weighing_starts >= 1
\* An item never claimed under the target's key: the start commits and the
\* record stays unbound.
AuditWitnessUnclaimedStartStandsUnbound ==
    /\ audit_started_under = "unclaimed"
    /\ audit_claims_made = 0
    /\ bound_claimed_at_utc_ms = 0
\* A second start commits under the next count, at a newer revision.
AuditWitnessSecondStartUnderTheNextCount ==
    /\ weighing_starts = 2
    /\ weighing_record = "Started"
    /\ weighed_item_revision = 2

NotAuditWitnessStartUnderALiveClaim == ~AuditWitnessStartUnderALiveClaim
NotAuditWitnessLapsedLeaseReadAsClaimLost == ~AuditWitnessLapsedLeaseReadAsClaimLost
NotAuditWitnessReleasedClaimReadAsClaimLost == ~AuditWitnessReleasedClaimReadAsClaimLost
NotAuditWitnessClaimUnderAnotherKeyReadAsClaimLost ==
    ~AuditWitnessClaimUnderAnotherKeyReadAsClaimLost
NotAuditWitnessPassedCountStartsNothing == ~AuditWitnessPassedCountStartsNothing
NotAuditWitnessUnclaimedStartStandsUnbound == ~AuditWitnessUnclaimedStartStandsUnbound
NotAuditWitnessSecondStartUnderTheNextCount == ~AuditWitnessSecondStartUnderTheNextCount
NotAuditWitnessStartOutstandingStartsNothing == ~AuditWitnessStartOutstandingStartsNothing
NotAuditWitnessMarkAtAnUnchangedRevisionRefused ==
    ~AuditWitnessMarkAtAnUnchangedRevisionRefused
NotAuditWitnessMarkAfterTheItemMovedAccepted == ~AuditWitnessMarkAfterTheItemMovedAccepted
====
