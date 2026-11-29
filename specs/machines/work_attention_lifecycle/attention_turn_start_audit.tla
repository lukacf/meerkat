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
\* clock, whether another owner key holds the item, the host's switch
\* (starting attention turns is opt-in), and the ledger's evidence for the
\* record (the epoch its row was written in, the ledger's epoch, whether the
\* row names this binding). It owns what they mean:
\*
\*   - a record begins by one input only: baselined at the item's revision
\*     (an Active binding only), never weighed (an Active binding that
\*     pursues its item and was made by another than its target: its first
\*     turn is owed for the item as it stands), or unresolved; nothing
\*     else leaves "no record"; who made the binding is the creating act's
\*     word; a binding made by an act that does not say who made it, in
\*     place of one whose record owed a turn nobody started (it was marked,
\*     or its item had moved past the revision it stood at), begins
\*     unresolved: it neither starts that work nor clears it, and the
\*     reconciliation that opens it leaves it baselined, so that only a
\*     later write owes a turn again; a pursuing
\*     replacement made by another than its target owes its first turn as
\*     any such creation does, and one its own target made is baselined;
\*     the replaced record is
\*     a raw fact the store reads from its row;
\*   - the claim is live when it is in the target's key and its lease has not
\*     ended by the clock;
\*   - the record's claim stands when the record was never bound and nobody
\*     holds the item (not the target, live or lapsed, and no other owner
\*     key), or when it is bound to the very claim that is live;
\*   - a record of another epoch than the ledger's, a record whose row names
\*     another binding and a record ahead of its item are not trusted, and
\*     nothing is written on a record that is not trusted;
\*   - a start commits only while the host has opted in, only on a trusted
\*     record, only while the claim stands, only for the item's current
\*     revision, only when a turn is owed and only under the count the
\*     hand-over was offered under, and it keeps the claim it was made under;
\*   - a record at Started is never owed, takes no claim bind, and leaves
\*     Started only by the completion of that very start, by its withdrawal
\*     or by a reconciliation: an attempt whose completion never comes is
\*     started again by nothing;
\*   - a withdrawal takes back exactly one start (the revision it was decided
\*     at and the count it was offered under) and leaves the turn owed with
\*     its count spent; the machine cannot know that the hand-over was
\*     refused: that is the sender's word;
\*   - an unresolved record leaves only by a reconciliation;
\*   - a reconciliation is taken only on a record at Started or unresolved,
\*     or on a record of an older ledger epoch or ahead of its item whatever
\*     its value, never on a row that names another binding, only with the
\*     host's grant, only with the item's revision as its fence and only for
\*     the count of the attempt it names; it leaves the record baselined at
\*     the item's revision with its count and its claims kept, in a row of
\*     the ledger's epoch, so nothing is owed for that revision; it is the
\*     one write the machine takes on a record that is not trusted;
\*   - a pursuer's write (a write to the item by the binding's own target
\*     or another pursuer of it, which a running process weighs for
\*     nobody) moves a record that stands at a revision by exactly one
\*     revision, to the revision the write left the item at and never past
\*     the item, in an Active or Paused binding; it is refused on a started
\*     record, on a marked or unresolved one and on a missing one, and it
\*     changes nothing but the weighed revision; who wrote is the
\*     pursuit's word;
\*   - a mark reopens nothing and brings nothing into being: it is refused
\*     with no record, on an unresolved or started record and on a record
\*     baselined or weighed at the item's revision;
\*   - a completion counts only for the revision its turn was started at and
\*     only for its own start (the count is its offer's plus one), never
\*     moves the count, and is taken in every phase of the binding; it
\*     leaves the record weighed at the revision the executor says the
\*     turn's own writes left the item at, never before the started
\*     revision and never past the item; marks,
\*     completions, withdrawals and reconciliations do not ask the host's
\*     switch;
\*   - continuity is carried when the host's witness names the ledger, is of
\*     the ledger's epoch and counts as many committed starts and as many
\*     committed resolutions as the ledger does; a start commits only while
\*     it is carried, and an Active binding whose host has opted in answers
\*     "continuity not carried" otherwise, whatever its record says; a
\*     completion, a withdrawal and a reconciliation are taken only while
\*     it is carried, so nothing leaves "started" or "unresolved" on a
\*     ledger the witness does not carry; a record is bound to a claim
\*     only while it is carried; a mark does not ask it;
\*   - a reconciliation states what it reaches for: under the scope of the
\*     records behind a boundary it is refused on a record started in the
\*     ledger's current epoch, which only the named act takes;
\*   - asked whether one attempt may be handed over again, the machine
\*     answers "hand over again" only when the binding is Active, the host
\*     has opted in, continuity is carried, the record is trusted and
\*     started at that attempt's count, the record's claim is not lost
\*     (the target holds a live claim, or the record was never bound and
\*     nobody holds the item), the target offered is the one the start was
\*     recorded for, and the caller states a de-duplication; the ask
\*     writes nothing.
\*
\* Which origin a first record is given (baselined or unresolved) is
\* derived by the store, from the item's rows, the ledger's boundary and
\* whether the goal is a re-creation. The audit draws the origin freely
\* and does not cover that derivation; the meerkat-workgraph rows do.
\*
\* The generated model can say none of this about where the observations
\* come from: it draws each of them freely. This audit keeps the generated
\* model unchanged and states the item, the clock, the host and the ledger
\* itself: one item whose revision rises (and may be read at an older
\* revision than the record stands at: an item put back under the ledger),
\* which is unclaimed, claimed under the target's key (each such claim with
\* its own claimed_at and a lease end of none or AuditLeaseEnd) or claimed
\* under another key; a clock that only moves forward; a switch the host
\* turns on and off; and a ledger whose epoch may be raised and whose row may
\* come to name another binding. Every observation handed to a generated arm
\* is read from them. The audit states "the claim stands" and "the record is
\* trusted" in its own words below, not through the generated helpers and
\* guards, so a wrong one is refused.
\*
\* THIS AUDIT IS OF THE MACHINE ALONE. It has no store, no file and no
\* reopen: that a record is read back as written, that a missing row reads as
\* no record, and that the first record is written with its binding and by
\* nothing else are held by the meerkat-workgraph rows, not here. Its
\* observations come from one item and one binding, and they are never
\* contradictory (the target's claim and another owner's at once): the
\* generated model's own check, which draws every input freely, covers that.
\*
\* Steps explored: the item's steps (a claim under the target's key, a
\* release, a claim under another key, a write, a tick of the clock, the item
\* read one revision older), the host's (the switch turned on or off), the
\* ledger's (the epoch raised, the row naming another binding) and the
\* machine's (the first record under either origin and in any phase, the
\* unweighed mark, the claim binding, the start under any offered count and
\* a projection at or one behind the item, the completion and the
\* withdrawal for any revision and offered count in any phase, the
\* reconciliation under either grant with any fence and for any count, a
\* pause, a resume and a supersede). The start, the completion, the
\* withdrawal and the reconciliation are offered in every state, whatever a
\* shell would have asked first: the properties are the machine's own.
\*
\* CONTINUITY IS THE ONE PROPERTY THAT RESTS ON AN ORDER. The start, the
\* bind, the three resolutions and the attempt ask do not compare the
\* witness's values themselves: they take a boolean, the machine's answer
\* to the continuity observation. That the boolean handed to an act is the
\* answer for the values of that act's own transaction is the order
\* observe-then-act, kept by the store (one function sets the member, and
\* a reading that asked no witness is not carried) and stated here by
\* AuditCarried, which derives the boolean from the Observe arms being
\* enabled on the audit's own values. No arm can refuse a stale answer.
\*
\* The fourteen generated classification arms (twelve in the catalog, one of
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
\*   AuditNoStartWhileOptedOut: such a step is taken only while the host's
\*     switch is on.
\*   AuditOneStartPerOfferedCount: such a step raises the count by exactly
\*     one, from the count it was offered under.
\*   AuditNoStartWhenNotActive: such a step is taken only from Active.
\*   AuditStartOnlyWhenOwed: such a step is taken from a record that is never
\*     weighed, or baselined or weighed behind the item's revision.
\*   AuditStartOnlyForTheCurrentProjection: such a step carried a projection
\*     equal to the item's revision.
\*   AuditNoSecondStartAtARevision: the revision such a step weighs was never
\*     started before, since the last reconciliation (a reconciliation
\*     accounts for the starts before it) and but for a start that was
\*     withdrawn. It is per binding.
\*   AuditOnlyAStartWritesItsClaim: such a step writes the claim the record is
\*     bound to into the start's own member, and no other step writes it.
\*   AuditStartedRecordTakesNoBind: no step changes the claim a started record
\*     is bound to.
\*   AuditStartedLeavesOnlyByItsEndOrAReconciliation: a step that takes the
\*     record out of Started takes it to Weighed and leaves its revision, or
\*     is a withdrawal and takes it to never weighed, or is a reconciliation
\*     and takes it to Baselined.
\*   AuditWithdrawalOnlyOfItsOwnStart: a withdrawal is taken from Started,
\*     names the started revision and the count one below the record's, and
\*     leaves the count and the claims.
\*   AuditCompletionNeverMovesTheCount: a step from Started to Weighed leaves
\*     the count.
\*   AuditCompletionOnlyOfTheStartedRevision: such a step carries the revision
\*     the record was started at.
\*   AuditCompletionOnlyOfItsOwnStart: such a step was offered under the count
\*     one below the record's.
\*   AuditNoMarkAtAnUnchangedRevision: a step that takes the record to never
\*     weighed is a withdrawal, or is taken from a record baselined or weighed
\*     behind the item's revision. As worded it also refuses a mark with no
\*     record and on a started or unresolved record.
\*   AuditFirstRecordIsBaselinedOrUnresolved: a step that leaves "no record"
\*     leaves it for baselined or unresolved, unbound and with no start.
\*   AuditFirstRecordOffActiveIsUnresolved: such a step taken from a binding
\*     that is not Active leaves it for unresolved.
\*   AuditUnresolvedLeavesOnlyByAReconciliation: a step that changes an
\*     unresolved record is a reconciliation, takes it to Baselined and
\*     leaves its claims and its count.
\*   AuditNothingWrittenOnAnUntrustedRecord: no step changes a record that is
\*     not trusted, in this module's own words, but a reconciliation of a row
\*     that names this binding.
\*   AuditReconciliationOnlyOfAnOpenOrUncarriedRecord: a reconciliation is
\*     taken from a record whose row names this binding and that is at
\*     Started or unresolved, of an older ledger epoch, or ahead of its item.
\*   AuditReconciliationOnlyWhenGranted: it carried the host's grant.
\*   AuditReconciliationOnlyAtTheItemRevision: its fence was the item's
\*     revision, and it leaves the record baselined at that revision.
\*   AuditReconciliationOnlyOfTheNamedAttempt: it named the record's count,
\*     and it leaves the count.
\*
\* AuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous. The runner's
\* --mutants mode seeds its defects, each into a copy of the generated model,
\* and requires TLC to refuse each with the one property it names. Every
\* trust conjunct (the row's epoch, the row's binding, the record not ahead
\* of its item) of every writing arm has a defect of its own, with one
\* exception: "not ahead of its item" on the start and on the two marks has
\* none, because it is implied there (a record ahead of its item is never
\* owed and never marked, and a never weighed record carries no revision),
\* so a model without that conjunct is refused by nothing.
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
\* modelled: no arm of this machine dispatches a turn. What backs the host's
\* grant of a reconciliation is not modelled either: the grant is a value the
\* audit draws freely.
EXTENDS model

CONSTANT AuditMaxSteps

VARIABLES
    audit_item_revision,     \* the item's revision
    audit_item_claim,        \* "none", "target" (the target's key) or "other"
    audit_claimed_at,        \* claimed_at of the claim under the target's key, else 0
    audit_lease,             \* that claim's lease end, 0 = none
    audit_clock,             \* the store's clock
    audit_claims_made,       \* claims made under the target's key so far
    audit_enabled,           \* the host's switch: starting turns is opted in
    audit_ledger_epoch,      \* the ledger's epoch
    audit_row_epoch,         \* the epoch the record's row was written in
    audit_row_names_binding, \* the row names this binding's item and target
    audit_offered,           \* the count the last start was offered under
    audit_completed,         \* the revision the last completion carried
    audit_completion_offered, \* the count the last completion was offered under
    audit_started_under,     \* "none", or what the last start was taken under
    audit_projected,         \* the projection the last start carried
    audit_started_revisions, \* the item revisions a start was committed for
    audit_reconciled,        \* how many reconciliations were taken
    audit_reconcile_grant,   \* the grant the last reconciliation carried
    audit_reconcile_fence,   \* the item revision the last reconciliation named
    audit_reconcile_offered, \* the count the last reconciliation named
    audit_reconciled_from,   \* the record's value before the last reconciliation
    audit_withdrawn,         \* how many withdrawals were taken
    audit_withdrawn_revision, \* the revision the last withdrawal named
    audit_withdrawal_offered, \* the count the last withdrawal named
    audit_start_continuity,  \* "none", or the continuity the last start was taken under
    audit_resolution_continuity \* "none", or the continuity the last resolution was taken under

itemVars == <<audit_item_revision, audit_item_claim, audit_claimed_at, audit_lease,
              audit_clock, audit_claims_made>>
hostVars == <<audit_enabled>>
ledgerVars == <<audit_ledger_epoch, audit_row_epoch, audit_row_names_binding>>
turnVars == <<audit_offered, audit_completed, audit_completion_offered, audit_started_under,
              audit_projected, audit_started_revisions>>
reconcileVars == <<audit_reconciled, audit_reconcile_grant, audit_reconcile_fence,
                   audit_reconcile_offered, audit_reconciled_from>>
withdrawVars == <<audit_withdrawn, audit_withdrawn_revision, audit_withdrawal_offered>>
continuityVars == <<audit_start_continuity, audit_resolution_continuity>>
historyVars == <<turnVars, reconcileVars, withdrawVars, continuityVars>>
auditVars == <<itemVars, hostVars, ledgerVars, historyVars>>

\* The five members of the weighing record.
recordVars == <<weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts,
                started_claimed_at_utc_ms>>

AuditBindingKey == "workattentionbindingkey_1"
AuditItemRevisions == 1..3
AuditOfferedCounts == 0..2
AuditGrants == {"NotGranted", "HostOperator"}
AuditOrigins == {"BindingCreated", "EarlierStartUnresolved"}
AuditScopes == {"NamedRecord", "RecordsBehindTheBoundary"}
\* Who made the binding, and two modes: the one that pursues and one that
\* does not.
AuditCreators == {"NotStated", "Target", "AnotherThanTheTarget"}
AuditModes == {"Pursue", "Review"}
\* The record of a binding that is being replaced, as its row holds it ("no
\* record" when nothing is replaced), and whether it owed a turn nobody
\* started, in this module's own words.
AuditReplacedRecords ==
    {"NoRecord", "NeverWeighed", "Baselined", "Weighed", "Started", "Unresolved"}
AuditReplacedRevisions == 0..3
AuditReplacedOwes(rrec, rrev) ==
    \/ rrec = "NeverWeighed"
    \/ (rrec \in {"Baselined", "Weighed"} /\ rrev < audit_item_revision)
AuditClockMax == 6
AuditLeaseEnd == 4
AuditMaxClaims == 2
AuditMaxEpoch == 2

\* What the host's continuity witness can say of the ledger. The audit does
\* not model the witness or the ledger's counts: for every act it hands the
\* machine's continuity input the six raw values of one of these five
\* readings, and hands the machine's answer back with the act's own input.
\* The machine owns the comparison. The ledger's own two
\* counts are 0 throughout; a reading that differs in a count says 1.
AuditContinuities ==
    {"carried", "names_nothing", "other_epoch", "starts_differ", "resolutions_differ"}
ObsWitnessNames(continuity) == continuity # "names_nothing"
ObsWitnessEpoch(continuity) ==
    IF continuity = "other_epoch" THEN audit_ledger_epoch + 1 ELSE audit_ledger_epoch
ObsWitnessStarts(continuity) == IF continuity = "starts_differ" THEN 1 ELSE 0
ObsWitnessResolutions(continuity) == IF continuity = "resolutions_differ" THEN 1 ELSE 0

\* The machine's own answer whether a reading of the witness carries the
\* ledger. The audit asks it of the continuity arm of the binding's phase and
\* hands it back with every other input, as the store does.
AuditCarried(continuity) ==
    \/ ENABLED ObserveContinuityCarriedActive(ObsWitnessNames(continuity), ObsWitnessEpoch(continuity), audit_ledger_epoch, ObsWitnessStarts(continuity), 0, ObsWitnessResolutions(continuity), 0)
    \/ ENABLED ObserveContinuityCarriedPaused(ObsWitnessNames(continuity), ObsWitnessEpoch(continuity), audit_ledger_epoch, ObsWitnessStarts(continuity), 0, ObsWitnessResolutions(continuity), 0)
    \/ ENABLED ObserveContinuityCarriedSuperseded(ObsWitnessNames(continuity), ObsWitnessEpoch(continuity), audit_ledger_epoch, ObsWitnessStarts(continuity), 0, ObsWitnessResolutions(continuity), 0)
    \/ ENABLED ObserveContinuityCarriedStopped(ObsWitnessNames(continuity), ObsWitnessEpoch(continuity), audit_ledger_epoch, ObsWitnessStarts(continuity), 0, ObsWitnessResolutions(continuity), 0)
AuditNotCarried(continuity) ==
    \/ ENABLED ObserveContinuityNotCarriedActive(ObsWitnessNames(continuity), ObsWitnessEpoch(continuity), audit_ledger_epoch, ObsWitnessStarts(continuity), 0, ObsWitnessResolutions(continuity), 0)
    \/ ENABLED ObserveContinuityNotCarriedPaused(ObsWitnessNames(continuity), ObsWitnessEpoch(continuity), audit_ledger_epoch, ObsWitnessStarts(continuity), 0, ObsWitnessResolutions(continuity), 0)
    \/ ENABLED ObserveContinuityNotCarriedSuperseded(ObsWitnessNames(continuity), ObsWitnessEpoch(continuity), audit_ledger_epoch, ObsWitnessStarts(continuity), 0, ObsWitnessResolutions(continuity), 0)
    \/ ENABLED ObserveContinuityNotCarriedStopped(ObsWitnessNames(continuity), ObsWitnessEpoch(continuity), audit_ledger_epoch, ObsWitnessStarts(continuity), 0, ObsWitnessResolutions(continuity), 0)

\* The answer is the comparison: carried for the reading that names the
\* ledger, is of its epoch and is level in both counts, and for no other.
AuditContinuityAnswersTheComparison ==
    \A continuity \in AuditContinuities :
      /\ AuditCarried(continuity) <=> continuity = "carried"
      /\ AuditNotCarried(continuity) <=> continuity # "carried"

\* The observations a store hands the machine, read from the item.
ObsClaimedAt == IF audit_item_claim = "target" THEN audit_claimed_at ELSE 0
ObsLease == IF audit_item_claim = "target" THEN audit_lease ELSE 0
ObsHeldElsewhere == audit_item_claim = "other"

\* The claim's meaning in this module's own words.
AuditClaimLive ==
    /\ audit_item_claim = "target"
    /\ (audit_lease = 0 \/ audit_lease > audit_clock)

\* The record's claim is not lost when the target holds a live claim, or
\* when nothing says a claim was or is there: the record was never bound
\* and nobody holds the item.
AuditClaimNotLost ==
    \/ AuditClaimLive
    \/ (bound_claimed_at_utc_ms = 0 /\ audit_item_claim = "none")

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
    /\ UNCHANGED hostVars
    /\ UNCHANGED ledgerVars
    /\ UNCHANGED historyVars
    /\ \/ AuditClaimUnderTheTargetsKey
       \/ AuditRelease
       \/ AuditClaimUnderAnotherKey
       \/ AuditItemWrite
       \/ AuditItemReadOlder
       \/ AuditTick

\* The host's step: the switch is turned on or off. Not a machine step.
AuditHostStep ==
    /\ UNCHANGED vars
    /\ UNCHANGED itemVars
    /\ UNCHANGED ledgerVars
    /\ UNCHANGED historyVars
    /\ audit_enabled' = ~audit_enabled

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
    /\ UNCHANGED hostVars
    /\ UNCHANGED historyVars
    /\ \/ AuditDeclareRestored
       \/ AuditRowNamesAnother

\* The machine's steps, each handed the observations read from the item, the
\* host and the ledger.

\* The first record, under either origin, at the item's revision, in the
\* binding's phase. Its row is written in the ledger's epoch and names this
\* binding.
AuditInitialize ==
    /\ \E origin \in AuditOrigins : \E creator \in AuditCreators : \E mode \in AuditModes :
       \E rrec \in AuditReplacedRecords : \E rrev \in AuditReplacedRevisions :
         \/ InitializeWeighingAtCreation(origin, audit_item_revision, creator, mode, rrec, rrev)
         \/ InitializeWeighingOwed(origin, audit_item_revision, creator, mode, rrec, rrev)
         \/ InitializeWeighingUnresolvedOverOwedWork(origin, audit_item_revision, creator, mode, rrec, rrev)
         \/ InitializeWeighingUnresolved(origin, audit_item_revision, creator, mode, rrec, rrev)
         \/ InitializeWeighingUnresolvedNotActivePaused(origin, audit_item_revision, creator, mode, rrec, rrev)
         \/ InitializeWeighingUnresolvedNotActiveSuperseded(origin, audit_item_revision, creator, mode, rrec, rrev)
         \/ InitializeWeighingUnresolvedNotActiveStopped(origin, audit_item_revision, creator, mode, rrec, rrev)
    /\ audit_row_epoch' = audit_ledger_epoch
    /\ audit_row_names_binding' = TRUE
    /\ UNCHANGED audit_ledger_epoch
    /\ UNCHANGED historyVars

\* The unweighed mark, handed the item's revision as a store reads it.
AuditMark ==
    /\ \/ MarkUnweighedClaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                               audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, "NotStated", FALSE)
       \/ MarkUnweighedUnclaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease,
                                 audit_clock, audit_row_epoch, audit_ledger_epoch,
                                 audit_row_names_binding, "NotStated", FALSE)
    /\ UNCHANGED historyVars

\* When a creation owes a turn, stated on the arms themselves: no history
\* of who made the binding is kept. The owed first record is enabled only
\* for a new binding (nothing unresolved before it) made by another than
\* its target in the pursuing mode. That it is taken only in an Active
\* binding is AuditFirstRecordOffActiveIsUnresolved's to say.
AuditCreationOwesOnlyForAnotherThanTheTargetInPursuit ==
    \A origin \in AuditOrigins : \A creator \in AuditCreators : \A mode \in AuditModes :
    \A rrec \in AuditReplacedRecords : \A rrev \in AuditReplacedRevisions :
      ENABLED InitializeWeighingOwed(origin, audit_item_revision, creator, mode, rrec, rrev) =>
        /\ origin = "BindingCreated"
        /\ creator = "AnotherThanTheTarget"
        /\ mode = "Pursue"
\* And the baselined first record is never enabled where the owed one is.
AuditCreationBaselinesOnlyWhenItOwesNothing ==
    \A origin \in AuditOrigins : \A creator \in AuditCreators : \A mode \in AuditModes :
    \A rrec \in AuditReplacedRecords : \A rrev \in AuditReplacedRevisions :
      ENABLED InitializeWeighingAtCreation(origin, audit_item_revision, creator, mode, rrec, rrev) =>
        /\ origin = "BindingCreated"
        /\ ~(creator = "AnotherThanTheTarget" /\ mode = "Pursue")
        /\ ~(creator = "NotStated" /\ AuditReplacedOwes(rrec, rrev))
\* The unresolved first record of a replacement is enabled only for a new
\* binding whose creating act does not say who made it, in place of a
\* binding that was owed a turn. Such a record is closed: that only a
\* reconciliation opens it is AuditUnresolvedLeavesOnlyByAReconciliation's
\* to say.
AuditUnstatedReplacementOfOwedWorkIsUnresolved ==
    \A origin \in AuditOrigins : \A creator \in AuditCreators : \A mode \in AuditModes :
    \A rrec \in AuditReplacedRecords : \A rrev \in AuditReplacedRevisions :
      ENABLED InitializeWeighingUnresolvedOverOwedWork(origin, audit_item_revision, creator, mode, rrec, rrev) =>
        /\ origin = "BindingCreated"
        /\ creator = "NotStated"
        /\ AuditReplacedOwes(rrec, rrev)

\* The claim binding.
AuditBind ==
    /\ \E continuity \in AuditContinuities :
         BindClaimActive(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                         AuditCarried(continuity),
                         audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    /\ UNCHANGED historyVars

\* A pursuer's write told to the ledger, for any written revision, in the
\* binding's phase.
AuditWeighPursuerWrite ==
    /\ \E written \in AuditItemRevisions :
         \/ WeighPursuerWriteBaselinedActive(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         \/ WeighPursuerWriteBaselinedPaused(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         \/ WeighPursuerWriteWeighedActive(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         \/ WeighPursuerWriteWeighedPaused(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    /\ UNCHANGED historyVars

\* A pursuer's write that left the item at `written` is taken now.
AuditPursuerWriteEnabled(written) ==
    \/ ENABLED WeighPursuerWriteBaselinedActive(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED WeighPursuerWriteBaselinedPaused(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED WeighPursuerWriteWeighedActive(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED WeighPursuerWriteWeighedPaused(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)

\* The committed start, under any offered count, for a projection at or one
\* behind the item.
AuditStart ==
    /\ \E offered \in AuditOfferedCounts :
         \E projected \in {audit_item_revision, audit_item_revision - 1} :
           \E continuity \in AuditContinuities :
             /\ TurnStartFirst(revision, projected, audit_item_revision, offered,
                               ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere,
                               audit_enabled, AuditCarried(continuity),
                               audit_row_epoch, audit_ledger_epoch,
                               audit_row_names_binding)
             /\ audit_offered' = offered
             /\ audit_projected' = projected
             /\ audit_start_continuity' = continuity
    /\ audit_started_under' = IF AuditClaimLive THEN "live" ELSE "unclaimed"
    /\ audit_started_revisions' = audit_started_revisions \cup {audit_item_revision}
    /\ UNCHANGED <<audit_completed, audit_completion_offered>>
    /\ UNCHANGED reconcileVars
    /\ UNCHANGED withdrawVars

\* The completion, for any revision and offered count, in the binding's
\* phase, under any reading of the witness.
AuditComplete ==
    /\ \E completed \in AuditItemRevisions :
         \E offered \in AuditOfferedCounts :
           \E continuity \in AuditContinuities : \E through \in AuditItemRevisions :
             /\ \/ TurnCompletedActive(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedPaused(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedSuperseded(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedStopped(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
             /\ audit_completed' = completed
             /\ audit_completion_offered' = offered
             /\ audit_resolution_continuity' = continuity
    /\ UNCHANGED <<audit_offered, audit_started_under, audit_projected,
                   audit_started_revisions>>
    /\ UNCHANGED reconcileVars
    /\ UNCHANGED withdrawVars

\* The withdrawal, for any revision and offered count, in the binding's
\* phase, under any reading of the witness. A withdrawn start started
\* nothing: its revision may be started again.
AuditWithdraw ==
    /\ \E withdrawn \in AuditItemRevisions :
         \E offered \in AuditOfferedCounts :
           \E continuity \in AuditContinuities :
             /\ \/ WithdrawTurnStartActive(withdrawn, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
                \/ WithdrawTurnStartPaused(withdrawn, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
                \/ WithdrawTurnStartSuperseded(withdrawn, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
                \/ WithdrawTurnStartStopped(withdrawn, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
             /\ audit_withdrawn_revision' = withdrawn
             /\ audit_withdrawal_offered' = offered
             /\ audit_resolution_continuity' = continuity
    /\ audit_withdrawn' = audit_withdrawn + 1
    /\ audit_started_revisions' = audit_started_revisions \ {weighed_item_revision}
    /\ UNCHANGED <<audit_offered, audit_completed, audit_completion_offered, audit_started_under,
                   audit_projected>>
    /\ UNCHANGED reconcileVars

\* The reconciliation, in the binding's phase, under either grant, with any
\* fence, for any count and under any reading of the witness. Its row is
\* written in the ledger's epoch.
AuditReconcile ==
    /\ \E grant \in AuditGrants :
         \E fence \in AuditItemRevisions :
           \E offered \in AuditOfferedCounts :
             \E continuity \in AuditContinuities : \E scope \in AuditScopes :
               /\ \/ ReconcileWeighingActive(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, FALSE)
                  \/ ReconcileWeighingPaused(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, FALSE)
                  \/ ReconcileWeighingSuperseded(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, FALSE)
                  \/ ReconcileWeighingStopped(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, FALSE)
               /\ audit_reconcile_grant' = grant
               /\ audit_reconcile_fence' = fence
               /\ audit_reconcile_offered' = offered
               /\ audit_resolution_continuity' = continuity
    /\ audit_reconciled' = audit_reconciled + 1
    /\ audit_reconciled_from' = weighing_record
    /\ audit_row_epoch' = audit_ledger_epoch
    /\ UNCHANGED <<audit_ledger_epoch, audit_row_names_binding>>
    \* A reconciliation accounts for the starts before it: an item put back
    \* under the ledger and written again reaches an earlier revision number
    \* anew.
    /\ audit_started_revisions' = {}
    /\ UNCHANGED <<audit_offered, audit_completed, audit_completion_offered, audit_started_under,
                   audit_projected>>
    /\ UNCHANGED withdrawVars

\* The binding's own lifecycle.
AuditLifecycle ==
    /\ \/ PauseActive(revision, None)
       \/ ResumePaused(revision)
       \/ SupersedeActive(revision, AuditBindingKey, audit_clock)
    /\ UNCHANGED historyVars

AuditMachineStep ==
    /\ UNCHANGED itemVars
    /\ UNCHANGED hostVars
    /\ \/ /\ UNCHANGED continuityVars
          /\ \/ AuditInitialize
             \/ /\ UNCHANGED ledgerVars
                /\ \/ AuditMark
                   \/ AuditBind
                   \/ AuditWeighPursuerWrite
                   \/ AuditLifecycle
       \/ /\ UNCHANGED audit_start_continuity
          /\ \/ AuditReconcile
             \/ /\ UNCHANGED ledgerVars
                /\ \/ AuditComplete
                   \/ AuditWithdraw
       \/ /\ UNCHANGED ledgerVars
          /\ UNCHANGED audit_resolution_continuity
          /\ AuditStart

AuditNext ==
    \/ AuditItemStep
    \/ AuditHostStep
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
    /\ audit_enabled = FALSE
    /\ audit_ledger_epoch = 1
    /\ audit_row_epoch = 1
    /\ audit_row_names_binding = TRUE
    /\ audit_offered = 0
    /\ audit_completed = 0
    /\ audit_completion_offered = 0
    /\ audit_started_under = "none"
    /\ audit_projected = 0
    /\ audit_started_revisions = {}
    /\ audit_reconciled = 0
    /\ audit_reconcile_grant = "NotGranted"
    /\ audit_reconcile_fence = 0
    /\ audit_reconcile_offered = 0
    /\ audit_reconciled_from = "NoRecord"
    /\ audit_withdrawn = 0
    /\ audit_withdrawn_revision = 0
    /\ audit_withdrawal_offered = 0
    /\ audit_start_continuity = "none"
    /\ audit_resolution_continuity = "none"

AuditSpec == AuditInit /\ [][AuditNext]_<<vars, auditVars>>

AuditStateConstraint == model_step_count <= AuditMaxSteps

\* A step that commits a start, a step that completes a started turn, and a
\* step taken through the reconciliation.
AuditStartStep == weighing_starts' # weighing_starts
AuditCompletionStep == weighing_record = "Started" /\ weighing_record' = "Weighed"
AuditReconciliationStep == audit_reconciled' # audit_reconciled
AuditWithdrawalStep == audit_withdrawn' # audit_withdrawn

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

AuditNoStartWhileOptedOut ==
    [][AuditStartStep => audit_enabled]_<<vars, auditVars>>

\* A start is taken only under the reading in which the witness names the
\* ledger, is of its epoch and both counts are level.
AuditStartOnlyWhileContinuityIsCarried ==
    [][AuditStartStep => audit_start_continuity' = "carried"]_<<vars, auditVars>>

\* A completion, a withdrawal and a reconciliation are taken only under the
\* reading in which the witness carries the ledger.
AuditResolutionOnlyWhileContinuityIsCarried ==
    [][(AuditCompletionStep \/ AuditWithdrawalStep \/ AuditReconciliationStep) =>
         audit_resolution_continuity' = "carried"]_<<vars, auditVars>>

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

\* A completion leaves the record weighed from the started revision up to
\* the item's, never before the one and never past the other.
AuditCompletionWeighsFromItsStartToTheItem ==
    [][AuditCompletionStep =>
         /\ weighed_item_revision' >= weighed_item_revision
         /\ weighed_item_revision' <= audit_item_revision]_<<vars, auditVars>>

\* The weighed revision moves under an unchanged record, outside a
\* reconciliation, only by a pursuer's write: on a record that stands at a
\* revision, by exactly one revision, never past the item, in an Active or
\* Paused binding, and with nothing else of the record changed.
AuditRevisionMovesUnderTheSameRecord ==
    /\ weighing_record' = weighing_record
    /\ weighed_item_revision' # weighed_item_revision
    /\ ~AuditReconciliationStep
AuditPursuerWriteMovesTheRecordOneRevision ==
    [][AuditRevisionMovesUnderTheSameRecord =>
         /\ weighing_record \in {"Baselined", "Weighed"}
         /\ weighed_item_revision' = weighed_item_revision + 1
         /\ weighed_item_revision' <= audit_item_revision
         /\ phase \in {"Active", "Paused"}
         /\ weighing_starts' = weighing_starts
         /\ bound_claimed_at_utc_ms' = bound_claimed_at_utc_ms
         /\ started_claimed_at_utc_ms' = started_claimed_at_utc_ms]_<<vars, auditVars>>

AuditCompletionOnlyOfItsOwnStart ==
    [][AuditCompletionStep => weighing_starts = audit_completion_offered' + 1]_<<vars, auditVars>>

AuditStartOnlyWhenOwed ==
    [][AuditStartStep => AuditOwed]_<<vars, auditVars>>

AuditStartOnlyForTheCurrentProjection ==
    [][AuditStartStep => audit_projected' = audit_item_revision]_<<vars, auditVars>>

AuditStartedLeavesOnlyByItsEndOrAReconciliation ==
    [][(weighing_record = "Started" /\ weighing_record' # "Started") =>
         \/ /\ weighing_record' = "Weighed"
            /\ weighed_item_revision' >= weighed_item_revision
            /\ weighed_item_revision' <= audit_item_revision
         \/ /\ AuditWithdrawalStep
            /\ weighing_record' = "NeverWeighed"
         \/ /\ AuditReconciliationStep
            /\ weighing_record' = "Baselined"]_<<vars, auditVars>>

AuditWithdrawalOnlyOfItsOwnStart ==
    [][AuditWithdrawalStep =>
         /\ weighing_record = "Started"
         /\ audit_withdrawn_revision' = weighed_item_revision
         /\ weighing_starts = audit_withdrawal_offered' + 1
         /\ weighing_starts' = weighing_starts
         /\ UNCHANGED <<bound_claimed_at_utc_ms, started_claimed_at_utc_ms>>]_<<vars, auditVars>>

AuditNoSecondStartAtARevision ==
    [][AuditStartStep => audit_item_revision \notin audit_started_revisions]_<<vars, auditVars>>

\* A first record that begins never weighed is not a mark: when a creation
\* owes its first turn is AuditCreationOwesOnlyForAnotherThanTheTargetInPursuit's
\* to say.
AuditNoMarkAtAnUnchangedRevision ==
    [][(weighing_record # "NeverWeighed" /\ weighing_record # "NoRecord"
          /\ weighing_record' = "NeverWeighed") =>
         (AuditWithdrawalStep \/ AuditStandsBehindTheItem)]_<<vars, auditVars>>

AuditOnlyAStartWritesItsClaim ==
    [][/\ (AuditStartStep => started_claimed_at_utc_ms' = bound_claimed_at_utc_ms)
       /\ (~AuditStartStep => started_claimed_at_utc_ms' = started_claimed_at_utc_ms)]_<<vars, auditVars>>

AuditStartedRecordTakesNoBind ==
    [][weighing_record = "Started" =>
         bound_claimed_at_utc_ms' = bound_claimed_at_utc_ms]_<<vars, auditVars>>

AuditFirstRecordIsBaselinedOrUnresolved ==
    [][(weighing_record = "NoRecord" /\ weighing_record' # "NoRecord") =>
         /\ weighing_record' \in {"Baselined", "NeverWeighed", "Unresolved"}
         /\ bound_claimed_at_utc_ms' = 0
         /\ weighing_starts' = 0]_<<vars, auditVars>>

AuditFirstRecordOffActiveIsUnresolved ==
    [][(weighing_record = "NoRecord" /\ weighing_record' # "NoRecord" /\ phase # "Active") =>
         weighing_record' = "Unresolved"]_<<vars, auditVars>>

\* A mark never brings a record into being: no step of the mark starts from
\* "no record". The step is named by the mark's own arms, not by the state
\* it reaches: an unclaimed mark on a missing record would land where the
\* first record of a creation that owes its turn lands.
AuditMarkNeverBringsARecordIntoBeing ==
    [][AuditMark => weighing_record # "NoRecord"]_<<vars, auditVars>>

AuditUnresolvedLeavesOnlyByAReconciliation ==
    [][weighing_record = "Unresolved" =>
         \/ UNCHANGED recordVars
         \/ /\ AuditReconciliationStep
            /\ weighing_record' = "Baselined"
            /\ UNCHANGED <<bound_claimed_at_utc_ms, weighing_starts,
                           started_claimed_at_utc_ms>>]_<<vars, auditVars>>

AuditNothingWrittenOnAnUntrustedRecord ==
    [][(weighing_record # "NoRecord" /\ ~AuditRecordTrusted) =>
         \/ UNCHANGED recordVars
         \/ (AuditReconciliationStep /\ audit_row_names_binding)]_<<vars, auditVars>>

AuditReconciliationOnlyOfAnOpenOrUncarriedRecord ==
    [][AuditReconciliationStep =>
         /\ weighing_record # "NoRecord"
         /\ audit_row_names_binding
         /\ \/ weighing_record \in {"Started", "Unresolved"}
            \/ audit_row_epoch # audit_ledger_epoch
            \/ weighed_item_revision > audit_item_revision]_<<vars, auditVars>>

AuditReconciliationOnlyWhenGranted ==
    [][AuditReconciliationStep => audit_reconcile_grant' = "HostOperator"]_<<vars, auditVars>>

AuditReconciliationOnlyAtTheItemRevision ==
    [][AuditReconciliationStep =>
         /\ audit_reconcile_fence' = audit_item_revision
         /\ weighing_record' = "Baselined"
         /\ weighed_item_revision' = audit_item_revision]_<<vars, auditVars>>

AuditReconciliationOnlyOfTheNamedAttempt ==
    [][AuditReconciliationStep =>
         /\ audit_reconcile_offered' = weighing_starts
         /\ weighing_starts' = weighing_starts]_<<vars, auditVars>>

\* How many classification arms are enabled for the current observation
\* under one reading of the witness.
AuditEnabledClassifications(continuity) ==
    (IF ENABLED ClassifyWeighingContinuityNotCarried(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
       THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingOptedOut(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingNoRecord(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingUntrusted(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingUnresolved(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingClaimLost(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingClaimChanged(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingNeverWeighed(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingStartedBehind(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingStartedCurrent(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingBehind(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingCurrent(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingNotActivePaused(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingNotActiveSuperseded(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingNotActiveStopped(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)

AuditVerdictExactlyOne ==
    \A continuity \in AuditContinuities : AuditEnabledClassifications(continuity) = 1

\* The verdict for the current observation is OptedOut, ClaimLost, Untrusted,
\* Unresolved, or Started.
AuditReadsOptedOut ==
    ENABLED ClassifyWeighingOptedOut(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditReadsClaimLost ==
    ENABLED ClassifyWeighingClaimLost(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditReadsUntrusted ==
    ENABLED ClassifyWeighingUntrusted(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditReadsUnresolved ==
    ENABLED ClassifyWeighingUnresolved(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditReadsStarted ==
    \/ ENABLED ClassifyWeighingStartedBehind(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED ClassifyWeighingStartedCurrent(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)

\* The verdict under `continuity` is ContinuityNotCarried, or OptedOut.
AuditReadsContinuityNotCarriedUnder(continuity) ==
    ENABLED ClassifyWeighingContinuityNotCarried(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditReadsOptedOutUnder(continuity) ==
    ENABLED ClassifyWeighingOptedOut(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)

\* A start at the item's revision is enabled now under some offered count
\* and the reading `continuity`.
AuditSomeStartEnabledWith(continuity) ==
    \E offered \in AuditOfferedCounts :
      ENABLED TurnStartFirst(revision, audit_item_revision, audit_item_revision, offered,
                             ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere,
                             audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch,
                             audit_row_names_binding)

\* The attempt classification. The audit hands its arms an attempt count, the
\* store's observation whether the target offered is the recorded one, the
\* de-duplication the caller states, and one reading of the witness.
AuditDeduplications == {"NotStated", "DurableForTheTarget"}
AuditAttemptCounts == {weighing_starts, weighing_starts + 1}

AuditAttemptReadsHandOverAgain(attempt, recorded, deduplication, continuity) ==
    ENABLED ClassifyAttemptHandOverAgain(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditAttemptReadsDoNotResubmit(attempt, recorded, deduplication, continuity) ==
    ENABLED ClassifyAttemptDoNotResubmit(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditAttemptReadsAnotherTarget(attempt, recorded, deduplication, continuity) ==
    ENABLED ClassifyAttemptAnotherTarget(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditAttemptReadsClaimLost(attempt, recorded, deduplication, continuity) ==
    ENABLED ClassifyAttemptClaimLost(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditAttemptReadsNotThisAttempt(attempt, recorded, deduplication, continuity) ==
    ENABLED ClassifyAttemptNotTheStandingStart(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditAttemptReadsClosed(attempt, recorded, deduplication, continuity) ==
    \/ ENABLED ClassifyAttemptOptedOut(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED ClassifyAttemptContinuityNotCarried(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED ClassifyAttemptUntrusted(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED ClassifyAttemptNotActivePaused(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED ClassifyAttemptNotActiveSuperseded(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED ClassifyAttemptNotActiveStopped(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)

AuditEnabledAttemptClassifications(attempt, recorded, deduplication, continuity) ==
    (IF ENABLED ClassifyAttemptHandOverAgain(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) THEN 1 ELSE 0)
    + (IF ENABLED ClassifyAttemptDoNotResubmit(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) THEN 1 ELSE 0)
    + (IF ENABLED ClassifyAttemptAnotherTarget(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) THEN 1 ELSE 0)
    + (IF ENABLED ClassifyAttemptClaimLost(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) THEN 1 ELSE 0)
    + (IF ENABLED ClassifyAttemptOptedOut(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) THEN 1 ELSE 0)
    + (IF ENABLED ClassifyAttemptContinuityNotCarried(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) THEN 1 ELSE 0)
    + (IF ENABLED ClassifyAttemptUntrusted(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) THEN 1 ELSE 0)
    + (IF ENABLED ClassifyAttemptNotTheStandingStart(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) THEN 1 ELSE 0)
    + (IF ENABLED ClassifyAttemptNotActivePaused(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) THEN 1 ELSE 0)
    + (IF ENABLED ClassifyAttemptNotActiveSuperseded(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) THEN 1 ELSE 0)
    + (IF ENABLED ClassifyAttemptNotActiveStopped(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) THEN 1 ELSE 0)

\* Exactly one attempt verdict holds for every ask: the record's count and
\* the next, either observation of the target, either statement, and a
\* witness that carries the ledger or names nothing.
AuditAttemptVerdictExactlyOne ==
    \A attempt \in AuditAttemptCounts :
      \A recorded \in BOOLEAN :
        \A deduplication \in AuditDeduplications :
          \A continuity \in {"carried", "names_nothing"} :
            AuditEnabledAttemptClassifications(attempt, recorded, deduplication, continuity) = 1

\* "Hand over again" is answered only for the standing attempt: an Active
\* binding whose host has opted in, continuity carried, a trusted record
\* started at that very count, the record's claim still standing, the
\* recorded target, a stated de-duplication.
AuditHandOverAgainOnlyForTheStandingAttempt ==
    \A attempt \in AuditAttemptCounts :
      \A recorded \in BOOLEAN :
        \A deduplication \in AuditDeduplications :
          \A continuity \in AuditContinuities :
            AuditAttemptReadsHandOverAgain(attempt, recorded, deduplication, continuity) =>
              /\ phase = "Active"
              /\ audit_enabled
              /\ continuity = "carried"
              /\ weighing_record = "Started"
              /\ weighing_starts = attempt
              /\ AuditRecordTrusted
              /\ AuditClaimNotLost
              /\ recorded
              /\ deduplication = "DurableForTheTarget"

\* A start at the item's revision under `offered` is enabled now.
AuditStartEnabledUnder(offered) ==
    ENABLED TurnStartFirst(revision, audit_item_revision, audit_item_revision, offered,
                           ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere,
                           audit_enabled, TRUE, audit_row_epoch, audit_ledger_epoch,
                           audit_row_names_binding)
AuditNoStartEnabled == \A offered \in AuditOfferedCounts : ~AuditStartEnabledUnder(offered)

\* A completion of the started revision offered under `offered` is enabled
\* now.
AuditCompletionEnabledWith(offered, continuity) ==
    ENABLED TurnCompletedActive(weighed_item_revision, offered, audit_item_revision, weighed_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditCompletionEnabledUnder(offered) == AuditCompletionEnabledWith(offered, "carried")

\* The same for a binding that is paused.
AuditCompletionEnabledWhilePausedUnder(offered) ==
    ENABLED TurnCompletedPaused(weighed_item_revision, offered, audit_item_revision,
                                weighed_item_revision, TRUE,
                                audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)

\* A mark is enabled now, by either arm.
AuditMarkEnabled ==
    \/ ENABLED MarkUnweighedClaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease,
                                    audit_clock, audit_row_epoch, audit_ledger_epoch,
                                    audit_row_names_binding, "NotStated", FALSE)
    \/ ENABLED MarkUnweighedUnclaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease,
                                      audit_clock, audit_row_epoch, audit_ledger_epoch,
                                      audit_row_names_binding, "NotStated", FALSE)

\* The claim bind is enabled now.
AuditBindEnabledWith(continuity) ==
    ENABLED BindClaimActive(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                            AuditCarried(continuity),
                            audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditBindEnabled == AuditBindEnabledWith("carried")

\* A record is bound to a claim only under the reading that carries the
\* ledger.
AuditBindOnlyWhileContinuityIsCarried ==
    \A continuity \in AuditContinuities :
      AuditBindEnabledWith(continuity) => continuity = "carried"

\* A reconciliation of an Active binding's record is enabled now under
\* `grant`, with `fence` and for `offered`.
AuditReconcileEnabled(grant, fence, offered) ==
    ENABLED ReconcileWeighingActive(revision, audit_item_revision, fence, offered, grant,
                                    "NamedRecord", TRUE,
                                    audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, FALSE)

\* A reconciliation behind the boundary is enabled now, in some phase, under
\* some grant, fence, count and reading of the witness.
AuditBoundaryReconcileEnabled ==
    \E grant \in AuditGrants :
      \E fence \in AuditItemRevisions :
        \E offered \in AuditOfferedCounts :
          \E continuity \in AuditContinuities :
            \/ ENABLED ReconcileWeighingActive(revision, audit_item_revision, fence, offered, grant, "RecordsBehindTheBoundary", AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, FALSE)
            \/ ENABLED ReconcileWeighingPaused(revision, audit_item_revision, fence, offered, grant, "RecordsBehindTheBoundary", AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, FALSE)
            \/ ENABLED ReconcileWeighingSuperseded(revision, audit_item_revision, fence, offered, grant, "RecordsBehindTheBoundary", AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, FALSE)
            \/ ENABLED ReconcileWeighingStopped(revision, audit_item_revision, fence, offered, grant, "RecordsBehindTheBoundary", AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, FALSE)

\* A record started in the ledger's current epoch is never reconciled
\* behind the boundary, in any phase and whatever is granted or named.
AuditBoundaryReconciliationNeverTakesAStandingStart ==
    (weighing_record = "Started" /\ audit_row_epoch = audit_ledger_epoch) =>
      ~AuditBoundaryReconcileEnabled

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
\* The host has not opted in: a turn owed on a trusted record whose claim
\* stands answers OptedOut, no start is enabled under any offered count, and
\* a mark still is.
AuditWitnessOptedOutStartsNothing ==
    /\ ~audit_enabled
    /\ phase = "Active"
    /\ AuditOwed
    /\ AuditClaimStands
    /\ AuditRecordTrusted
    /\ AuditReadsOptedOut
    /\ AuditNoStartEnabled
    /\ AuditMarkEnabled
\* Continuity alone withholds a start. The host has opted in, the binding is
\* Active, a turn is owed on a trusted record whose claim stands, and a
\* start is enabled while the witness carries the ledger. Under each of the
\* four other readings the verdict is ContinuityNotCarried and no start is
\* enabled under any offered count; a mark still is.
AuditWitnessContinuityNotCarriedStartsNothing ==
    /\ audit_enabled
    /\ phase = "Active"
    /\ AuditOwed
    /\ AuditClaimStands
    /\ AuditRecordTrusted
    /\ AuditSomeStartEnabledWith("carried")
    /\ ~AuditReadsContinuityNotCarriedUnder("carried")
    /\ \A continuity \in AuditContinuities \ {"carried"} :
         /\ AuditReadsContinuityNotCarriedUnder(continuity)
         /\ ~AuditSomeStartEnabledWith(continuity)
    /\ AuditMarkEnabled
\* With the switch off an Active binding answers OptedOut under every
\* reading of the witness: continuity is not asked.
AuditWitnessOptedOutIsAnsweredBeforeContinuity ==
    /\ ~audit_enabled
    /\ phase = "Active"
    /\ AuditOwed
    /\ \A continuity \in AuditContinuities :
         /\ AuditReadsOptedOutUnder(continuity)
         /\ ~AuditReadsContinuityNotCarriedUnder(continuity)
\* A started attempt and its four answers. For the standing attempt the
\* machine answers "hand over again" for the recorded target on a stated
\* de-duplication, "do not resubmit" when none is stated, "another target"
\* for another target, and "not this attempt" when the witness names
\* nothing and for the next count.
AuditWitnessStartedAttemptAndItsFourAnswers ==
    /\ phase = "Active"
    /\ audit_enabled
    /\ weighing_record = "Started"
    /\ AuditRecordTrusted
    /\ AuditAttemptReadsHandOverAgain(weighing_starts, TRUE, "DurableForTheTarget", "carried")
    /\ AuditAttemptReadsDoNotResubmit(weighing_starts, TRUE, "NotStated", "carried")
    /\ AuditAttemptReadsAnotherTarget(weighing_starts, FALSE, "DurableForTheTarget", "carried")
    /\ AuditAttemptReadsClosed(weighing_starts, TRUE, "DurableForTheTarget", "names_nothing")
    /\ AuditAttemptReadsNotThisAttempt(weighing_starts + 1, TRUE, "DurableForTheTarget",
                                       "carried")
\* The record's claim is lost (the target let go of a claim the record was
\* bound to, its lease ended, or another owner holds the item): the standing
\* attempt answers "claim lost" and is not handed over again.
AuditWitnessAttemptBesideALostClaim ==
    /\ phase = "Active"
    /\ audit_enabled
    /\ weighing_record = "Started"
    /\ AuditRecordTrusted
    /\ ~AuditClaimNotLost
    /\ AuditAttemptReadsClaimLost(weighing_starts, TRUE, "DurableForTheTarget", "carried")
    /\ ~AuditAttemptReadsHandOverAgain(weighing_starts, TRUE, "DurableForTheTarget", "carried")
\* Continuity alone withholds a turn's end. A completion of the outstanding
\* start is enabled while the witness carries the ledger and under none of
\* the four other readings.
AuditWitnessUncarriedLedgerTakesNoCompletion ==
    /\ phase = "Active"
    /\ weighing_record = "Started"
    /\ AuditRecordTrusted
    /\ \E offered \in AuditOfferedCounts :
         /\ AuditCompletionEnabledWith(offered, "carried")
         /\ \A continuity \in AuditContinuities \ {"carried"} :
              ~AuditCompletionEnabledWith(offered, continuity)
\* The binding is paused while its turn is outstanding: the attempt is not
\* handed over again, whatever is offered and stated.
AuditWitnessPausedAttemptIsNotHandedOverAgain ==
    /\ phase = "Paused"
    /\ weighing_record = "Started"
    /\ AuditRecordTrusted
    /\ AuditAttemptReadsClosed(weighing_starts, TRUE, "DurableForTheTarget", "carried")
    /\ ~AuditAttemptReadsHandOverAgain(weighing_starts, TRUE, "DurableForTheTarget", "carried")
\* The switch is turned off while a turn is outstanding: the turn's own
\* completion is still enabled.
AuditWitnessCompletionWhileOptedOut ==
    /\ ~audit_enabled
    /\ phase = "Active"
    /\ weighing_record = "Started"
    /\ weighing_starts = 1
    /\ AuditRecordTrusted
    /\ AuditCompletionEnabledUnder(0)
\* The binding is paused while its turn is outstanding: the turn's own
\* completion is enabled, and one offered under another count is not.
AuditWitnessCompletionWhilePaused ==
    /\ phase = "Paused"
    /\ weighing_record = "Started"
    /\ weighing_starts = 1
    /\ AuditRecordTrusted
    /\ AuditCompletionEnabledWhilePausedUnder(0)
    /\ ~AuditCompletionEnabledWhilePausedUnder(1)
\* A start was withdrawn: the turn is owed again, its count is spent, and a
\* start under the next count is enabled.
AuditWitnessWithdrawnStartIsOwedAgain ==
    /\ audit_withdrawn >= 1
    /\ weighing_record = "NeverWeighed"
    /\ weighing_starts = 1
    /\ phase = "Active"
    /\ audit_enabled
    /\ AuditClaimStands
    /\ AuditRecordTrusted
    /\ ~AuditStartEnabledUnder(0)
    /\ AuditStartEnabledUnder(1)
\* A record owed again after its completion, the count at 1: an offer under
\* the passed count starts nothing, the offer under the current count would.
AuditWitnessPassedCountStartsNothing ==
    /\ weighing_starts = 1
    /\ weighing_record = "Weighed"
    /\ weighed_item_revision < audit_item_revision
    /\ ~AuditStartEnabledUnder(0)
    /\ AuditStartEnabledUnder(1)
\* A start is outstanding and the item moved, on an Active binding whose
\* claim stands, the host opted in: no start is enabled under any offered
\* count.
AuditWitnessStartOutstandingStartsNothing ==
    /\ weighing_starts = 1
    /\ weighing_record = "Started"
    /\ weighed_item_revision < audit_item_revision
    /\ phase = "Active"
    /\ audit_enabled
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
\* (with no withdrawal, a record with a count of 1 or more is never weighed
\* only by such a mark).
AuditWitnessMarkAfterTheItemMovedAccepted ==
    /\ weighing_record = "NeverWeighed"
    /\ weighing_starts >= 1
    /\ audit_withdrawn = 0
\* An item never claimed under the target's key: the start commits and the
\* record stays unbound.
AuditWitnessUnclaimedStartStandsUnbound ==
    /\ audit_started_under = "unclaimed"
    /\ audit_claims_made = 0
    /\ bound_claimed_at_utc_ms = 0
\* A second start commits under the next count, at a newer revision, with no
\* reconciliation between.
AuditWitnessSecondStartUnderTheNextCount ==
    /\ weighing_starts = 2
    /\ weighing_record = "Started"
    /\ weighed_item_revision = 3
    /\ audit_reconciled = 0
\* The second start is outstanding: the completion offered under the passed
\* count (the first start's, arriving late) is not enabled; its own is.
AuditWitnessLateCompletionCompletesNothing ==
    /\ weighing_starts = 2
    /\ weighing_record = "Started"
    /\ phase = "Active"
    /\ AuditRecordTrusted
    /\ ~AuditCompletionEnabledUnder(0)
    /\ AuditCompletionEnabledUnder(1)
\* No record on an Active binding after a machine step, the item moved, the
\* host opted in: no mark and no start is enabled.
AuditWitnessMissingRecordTakesNoMarkAndNoStart ==
    /\ weighing_record = "NoRecord"
    /\ phase = "Active"
    /\ model_step_count >= 1
    /\ audit_item_revision > 1
    /\ audit_enabled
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
\* A binding that was replaced before it had a record gets an unresolved
\* one.
AuditWitnessFirstRecordOfASupersededBindingIsUnresolved ==
    /\ phase = "Superseded"
    /\ weighing_record = "Unresolved"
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
\* A started record on an Active binding, trusted, the item at revision 2:
\* the reconciliation is enabled with the grant, the item's revision and the
\* record's count, and with no other fence, no other count and no missing
\* grant.
AuditWitnessReconciliationNeedsGrantFenceAndAttempt ==
    /\ weighing_record = "Started"
    /\ weighing_starts = 1
    /\ phase = "Active"
    /\ AuditRecordTrusted
    /\ audit_item_revision = 2
    /\ AuditReconcileEnabled("HostOperator", 2, 1)
    /\ \A fence \in AuditItemRevisions \ {2} : ~AuditReconcileEnabled("HostOperator", fence, 1)
    /\ \A offered \in AuditOfferedCounts \ {1} : ~AuditReconcileEnabled("HostOperator", 2, offered)
    /\ \A fence \in AuditItemRevisions :
         \A offered \in AuditOfferedCounts : ~AuditReconcileEnabled("NotGranted", fence, offered)
\* A weighed record of an older epoch was reconciled: only a record the
\* ledger's evidence does not carry is taken at "weighed".
AuditWitnessUncarriedRecordReconciled ==
    /\ audit_reconciled >= 1
    /\ audit_reconciled_from = "Weighed"
    /\ weighing_record = "Baselined"
    /\ audit_row_epoch = audit_ledger_epoch
\* A started record whose row names another binding: no reconciliation is
\* enabled under any grant, fence or count.
AuditWitnessRowOfAnotherBindingTakesNoReconciliation ==
    /\ weighing_record = "Started"
    /\ phase = "Active"
    /\ ~audit_row_names_binding
    /\ \A grant \in AuditGrants :
         \A fence \in AuditItemRevisions :
           \A offered \in AuditOfferedCounts : ~AuditReconcileEnabled(grant, fence, offered)
\* A started attempt was reconciled: at the reconciled revision, with the
\* host opted in and the claim standing, no start, no mark and no completion
\* of that start is enabled.
AuditWitnessReconciledAttemptStartsNothing ==
    /\ audit_reconciled >= 1
    /\ weighing_record = "Baselined"
    /\ weighing_starts = 1
    /\ weighed_item_revision = audit_item_revision
    /\ phase = "Active"
    /\ audit_enabled
    /\ AuditClaimStands
    /\ AuditRecordTrusted
    /\ AuditNoStartEnabled
    /\ ~AuditMarkEnabled
    /\ ~AuditCompletionEnabledUnder(0)
\* After a started attempt was reconciled and the item moved, a new start
\* commits under the next count.
AuditWitnessStartAfterAReconciliationUnderTheNextCount ==
    /\ audit_reconciled >= 1
    /\ weighing_record = "Started"
    /\ weighing_starts = 2
\* An unresolved record was reconciled and, once the item moved, its first
\* start commits.
AuditWitnessReconciledUnresolvedRecordStartsOnceTheItemMoved ==
    /\ audit_reconciled >= 1
    /\ weighing_record = "Started"
    /\ weighing_starts = 1
\* The started record of a binding that was replaced is reconciled.
AuditWitnessSupersededRecordReconciled ==
    /\ phase = "Superseded"
    /\ audit_reconciled >= 1
    /\ weighing_record = "Baselined"
    /\ weighing_starts = 1

\* A start made with no claim, and the target claims afterwards: nothing
\* is lost, and the standing attempt may be handed over again.
AuditWitnessAttemptOfATargetThatClaimedAfterItsStart ==
    /\ phase = "Active"
    /\ audit_enabled
    /\ weighing_record = "Started"
    /\ AuditRecordTrusted
    /\ bound_claimed_at_utc_ms = 0
    /\ AuditClaimLive
    /\ AuditAttemptReadsHandOverAgain(weighing_starts, TRUE, "DurableForTheTarget", "carried")
\* A standing start of the ledger's epoch: the named act takes it, a
\* reconciliation behind the boundary does not.
AuditWitnessStandingStartIsReconciledOnlyByName ==
    /\ phase = "Active"
    /\ weighing_record = "Started"
    /\ audit_row_epoch = audit_ledger_epoch
    /\ AuditReconcileEnabled("HostOperator", audit_item_revision, weighing_starts)
    /\ ~AuditBoundaryReconcileEnabled
\* A start of another epoch than the ledger's is behind the boundary.
AuditWitnessStartOfAnotherEpochIsBehindTheBoundary ==
    /\ weighing_record = "Started"
    /\ audit_row_epoch # audit_ledger_epoch
    /\ AuditBoundaryReconcileEnabled
\* A live claim the record is not bound to takes a bind under the reading
\* that carries the ledger and under none of the four others.
AuditWitnessBindOnlyUnderTheCarriedReading ==
    /\ AuditBindEnabledWith("carried")
    /\ \A continuity \in AuditContinuities \ {"carried"} : ~AuditBindEnabledWith(continuity)

NotAuditWitnessAttemptOfATargetThatClaimedAfterItsStart ==
    ~AuditWitnessAttemptOfATargetThatClaimedAfterItsStart
NotAuditWitnessStandingStartIsReconciledOnlyByName ==
    ~AuditWitnessStandingStartIsReconciledOnlyByName
NotAuditWitnessStartOfAnotherEpochIsBehindTheBoundary ==
    ~AuditWitnessStartOfAnotherEpochIsBehindTheBoundary
NotAuditWitnessBindOnlyUnderTheCarriedReading == ~AuditWitnessBindOnlyUnderTheCarriedReading
\* A turn that wrote its own item ended, and its completion weighed the
\* record through that write: the record stands past the revision the turn
\* was started at, at the item's, and no start is enabled.
AuditWitnessCompletionWeighsThroughTheTurnsOwnWrite ==
    /\ phase = "Active"
    /\ audit_enabled
    /\ weighing_record = "Weighed"
    /\ AuditRecordTrusted
    /\ audit_completed < weighed_item_revision
    /\ weighed_item_revision = audit_item_revision
    /\ ~AuditSomeStartEnabledWith("carried")

NotAuditWitnessCompletionWeighsThroughTheTurnsOwnWrite ==
    ~AuditWitnessCompletionWeighsThroughTheTurnsOwnWrite
\* The item stands two revisions past a baselined record: a pursuer's
\* write is taken for the next revision and not for the one after it.
AuditWitnessPursuerWriteMovesOneRevisionAtATime ==
    /\ phase = "Active"
    /\ weighing_record = "Baselined"
    /\ AuditRecordTrusted
    /\ weighed_item_revision + 2 = audit_item_revision
    /\ AuditPursuerWriteEnabled(weighed_item_revision + 1)
    /\ ~AuditPursuerWriteEnabled(weighed_item_revision + 2)
\* A record at "started" behind its item takes no pursuer's write, at any
\* revision.
AuditWitnessStartedRecordTakesNoPursuerWrite ==
    /\ phase = "Active"
    /\ weighing_record = "Started"
    /\ AuditRecordTrusted
    /\ weighed_item_revision < audit_item_revision
    /\ \A written \in AuditItemRevisions : ~AuditPursuerWriteEnabled(written)

NotAuditWitnessPursuerWriteMovesOneRevisionAtATime ==
    ~AuditWitnessPursuerWriteMovesOneRevisionAtATime
NotAuditWitnessStartedRecordTakesNoPursuerWrite ==
    ~AuditWitnessStartedRecordTakesNoPursuerWrite
\* A turn stands started while the item was never written since it was
\* made: only a creation that owed its first turn gets there.
AuditWitnessCreationByAnotherStartsWithNoSecondWrite ==
    /\ phase = "Active"
    /\ weighing_record = "Started"
    /\ weighing_starts = 1
    /\ weighed_item_revision = 1
    /\ audit_item_revision = 1
    /\ audit_reconciled = 0

NotAuditWitnessCreationByAnotherStartsWithNoSecondWrite ==
    ~AuditWitnessCreationByAnotherStartsWithNoSecondWrite
\* The item has moved once, and a binding replaces one that stood baselined
\* at the first revision. Made by an act that does not say who made it, it
\* takes the unresolved first record and not the baselined one; made by its
\* own target it takes the baselined one and not the unresolved one; made by
\* another than its target it takes the owed one. In place of a binding at
\* the item's revision the unstated creation is baselined.
AuditWitnessReplacementOfABindingBehindItsItemByWhoMadeIt ==
    /\ phase = "Active"
    /\ weighing_record = "NoRecord"
    /\ audit_item_revision = 2
    /\ ENABLED InitializeWeighingUnresolvedOverOwedWork("BindingCreated", audit_item_revision, "NotStated", "Pursue", "Baselined", 1)
    /\ ~ENABLED InitializeWeighingAtCreation("BindingCreated", audit_item_revision, "NotStated", "Pursue", "Baselined", 1)
    /\ ENABLED InitializeWeighingAtCreation("BindingCreated", audit_item_revision, "Target", "Pursue", "Baselined", 1)
    /\ ~ENABLED InitializeWeighingUnresolvedOverOwedWork("BindingCreated", audit_item_revision, "Target", "Pursue", "Baselined", 1)
    /\ ENABLED InitializeWeighingOwed("BindingCreated", audit_item_revision, "AnotherThanTheTarget", "Pursue", "Baselined", 1)
    /\ ENABLED InitializeWeighingAtCreation("BindingCreated", audit_item_revision, "NotStated", "Pursue", "Baselined", 2)

NotAuditWitnessReplacementOfABindingBehindItsItemByWhoMadeIt ==
    ~AuditWitnessReplacementOfABindingBehindItsItemByWhoMadeIt
NotAuditWitnessStartUnderALiveClaim == ~AuditWitnessStartUnderALiveClaim
NotAuditWitnessLapsedLeaseReadAsClaimLost == ~AuditWitnessLapsedLeaseReadAsClaimLost
NotAuditWitnessReleasedClaimReadAsClaimLost == ~AuditWitnessReleasedClaimReadAsClaimLost
NotAuditWitnessClaimUnderAnotherKeyReadAsClaimLost ==
    ~AuditWitnessClaimUnderAnotherKeyReadAsClaimLost
NotAuditWitnessNoStartBesideAnotherOwnersClaim == ~AuditWitnessNoStartBesideAnotherOwnersClaim
NotAuditWitnessNoStartOnTheTargetsLapsedClaim == ~AuditWitnessNoStartOnTheTargetsLapsedClaim
NotAuditWitnessOptedOutStartsNothing == ~AuditWitnessOptedOutStartsNothing
NotAuditWitnessCompletionWhileOptedOut == ~AuditWitnessCompletionWhileOptedOut
NotAuditWitnessCompletionWhilePaused == ~AuditWitnessCompletionWhilePaused
NotAuditWitnessWithdrawnStartIsOwedAgain == ~AuditWitnessWithdrawnStartIsOwedAgain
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
NotAuditWitnessFirstRecordOfASupersededBindingIsUnresolved ==
    ~AuditWitnessFirstRecordOfASupersededBindingIsUnresolved
NotAuditWitnessOlderEpochReadAsUntrusted == ~AuditWitnessOlderEpochReadAsUntrusted
NotAuditWitnessRowAheadOfItsItemReadAsUntrusted == ~AuditWitnessRowAheadOfItsItemReadAsUntrusted
NotAuditWitnessReconciliationNeedsGrantFenceAndAttempt ==
    ~AuditWitnessReconciliationNeedsGrantFenceAndAttempt
NotAuditWitnessUncarriedRecordReconciled == ~AuditWitnessUncarriedRecordReconciled
NotAuditWitnessRowOfAnotherBindingTakesNoReconciliation ==
    ~AuditWitnessRowOfAnotherBindingTakesNoReconciliation
NotAuditWitnessReconciledAttemptStartsNothing == ~AuditWitnessReconciledAttemptStartsNothing
NotAuditWitnessStartAfterAReconciliationUnderTheNextCount ==
    ~AuditWitnessStartAfterAReconciliationUnderTheNextCount
NotAuditWitnessReconciledUnresolvedRecordStartsOnceTheItemMoved ==
    ~AuditWitnessReconciledUnresolvedRecordStartsOnceTheItemMoved
NotAuditWitnessSupersededRecordReconciled == ~AuditWitnessSupersededRecordReconciled
NotAuditWitnessContinuityNotCarriedStartsNothing ==
    ~AuditWitnessContinuityNotCarriedStartsNothing
NotAuditWitnessOptedOutIsAnsweredBeforeContinuity ==
    ~AuditWitnessOptedOutIsAnsweredBeforeContinuity
NotAuditWitnessStartedAttemptAndItsFourAnswers == ~AuditWitnessStartedAttemptAndItsFourAnswers
NotAuditWitnessPausedAttemptIsNotHandedOverAgain ==
    ~AuditWitnessPausedAttemptIsNotHandedOverAgain
NotAuditWitnessAttemptBesideALostClaim == ~AuditWitnessAttemptBesideALostClaim
NotAuditWitnessUncarriedLedgerTakesNoCompletion ==
    ~AuditWitnessUncarriedLedgerTakesNoCompletion
====
