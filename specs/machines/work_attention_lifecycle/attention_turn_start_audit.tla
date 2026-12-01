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
\*   - the write of the binding's own target, as the store tells it inside
\*     that write's own transaction, moves a record that stands at a
\*     revision by exactly one revision, to the revision the write left the
\*     item at and never past the item, in an Active or Paused binding; it
\*     is refused on a marked or unresolved record and on a missing one,
\*     and it changes nothing but the weighed revision. On a started
\*     record it leaves the weighed revision where the turn was started and
\*     moves one member of its own, the revision through which the store
\*     recorded the turn's own writes: by exactly one revision past the
\*     started revision or past the last own write recorded, never past the
\*     item, and never while a write by another is marked past the started
\*     revision; who wrote is the store's comparison of the commit's origin
\*     with the binding's target;
\*   - a mark reopens nothing and brings nothing into being: it is refused
\*     with no record, on an unresolved or started record and on a record
\*     baselined or weighed at the item's revision;
\*   - a completion counts only for the revision its turn was started at and
\*     only for its own start (the count is its offer's plus one), never
\*     moves the count, and is taken in every phase of the binding; it
\*     clears only what the store recorded: it leaves the record weighed at
\*     the last of the turn's own writes the store recorded, and at the
\*     started revision when it recorded none, whatever value its caller
\*     passes for how far the turn wrote; it keeps a mark of another's
\*     write past the started revision, with or without the marker of an
\*     incomplete end, and clears a mark at or before it; marks,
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
\*     is a withdrawal (or an end that staged nothing) and takes it to never
\*     weighed, or under the marker back to a record that stands at a
\*     revision or ended incomplete, or is an end with a stage attempt and
\*     takes it to ended incomplete, or is a reconciliation and takes it to
\*     Baselined.
\*   AuditWithdrawalOnlyOfItsOwnStart: a withdrawal is taken from Started,
\*     names the started revision and the count one below the record's, and
\*     leaves the count and the claims.
\*   AuditCompletionNeverMovesTheCount: a step from Started to Weighed leaves
\*     the count.
\*   AuditCompletionOnlyOfTheStartedRevision: such a step carries the revision
\*     the record was started at.
\*   AuditCompletionOnlyOfItsOwnStart: such a step was offered under the count
\*     one below the record's.
\*   AuditACompletionWeighsOnlyWhatTheStoreRecorded: such a step leaves the
\*     record weighed at the last own write the store recorded for the turn,
\*     and at the started revision when none is recorded, whatever value
\*     the completion's caller passed.
\*   AuditOwnWritesAreAChainFromTheStart: the member that holds a turn's own
\*     writes moves only on a trusted started record of an Active or Paused
\*     binding, by exactly one revision past the started revision or past
\*     its own value, never past the item, and only while no mark stands
\*     past the started revision, with nothing else of the record changed;
\*     it goes back to nothing only with a step that takes the record out
\*     of Started.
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
\*     Started, unresolved or ended incomplete, of an older ledger epoch, or
\*     ahead of its item; or it says it acknowledges an incomplete end and
\*     the record carries the marker of one.
\*   AuditReconciliationOnlyWhenGranted: it carried the host's grant.
\*   AuditReconciliationOnlyAtTheItemRevision: its fence was the item's
\*     revision, and it leaves the record baselined at that revision; an
\*     acknowledgment of an end the record has moved on from changes the
\*     marker and nothing else.
\*   AuditReconciliationOnlyOfTheNamedAttempt: it named the record's count,
\*     or, as an acknowledgment, the count of the start that ended
\*     incomplete, and it leaves the count.
\*
\* A start whose run ended without completing (the end's arms, the marks
\* of another's write, the starts and the verdicts under the marker, the
\* put-back of a start that started nothing, the acknowledging
\* reconciliations and the answer to one asked beside a later start).
\* "Under the marker" means an incomplete end stands unacknowledged
\* (incomplete_end_starts is not 0). The audit draws the receipt's three
\* words freely, as it draws a grant: what backs them is the caller's. It
\* draws who a mark names freely too (nobody, or a named writer, and
\* whether that writer is the binding's target): that
\* the name comes from the write's authenticated origin is the store's.
\*   AuditEndOnlyOfTheStandingStart: the end is taken in an Active binding,
\*     of a record at Started, at the revision and under the count it
\*     names, and moves neither the count nor a claim.
\*   AuditEndOnlyOnAReceiptThatNamesTheStart: its receipt named the start
\*     and said the run ended without completing.
\*   AuditAnyStageAttemptLeavesEffectsUnknown: with a stage attempt the
\*     record is left ended incomplete, its marker the start's count and
\*     its revision kept; a mark past the started revision is kept, and
\*     the mark the start was made for is cleared.
\*   AuditAnEndThatStagedNothingLeavesWhatAWithdrawalLeaves: with none, and
\*     with no incomplete end unacknowledged, the record is left never
\*     weighed with no revision, no mark and no marker, as a withdrawal
\*     leaves it.
\*   AuditAStartThatStartedNothingPutsTheRecordBack: under the marker a
\*     withdrawal and an end that staged nothing put the record back to
\*     the value and the revision it was started over, with its count
\*     spent and the marker kept; the mark stands again only while the
\*     binding is Active and the record's claim stands, in this module's
\*     own words, and is cleared otherwise.
\*   AuditEndedIncompleteLeavesOnlyByAStartOrAReconciliation: nothing else
\*     takes a record out of ended incomplete.
\*   AuditNoStartAtTheRevisionOfAnEndedStart: a start from ended incomplete
\*     is made past the ended start's revision, under the record's count
\*     and never under the marker's count again.
\*   AuditStartOnlyWhenOwed also says what owes a start under the marker: a
\*     write past the revision the record stands at that was marked for a
\*     named writer. The audit keeps those marks itself, by the item's
\*     revision, and only for a mark that named a writer who
\*     is not the binding's target.
\*   AuditNoStartUnderTheMarkerWithoutANamedMark: a start under the marker
\*     is made from a record that stands at a revision or ended incomplete,
\*     for such a mark past that revision and at or before the item's.
\*   AuditAStartClearsItsMarkOrRemembersWhatItWasMadeOver: an ordinary
\*     start clears the mark; a start under the marker keeps it and
\*     remembers the value and the revision of the record it was made over.
\*   AuditMarkerChangesOnlyByItsEndOrItsAcknowledgment: the marker is set by
\*     the end with effects unknown and cleared only by a granted
\*     reconciliation that says it acknowledges the end and names its
\*     count, on a record the ledger's evidence carries.
\*   AuditAnAcknowledgmentKeepsAMarkedWriteOwed: an acknowledgment clears
\*     the marker; with no mark it settles the record at the item's
\*     revision; with a mark it keeps the mark and leaves the record behind
\*     it, so that write still owes its one turn.
\*   AuditAMarkOfAnothersWriteKeepsTheRecord: such a mark is taken, in an
\*     Active or a Paused binding that stays in its phase, on a
\*     trusted record at Started or ended incomplete, or under the marker
\*     on a record that stands at a revision; at the item's revision, past
\*     the record's, past the mark that stands and past the own writes the
\*     store recorded for a started turn; it changes nothing else,
\*     and is cleared only by a start, the end of the start, a
\*     reconciliation or the unweighed mark.
\*   AuditACompletionKeepsAMarkPastItsStart: a completion keeps a mark past
\*     the started revision, with or without the marker, and clears a mark
\*     at or before it.
\*   AuditAnEndedStartTakesNoOtherEnd (state): at ended incomplete no
\*     completion, withdrawal or second end is enabled, whatever it names.
\*   AuditNothingStartsUnderTheMarkerWithoutANamedMark (state): under the
\*     marker, with no such mark owed, no start is enabled under any count
\*     or reading, whatever the record's value.
\*   AuditUnderTheMarkerReadsOwedOnlyForANamedMark (state): under the
\*     marker the verdict is "owed" only with such a mark and the closed
\*     answer only without one; the ordinary "behind" verdict is never read
\*     there.
\*   AuditAStandingMarkIsANamedOne (state): a mark the machine holds is one
\*     the audit kept.
\*   AuditAcknowledgmentIsDeferredOnlyBesideAStart (state): the answer that
\*     an acknowledgment waits for a later start is enabled only on a
\*     started record under the marker.
\*   AuditNoUnweighedMarkUnderTheMarker (state): the unweighed mark is not
\*     enabled under the marker.
\*   AuditNoPursuerWriteOverAMark (state): the write of the binding's own
\*     target is not enabled on a record that carries a mark past the
\*     revision it stands at; a started record whose mark is the one its
\*     start was made for, at or before the started revision, takes it.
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
\* attention_turn_start_audit.sh. The least bound is 6:
\*   specs/machines/work_attention_lifecycle/attention_turn_start_audit.sh 6
\* One witness lies one machine step deeper (a later start withdrawn while
\* its binding is paused): the runner makes that run at the given bound
\* plus one. The runs whose violation lies eight
\* states or more from the initial state and comes after an incomplete end
\* are made under AuditQuietWorld (see there); every witness and seeded
\* defect run takes one worker. One family of arms is first taken at
\* the deeper step (the withdrawal under the marker off Active), so the
\* whole-space run never steps through it: the runner also checks every
\* property of this module at the bound plus one inside AuditQuietWorld,
\* which does.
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
    audit_resolution_continuity, \* "none", or the continuity the last resolution was taken under
    audit_reconcile_acknowledges, \* the last reconciliation said it acknowledges an incomplete end
    audit_ended,             \* how many ends of a run that did not complete were taken
    audit_end_revision,      \* the revision the last such end named
    audit_end_offered,       \* the count the last such end named
    audit_end_terminal,      \* how the receipt of the last such end said the run ended
    audit_end_staged,        \* the stage attempts the receipt of the last such end counted
    audit_end_receipt,       \* whether the receipt of the last such end named the start
    audit_marks_of_another,  \* the item revisions marked for a named writer, not the target, and still owed
    audit_marks_served       \* the marks the outstanding start was made for

itemVars == <<audit_item_revision, audit_item_claim, audit_claimed_at, audit_lease,
              audit_clock, audit_claims_made>>
hostVars == <<audit_enabled>>
ledgerVars == <<audit_ledger_epoch, audit_row_epoch, audit_row_names_binding>>
turnVars == <<audit_offered, audit_completed, audit_completion_offered, audit_started_under,
              audit_projected, audit_started_revisions>>
reconcileVars == <<audit_reconciled, audit_reconcile_grant, audit_reconcile_fence,
                   audit_reconcile_offered, audit_reconciled_from,
                   audit_reconcile_acknowledges>>
withdrawVars == <<audit_withdrawn, audit_withdrawn_revision, audit_withdrawal_offered>>
continuityVars == <<audit_start_continuity, audit_resolution_continuity>>
endVars == <<audit_ended, audit_end_revision, audit_end_offered, audit_end_terminal,
             audit_end_staged, audit_end_receipt>>
markVars == <<audit_marks_of_another, audit_marks_served>>
historyVars == <<turnVars, reconcileVars, withdrawVars, continuityVars, endVars, markVars>>
auditVars == <<itemVars, hostVars, ledgerVars, historyVars>>

\* The ten members of the weighing record.
recordVars == <<weighing_record, weighed_item_revision, bound_claimed_at_utc_ms, weighing_starts,
                started_claimed_at_utc_ms, incomplete_end_starts, marked_item_revision,
                started_over_record, started_over_item_revision,
                own_writes_through_item_revision>>

AuditBindingKey == "workattentionbindingkey_1"
AuditItemRevisions == 1..3
AuditOfferedCounts == 0..2
AuditGrants == {"NotGranted", "HostOperator"}
AuditOrigins == {"BindingCreated", "EarlierStartUnresolved"}
AuditScopes == {"NamedRecord", "RecordsBehindTheBoundary"}
\* Who a mark says made the write: nobody, or a named writer (the machine's
\* value for it keeps its name).
AuditWriters == {"NotStated", "AnotherThanAPursuer"}
\* Who made the binding, and two modes: the one that pursues and one that
\* does not.
AuditCreators == {"NotStated", "Target", "AnotherThanTheTarget"}
AuditModes == {"Pursue", "Review"}
\* The record of a binding that is being replaced, as its row holds it ("no
\* record" when nothing is replaced), and whether it owed a turn nobody
\* started, in this module's own words.
AuditReplacedRecords ==
    {"NoRecord", "NeverWeighed", "Baselined", "Weighed", "Started", "Unresolved",
     "EndedIncomplete"}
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

\* The mark, handed the item's revision as a store reads it and who the
\* mark says made the write: the unweighed mark, which does not ask who
\* wrote, or, on a record at "started" or "ended incomplete", the mark of
\* another's write. The audit keeps a marked revision itself, and only for
\* a mark that named its writer, another than the binding's target: a mark with
\* no attribution that an arm took all the same leaves the audit's own
\* record empty, and what then starts or reads as owed is refused by the
\* properties that ask that record.
AuditMark ==
    \/ /\ \E writer \in AuditWriters : \E target \in BOOLEAN :
            \/ MarkUnweighedClaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                 audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, writer, target)
            \/ MarkUnweighedUnclaimed(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                 audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, writer, target)
       /\ UNCHANGED historyVars
    \/ /\ \E writer \in AuditWriters : \E target \in BOOLEAN :
            /\ \/ MarkAnothersWriteWhileStarted(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                 audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, writer, target)
               \/ MarkAnothersWriteAfterIncompleteEnd(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                 audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, writer, target)
               \/ MarkAnothersWriteWhileTheMarkerStands(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                 audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, writer, target)
               \/ MarkAnothersWriteWhileStartedPaused(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                 audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, writer, target)
               \/ MarkAnothersWriteAfterIncompleteEndPaused(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                 audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, writer, target)
               \/ MarkAnothersWriteWhileTheMarkerStandsPaused(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock,
                 audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, writer, target)
            \* The audit keeps a mark only when it names a writer that is
            \* not the binding's target.
            /\ audit_marks_of_another' =
                 IF writer = "AnotherThanAPursuer" /\ ~target
                   THEN audit_marks_of_another \cup {audit_item_revision}
                   ELSE audit_marks_of_another
       /\ UNCHANGED <<turnVars, reconcileVars, withdrawVars, continuityVars, endVars,
                      audit_marks_served>>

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

\* The write of the binding's own target told to the ledger, for any written
\* revision, in the binding's phase: on a record that stands at a revision,
\* and on a started one.
AuditWeighPursuerWrite ==
    /\ \E written \in AuditItemRevisions :
         \/ WeighPursuerWriteBaselinedActive(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         \/ WeighPursuerWriteBaselinedPaused(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         \/ WeighPursuerWriteWeighedActive(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         \/ WeighPursuerWriteWeighedPaused(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         \/ WeighPursuerWriteStartedActive(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         \/ WeighPursuerWriteStartedPaused(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    /\ UNCHANGED historyVars

\* Such a write that left the item at `written` is taken now.
AuditPursuerWriteEnabled(written) ==
    \/ ENABLED WeighPursuerWriteBaselinedActive(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED WeighPursuerWriteBaselinedPaused(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED WeighPursuerWriteWeighedActive(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED WeighPursuerWriteWeighedPaused(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED WeighPursuerWriteStartedActive(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED WeighPursuerWriteStartedPaused(revision, audit_item_revision, written, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)

\* The committed start, under any offered count, for a projection at or one
\* behind the item.
AuditStart ==
    /\ \E offered \in AuditOfferedCounts :
         \E projected \in {audit_item_revision, audit_item_revision - 1} :
           \E continuity \in AuditContinuities :
             /\ \/ TurnStartFirst(revision, projected, audit_item_revision, offered,
                                  ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere,
                                  audit_enabled, AuditCarried(continuity),
                                  audit_row_epoch, audit_ledger_epoch,
                                  audit_row_names_binding, 0, FALSE)
                \/ TurnStartAfterIncompleteEnd(revision, projected, audit_item_revision, offered,
                                               ObsClaimedAt, ObsLease, audit_clock,
                                               ObsHeldElsewhere, audit_enabled,
                                               AuditCarried(continuity), audit_row_epoch,
                                               audit_ledger_epoch, audit_row_names_binding, 0, FALSE)
                \/ TurnStartWhileTheMarkerStands(revision, projected, audit_item_revision, offered,
                                                 ObsClaimedAt, ObsLease, audit_clock,
                                                 ObsHeldElsewhere, audit_enabled,
                                                 AuditCarried(continuity), audit_row_epoch,
                                                 audit_ledger_epoch, audit_row_names_binding, 0, FALSE)
             /\ audit_offered' = offered
             /\ audit_projected' = projected
             /\ audit_start_continuity' = continuity
    /\ audit_started_under' = IF AuditClaimLive THEN "live" ELSE "unclaimed"
    /\ audit_started_revisions' = audit_started_revisions \cup {audit_item_revision}
    /\ UNCHANGED <<audit_completed, audit_completion_offered>>
    /\ UNCHANGED reconcileVars
    /\ UNCHANGED withdrawVars
    /\ UNCHANGED endVars
    \* The marks that stand are the ones this start is made for.
    /\ audit_marks_served' = audit_marks_of_another
    /\ audit_marks_of_another' = {}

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
                \/ TurnCompletedKeepingAnothersMarkActive(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedKeepingAnothersMarkPaused(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedKeepingAnothersMarkSuperseded(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedKeepingAnothersMarkStopped(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedOverItsOwnWritesActive(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedOverItsOwnWritesPaused(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedOverItsOwnWritesSuperseded(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedOverItsOwnWritesStopped(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
                \/ TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped(completed, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
             /\ audit_completed' = completed
             /\ audit_completion_offered' = offered
             /\ audit_resolution_continuity' = continuity
    /\ UNCHANGED <<audit_offered, audit_started_under, audit_projected,
                   audit_started_revisions>>
    /\ UNCHANGED reconcileVars
    /\ UNCHANGED withdrawVars
    /\ UNCHANGED endVars
    /\ audit_marks_served' = {}
    /\ audit_marks_of_another' =
         {marked \in audit_marks_of_another : marked > weighed_item_revision'}

\* What the audit keeps of the marks when a start proves to have started
\* nothing (its withdrawal, or its end with no stage attempt), in this
\* module's own words. With no incomplete end unacknowledged nothing is
\* kept: the record is owed again by the ordinary rule. Under the marker
\* the marks the start was made for are owed again, with any marked during
\* it, only on the proof that the obligation is the same: the binding is
\* Active and the record's claim stands now. Otherwise none is.
AuditMarksAfterAStartThatStartedNothing ==
    IF incomplete_end_starts = 0
      THEN {}
      ELSE IF phase = "Active" /\ AuditClaimStands
             THEN audit_marks_of_another \cup audit_marks_served
             ELSE {}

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
                \/ WithdrawTurnStartRestoringTheMark(withdrawn, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
                \/ WithdrawTurnStartUnderTheMarker(withdrawn, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
                \/ WithdrawTurnStartUnderTheMarkerNotActivePaused(withdrawn, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
                \/ WithdrawTurnStartUnderTheMarkerNotActiveSuperseded(withdrawn, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
                \/ WithdrawTurnStartUnderTheMarkerNotActiveStopped(withdrawn, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
             /\ audit_withdrawn_revision' = withdrawn
             /\ audit_withdrawal_offered' = offered
             /\ audit_resolution_continuity' = continuity
    /\ audit_withdrawn' = audit_withdrawn + 1
    /\ audit_started_revisions' = audit_started_revisions \ {weighed_item_revision}
    /\ UNCHANGED <<audit_offered, audit_completed, audit_completion_offered, audit_started_under,
                   audit_projected>>
    /\ UNCHANGED reconcileVars
    /\ UNCHANGED endVars
    /\ audit_marks_served' = {}
    /\ audit_marks_of_another' = AuditMarksAfterAStartThatStartedNothing

\* The reconciliation, in the binding's phase, under either grant, with any
\* fence, for any count, under any reading of the witness, and with or
\* without the word that it acknowledges an incomplete end. Its row is
\* written in the ledger's epoch.
AuditReconcile ==
    /\ \E grant \in AuditGrants :
         \E fence \in AuditItemRevisions :
           \E offered \in AuditOfferedCounts :
             \E continuity \in AuditContinuities : \E scope \in AuditScopes :
               \E acknowledges \in BOOLEAN :
                 /\ \/ ReconcileWeighingActive(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ ReconcileWeighingPaused(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ ReconcileWeighingSuperseded(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ ReconcileWeighingStopped(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ ReconcileAcknowledgingIncompleteEndActive(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ ReconcileAcknowledgingIncompleteEndPaused(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ ReconcileAcknowledgingIncompleteEndSuperseded(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ ReconcileAcknowledgingIncompleteEndStopped(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ AcknowledgeIncompleteEndActive(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ AcknowledgeIncompleteEndPaused(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ AcknowledgeIncompleteEndSuperseded(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ AcknowledgeIncompleteEndStopped(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ AcknowledgeIncompleteEndKeepingAnothersMarkActive(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ AcknowledgeIncompleteEndKeepingAnothersMarkPaused(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                    \/ AcknowledgeIncompleteEndKeepingAnothersMarkStopped(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
                 /\ audit_reconcile_grant' = grant
                 /\ audit_reconcile_fence' = fence
                 /\ audit_reconcile_offered' = offered
                 /\ audit_reconcile_acknowledges' = acknowledges
                 /\ audit_resolution_continuity' = continuity
    /\ audit_reconciled' = audit_reconciled + 1
    /\ audit_reconciled_from' = weighing_record
    /\ audit_row_epoch' = audit_ledger_epoch
    /\ UNCHANGED <<audit_ledger_epoch, audit_row_names_binding>>
    \* A reconciliation that baselines accounts for the starts before it: an
    \* item put back under the ledger and written again reaches an earlier
    \* revision number anew. An acknowledgment taken while a write by
    \* another is marked keeps that mark and accounts for nothing.
    /\ LET keeps_a_mark ==
             audit_reconcile_acknowledges' /\ marked_item_revision # 0
       IN /\ audit_started_revisions' =
               IF keeps_a_mark THEN audit_started_revisions ELSE {}
          /\ audit_marks_of_another' =
               IF keeps_a_mark THEN audit_marks_of_another ELSE {}
    /\ audit_marks_served' = {}
    /\ UNCHANGED <<audit_offered, audit_completed, audit_completion_offered, audit_started_under,
                   audit_projected>>
    /\ UNCHANGED withdrawVars
    /\ UNCHANGED endVars

\* How the receipt of a run can say it ended, and its count of stage
\* attempts: none, or one.
AuditTerminals == {"NoneOnRecord", "Completed", "EndedWithoutCompleting"}
AuditStageAttempts == 0..1

\* The end of a run that did not complete, for any revision and offered
\* count, any word of the receipt (whether it names the start, how the run
\* ended, how many requests were staged) and under any reading of the
\* witness. An end with effects unknown keeps its revision started: nothing
\* is started for it again. An end that staged nothing started nothing: its
\* revision may be started again, as after a withdrawal.
AuditEnd ==
    /\ \E ended \in AuditItemRevisions :
         \E offered \in AuditOfferedCounts :
           \E terminal \in AuditTerminals : \E staged \in AuditStageAttempts :
             \E receipt \in BOOLEAN : \E continuity \in AuditContinuities :
               /\ \/ TurnEndedIncomplete(ended, offered, audit_item_revision, terminal, staged, receipt, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
                  \/ TurnEndedNeverStaged(ended, offered, audit_item_revision, terminal, staged, receipt, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
                  \/ TurnEndedNeverStagedRestoringTheMark(ended, offered, audit_item_revision, terminal, staged, receipt, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
                  \/ TurnEndedNeverStagedUnderTheMarker(ended, offered, audit_item_revision, terminal, staged, receipt, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
                  \/ TurnEndedIncompleteOverItsOwnMark(ended, offered, audit_item_revision, terminal, staged, receipt, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
               /\ audit_end_revision' = ended
               /\ audit_end_offered' = offered
               /\ audit_end_terminal' = terminal
               /\ audit_end_staged' = staged
               /\ audit_end_receipt' = receipt
               /\ audit_resolution_continuity' = continuity
    /\ audit_ended' = audit_ended + 1
    /\ audit_started_revisions' =
         IF audit_end_staged' = 0
           THEN audit_started_revisions \ {weighed_item_revision}
           ELSE audit_started_revisions
    /\ audit_marks_served' = {}
    /\ audit_marks_of_another' =
         IF audit_end_staged' = 0
           THEN AuditMarksAfterAStartThatStartedNothing
           ELSE audit_marks_of_another
    /\ UNCHANGED <<audit_offered, audit_completed, audit_completion_offered, audit_started_under,
                   audit_projected>>
    /\ UNCHANGED reconcileVars
    /\ UNCHANGED withdrawVars

\* The acknowledgment asked while a later start is outstanding: the arm
\* that answers it changes nothing, so the audit keeps nothing of it.
AuditAcknowledgeBesideAStart ==
    /\ \E fence \in AuditItemRevisions :
         \E offered \in AuditOfferedCounts :
           \E grant \in AuditGrants : \E scope \in AuditScopes :
             \E continuity \in AuditContinuities : \E acknowledges \in BOOLEAN :
               \/ AcknowledgeIncompleteEndAwaitsTheLaterStartActive(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
               \/ AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
               \/ AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
               \/ AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, acknowledges)
    /\ UNCHANGED historyVars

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
                   \/ AuditAcknowledgeBesideAStart
       \/ /\ UNCHANGED audit_start_continuity
          /\ \/ AuditReconcile
             \/ /\ UNCHANGED ledgerVars
                /\ \/ AuditComplete
                   \/ AuditWithdraw
                   \/ AuditEnd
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
    /\ audit_reconcile_acknowledges = FALSE
    /\ audit_ended = 0
    /\ audit_end_revision = 0
    /\ audit_end_offered = 0
    /\ audit_end_terminal = "NoneOnRecord"
    /\ audit_end_staged = 0
    /\ audit_end_receipt = FALSE
    /\ audit_marks_of_another = {}
    /\ audit_marks_served = {}

AuditSpec == AuditInit /\ [][AuditNext]_<<vars, auditVars>>

AuditStateConstraint == model_step_count <= AuditMaxSteps

\* A quieter world, for the runs whose violation lies eight states or more
\* from the initial state and comes after an incomplete end (the runner
\* names them), and for one run of every property one machine step past
\* the bound: the clock stands, the ledger's epoch is never raised
\* and its row names this binding, the target never claims the item, the
\* host's switch stays on once a record exists, no first record is
\* unresolved and the binding is never superseded. A constraint only takes
\* behaviors away: a state reached under it is reached without it, so a
\* witness found under it is reached in the whole space and a seeded defect
\* refused under it is refused there; a property that holds under it is
\* shown only for the behaviors it leaves. The whole-space run at the
\* bound never takes it.
AuditQuietWorld ==
    /\ audit_clock = 1
    /\ audit_ledger_epoch = 1
    /\ audit_row_epoch = 1
    /\ audit_row_names_binding
    /\ audit_claims_made = 0
    /\ (audit_enabled \/ weighing_record = "NoRecord")
    /\ weighing_record # "Unresolved"
    /\ phase # "Superseded"

\* A step that commits a start, a step that completes a started turn, and a
\* step taken through the reconciliation.
AuditStartStep == weighing_starts' # weighing_starts
AuditReconciliationStep == audit_reconciled' # audit_reconciled
AuditWithdrawalStep == audit_withdrawn' # audit_withdrawn
\* A step that records the end of a run that did not complete.
AuditEndStep == audit_ended' # audit_ended
\* A completion: a started record left weighed by no withdrawal and no end
\* (under the marker those two can put a weighed record back).
AuditCompletionStep ==
    /\ weighing_record = "Started"
    /\ weighing_record' = "Weighed"
    /\ ~AuditWithdrawalStep
    /\ ~AuditEndStep
\* A step by which a start proves to have started nothing: its withdrawal,
\* or its end with no stage attempt.
AuditStartedNothingStep == AuditWithdrawalStep \/ (AuditEndStep /\ audit_end_staged' = 0)
\* An incomplete end stands unacknowledged.
AuditUnderTheMarker == incomplete_end_starts # 0

\* A record stands behind the item, and a turn is owed, in this module's own
\* words.
AuditStandsBehindTheItem ==
    /\ weighing_record \in {"Baselined", "Weighed"}
    /\ weighed_item_revision < audit_item_revision
\* The ordinary rule holds only while no incomplete end stands
\* unacknowledged.
AuditOwed ==
    /\ ~AuditUnderTheMarker
    /\ (weighing_record = "NeverWeighed" \/ AuditStandsBehindTheItem)
\* A turn is owed under the marker, in this module's own words: a write
\* past the revision the record stands at was marked for a named writer,
\* not the target, and is still owed.
AuditOwedUnderTheMarker ==
    /\ AuditUnderTheMarker
    /\ weighing_record \in {"EndedIncomplete", "Baselined", "Weighed"}
    /\ \E marked \in audit_marks_of_another : marked > weighed_item_revision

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
    [][(AuditCompletionStep \/ AuditWithdrawalStep \/ AuditReconciliationStep \/ AuditEndStep) =>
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

\* And only at what the store recorded: the last own write of the turn it
\* holds, or the started revision when it holds none. The value the
\* completion's caller passes for how far the turn wrote (the audit draws
\* it freely) decides nothing, and the member is spent.
AuditACompletionWeighsOnlyWhatTheStoreRecorded ==
    [][AuditCompletionStep =>
         /\ weighed_item_revision' =
              IF own_writes_through_item_revision # 0
                THEN own_writes_through_item_revision
                ELSE weighed_item_revision
         /\ own_writes_through_item_revision' = 0]_<<vars, auditVars>>

\* The member that holds a started turn's own writes changes in two ways
\* only. It moves by the write of the binding's own target: on a trusted
\* record at "started" that stays started, in an Active or Paused binding,
\* by exactly one revision past the started revision (when it holds
\* nothing) or past its own value, never past the item, only while no mark
\* stands past the started revision, and with nothing else of the record
\* changed. Or it goes back to nothing, with a step that takes the record
\* out of "started".
AuditOwnWritesAreAChainFromTheStart ==
    [][own_writes_through_item_revision' # own_writes_through_item_revision =>
         \/ /\ own_writes_through_item_revision' = 0
            /\ weighing_record = "Started"
            /\ weighing_record' # "Started"
         \/ /\ weighing_record = "Started"
            /\ AuditRecordTrusted
            /\ phase \in {"Active", "Paused"}
            /\ own_writes_through_item_revision' =
                 (IF own_writes_through_item_revision = 0
                    THEN weighed_item_revision
                    ELSE own_writes_through_item_revision) + 1
            /\ own_writes_through_item_revision' <= audit_item_revision
            /\ marked_item_revision <= weighed_item_revision
            /\ UNCHANGED <<weighing_record, weighed_item_revision, bound_claimed_at_utc_ms,
                           weighing_starts, started_claimed_at_utc_ms,
                           incomplete_end_starts, marked_item_revision,
                           started_over_record, started_over_item_revision>>]_<<vars, auditVars>>

\* The weighed revision moves under an unchanged record, outside a
\* reconciliation, only by the write of the binding's own target: on a
\* record that stands at a
\* revision, by exactly one revision, never past the item, in an Active or
\* Paused binding, and with nothing else of the record changed. On a
\* started record that write never moves the weighed revision.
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
    [][AuditStartStep => (AuditOwed \/ AuditOwedUnderTheMarker)]_<<vars, auditVars>>

AuditStartOnlyForTheCurrentProjection ==
    [][AuditStartStep => audit_projected' = audit_item_revision]_<<vars, auditVars>>

AuditStartedLeavesOnlyByItsEndOrAReconciliation ==
    [][(weighing_record = "Started" /\ weighing_record' # "Started") =>
         \/ /\ weighing_record' = "Weighed"
            /\ weighed_item_revision' >= weighed_item_revision
            /\ weighed_item_revision' <= audit_item_revision
         \/ /\ AuditStartedNothingStep
            /\ IF AuditUnderTheMarker
                 THEN weighing_record' \in {"EndedIncomplete", "Baselined", "Weighed"}
                 ELSE weighing_record' = "NeverWeighed"
         \/ /\ AuditEndStep
            /\ audit_end_staged' # 0
            /\ weighing_record' = "EndedIncomplete"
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
         (AuditWithdrawalStep \/ AuditEndStep \/ AuditStandsBehindTheItem)]_<<vars, auditVars>>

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
         /\ \/ weighing_record \in {"Started", "Unresolved", "EndedIncomplete"}
            \/ audit_row_epoch # audit_ledger_epoch
            \/ weighed_item_revision > audit_item_revision
            \/ (audit_reconcile_acknowledges' /\ incomplete_end_starts # 0)]_<<vars, auditVars>>

AuditReconciliationOnlyWhenGranted ==
    [][AuditReconciliationStep => audit_reconcile_grant' = "HostOperator"]_<<vars, auditVars>>

AuditReconciliationOnlyAtTheItemRevision ==
    [][AuditReconciliationStep =>
         /\ audit_reconcile_fence' = audit_item_revision
         /\ \/ /\ weighing_record' = "Baselined"
               /\ weighed_item_revision' = audit_item_revision
            \* An acknowledgment taken while a write by another is marked
            \* keeps the mark and leaves the record behind its item.
            \/ /\ audit_reconcile_acknowledges'
               /\ marked_item_revision # 0
               /\ weighing_record' \in {"Baselined", "Weighed"}
               /\ UNCHANGED <<weighed_item_revision, bound_claimed_at_utc_ms,
                              weighing_starts, started_claimed_at_utc_ms,
                              marked_item_revision>>]_<<vars, auditVars>>

AuditReconciliationOnlyOfTheNamedAttempt ==
    [][AuditReconciliationStep =>
         \* An acknowledgment names the count of the start that ended
         \* incomplete; any other reconciliation names the record's count.
         /\ audit_reconcile_offered' =
              IF audit_reconcile_acknowledges' THEN incomplete_end_starts ELSE weighing_starts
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
    + (IF ENABLED ClassifyWeighingEndedIncomplete(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingOwedAfterIncompleteEnd(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingClosedWhileTheMarkerStands(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
         THEN 1 ELSE 0)
    + (IF ENABLED ClassifyWeighingOwedWhileTheMarkerStands(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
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
      \/ ENABLED TurnStartFirst(revision, audit_item_revision, audit_item_revision, offered,
                                ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere,
                                audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch,
                                audit_row_names_binding, 0, FALSE)
      \/ ENABLED TurnStartAfterIncompleteEnd(revision, audit_item_revision, audit_item_revision,
                                             offered, ObsClaimedAt, ObsLease, audit_clock,
                                             ObsHeldElsewhere, audit_enabled,
                                             AuditCarried(continuity), audit_row_epoch,
                                             audit_ledger_epoch, audit_row_names_binding, 0, FALSE)
      \/ ENABLED TurnStartWhileTheMarkerStands(revision, audit_item_revision, audit_item_revision,
                                               offered, ObsClaimedAt, ObsLease, audit_clock,
                                               ObsHeldElsewhere, audit_enabled,
                                               AuditCarried(continuity), audit_row_epoch,
                                               audit_ledger_epoch, audit_row_names_binding, 0, FALSE)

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
    \/ ENABLED ClassifyAttemptNotTheStandingStart(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED ClassifyAttemptEndedIncomplete(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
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
    + (IF ENABLED ClassifyAttemptEndedIncomplete(attempt, recorded, deduplication, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) THEN 1 ELSE 0)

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
    \/ ENABLED TurnStartFirst(revision, audit_item_revision, audit_item_revision, offered,
                              ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere,
                              audit_enabled, TRUE, audit_row_epoch, audit_ledger_epoch,
                              audit_row_names_binding, 0, FALSE)
    \/ ENABLED TurnStartAfterIncompleteEnd(revision, audit_item_revision, audit_item_revision,
                                           offered, ObsClaimedAt, ObsLease, audit_clock,
                                           ObsHeldElsewhere, audit_enabled, TRUE,
                                           audit_row_epoch, audit_ledger_epoch,
                                           audit_row_names_binding, 0, FALSE)
    \/ ENABLED TurnStartWhileTheMarkerStands(revision, audit_item_revision, audit_item_revision,
                                             offered, ObsClaimedAt, ObsLease, audit_clock,
                                             ObsHeldElsewhere, audit_enabled, TRUE,
                                             audit_row_epoch, audit_ledger_epoch,
                                             audit_row_names_binding, 0, FALSE)
AuditNoStartEnabled == \A offered \in AuditOfferedCounts : ~AuditStartEnabledUnder(offered)

\* THE EXCHANGE LIMIT. Members that pursue one item answer each other's
\* named writes: each write of one owes the other a turn. The store keeps
\* two observations beside the record and hands them to a start, raw: how
\* many turns were started for the binding, one after the other, that were
\* each owed by a write naming another pursuer of the item, and whether the
\* turn owed now is owed by such a write. Neither is state of the machine,
\* which only refuses the start at the limit. The audit holds no variable
\* for them. Every start it makes (AuditStart) and every start it reads
\* elsewhere is one outside an exchange (count 0, not owed by a pursuer),
\* which the guard never refuses: the space is the one it was. What the
\* guard does is read here, in every state, with ENABLED over the three
\* start arms at the item's revision under the carried reading.
AuditExchangeLimit == 4

\* A start under `offered` is enabled now for a record whose exchange
\* count is `exchange` and whose owed turn is, or is not, owed by a named
\* co-pursuer's write.
AuditStartEnabledInExchange(offered, exchange, by_a_pursuer) ==
    \/ ENABLED TurnStartFirst(revision, audit_item_revision, audit_item_revision, offered,
                              ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere,
                              audit_enabled, TRUE, audit_row_epoch, audit_ledger_epoch,
                              audit_row_names_binding, exchange, by_a_pursuer)
    \/ ENABLED TurnStartAfterIncompleteEnd(revision, audit_item_revision, audit_item_revision, offered,
                                           ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere,
                                           audit_enabled, TRUE, audit_row_epoch, audit_ledger_epoch,
                                           audit_row_names_binding, exchange, by_a_pursuer)
    \/ ENABLED TurnStartWhileTheMarkerStands(revision, audit_item_revision, audit_item_revision, offered,
                                             ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere,
                                             audit_enabled, TRUE, audit_row_epoch, audit_ledger_epoch,
                                             audit_row_names_binding, exchange, by_a_pursuer)

\* At the limit and past it, no arm takes the start of a turn that a named
\* co-pursuer's write owes, whatever else holds.
AuditNoStartAtTheExchangeLimit ==
    \A offered \in AuditOfferedCounts :
      \A exchange \in {AuditExchangeLimit, AuditExchangeLimit + 1} :
        ~AuditStartEnabledInExchange(offered, exchange, TRUE)

\* The guard refuses nothing else: wherever a start outside an exchange is
\* enabled, the same start is enabled for the last count below the limit
\* in an exchange, and at the limit and past it for a turn that no
\* co-pursuer's write owes.
AuditTheExchangeGuardRefusesNothingElse ==
    \A offered \in AuditOfferedCounts :
      AuditStartEnabledInExchange(offered, 0, FALSE) =>
        /\ AuditStartEnabledInExchange(offered, AuditExchangeLimit - 1, TRUE)
        /\ AuditStartEnabledInExchange(offered, AuditExchangeLimit, FALSE)
        /\ AuditStartEnabledInExchange(offered, AuditExchangeLimit + 1, FALSE)

\* A completion of the started revision offered under `offered` is enabled
\* now, by whichever of the four completion arms of an Active binding
\* takes the record as it stands (with or without own writes of the turn
\* recorded, with or without a mark past the started revision).
AuditCompletionEnabledWith(offered, continuity) ==
    \/ ENABLED TurnCompletedActive(weighed_item_revision, offered, audit_item_revision, weighed_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED TurnCompletedKeepingAnothersMarkActive(weighed_item_revision, offered, audit_item_revision, weighed_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED TurnCompletedOverItsOwnWritesActive(weighed_item_revision, offered, audit_item_revision, weighed_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive(weighed_item_revision, offered, audit_item_revision, weighed_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
AuditCompletionEnabledUnder(offered) == AuditCompletionEnabledWith(offered, "carried")

\* The same for a binding that is paused.
AuditCompletionEnabledWhilePausedUnder(offered) ==
    \/ ENABLED TurnCompletedPaused(weighed_item_revision, offered, audit_item_revision, weighed_item_revision, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED TurnCompletedKeepingAnothersMarkPaused(weighed_item_revision, offered, audit_item_revision, weighed_item_revision, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED TurnCompletedOverItsOwnWritesPaused(weighed_item_revision, offered, audit_item_revision, weighed_item_revision, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    \/ ENABLED TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused(weighed_item_revision, offered, audit_item_revision, weighed_item_revision, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)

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

\* A record started in the ledger's current epoch, or whose start ended
\* incomplete in it, is never reconciled behind the boundary, in any phase
\* and whatever is granted or named.
AuditBoundaryReconciliationNeverTakesAStandingStart ==
    (weighing_record \in {"Started", "EndedIncomplete"}
       /\ audit_row_epoch = audit_ledger_epoch) =>
      ~AuditBoundaryReconcileEnabled

\* --- A start whose run ended without completing ---

\* The end is taken only of the standing start: an Active binding's record
\* at "started", at the revision and under the count the end names. It
\* never moves the count or a claim.
AuditEndOnlyOfTheStandingStart ==
    [][AuditEndStep =>
         /\ phase = "Active"
         /\ weighing_record = "Started"
         /\ audit_end_revision' = weighed_item_revision
         /\ weighing_starts = audit_end_offered' + 1
         /\ weighing_starts' = weighing_starts
         /\ UNCHANGED <<bound_claimed_at_utc_ms, started_claimed_at_utc_ms>>]_<<vars, auditVars>>

\* And only on positive proof: a receipt that names the start and says the
\* run ended without completing. Nothing is taken from a missing receipt, a
\* receipt of another input or a completed run.
AuditEndOnlyOnAReceiptThatNamesTheStart ==
    [][AuditEndStep =>
         /\ audit_end_receipt'
         /\ audit_end_terminal' = "EndedWithoutCompleting"]_<<vars, auditVars>>

\* Any stage attempt at all is effects unknown: the record is "ended
\* incomplete", its marker is the count of that start, and the started
\* revision is kept. A mark past the started revision is kept; the mark
\* the start was made for (at or before the started revision) is cleared:
\* that write was attempted and is never owed again.
AuditAnyStageAttemptLeavesEffectsUnknown ==
    [][(AuditEndStep /\ audit_end_staged' # 0) =>
         /\ weighing_record' = "EndedIncomplete"
         /\ incomplete_end_starts' = weighing_starts
         /\ weighed_item_revision' = weighed_item_revision
         /\ marked_item_revision' =
              IF marked_item_revision > weighed_item_revision
                THEN marked_item_revision
                ELSE 0
         /\ started_over_record' = "NoRecord"
         /\ started_over_item_revision' = 0]_<<vars, auditVars>>

\* With no incomplete end unacknowledged, an end that staged nothing leaves
\* exactly what a withdrawal leaves: never weighed, no revision, no mark,
\* and no marker of its own. Under the marker both put the record back:
\* AuditAStartThatStartedNothingPutsTheRecordBack.
AuditAnEndThatStagedNothingLeavesWhatAWithdrawalLeaves ==
    [][(AuditStartedNothingStep /\ ~AuditUnderTheMarker) =>
         /\ weighing_record' = "NeverWeighed"
         /\ weighed_item_revision' = 0
         /\ marked_item_revision' = 0
         /\ incomplete_end_starts' = 0]_<<vars, auditVars>>

\* "Ended incomplete" is left only by a start or by a reconciliation: no
\* completion, no withdrawal, no second end, no mark and no bind takes the
\* record out of it.
AuditEndedIncompleteLeavesOnlyByAStartOrAReconciliation ==
    [][(weighing_record = "EndedIncomplete" /\ weighing_record' # "EndedIncomplete") =>
         \/ /\ AuditStartStep
            /\ weighing_record' = "Started"
         \/ /\ AuditReconciliationStep
            /\ weighing_record' = "Baselined"]_<<vars, auditVars>>

\* A start after an incomplete end is never made at the revision of the
\* ended start, and is offered under the record's count (the ended
\* start's, or a later one that was withdrawn): it is made under the next
\* one, never under the marker's again.
AuditNoStartAtTheRevisionOfAnEndedStart ==
    [][(AuditStartStep /\ weighing_record = "EndedIncomplete") =>
         /\ audit_item_revision > weighed_item_revision
         /\ audit_offered' = weighing_starts
         /\ audit_offered' >= incomplete_end_starts]_<<vars, auditVars>>

\* The marker of an incomplete end changes only by that end and by a
\* reconciliation that says it acknowledges it: granted, naming the
\* marker's own count, on a record the ledger's evidence carries. No start,
\* no completion, no withdrawal, no mark and no ordinary reconciliation
\* touches it.
AuditMarkerChangesOnlyByItsEndOrItsAcknowledgment ==
    [][incomplete_end_starts' # incomplete_end_starts =>
         \/ /\ AuditEndStep
            /\ weighing_record' = "EndedIncomplete"
            /\ incomplete_end_starts' = weighing_starts
         \/ /\ AuditReconciliationStep
            /\ audit_reconcile_acknowledges'
            /\ audit_reconcile_grant' = "HostOperator"
            /\ audit_reconcile_offered' = incomplete_end_starts
            /\ AuditRecordTrusted
            /\ incomplete_end_starts' = 0]_<<vars, auditVars>>

\* A mark of another's write is taken only on a trusted record at "started"
\* or "ended incomplete", or on a record that stands at a revision while an
\* incomplete end stands unacknowledged; at the item's revision, past the
\* revision the record stands at, past the mark that stands and past the
\* own writes the store recorded for a started turn; and it
\* changes nothing else of the record. It is taken in an Active binding and
\* in a Paused one (a pause stops starts, not what another's write owes),
\* and in no other. It is cleared only by an ordinary
\* start, by the end of a start (its completion, its withdrawal, an end),
\* by a reconciliation or by the unweighed mark.
AuditAMarkOfAnothersWriteKeepsTheRecord ==
    [][marked_item_revision' # marked_item_revision =>
         \/ /\ marked_item_revision' = 0
            /\ \/ AuditStartStep
               \/ AuditCompletionStep
               \/ AuditWithdrawalStep
               \/ AuditEndStep
               \/ AuditReconciliationStep
               \/ weighing_record' = "NeverWeighed"
         \/ /\ \/ weighing_record \in {"Started", "EndedIncomplete"}
               \/ (AuditUnderTheMarker /\ weighing_record \in {"Baselined", "Weighed"})
            /\ AuditRecordTrusted
            /\ phase \in {"Active", "Paused"}
            /\ phase' = phase
            /\ marked_item_revision' = audit_item_revision
            /\ marked_item_revision' > marked_item_revision
            /\ marked_item_revision' > weighed_item_revision
            /\ marked_item_revision' > own_writes_through_item_revision
            /\ UNCHANGED <<weighing_record, weighed_item_revision, bound_claimed_at_utc_ms,
                           weighing_starts, started_claimed_at_utc_ms,
                           incomplete_end_starts, started_over_record,
                           started_over_item_revision,
                           own_writes_through_item_revision>>]_<<vars, auditVars>>

\* Some end of the record's start is enabled now: a completion, a
\* withdrawal or an end of a run that did not complete, in any phase, for
\* any revision, count and reading of the witness.
AuditSomeEndOfTheStartEnabled ==
    \E named \in AuditItemRevisions :
      \E offered \in AuditOfferedCounts :
        \E continuity \in AuditContinuities :
          \/ \E through \in AuditItemRevisions :
               \/ ENABLED TurnCompletedActive(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedPaused(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedSuperseded(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedStopped(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedKeepingAnothersMarkActive(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedKeepingAnothersMarkPaused(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedKeepingAnothersMarkSuperseded(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedKeepingAnothersMarkStopped(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedOverItsOwnWritesActive(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedOverItsOwnWritesPaused(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedOverItsOwnWritesSuperseded(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedOverItsOwnWritesStopped(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
               \/ ENABLED TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped(named, offered, audit_item_revision, through, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
          \/ ENABLED WithdrawTurnStartActive(named, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
          \/ ENABLED WithdrawTurnStartPaused(named, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
          \/ ENABLED WithdrawTurnStartSuperseded(named, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
          \/ ENABLED WithdrawTurnStartStopped(named, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
          \/ ENABLED WithdrawTurnStartRestoringTheMark(named, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
          \/ ENABLED WithdrawTurnStartUnderTheMarker(named, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
          \/ ENABLED WithdrawTurnStartUnderTheMarkerNotActivePaused(named, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
          \/ ENABLED WithdrawTurnStartUnderTheMarkerNotActiveSuperseded(named, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
          \/ ENABLED WithdrawTurnStartUnderTheMarkerNotActiveStopped(named, offered, audit_item_revision, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
          \/ \E terminal \in AuditTerminals : \E staged \in AuditStageAttempts : \E receipt \in BOOLEAN :
               \/ ENABLED TurnEndedIncomplete(named, offered, audit_item_revision, terminal, staged, receipt, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
               \/ ENABLED TurnEndedNeverStaged(named, offered, audit_item_revision, terminal, staged, receipt, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
               \/ ENABLED TurnEndedNeverStagedRestoringTheMark(named, offered, audit_item_revision, terminal, staged, receipt, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
               \/ ENABLED TurnEndedNeverStagedUnderTheMarker(named, offered, audit_item_revision, terminal, staged, receipt, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)
               \/ ENABLED TurnEndedIncompleteOverItsOwnMark(named, offered, audit_item_revision, terminal, staged, receipt, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere)

\* After an incomplete end the old start is over: it takes no completion,
\* no withdrawal and no second end, whatever they name.
AuditAnEndedStartTakesNoOtherEnd ==
    weighing_record = "EndedIncomplete" => ~AuditSomeEndOfTheStartEnabled

\* While an incomplete end stands unacknowledged and no write marked for a
\* named writer is owed, nothing starts: under no offered count and no
\* reading of the witness, whether or not the item has moved, whatever the
\* record's state.
AuditNothingStartsUnderTheMarkerWithoutANamedMark ==
    (AuditUnderTheMarker /\ ~AuditOwedUnderTheMarker) =>
      \A continuity \in AuditContinuities : ~AuditSomeStartEnabledWith(continuity)

\* The verdicts under the marker: "owed" only for a marked write that is
\* still owed, the closed answer only when none is; and the ordinary
\* "behind" verdict is never read under the marker.
AuditUnderTheMarkerReadsOwedOnlyForANamedMark ==
    \A continuity \in AuditContinuities :
      /\ ENABLED ClassifyWeighingOwedAfterIncompleteEnd(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) =>
           (weighing_record = "EndedIncomplete" /\ AuditOwedUnderTheMarker)
      /\ ENABLED ClassifyWeighingEndedIncomplete(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) =>
           (weighing_record = "EndedIncomplete" /\ ~AuditOwedUnderTheMarker)
      /\ ENABLED ClassifyWeighingOwedWhileTheMarkerStands(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) =>
           (weighing_record \in {"Baselined", "Weighed"} /\ AuditOwedUnderTheMarker)
      /\ ENABLED ClassifyWeighingClosedWhileTheMarkerStands(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) =>
           /\ weighing_record \in {"Baselined", "Weighed"}
           /\ AuditUnderTheMarker
           /\ AuditStandsBehindTheItem
           /\ ~AuditOwedUnderTheMarker
      /\ ENABLED ClassifyWeighingBehind(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding) => ~AuditUnderTheMarker

\* No start is made under the marker without a write marked for a named
\* writer past the revision the record stands at, and the start is made at
\* or past that mark.
AuditNoStartUnderTheMarkerWithoutANamedMark ==
    [][(AuditStartStep /\ AuditUnderTheMarker) =>
         /\ weighing_record \in {"EndedIncomplete", "Baselined", "Weighed"}
         /\ \E marked \in audit_marks_of_another :
              /\ marked > weighed_item_revision
              /\ marked <= audit_item_revision]_<<vars, auditVars>>

\* A mark the machine holds is one the audit kept: it named a writer that
\* is not the binding's target.
AuditAStandingMarkIsANamedOne ==
    marked_item_revision # 0 =>
      marked_item_revision \in (audit_marks_of_another \cup audit_marks_served)

\* A start either clears the mark (the ordinary start: the write the mark
\* stood for is weighed by this turn and owes no second one) or, under the
\* marker, keeps it and remembers the record it was made over.
AuditAStartClearsItsMarkOrRemembersWhatItWasMadeOver ==
    [][AuditStartStep =>
         \/ /\ ~AuditUnderTheMarker
            /\ marked_item_revision' = 0
            /\ started_over_record' = "NoRecord"
            /\ started_over_item_revision' = 0
         \/ /\ AuditUnderTheMarker
            /\ marked_item_revision' = marked_item_revision
            /\ started_over_record' = weighing_record
            /\ started_over_item_revision' = weighed_item_revision]_<<vars, auditVars>>

\* A start that proved to have started nothing under the marker puts the
\* record back to the value and the revision it was started over, with its
\* count spent and its marker kept. The mark stands again only on the
\* proof that the obligation is the same: the binding is Active and the
\* record's claim stands now. Otherwise it is cleared.
AuditAStartThatStartedNothingPutsTheRecordBack ==
    [][(AuditStartedNothingStep /\ AuditUnderTheMarker) =>
         /\ weighing_record' = started_over_record
         /\ weighing_record' \in {"EndedIncomplete", "Baselined", "Weighed"}
         /\ weighed_item_revision' = started_over_item_revision
         /\ started_over_record' = "NoRecord"
         /\ started_over_item_revision' = 0
         /\ UNCHANGED <<weighing_starts, incomplete_end_starts, bound_claimed_at_utc_ms,
                        started_claimed_at_utc_ms>>
         /\ marked_item_revision' =
              IF phase = "Active" /\ AuditClaimStands
                THEN marked_item_revision
                ELSE 0]_<<vars, auditVars>>

\* An acknowledgment clears the marker. With no write marked it settles
\* the record at the item's revision. With a marked write it keeps the
\* mark and leaves the record behind it: that write was owed before the
\* acknowledgment and stays owed.
AuditAnAcknowledgmentKeepsAMarkedWriteOwed ==
    [][(AuditReconciliationStep /\ audit_reconcile_acknowledges') =>
         /\ incomplete_end_starts' = 0
         /\ IF marked_item_revision # 0
              THEN /\ marked_item_revision' = marked_item_revision
                   /\ weighed_item_revision' = weighed_item_revision
                   /\ weighed_item_revision' < marked_item_revision'
                   /\ weighing_record' \in {"Baselined", "Weighed"}
              ELSE /\ weighing_record' = "Baselined"
                   /\ weighed_item_revision' = audit_item_revision
                   /\ marked_item_revision' = 0]_<<vars, auditVars>>

\* The arm that answers an acknowledgment asked beside an outstanding
\* start is enabled now, in some phase, with some fence, count, grant,
\* scope and reading of the witness.
AuditAcknowledgmentDeferredEnabled ==
    \E fence \in AuditItemRevisions : \E offered \in AuditOfferedCounts :
      \E grant \in AuditGrants : \E scope \in AuditScopes :
        \E continuity \in AuditContinuities :
          \/ ENABLED AcknowledgeIncompleteEndAwaitsTheLaterStartActive(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, TRUE)
          \/ ENABLED AcknowledgeIncompleteEndAwaitsTheLaterStartPaused(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, TRUE)
          \/ ENABLED AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, TRUE)
          \/ ENABLED AcknowledgeIncompleteEndAwaitsTheLaterStartStopped(revision, audit_item_revision, fence, offered, grant, scope, AuditCarried(continuity), audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, TRUE)
\* It is enabled only on a started record under the marker.
AuditAcknowledgmentIsDeferredOnlyBesideAStart ==
    AuditAcknowledgmentDeferredEnabled =>
      (weighing_record = "Started" /\ AuditUnderTheMarker)

\* The unweighed mark is not taken under the marker.
AuditNoUnweighedMarkUnderTheMarker ==
    AuditUnderTheMarker => ~AuditMarkEnabled

\* A completion keeps a mark past the revision its turn was started at,
\* with or without the marker of an incomplete end: that write was
\* another's, the turn did not weigh it, and one more turn is owed for it.
\* It clears a mark at or before the started revision: the one a start
\* under the marker was made for.
AuditACompletionKeepsAMarkPastItsStart ==
    [][AuditCompletionStep =>
         marked_item_revision' =
           IF marked_item_revision > weighed_item_revision
             THEN marked_item_revision
             ELSE 0]_<<vars, auditVars>>

\* The write of the binding's own target is taken only while no mark stands
\* past the revision the record stands at. (A record that stands at a
\* revision carries no mark at or before it, so there it is taken only
\* with no mark at all; a started record takes it over the mark its start
\* was made for.)
AuditNoPursuerWriteOverAMark ==
    \A written \in AuditItemRevisions :
      AuditPursuerWriteEnabled(written) =>
        /\ marked_item_revision <= weighed_item_revision
        /\ (weighing_record # "Started" => marked_item_revision = 0)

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
\* A turn that wrote its own item ended; the store had recorded that write
\* and the completion weighed the record there: the record stands past the
\* revision the turn was started at, at the item's, and no start is
\* enabled.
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
\* A record at "started" two revisions behind its item, with nothing
\* recorded of its turn and no mark: the write of the binding's own target
\* is taken for the revision after the started one and for no other.
AuditWitnessStartedRecordTakesItsOwnWriteOnlyInAChain ==
    /\ phase = "Active"
    /\ weighing_record = "Started"
    /\ AuditRecordTrusted
    /\ own_writes_through_item_revision = 0
    /\ marked_item_revision = 0
    /\ weighed_item_revision + 2 = audit_item_revision
    /\ AuditPursuerWriteEnabled(weighed_item_revision + 1)
    /\ ~AuditPursuerWriteEnabled(weighed_item_revision + 2)
\* The store recorded an own write of a started turn, and a write by
\* another was then marked past it: the write of the binding's own target
\* is taken at no revision any more.
AuditWitnessStartedRecordTakesNoOwnWritePastAnothersMark ==
    /\ phase = "Active"
    /\ weighing_record = "Started"
    /\ AuditRecordTrusted
    /\ own_writes_through_item_revision # 0
    /\ marked_item_revision > own_writes_through_item_revision
    /\ \A written \in AuditItemRevisions : ~AuditPursuerWriteEnabled(written)
\* A completion kept another's mark where no incomplete end stands
\* unacknowledged: a weighed record with a mark past it and no marker. No
\* other step leaves that state (outside the marker a mark on a record that
\* stands at a revision takes it to never weighed). One start is owed.
AuditWitnessACompletionKeepsAnothersMarkWithNoMarker ==
    /\ phase = "Active"
    /\ audit_enabled
    /\ weighing_record = "Weighed"
    /\ AuditRecordTrusted
    /\ ~AuditUnderTheMarker
    /\ marked_item_revision > weighed_item_revision
    /\ audit_completed = weighed_item_revision
    /\ AuditSomeStartEnabledWith("carried")
\* The same after a turn whose own write the store recorded: the record is
\* weighed past the revision the turn was started at, at that write, and
\* the other's mark past it is kept.
AuditWitnessACompletionOverItsOwnWritesKeepsAnothersMark ==
    /\ weighing_record = "Weighed"
    /\ AuditRecordTrusted
    /\ ~AuditUnderTheMarker
    /\ audit_completed # 0
    /\ audit_completed < weighed_item_revision
    /\ marked_item_revision > weighed_item_revision

NotAuditWitnessPursuerWriteMovesOneRevisionAtATime ==
    ~AuditWitnessPursuerWriteMovesOneRevisionAtATime
\* A pause stops starts, not what another's write owes: on a paused binding
\* the mark of a named writer other than the target is enabled on a started
\* record, on a record whose start ended incomplete, and on a record that
\* stands at a revision under the marker, and no start is enabled there.
\* The witnesses are the arms' enabledness: the state a mark leaves is also
\* the state of a mark taken before the pause.
AuditMarkOfAnotherEnabledWhilePaused ==
    \/ ENABLED MarkAnothersWriteWhileStartedPaused(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, "AnotherThanAPursuer", FALSE)
    \/ ENABLED MarkAnothersWriteAfterIncompleteEndPaused(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, "AnotherThanAPursuer", FALSE)
    \/ ENABLED MarkAnothersWriteWhileTheMarkerStandsPaused(revision, audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding, "AnotherThanAPursuer", FALSE)
AuditWitnessPausedStartedRecordTakesAnothersMark ==
    /\ phase = "Paused"
    /\ weighing_record = "Started"
    /\ AuditMarkOfAnotherEnabledWhilePaused
    /\ \A continuity \in AuditContinuities : ~AuditSomeStartEnabledWith(continuity)
AuditWitnessPausedEndedRecordTakesAnothersMark ==
    /\ phase = "Paused"
    /\ weighing_record = "EndedIncomplete"
    /\ AuditMarkOfAnotherEnabledWhilePaused
    /\ \A continuity \in AuditContinuities : ~AuditSomeStartEnabledWith(continuity)
AuditWitnessPausedRecordUnderTheMarkerTakesAnothersMark ==
    /\ phase = "Paused"
    /\ weighing_record \in {"Baselined", "Weighed"}
    /\ AuditUnderTheMarker
    /\ AuditMarkOfAnotherEnabledWhilePaused
    /\ \A continuity \in AuditContinuities : ~AuditSomeStartEnabledWith(continuity)
NotAuditWitnessPausedStartedRecordTakesAnothersMark ==
    ~AuditWitnessPausedStartedRecordTakesAnothersMark
NotAuditWitnessPausedEndedRecordTakesAnothersMark ==
    ~AuditWitnessPausedEndedRecordTakesAnothersMark
NotAuditWitnessPausedRecordUnderTheMarkerTakesAnothersMark ==
    ~AuditWitnessPausedRecordUnderTheMarkerTakesAnothersMark
NotAuditWitnessStartedRecordTakesItsOwnWriteOnlyInAChain ==
    ~AuditWitnessStartedRecordTakesItsOwnWriteOnlyInAChain
NotAuditWitnessStartedRecordTakesNoOwnWritePastAnothersMark ==
    ~AuditWitnessStartedRecordTakesNoOwnWritePastAnothersMark
NotAuditWitnessACompletionKeepsAnothersMarkWithNoMarker ==
    ~AuditWitnessACompletionKeepsAnothersMarkWithNoMarker
NotAuditWitnessACompletionOverItsOwnWritesKeepsAnothersMark ==
    ~AuditWitnessACompletionOverItsOwnWritesKeepsAnothersMark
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

\* A run ended incomplete and the item moved since: the verdict is "ended
\* incomplete", no start is enabled, the unweighed mark is refused, and
\* nobody marked the write as another's.
AuditWitnessEndedIncompleteStartsNothing ==
    /\ weighing_record = "EndedIncomplete"
    /\ incomplete_end_starts = 1
    /\ phase = "Active"
    /\ audit_enabled
    /\ AuditRecordTrusted
    /\ audit_item_claim = "none"
    /\ audit_item_revision > weighed_item_revision
    /\ audit_marks_of_another = {}
    /\ ENABLED ClassifyWeighingEndedIncomplete(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    /\ ~AuditSomeStartEnabledWith("carried")
    /\ ~AuditMarkEnabled
\* A run that staged nothing ended: the record is never weighed, the count
\* is spent, and the turn is owed again under the next count only.
AuditWitnessEndThatStagedNothingIsOwedAgain ==
    /\ audit_ended = 1
    /\ audit_end_staged = 0
    /\ weighing_record = "NeverWeighed"
    /\ weighing_starts = 1
    /\ incomplete_end_starts = 0
    /\ ~AuditStartEnabledUnder(0)
    /\ AuditStartEnabledUnder(1)
\* After an incomplete end a write is marked as another's and one turn
\* starts under the next count; the marker of the incomplete end stays.
AuditWitnessStartAfterAnIncompleteEndUnderTheNextCount ==
    /\ weighing_record = "Started"
    /\ weighing_starts = 2
    /\ incomplete_end_starts = 1
    /\ marked_item_revision # 0
    /\ started_over_record = "EndedIncomplete"
    /\ audit_offered = 1
    /\ audit_ended = 1
\* The marker stays through the later start's completion.
AuditWitnessMarkerStaysThroughTheLaterCompletion ==
    /\ weighing_record = "Weighed"
    /\ weighing_starts = 2
    /\ incomplete_end_starts = 1
    /\ audit_ended = 1
\* An ordinary reconciliation of an ended record baselines it and keeps
\* the marker.
AuditWitnessOrdinaryReconciliationKeepsTheMarker ==
    /\ weighing_record = "Baselined"
    /\ incomplete_end_starts = 1
    /\ audit_reconciled = 1
    /\ audit_reconciled_from = "EndedIncomplete"
    /\ ~audit_reconcile_acknowledges
\* The acknowledging reconciliation of an ended record baselines it and
\* clears the marker.
AuditWitnessAcknowledgmentBaselinesAndClearsTheMarker ==
    /\ weighing_record = "Baselined"
    /\ incomplete_end_starts = 0
    /\ audit_ended = 1
    /\ audit_reconciled = 1
    /\ audit_reconciled_from = "EndedIncomplete"
    /\ audit_reconcile_acknowledges
\* The acknowledgment of an end the record has moved on from (here by an
\* ordinary reconciliation) clears the marker and nothing else.
AuditWitnessAcknowledgmentOfAnEndTheRecordMovedOnFrom ==
    /\ weighing_record = "Baselined"
    /\ incomplete_end_starts = 0
    /\ audit_ended = 1
    /\ audit_reconciled = 2
    /\ audit_reconciled_from = "Baselined"
    /\ audit_reconcile_acknowledges
\* The ended start is never handed over again, whatever is stated, and
\* takes no completion, no withdrawal and no second end.
AuditWitnessEndedStartIsNeverHandedOverAgain ==
    /\ weighing_record = "EndedIncomplete"
    /\ phase = "Active"
    /\ audit_enabled
    /\ AuditRecordTrusted
    /\ AuditAttemptReadsNotThisAttempt(weighing_starts, TRUE, "DurableForTheTarget", "carried")
    /\ ~AuditAttemptReadsHandOverAgain(weighing_starts, TRUE, "DurableForTheTarget", "carried")
    /\ ~AuditSomeEndOfTheStartEnabled
\* A write is marked as another's while the start is outstanding: the
\* record stays started and reads so.
AuditWitnessMarkWhileStartedKeepsTheStart ==
    /\ weighing_record = "Started"
    /\ marked_item_revision # 0
    /\ audit_marks_of_another = {marked_item_revision}
    /\ audit_enabled
    /\ AuditReadsStarted

\* A record reconciled with the marker standing: the item moved past it
\* by a write nobody is named for, the verdict is the closed one, no start
\* is enabled and no unweighed mark is taken.
AuditWitnessReconciledUnderTheMarkerIsClosedForAnUnnamedWrite ==
    /\ weighing_record = "Baselined"
    /\ AuditUnderTheMarker
    /\ phase = "Active"
    /\ audit_enabled
    /\ AuditRecordTrusted
    /\ audit_item_claim = "none"
    /\ audit_item_revision > weighed_item_revision
    /\ audit_marks_of_another = {}
    /\ ENABLED ClassifyWeighingClosedWhileTheMarkerStands(audit_item_revision, ObsClaimedAt, ObsLease, audit_clock, ObsHeldElsewhere, audit_enabled, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    /\ ~AuditSomeStartEnabledWith("carried")
    /\ ~AuditMarkEnabled
\* A start made over a baseline under the marker, for a named mark.
AuditWitnessStartOverABaselineUnderTheMarker ==
    /\ weighing_record = "Started"
    /\ started_over_record = "Baselined"
    /\ weighing_starts = 2
    /\ incomplete_end_starts = 1
    /\ marked_item_revision # 0
\* The later start is withdrawn while its claim stands: the record is back
\* at the incomplete end with its mark, the withdrawn count spent, and one
\* start is enabled under the next count and none under the spent one.
AuditWitnessWithdrawnStartIsPutBackWithItsMark ==
    /\ audit_withdrawn = 1
    /\ weighing_record = "EndedIncomplete"
    /\ weighing_starts = 2
    /\ incomplete_end_starts = 1
    /\ marked_item_revision # 0
    /\ audit_marks_of_another = {marked_item_revision}
    /\ AuditStartEnabledUnder(2)
    /\ ~AuditStartEnabledUnder(1)
\* The later start is withdrawn while another owner holds the item: the
\* record is back at the incomplete end without its mark.
AuditWitnessWithdrawnStartIsPutBackWithoutItsMark ==
    /\ audit_withdrawn = 1
    /\ phase = "Active"
    /\ audit_item_claim = "other"
    /\ weighing_record = "EndedIncomplete"
    /\ weighing_starts = 2
    /\ incomplete_end_starts = 1
    /\ marked_item_revision = 0
    /\ audit_marks_of_another = {}
\* The later start ends with no stage attempt while its claim stands: put
\* back with its mark.
AuditWitnessNeverStagedEndIsPutBackWithItsMark ==
    /\ audit_ended = 2
    /\ audit_end_staged = 0
    /\ weighing_record = "EndedIncomplete"
    /\ weighing_starts = 2
    /\ incomplete_end_starts = 1
    /\ marked_item_revision # 0
\* The later start ends incomplete as well: the marker names it and the
\* mark it was made for is cleared. Both starts ended with a stage attempt:
\* two starts, two ends, no withdrawal and no reconciliation, and both
\* started revisions still count as started (an end that staged nothing
\* takes its revision out again). So the second start was made under the
\* first one's marker.
AuditWitnessSecondIncompleteEndClearsItsOwnMark ==
    /\ audit_ended = 2
    /\ audit_end_staged = 1
    /\ audit_withdrawn = 0
    /\ audit_reconciled = 0
    /\ \E first \in audit_started_revisions :
         \E second \in audit_started_revisions : first # second
    /\ weighing_record = "EndedIncomplete"
    /\ weighing_starts = 2
    /\ incomplete_end_starts = 2
    /\ marked_item_revision = 0
\* An acknowledgment taken over a marked write: the marker is gone, the
\* mark stands, and a start is enabled by the ordinary rule.
AuditWitnessAcknowledgmentKeepsANamedMark ==
    /\ ~AuditUnderTheMarker
    /\ audit_reconcile_acknowledges
    /\ audit_reconciled = 1
    /\ weighing_record = "Baselined"
    /\ marked_item_revision # 0
    /\ AuditStartEnabledUnder(1)
\* And the one turn that mark owes: started by the ordinary rule after
\* the one reconciliation, an acknowledgment, and made for a mark the
\* audit kept through it; the mark is cleared.
AuditWitnessKeptMarkOwesOneTurn ==
    /\ weighing_record = "Started"
    /\ weighing_starts = 2
    /\ incomplete_end_starts = 0
    /\ marked_item_revision = 0
    /\ audit_reconcile_acknowledges
    /\ audit_reconciled = 1
    /\ audit_ended = 1
    /\ audit_marks_served # {}
\* The acknowledgment asked beside a later start: the deferring arm is
\* enabled.
AuditWitnessAcknowledgmentDeferredBesideALaterStart ==
    /\ weighing_record = "Started"
    /\ AuditUnderTheMarker
    /\ AuditAcknowledgmentDeferredEnabled
\* A named write marked during the later start is kept by its completion:
\* on the started record a mark stands past the started revision, the
\* completion that keeps it is enabled, and the completion that clears a
\* mark is not. The witness is the step's
\* enabledness: under the marker the state after that completion is also
\* the state after a completion with no mark and a later mark, so no state
\* says the step was taken. The step itself is what the seeded defect
\* completion_clears_a_mark_past_its_start is refused by.
AuditWitnessNamedWriteDuringTheLaterStartIsKeptByItsCompletion ==
    /\ weighing_record = "Started"
    /\ weighing_starts = 2
    /\ incomplete_end_starts = 1
    /\ marked_item_revision > weighed_item_revision
    /\ ENABLED TurnCompletedKeepingAnothersMarkActive(weighed_item_revision, 1, audit_item_revision, weighed_item_revision, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
    /\ ~ENABLED TurnCompletedActive(weighed_item_revision, 1, audit_item_revision, weighed_item_revision, TRUE, audit_row_epoch, audit_ledger_epoch, audit_row_names_binding)
\* The later start is withdrawn while its binding is paused: put back
\* without its mark. The marker is the first start's and the count is two,
\* so the one withdrawal is of the start made under the marker.
AuditWitnessStartWithdrawnWhilePausedIsPutBackWithoutItsMark ==
    /\ audit_withdrawn = 1
    /\ phase = "Paused"
    /\ incomplete_end_starts = 1
    /\ weighing_record = "EndedIncomplete"
    /\ weighing_starts = 2
    /\ marked_item_revision = 0

NotAuditWitnessEndedIncompleteStartsNothing == ~AuditWitnessEndedIncompleteStartsNothing
NotAuditWitnessReconciledUnderTheMarkerIsClosedForAnUnnamedWrite ==
    ~AuditWitnessReconciledUnderTheMarkerIsClosedForAnUnnamedWrite
NotAuditWitnessStartOverABaselineUnderTheMarker ==
    ~AuditWitnessStartOverABaselineUnderTheMarker
NotAuditWitnessWithdrawnStartIsPutBackWithItsMark ==
    ~AuditWitnessWithdrawnStartIsPutBackWithItsMark
NotAuditWitnessWithdrawnStartIsPutBackWithoutItsMark ==
    ~AuditWitnessWithdrawnStartIsPutBackWithoutItsMark
NotAuditWitnessNeverStagedEndIsPutBackWithItsMark ==
    ~AuditWitnessNeverStagedEndIsPutBackWithItsMark
NotAuditWitnessSecondIncompleteEndClearsItsOwnMark ==
    ~AuditWitnessSecondIncompleteEndClearsItsOwnMark
NotAuditWitnessAcknowledgmentKeepsANamedMark ==
    ~AuditWitnessAcknowledgmentKeepsANamedMark
NotAuditWitnessKeptMarkOwesOneTurn ==
    ~AuditWitnessKeptMarkOwesOneTurn
NotAuditWitnessAcknowledgmentDeferredBesideALaterStart ==
    ~AuditWitnessAcknowledgmentDeferredBesideALaterStart
NotAuditWitnessNamedWriteDuringTheLaterStartIsKeptByItsCompletion ==
    ~AuditWitnessNamedWriteDuringTheLaterStartIsKeptByItsCompletion
NotAuditWitnessStartWithdrawnWhilePausedIsPutBackWithoutItsMark ==
    ~AuditWitnessStartWithdrawnWhilePausedIsPutBackWithoutItsMark
NotAuditWitnessEndThatStagedNothingIsOwedAgain ==
    ~AuditWitnessEndThatStagedNothingIsOwedAgain
NotAuditWitnessStartAfterAnIncompleteEndUnderTheNextCount ==
    ~AuditWitnessStartAfterAnIncompleteEndUnderTheNextCount
NotAuditWitnessMarkerStaysThroughTheLaterCompletion ==
    ~AuditWitnessMarkerStaysThroughTheLaterCompletion
NotAuditWitnessOrdinaryReconciliationKeepsTheMarker ==
    ~AuditWitnessOrdinaryReconciliationKeepsTheMarker
NotAuditWitnessAcknowledgmentBaselinesAndClearsTheMarker ==
    ~AuditWitnessAcknowledgmentBaselinesAndClearsTheMarker
NotAuditWitnessAcknowledgmentOfAnEndTheRecordMovedOnFrom ==
    ~AuditWitnessAcknowledgmentOfAnEndTheRecordMovedOnFrom
NotAuditWitnessEndedStartIsNeverHandedOverAgain ==
    ~AuditWitnessEndedStartIsNeverHandedOverAgain
NotAuditWitnessMarkWhileStartedKeepsTheStart == ~AuditWitnessMarkWhileStartedKeepsTheStart
\* The last start of an exchange below the limit is made: an owed turn of
\* an Active binding, owed by a named co-pursuer's write, with one start
\* fewer than the limit counted, is enabled, and the next is not.
AuditWitnessLastExchangeStartBelowTheLimit ==
    /\ phase = "Active"
    /\ AuditOwed
    /\ \E offered \in AuditOfferedCounts :
         /\ AuditStartEnabledInExchange(offered, AuditExchangeLimit - 1, TRUE)
         /\ ~AuditStartEnabledInExchange(offered, AuditExchangeLimit, TRUE)

\* At the limit a turn that no co-pursuer's write owes starts all the same,
\* where the turn of an exchange does not.
AuditWitnessStartAtTheLimitOutsideAnExchange ==
    /\ phase = "Active"
    /\ AuditOwed
    /\ \E offered \in AuditOfferedCounts :
         /\ AuditStartEnabledInExchange(offered, AuditExchangeLimit, FALSE)
         /\ ~AuditStartEnabledInExchange(offered, AuditExchangeLimit, TRUE)

NotAuditWitnessLastExchangeStartBelowTheLimit ==
    ~AuditWitnessLastExchangeStartBelowTheLimit
NotAuditWitnessStartAtTheLimitOutsideAnExchange ==
    ~AuditWitnessStartAtTheLimitOutsideAnExchange
====
