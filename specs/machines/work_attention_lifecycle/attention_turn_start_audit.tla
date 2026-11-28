---- MODULE attention_turn_start_audit ----
\* Hand-written bounded audit of the decision whether an owed attention turn
\* may start, over the generated WorkAttentionLifecycleMachine model.
\*
\* A binding's weighing record says whether a turn is owed for its item's
\* revision (weighing_record, weighed_item_revision), which claim the record
\* is bound to (bound_claimed_at_utc_ms, 0 = never bound), how many turn
\* starts were committed for the binding (weighing_starts) and which claim
\* the latest start was made under (started_claimed_at_utc_ms). The machine
\* is handed raw observations with every input that takes them: the
\* claimed_at of the item's claim when the item is claimed under the binding's
\* target owner key (else 0), that claim's lease end (0 = none), the store's
\* clock, whether another owner key holds the item, and the ledger's
\* evidence for the record (the epoch its row was written in, the ledger's
\* epoch, whether the row names this binding). It owns what they mean:
\*
\*   - a record begins with its binding and by one input only: baselined at
\*     the item's revision, or unresolved; nothing else leaves "no record";
\*   - the claim is live when it is in the target's key and its lease has not
\*     ended by the clock;
\*   - the record's claim stands when the record was never bound and nobody
\*     holds the item (not the target, live or lapsed, and no other owner
\*     key), or when it is bound to the very claim that is live;
\*   - a record of another epoch than the ledger's, a record whose row names
\*     another binding and a record ahead of its item are not trusted, and
\*     nothing is written on a record that is not trusted;
\*   - a start commits only on a trusted record, only while the claim stands,
\*     only for the item's current revision, only when a turn is owed and only
\*     under the count the hand-over was offered under, and it keeps the claim
\*     it was made under;
\*   - a record at Started is never owed, takes no claim bind, and leaves
\*     Started only by the completion of that very start: an attempt whose
\*     completion never comes is started again by nothing;
\*   - an unresolved record leaves by nothing;
\*   - a mark reopens nothing and brings nothing into being: it is refused
\*     with no record, on an unresolved or started record and on a record
\*     baselined or weighed at the item's revision;
\*   - a completion counts only for the revision its turn was started at and
\*     only for its own start (the count is its offer's plus one), and never
\*     moves the count.
\*
\* The generated model can say none of this about where the observations
\* come from: it draws each of them freely. This audit keeps the generated
\* model unchanged and states the item, the clock and the ledger itself: one
\* item whose revision rises (and may once be read at an older revision than
\* the record stands at: an item put back under the ledger), which is
\* unclaimed, claimed under the target's key (each such claim with its own
\* claimed_at and a lease end of none or AuditLeaseEnd) or claimed under
\* another key; a clock that only moves forward; and a ledger whose epoch may
\* be raised and whose row may come to name another binding. Every
\* observation handed to a generated arm is read from them. The audit states
\* "the claim stands" and "the record is trusted" in its own words below, not
\* through the generated helpers and guards, so a wrong one is refused.
\*
\* THIS AUDIT IS OF THE MACHINE ALONE. It has no store, no file and no
\* reopen: that a record is read back as written, that a missing row reads as
\* no record, and that the first record is written with its binding and by
\* nothing else are held by the meerkat-workgraph rows named below, not here.
\* The runner's observations come from one item and one binding.
\*
\* Steps explored: the item's steps (a claim under the target's key, a
\* release, a claim under another key, a write, a tick of the clock, the item
\* read one revision older), the ledger's (the epoch raised, the row naming
\* another binding) and the machine's (the first record under either origin,
\* the unweighed mark, the claim binding, the start under any offered count
\* and a projection at or one behind the item, the completion for any
\* revision and offered count, a pause, a resume and a supersede). The start
\* and the completion are offered in every state, whatever a shell would have
\* asked first: the properties are the machine's own.
\*
\* The thirteen generated classification arms (eleven in the catalog, one of
\* them for each of three phases) never change state, so the audit takes no
\* classification step: it asks in every state which of them are enabled for
\* the current observation (ENABLED). What an arm ANSWERS is an effect, and
\* the generated model has no effects: the answers are held by the
\* meerkat-workgraph rows' decisions, not by a property here.
\*
\* Properties (all action properties but the first):
\*
\*   AuditVerdictExactlyOne (invariant): for the current observation exactly
\*     one classification arm is enabled.
\*   AuditStartOnlyWhileTheClaimStands: a step that raises weighing_starts is
\*     taken while the item's claim, as this module states it, stands.
\*   AuditNoStartBesideAnotherOwnersClaim: such a step is never taken while
\*     another owner key holds the item.
\*   AuditOneStartPerOfferedCount: such a step raises the count by exactly
\*     one, from the count it was offered under.
\*   AuditNoStartWhenNotActive: such a step is taken only from Active.
\*   AuditStartOnlyWhenOwed: such a step is taken from a record that is never
\*     weighed, or baselined or weighed behind the item's revision.
\*   AuditStartOnlyForTheCurrentProjection: such a step carried a projection
\*     equal to the item's revision.
\*   AuditNoSecondStartAtARevision: the revision such a step weighs was never
\*     started before. It is per binding.
\*   AuditOnlyAStartWritesItsClaim: such a step writes the claim the record is
\*     bound to into the start's own member, and no other step writes it.
\*   AuditStartedRecordTakesNoBind: no step changes the claim a started record
\*     is bound to.
\*   AuditStartedLeavesOnlyByItsCompletion: a step that takes the record out
\*     of Started takes it to Weighed and leaves its revision.
\*   AuditCompletionNeverMovesTheCount: a step from Started to Weighed leaves
\*     the count.
\*   AuditCompletionOnlyOfTheStartedRevision: such a step carries the revision
\*     the record was started at.
\*   AuditCompletionOnlyOfItsOwnStart: such a step was offered under the count
\*     one below the record's.
\*   AuditNoMarkAtAnUnchangedRevision: a step that takes the record to never
\*     weighed is taken from a record baselined or weighed behind the item's
\*     revision. As worded it also refuses a mark with no record and on a
\*     started or unresolved record.
\*   AuditFirstRecordIsBaselinedOrUnresolved: a step that leaves "no record"
\*     leaves it for baselined or unresolved, unbound and with no start.
\*   AuditUnresolvedLeavesByNothing: no step changes an unresolved record.
\*   AuditNothingWrittenOnAnUntrustedRecord: no step changes a record that is
\*     not trusted, in this module's own words.
\*
\* AuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous. The runner's
\* --mutants mode seeds twenty-one defects, each into a copy of the generated
\* model, and requires TLC to refuse each with the one property it names. A
\* row that names another binding has no witness of its own: the defect
\* start_on_an_untrusted_record reaches it.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* attention_turn_start_audit.sh. Run a deeper bound by hand with:
\*   specs/machines/work_attention_lifecycle/attention_turn_start_audit.sh 6
\*
\* Scope limits: where a store reads the observations (one lock or one
\* transaction with the start), the ledger's rows and what a reopen reads are
\* the shell's part and outside the model; the meerkat-workgraph rows of
\* store::attention_weighing cover both stores'. A record that carries no
\* revision (never weighed, unresolved) cannot be ahead of its item, so an
\* item put back under such a record is not seen by this evidence: the audit
\* takes that step only from a record that stands at the item's revision.
\* Whether a started turn runs, and what a write does to the record, are not
\* modelled: no arm of this machine dispatches a turn, and nothing here
\* resolves an attempt whose completion never comes or an unresolved record.
EXTENDS model

CONSTANT AuditMaxSteps

VARIABLES
    audit_item_revision,     \* the item's revision
    audit_item_claim,        \* "none", "target" (the target's key) or "other"
    audit_claimed_at,        \* claimed_at of the claim under the target's key, else 0
    audit_lease,             \* that claim's lease end, 0 = none
    audit_clock,             \* the store's clock
    audit_claims_made,       \* claims made under the target's key so far
    audit_ledger_epoch,      \* the ledger's epoch
    audit_row_epoch,         \* the epoch the record's row was written in
    audit_row_names_binding, \* the row names this binding's item and target
    audit_offered,           \* the count the last start was offered under
    audit_completed,         \* the revision the last completion carried
    audit_completion_offered, \* the count the last completion was offered under
    audit_started_under,     \* "none", or what the last start was taken under
    audit_projected,         \* the projection the last start carried
    audit_started_revisions  \* the item revisions a start was committed for

itemVars == <<audit_item_revision, audit_item_claim, audit_claimed_at, audit_lease,
              audit_clock, audit_claims_made>>
ledgerVars == <<audit_ledger_epoch, audit_row_epoch, audit_row_names_binding>>
historyVars == <<audit_offered, audit_completed, audit_completion_offered, audit_started_under,
                 audit_projected, audit_started_revisions>>
auditVars == <<itemVars, ledgerVars, historyVars>>

\* The five members of the weighing record.
recordVars == <<weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts,
                started_claimed_at_utc_ms>>

AuditBindingKey == "workattentionbindingkey_1"
AuditItemRevisions == 1..3
AuditOfferedCounts == 0..2
AuditClockMax == 6
AuditLeaseEnd == 4
AuditMaxClaims == 2
AuditMaxEpoch == 2

\* The observations a store hands the machine, read from the item.
ObsClaimedAt == IF audit_item_claim = "target" THEN audit_claimed_at ELSE 0
ObsLease == IF audit_item_claim = "target" THEN audit_lease ELSE 0
ObsHeldElsewhere == audit_item_claim = "other"

\* The claim's meaning in this module's own words.
AuditClaimLive ==
    /\ audit_item_claim = "target"
    /\ (audit_lease = 0 \/ audit_lease > audit_clock)

AuditClaimStands ==
    \/ (bound_claimed_at_utc_ms = 0 /\ audit_item_claim = "none")
    \/ /\ bound_claimed_at_utc_ms # 0
       /\ AuditClaimLive
       /\ bound_claimed_at_utc_ms = audit_claimed_at

\* The ledger's evidence carries the record, in this module's own words.
AuditRecordTrusted ==
    /\ audit_row_epoch = audit_ledger_epoch
    /\ audit_row_names_binding
    /\ weighed_item_revision <= audit_item_revision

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

\* The item is read one revision older than the record stands at: an item
\* put back from an older copy under the ledger. Taken only from a record
\* that carries the item's revision (see the scope limits).
AuditItemReadOlder ==
    /\ weighing_record \in {"Baselined", "Weighed", "Started"}
    /\ weighed_item_revision = audit_item_revision
    /\ audit_item_revision > 1
    /\ audit_item_revision' = audit_item_revision - 1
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
    /\ UNCHANGED ledgerVars
    /\ UNCHANGED historyVars
    /\ \/ AuditClaimUnderTheTargetsKey
       \/ AuditRelease
       \/ AuditClaimUnderAnotherKey
       \/ AuditItemWrite
       \/ AuditItemReadOlder
       \/ AuditTick

\* The ledger's steps. None of them is a machine step.

\* The store is told that its file was put back from an older copy: the
\* ledger's epoch rises, and the row is of an older epoch from then on.
AuditDeclareRestored ==
    /\ audit_ledger_epoch < AuditMaxEpoch
    /\ audit_ledger_epoch' = audit_ledger_epoch + 1
    /\ UNCHANGED <<audit_row_epoch, audit_row_names_binding>>

\* The row comes to name another item or target than this binding's.
AuditRowNamesAnother ==
    /\ audit_row_names_binding
    /\ audit_row_names_binding' = FALSE
    /\ UNCHANGED <<audit_ledger_epoch, audit_row_epoch>>

AuditLedgerStep ==
    /\ UNCHANGED vars
    /\ UNCHANGED itemVars
    /\ UNCHANGED historyVars
    /\ \/ AuditDeclareRestored
       \/ AuditRowNamesAnother

\* The machine's steps, each handed the observations read from the item and
\* the ledger.

\* The first record, under either origin, at the item's revision. Its row is
\* written in the ledger's epoch and names this binding.
AuditInitialize ==
    /\ \E origin \in {"BindingCreated", "EarlierStartUnresolved"} :
         \/ InitializeWeighingAtCreation(origin, audit_item_revision)
         \/ InitializeWeighingUnresolved(origin, audit_item_revision)
    /\ audit_row_epoch' = audit_ledger_epoch
    /\ audit_row_names_binding' = TRUE
    /\ UNCHANGED audit_ledger_epoch
    /\ UNCHANGED historyVars

\* The unweighed mark, handed the item's revision as a store reads it.
AuditMark ==
    /\ \/ MarkUnweighedClaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                               audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
       \/ MarkUnweighedUnclaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease,
                                 audit_clock, audit_row_epoch, audit_ledger_epoch,
                                 audit_row_names_binding)
    /\ UNCHANGED historyVars

\* The claim binding.
AuditBind ==
    /\ BindClaimActive(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                       audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    /\ UNCHANGED historyVars

\* The committed start, under any offered count, for a projection at or one
\* behind the item.
AuditStart ==
    /\ \E offered \in AuditOfferedCounts :
         \E projected \in {audit_item_revision, audit_item_revision - 1} :
           /\ TurnStartFirst(revision, projected, audit_item_revision, offered,
                             ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere,
                             audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
           /\ audit_offered' = offered
           /\ audit_projected' = projected
    /\ audit_started_under' = IF AuditClaimLive THEN "live" ELSE "unclaimed"
    /\ audit_started_revisions' = audit_started_revisions \cup {audit_item_revision}
    /\ UNCHANGED <<audit_completed, audit_completion_offered>>

\* The completion, for any revision and offered count.
AuditComplete ==
    /\ \E completed \in AuditItemRevisions :
         \E offered \in AuditOfferedCounts :
           /\ TurnCompletedActive(revision, completed, offered, audit_item_revision,
                                  audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
           /\ audit_completed' = completed
           /\ audit_completion_offered' = offered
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
    /\ \/ AuditInitialize
       \/ /\ UNCHANGED ledgerVars
          /\ \/ AuditMark
             \/ AuditBind
             \/ AuditStart
             \/ AuditComplete
             \/ AuditLifecycle

AuditNext ==
    \/ AuditItemStep
    \/ AuditLedgerStep
    \/ AuditMachineStep

AuditInit ==
    /\ Init
    /\ audit_item_revision = 1
    /\ audit_item_claim = "none"
    /\ audit_claimed_at = 0
    /\ audit_lease = 0
    /\ audit_clock = 1
    /\ audit_claims_made = 0
    /\ audit_ledger_epoch = 1
    /\ audit_row_epoch = 1
    /\ audit_row_names_binding = TRUE
    /\ audit_offered = 0
    /\ audit_completed = 0
    /\ audit_completion_offered = 0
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

AuditNoStartBesideAnotherOwnersClaim ==
    [][AuditStartStep => audit_item_claim # "other"]_<<vars, auditVars>>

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

AuditCompletionOnlyOfItsOwnStart ==
    [][AuditCompletionStep => weighing_starts = audit_completion_offered' + 1]_<<vars, auditVars>>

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
         AuditStandsBehindTheItem]_<<vars, auditVars>>

AuditOnlyAStartWritesItsClaim ==
    [][/\ (AuditStartStep => started_claimed_at_utc_ms' = bound_claimed_at_utc_ms)
       /\ (~AuditStartStep => started_claimed_at_utc_ms' = started_claimed_at_utc_ms)]_<<vars, auditVars>>

AuditStartedRecordTakesNoBind ==
    [][weighing_record = "Started" =>
         bound_claimed_at_utc_ms' = bound_claimed_at_utc_ms]_<<vars, auditVars>>

AuditFirstRecordIsBaselinedOrUnresolved ==
    [][(weighing_record = "NoRecord" /\ weighing_record' # "NoRecord") =>
         /\ weighing_record' \in {"Baselined", "Unresolved"}
         /\ bound_claimed_at_utc_ms' = 0
         /\ weighing_starts' = 0]_<<vars, auditVars>>

AuditUnresolvedLeavesByNothing ==
    [][weighing_record = "Unresolved" => UNCHANGED recordVars]_<<vars, auditVars>>

AuditNothingWrittenOnAnUntrustedRecord ==
    [][(weighing_record # "NoRecord" /\ ~AuditRecordTrusted) =>
         UNCHANGED recordVars]_<<vars, auditVars>>

\* How many classification arms are enabled for the current observation.
AuditEnabledClassifications ==
    (IF ENABLED ClassifyWeighingNoRecord(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
       THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingUntrusted(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingUnresolved(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingClaimLost(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingClaimChanged(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingNeverWeighed(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingStartedBehind(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingStartedCurrent(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingBehind(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingCurrent(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingNotActivePaused(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingNotActiveSuperseded(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingNotActiveStopped(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)

AuditVerdictExactlyOne == AuditEnabledClassifications = 1

\* The verdict for the current observation is ClaimLost, Untrusted,
\* Unresolved, or Started.
AuditReadsClaimLost ==
    ENABLED ClassifyWeighingClaimLost(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditReadsUntrusted ==
    ENABLED ClassifyWeighingUntrusted(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditReadsUnresolved ==
    ENABLED ClassifyWeighingUnresolved(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditReadsStarted ==
    \/ ENABLED ClassifyWeighingStartedBehind(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED ClassifyWeighingStartedCurrent(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)

\* A start at the item's revision under `offered` is enabled now.
AuditStartEnabledUnder(offered) ==
    ENABLED TurnStartFirst(revision, audit_item_revision, audit_item_revision, offered,
                           ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere,
                           audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditNoStartEnabled == \A offered \in AuditOfferedCounts : ~AuditStartEnabledUnder(offered)

\* A completion of the started revision offered under `offered` is enabled
\* now.
AuditCompletionEnabledUnder(offered) ==
    ENABLED TurnCompletedActive(revision, weighed_item_revision, offered, audit_item_revision,
                                audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)

\* A mark is enabled now, by either arm.
AuditMarkEnabled ==
    \/ ENABLED MarkUnweighedClaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease,
                                    audit_clock, audit_row_epoch, audit_ledger_epoch,
                                    audit_row_names_binding)
    \/ ENABLED MarkUnweighedUnclaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease,
                                      audit_clock, audit_row_epoch, audit_ledger_epoch,
                                      audit_row_names_binding)

\* The claim bind is enabled now.
AuditBindEnabled ==
    ENABLED BindClaimActive(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                            audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)

\* Reachability goals, each checked as an expected violation of its negation.
\* A start commits under a live claim in the target's key.
AuditWitnessStartUnderALiveClaim == audit_started_under = "live"
\* The lease of the target's claim lapses with no write, and the verdict is
\* ClaimLost.
AuditWitnessLapsedLeaseReadAsClaimLost ==
    /\ audit_item_claim = "target"
    /\ audit_lease # 0
    /\ audit_lease <= audit_clock
    /\ bound_claimed_at_utc_ms # 0
    /\ AuditReadsClaimLost
\* The bound claim is released and nobody holds the item: ClaimLost.
AuditWitnessReleasedClaimReadAsClaimLost ==
    /\ audit_item_claim = "none"
    /\ AuditReadsClaimLost
\* The item is held under another owner key and the record was bound: ClaimLost.
AuditWitnessClaimUnderAnotherKeyReadAsClaimLost ==
    /\ audit_item_claim = "other"
    /\ bound_claimed_at_utc_ms # 0
    /\ AuditReadsClaimLost
\* A record never bound and owed, the item held under another owner key:
\* ClaimLost, and no start is enabled under any offered count.
AuditWitnessNoStartBesideAnotherOwnersClaim ==
    /\ audit_item_claim = "other"
    /\ bound_claimed_at_utc_ms = 0
    /\ AuditOwed
    /\ phase = "Active"
    /\ AuditRecordTrusted
    /\ AuditReadsClaimLost
    /\ AuditNoStartEnabled
\* A record never bound and owed, the target's own claim lapsed with no
\* write: ClaimLost, and no start is enabled.
AuditWitnessNoStartOnTheTargetsLapsedClaim ==
    /\ audit_item_claim = "target"
    /\ audit_lease # 0
    /\ audit_lease <= audit_clock
    /\ bound_claimed_at_utc_ms = 0
    /\ AuditOwed
    /\ phase = "Active"
    /\ AuditRecordTrusted
    /\ AuditReadsClaimLost
    /\ AuditNoStartEnabled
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
    /\ AuditRecordTrusted
    /\ AuditNoStartEnabled
\* A started record under a new live claim of the target: the verdict is
\* Started and the claim bind is not enabled.
AuditWitnessStartedUnderANewClaimReadAsStarted ==
    /\ weighing_record = "Started"
    /\ phase = "Active"
    /\ AuditClaimLive
    /\ bound_claimed_at_utc_ms # audit_claimed_at
    /\ AuditRecordTrusted
    /\ AuditReadsStarted
    /\ ~AuditBindEnabled
\* A record weighed at the item's revision, on an Active binding: no mark is
\* enabled.
AuditWitnessMarkAtAnUnchangedRevisionRefused ==
    /\ weighing_record = "Weighed"
    /\ weighed_item_revision = audit_item_revision
    /\ phase = "Active"
    /\ AuditRecordTrusted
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
    /\ weighed_item_revision = 3
\* The second start is outstanding: the completion offered under the passed
\* count (the first start's, arriving late) is not enabled; its own is.
AuditWitnessLateCompletionCompletesNothing ==
    /\ weighing_starts = 2
    /\ weighing_record = "Started"
    /\ phase = "Active"
    /\ AuditRecordTrusted
    /\ ~AuditCompletionEnabledUnder(0)
    /\ AuditCompletionEnabledUnder(1)
\* No record on an Active binding after a machine step, the item moved: no
\* mark and no start is enabled.
AuditWitnessMissingRecordTakesNoMarkAndNoStart ==
    /\ weighing_record = "NoRecord"
    /\ phase = "Active"
    /\ model_step_count >= 1
    /\ audit_item_revision > 1
    /\ ~AuditMarkEnabled
    /\ AuditNoStartEnabled
\* An unresolved record on an Active binding, the item moved: the verdict is
\* Unresolved, and no mark, no bind and no start is enabled.
AuditWitnessUnresolvedStartsNothing ==
    /\ weighing_record = "Unresolved"
    /\ phase = "Active"
    /\ audit_item_revision > 1
    /\ AuditClaimLive
    /\ AuditRecordTrusted
    /\ AuditReadsUnresolved
    /\ ~AuditMarkEnabled
    /\ ~AuditBindEnabled
    /\ AuditNoStartEnabled
\* A record of an older epoch than the ledger's, behind the item: the verdict
\* is Untrusted, and no mark and no start is enabled.
AuditWitnessOlderEpochReadAsUntrusted ==
    /\ weighing_record = "Baselined"
    /\ weighed_item_revision < audit_item_revision
    /\ phase = "Active"
    /\ audit_row_epoch # audit_ledger_epoch
    /\ audit_row_names_binding
    /\ AuditReadsUntrusted
    /\ ~AuditMarkEnabled
    /\ AuditNoStartEnabled
\* A started record ahead of its item: Untrusted, and its own completion is
\* not enabled.
AuditWitnessRowAheadOfItsItemReadAsUntrusted ==
    /\ weighing_record = "Started"
    /\ weighing_starts = 1
    /\ weighed_item_revision > audit_item_revision
    /\ phase = "Active"
    /\ audit_row_epoch = audit_ledger_epoch
    /\ audit_row_names_binding
    /\ AuditReadsUntrusted
    /\ ~AuditCompletionEnabledUnder(0)

NotAuditWitnessStartUnderALiveClaim == ~AuditWitnessStartUnderALiveClaim
NotAuditWitnessLapsedLeaseReadAsClaimLost == ~AuditWitnessLapsedLeaseReadAsClaimLost
NotAuditWitnessReleasedClaimReadAsClaimLost == ~AuditWitnessReleasedClaimReadAsClaimLost
NotAuditWitnessClaimUnderAnotherKeyReadAsClaimLost ==
    ~AuditWitnessClaimUnderAnotherKeyReadAsClaimLost
NotAuditWitnessNoStartBesideAnotherOwnersClaim == ~AuditWitnessNoStartBesideAnotherOwnersClaim
NotAuditWitnessNoStartOnTheTargetsLapsedClaim == ~AuditWitnessNoStartOnTheTargetsLapsedClaim
NotAuditWitnessPassedCountStartsNothing == ~AuditWitnessPassedCountStartsNothing
NotAuditWitnessUnclaimedStartStandsUnbound == ~AuditWitnessUnclaimedStartStandsUnbound
NotAuditWitnessSecondStartUnderTheNextCount == ~AuditWitnessSecondStartUnderTheNextCount
NotAuditWitnessStartOutstandingStartsNothing == ~AuditWitnessStartOutstandingStartsNothing
NotAuditWitnessStartedUnderANewClaimReadAsStarted ==
    ~AuditWitnessStartedUnderANewClaimReadAsStarted
NotAuditWitnessMarkAtAnUnchangedRevisionRefused ==
    ~AuditWitnessMarkAtAnUnchangedRevisionRefused
NotAuditWitnessMarkAfterTheItemMovedAccepted == ~AuditWitnessMarkAfterTheItemMovedAccepted
NotAuditWitnessLateCompletionCompletesNothing == ~AuditWitnessLateCompletionCompletesNothing
NotAuditWitnessMissingRecordTakesNoMarkAndNoStart ==
    ~AuditWitnessMissingRecordTakesNoMarkAndNoStart
NotAuditWitnessUnresolvedStartsNothing == ~AuditWitnessUnresolvedStartsNothing
NotAuditWitnessOlderEpochReadAsUntrusted == ~AuditWitnessOlderEpochReadAsUntrusted
NotAuditWitnessRowAheadOfItsItemReadAsUntrusted == ~AuditWitnessRowAheadOfItsItemReadAsUntrusted
====
