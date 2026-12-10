---- MODULE guidance_region_audit ----
\* Hand-written audit of the product-guidance region of the generated
\* SessionDocumentMachine model.
\*
\* The machine holds, per session and per guidance, the version and digest
\* of a text, its status, and the optional digest of the rendering the giving
\* run received. The generated CI sweep
\* does not explore this region (its profile samples a recovery of two
\* records, which a CI map of one key cannot hold); this audit does. It
\* drives the generated arms as the shell does (one session, two guidance
\* names, two digests, versions 1 and 2): a first recovery from bounded projections
\* and counts, including torn projections and invalid witnesses, which
\* the recovery guard must refuse; a build's observation with any facts; the
\* question a run start asks before it resolves anything, on any road; a
\* run start of any kind, resolved or not, on any road; a fold; a fork's
\* copy, whose rows hold what gave the text or do not; and a host's
\* replacement of a system prompt, the one the session was born with or
\* another. It checks the machine's own state.
\*
\* Invariants (each a property of the last step, through audit_breach):
\*
\*   AuditGivenAtARunStartOnlyByAFreshResolvedRunStart: only a fresh run
\*     start whose text resolved, of a text that is due on the road of the
\*     run's build, gives it at a run start; no build does, and no resumed
\*     run or empty turn.
\*   AuditADueTextIsGivenAtAFreshResolvedRunStart: such a run start gives
\*     it.
\*   AuditAClosedRoadGivesAnOldSessionNothing: a run start on a road that is
\*     not open changes nothing of a text that is due to a session which
\*     existed before.
\*   AuditGivenAtBirthOnlyByABornBuild: only a build that creates the
\*     session with the text gives it at birth.
\*   AuditAGivenTextIsKept: a build that observes the digest the session was
\*     given keeps the record as it is, on every road and whatever its tools
\*     (only a build that creates the session writes it again).
\*   AuditANewTextIsDueOnTheOpenRoad: a build that continues the session on
\*     the open road with a digest the session does not hold leaves the text
\*     deferred at the observed version and digest: awaiting a run start,
\*     or still awaiting the first run of a session created under the
\*     guidance.
\*   AuditAClosedRoadNeverDefers: a build on a governed or skill-less road
\*     never leaves a text awaiting a run start or folded that it wrote.
\*   AuditACreatedSessionIsOwedAtItsFirstRun: a build that creates the
\*     session without the text in its first prompt, with a skill engine,
\*     leaves the text awaiting the session's first run, on an open road and
\*     on a governed one alike.
\*   AuditFirstRunIsOwedOnlyToACreatedSession: a text comes to await a first
\*     run only by such a build or by a fork whose rows dropped what gave
\*     it; no session that existed before is owed a first run.
\*   AuditABuildWritesTheObservedText: a build that changes a record's
\*     version or digest writes the observed ones.
\*   AuditARunStartKeepsVersionAndDigest: a run start changes only a
\*     deferred text, without changing its version or source digest.
\*   AuditARunStartRecordsItsRendering: a successful giving step stores
\*     the exact rendering it received, not the source digest.
\*   AuditARecoveryKeepsItsRecords: recovery copies the version, source
\*     digest, status and rendering of every record, including legacy records.
\*   AuditAClosedRoadClosesWhatIsDueToAnOldSession: asked at a fresh run
\*     start on a road that is not open, the machine leaves a text that was
\*     awaiting a run start or folded unavailable with the road's reason, at
\*     the same version and digest.
\*   AuditACloseKeepsEverythingElse: that question changes nothing else: not
\*     on an open road, not at a run start that is not fresh, not a text
\*     that was given, and not a text awaiting the first run of a session
\*     created under the guidance.
\*   AuditAFoldTouchesOnlyARunStartGiven: a fold changes only a text given
\*     at a run start, to deferred by the fold; a text given at birth is
\*     never folded.
\*   AuditOneGuidanceAtATime: no step changes the record of another
\*     guidance.
\*   AuditARecoveryHoldsTheStatedCount: a recovery that is taken holds
\*     exactly the number of records the shell stated.
\*   AuditAForkKeepsWhatItsRowsHold: a fork whose rows hold what gave the
\*     text, and a fork of a guidance its source was not given, keeps the
\*     record as it is: nothing is given a second time.
\*   AuditAForkIsOwedOnceWhatItsRowsDropped: a fork whose rows do not hold
\*     what gave a given text is left awaiting its first run, at the same
\*     version and digest.
\*   AuditAReplacementKeepsWhatThePromptDidNotHold: a replacement of a
\*     prompt the session was not born with, and a replacement of the birth
\*     prompt of a session whose text was not given at birth, keeps the
\*     record as it is.
\*   AuditAReplacedBirthTextIsOwedOnce: a replacement of the prompt the
\*     session was born with leaves a text given at birth deferred, awaiting
\*     a run start, at the same version and digest.
\*
\* The witnesses (NotAuditWitness*, expected violations, each checked in a
\* TLC run of its own without -continue) show that every way a session can
\* stand is reached by a step the shell makes.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* guidance_region_audit.sh (its constants, its invariants and its step
\* constraint, unchanged):
\*   specs/machines/session_document/guidance_region_audit.sh --mutants
EXTENDS model

AuditSession == CHOOSE s \in SessionIdValues : TRUE
AuditNames == {"g1", "g2"}
AuditDigests == {"d1", "d2"}
\* Distinct from source digests so storing the source instead cannot pass.
AuditCompleteRenderings == {Some("r1"), Some("r2")}
AuditRenderings == AuditCompleteRenderings \cup {None, Some("")}
AuditVersions == 1..2
AuditRoads == {"Open", "GovernedHost", "SkillsUnavailable"}
AuditRunStarts == {"FreshRun", "ResumeRun", "NoRun"}
AuditGiven == {"GivenAtBirth", "GivenAtRunStart"}
\* Due to a session that existed before: a road that is not open closes it.
AuditDeferred == {"DeferredAwaitingRunStart", "DeferredFolded"}
\* Due to a session created under the guidance, at its first run.
AuditFirstRun == "DeferredAwaitingFirstRun"

\* The original three recovery columns, including a zero version, an empty
\* source digest, and independent key sets. AuditRenderingMaps adds the fourth.
AuditProjections ==
    UNION { [version : [kv -> 0..2],
             digest : [kd -> AuditDigests \cup {""}],
             status : [ks -> GuidanceStatusValues]]
            : kv \in SUBSET AuditNames, kd \in SUBSET AuditNames, ks \in SUBSET AuditNames }

VARIABLES audit_breach, witnessed

audit_vars == << audit_breach, witnessed >>
audit_all_vars == << vars, audit_vars >>

AuditSeeded == AuditSession \in DOMAIN session_guidance_status

\* A present record includes the rendering witness, even when it is None.
AuditRecord(name) ==
    IF name \in DOMAIN session_guidance_status[AuditSession]
    THEN << session_guidance_version[AuditSession][name],
            session_guidance_digest[AuditSession][name],
            session_guidance_status[AuditSession][name],
            session_guidance_rendering[AuditSession][name] >>
    ELSE << >>
AuditRecordNext(name) ==
    IF name \in DOMAIN session_guidance_status'[AuditSession]
    THEN << session_guidance_version'[AuditSession][name],
            session_guidance_digest'[AuditSession][name],
            session_guidance_status'[AuditSession][name],
            session_guidance_rendering'[AuditSession][name] >>
    ELSE << >>
AuditStatusOf(record) == IF record = << >> THEN "None" ELSE record[3]
AuditHolds(record, digest) == record # << >> /\ record[2] = digest

AuditOthersKept(name) ==
    \A other \in AuditNames \ {name} : AuditRecordNext(other) = AuditRecord(other)

\* A text that is due on this road at a fresh run start.
AuditDueOnRoad(status, road) ==
    status = AuditFirstRun \/ (status \in AuditDeferred /\ road = "Open")

AuditInit ==
    /\ Init
    /\ audit_breach = {}
    /\ witnessed = {}

\* Vary rendering independently when the older columns and count agree.
\* For every other projection try both legacy records and a complete witness
\* on each run-start receipt. A count defect must be refused in either format.
AuditRenderingMaps(p, records) ==
    IF DOMAIN p.version = DOMAIN p.digest /\ DOMAIN p.version = DOMAIN p.status
       /\ Cardinality(DOMAIN p.version) = records
       /\ (\A n \in DOMAIN p.version : p.version[n] > 0 /\ p.digest[n] # "")
    THEN UNION { [ks -> AuditRenderings] : ks \in SUBSET AuditNames }
    ELSE {[n \in DOMAIN p.status |-> None],
          [n \in DOMAIN p.status |-> IF p.status[n] = "GivenAtRunStart" THEN Some("r1") ELSE None]}

AuditSeed ==
    /\ ~AuditSeeded
    /\ \E p \in AuditProjections, records \in 0..3 :
        \E rendering \in AuditRenderingMaps(p, records) :
            /\ RecoverSessionGuidance(AuditSession, records, p.version, p.digest, rendering, p.status)
            /\ LET versions == session_guidance_version'[AuditSession]
                   digests == session_guidance_digest'[AuditSession]
                   statuses == session_guidance_status'[AuditSession]
                   renderings == session_guidance_rendering'[AuditSession]
               IN /\ audit_breach' =
                         (IF Cardinality(DOMAIN statuses) # records
                          THEN {"RecoveredAnotherCount"} ELSE {})
                         \cup (IF <<versions, digests, statuses, renderings>> #
                                  <<p.version, p.digest, p.status, rendering>>
                               THEN {"ChangedRecoveredRecord"} ELSE {})
                  /\ witnessed' =
                         (IF \E n \in (DOMAIN statuses \cap DOMAIN renderings) :
                                 statuses[n] = "GivenAtRunStart" /\ renderings[n] = None
                          THEN {"RecoveredLegacyGiven"} ELSE {})
                         \cup (IF statuses = [n \in AuditNames |-> "GivenAtRunStart"]
                                  /\ renderings = [g1 |-> Some("r1"), g2 |-> Some("r2")]
                               THEN {"RecoveredTwoRenderings"} ELSE {})

\* A build tells the machine what it observed. The machine takes the arm
\* whose guard holds. A build whose first prompt holds the text creates the
\* session, so `born` is stated only with `creates`.
AuditBuild ==
    /\ AuditSeeded
    /\ \E name \in AuditNames, version \in AuditVersions, digest \in AuditDigests,
          applicable \in BOOLEAN, born \in BOOLEAN, road \in AuditRoads, creates \in BOOLEAN :
        /\ born => creates
        /\ \/ ObserveGuidanceAtBuildBorn(AuditSession, name, version, digest, applicable, born, road, creates)
           \/ ObserveGuidanceAtBuildHeld(AuditSession, name, version, digest, applicable, born, road, creates)
           \/ ObserveGuidanceAtBuildOwedAfterFold(AuditSession, name, version, digest, applicable, born, road, creates)
           \/ ObserveGuidanceAtBuildOwed(AuditSession, name, version, digest, applicable, born, road, creates)
           \/ ObserveGuidanceAtBuildGovernedHost(AuditSession, name, version, digest, applicable, born, road, creates)
           \/ ObserveGuidanceAtBuildSkillsUnavailable(AuditSession, name, version, digest, applicable, born, road, creates)
           \/ ObserveGuidanceAtBuildNotApplicable(AuditSession, name, version, digest, applicable, born, road, creates)
           \/ ObserveGuidanceAtBuildNothingDue(AuditSession, name, version, digest, applicable, born, road, creates)
           \/ ObserveGuidanceAtBuildOwedAtFirstRun(AuditSession, name, version, digest, applicable, born, road, creates)
        /\ LET before == AuditRecord(name)
               after == AuditRecordNext(name)
               was == AuditStatusOf(before)
               is == AuditStatusOf(after)
               born_build == applicable /\ born
               creating == applicable /\ creates
               pinned_birth == applicable /\ creates /\ ~born
               continues == applicable /\ ~creates
           IN /\ audit_breach' =
                     (IF is = "GivenAtRunStart" /\ after # before
                      THEN {"GivenAtARunStartOffAFreshResolvedRunStart"} ELSE {})
                     \cup (IF is = "GivenAtBirth" /\ after # before /\ ~born_build
                           THEN {"GivenAtBirthWithoutABornBuild"} ELSE {})
                     \cup (IF was \in AuditGiven /\ AuditHolds(before, digest) /\ ~creating
                              /\ after # before
                           THEN {"GivenTextNotKept"} ELSE {})
                     \cup (IF continues /\ road = "Open" /\ ~AuditHolds(before, digest)
                              /\ after # << version, digest,
                                            IF was = AuditFirstRun THEN AuditFirstRun
                                            ELSE "DeferredAwaitingRunStart", None >>
                           THEN {"NewTextNotDue"} ELSE {})
                     \cup (IF road # "Open" /\ after # before /\ is \in AuditDeferred
                           THEN {"ClosedRoadDeferred"} ELSE {})
                     \cup (IF pinned_birth /\ road # "SkillsUnavailable"
                              /\ after # << version, digest, AuditFirstRun, None >>
                           THEN {"CreatedNotOwedAtFirstRun"} ELSE {})
                     \cup (IF is = AuditFirstRun /\ was # AuditFirstRun /\ ~pinned_birth
                           THEN {"FirstRunOwedToAnOldSession"} ELSE {})
                     \cup (IF after # << >> /\ before # << >>
                              /\ (after[1] # before[1] \/ after[2] # before[2])
                              /\ (after[1] # version \/ after[2] # digest)
                           THEN {"BuildWroteAnotherText"} ELSE {})
                     \cup (IF before = << >> /\ after # << >>
                              /\ (after[1] # version \/ after[2] # digest)
                           THEN {"BuildWroteAnotherText"} ELSE {})
                     \cup (IF ~AuditOthersKept(name) THEN {"AnotherGuidanceTouched"} ELSE {})
              /\ witnessed' =
                     (IF is = "GivenAtBirth" /\ after # before THEN {"BornWithTheText"} ELSE {})
                     \cup (IF was \in AuditGiven /\ is = "DeferredAwaitingRunStart"
                           THEN {"NewTextDueAgain"} ELSE {})
                     \cup (IF was \in AuditGiven /\ after = before /\ road # "Open" /\ continues
                           THEN {"KeptOnAClosedRoad"} ELSE {})
                     \cup (IF was = "DeferredFolded" /\ after = before /\ continues
                           THEN {"FoldKeptAcrossABuild"} ELSE {})
                     \cup (IF is = "UnavailableGovernedHost" /\ after # before
                           THEN {"GovernedHostUnavailable"} ELSE {})
                     \cup (IF is = "UnavailableSkillsUnavailable" /\ after # before
                           THEN {"SkillsUnavailable"} ELSE {})
                     \cup (IF is = "NotApplicable" /\ after # before THEN {"NotApplicable"} ELSE {})
                     \cup (IF pinned_birth /\ road = "GovernedHost" /\ before = << >>
                              /\ is = AuditFirstRun
                           THEN {"CreatedOwedAtFirstRunOnAGovernedRoad"} ELSE {})
                     \cup (IF was = AuditFirstRun /\ continues /\ road = "GovernedHost"
                              /\ after = before
                           THEN {"FirstRunKeptAcrossAGovernedBuild"} ELSE {})

\* Before a run's input is resolved, the shell asks what the road of the
\* run's build closes.
AuditClose ==
    /\ AuditSeeded
    /\ \E name \in AuditNames, run_start \in AuditRunStarts, road \in AuditRoads :
        /\ \/ CloseGuidanceAtRunStartGovernedHost(AuditSession, name, run_start, road)
           \/ CloseGuidanceAtRunStartSkillsUnavailable(AuditSession, name, run_start, road)
           \/ CloseGuidanceAtRunStartNothingClosed(AuditSession, name, run_start, road)
        /\ LET before == AuditRecord(name)
               after == AuditRecordNext(name)
               was == AuditStatusOf(before)
               closes == run_start = "FreshRun" /\ road # "Open" /\ was \in AuditDeferred
               closed == IF road = "GovernedHost" THEN "UnavailableGovernedHost"
                         ELSE "UnavailableSkillsUnavailable"
           IN /\ audit_breach' =
                     (IF closes /\ after # << before[1], before[2], closed, None >>
                      THEN {"ClosedRoadLeftATextDue"} ELSE {})
                     \cup (IF ~closes /\ after # before
                           THEN {"CloseChangedWhatTheRoadDoesNotClose"} ELSE {})
                     \cup (IF ~AuditOthersKept(name) THEN {"AnotherGuidanceTouched"} ELSE {})
              /\ witnessed' =
                     (IF closes /\ road = "GovernedHost" /\ after # before
                      THEN {"ClosedOnAGovernedRoad"} ELSE {})
                     \cup (IF was = AuditFirstRun /\ run_start = "FreshRun"
                              /\ road = "GovernedHost" /\ after = before
                           THEN {"FirstRunKeptOnAGovernedRoad"} ELSE {})

\* A run start of any kind, with the text resolved or not, on any road.
AuditRunStart ==
    /\ AuditSeeded
    /\ \E name \in AuditNames, run_start \in AuditRunStarts, rendering \in AuditRenderings,
          road \in AuditRoads :
        /\ \/ GiveGuidanceAtRunStart(AuditSession, name, run_start, rendering, road)
           \/ GiveGuidanceAtRunStartUnresolved(AuditSession, name, run_start, rendering, road)
           \/ GiveGuidanceAtRunStartNothingDue(AuditSession, name, run_start, rendering, road)
        /\ LET before == AuditRecord(name)
               after == AuditRecordNext(name)
               was == AuditStatusOf(before)
               is == AuditStatusOf(after)
               due == AuditDueOnRoad(was, road)
               gives == run_start = "FreshRun" /\ rendering \in AuditCompleteRenderings /\ due
           IN /\ audit_breach' =
                     (IF is = "GivenAtRunStart" /\ after # before /\ ~gives
                      THEN {"GivenAtARunStartOffAFreshResolvedRunStart"} ELSE {})
                     \cup (IF gives /\ is # "GivenAtRunStart"
                           THEN {"DueTextNotGiven"} ELSE {})
                     \cup (IF gives /\ after # << before[1], before[2], "GivenAtRunStart", rendering >>
                           THEN {"DidNotRecordTheGivenRendering"} ELSE {})
                     \cup (IF road # "Open" /\ was \in AuditDeferred /\ after # before
                           THEN {"ClosedRoadChangedAnOldSessionsText"} ELSE {})
                     \cup (IF after # before
                              /\ (before = << >> \/ after = << >>
                                  \/ was \notin (AuditDeferred \cup {AuditFirstRun})
                                  \/ after[1] # before[1] \/ after[2] # before[2])
                           THEN {"RunStartChangedMoreThanADeferredStatus"} ELSE {})
                     \cup (IF after # before /\ is \notin {"GivenAtRunStart", "UnavailableUnresolved"}
                           THEN {"RunStartChangedMoreThanADeferredStatus"} ELSE {})
                     \cup (IF ~AuditOthersKept(name) THEN {"AnotherGuidanceTouched"} ELSE {})
              /\ witnessed' =
                     (IF was = "DeferredAwaitingRunStart" /\ is = "GivenAtRunStart"
                      THEN {"GivenAtARunStart"} ELSE {})
                     \cup (IF was = "DeferredFolded" /\ is = "GivenAtRunStart"
                           THEN {"GivenAgainAfterAFold"} ELSE {})
                     \cup (IF is = "UnavailableUnresolved" /\ after # before
                           THEN {"Unresolved"} ELSE {})
                     \cup (IF was \in AuditDeferred /\ after = before /\ run_start # "FreshRun"
                           THEN {"ResumedRunGivenNothing"} ELSE {})
                     \cup (IF was = AuditFirstRun /\ road = "GovernedHost"
                              /\ is = "GivenAtRunStart"
                           THEN {"FirstRunGivenOnAGovernedRoad"} ELSE {})

\* A compaction folded the block of a guidance away.
AuditFold ==
    /\ AuditSeeded
    /\ \E name \in AuditNames :
        /\ \/ FoldGuidance(AuditSession, name)
           \/ FoldGuidanceNothingFolded(AuditSession, name)
        /\ LET before == AuditRecord(name)
               after == AuditRecordNext(name)
               was == AuditStatusOf(before)
           IN /\ audit_breach' =
                     (IF after # before
                         /\ (was # "GivenAtRunStart"
                             \/ after # << before[1], before[2], "DeferredFolded", None >>)
                      THEN {"FoldTouchedMoreThanARunStartGiven"} ELSE {})
                     \cup (IF was = "GivenAtRunStart" /\ after = before
                           THEN {"FoldLeftARunStartGiven"} ELSE {})
                     \cup (IF ~AuditOthersKept(name) THEN {"AnotherGuidanceTouched"} ELSE {})
              /\ witnessed' =
                     (IF was = "GivenAtRunStart" /\ after # before THEN {"Folded"} ELSE {})
                     \cup (IF was = "GivenAtBirth" /\ after = before
                           THEN {"BirthGivenNotFolded"} ELSE {})

\* A fork copied the session's guidance state with its rows; the shell says
\* whether the fork's rows hold what gave the text. The fork is a session
\* created now: what its rows dropped it is owed at its first run.
AuditFork ==
    /\ AuditSeeded
    /\ \E name \in AuditNames, carried \in BOOLEAN :
        /\ \/ CarryGuidanceAtForkOwed(AuditSession, name, carried)
           \/ CarryGuidanceAtForkKept(AuditSession, name, carried)
        /\ LET before == AuditRecord(name)
               after == AuditRecordNext(name)
               was == AuditStatusOf(before)
               dropped == was \in AuditGiven /\ ~carried
           IN /\ audit_breach' =
                     (IF ~dropped /\ after # before
                      THEN {"ForkChangedWhatItsRowsHold"} ELSE {})
                     \cup (IF dropped
                              /\ after # << before[1], before[2], AuditFirstRun, None >>
                           THEN {"ForkNotOwedOnce"} ELSE {})
                     \cup (IF ~AuditOthersKept(name) THEN {"AnotherGuidanceTouched"} ELSE {})
              /\ witnessed' =
                     (IF dropped /\ after # before THEN {"ForkOwedOnce"} ELSE {})
                     \cup (IF was \in AuditGiven /\ carried /\ after = before
                           THEN {"ForkKeptGiven"} ELSE {})

\* A host replaced a system prompt of the session; the shell says whether it
\* is the prompt the session was born with.
AuditReplace ==
    /\ AuditSeeded
    /\ \E name \in AuditNames, birth_prompt \in BOOLEAN :
        /\ \/ ReplaceGuidancePromptOwed(AuditSession, name, birth_prompt)
           \/ ReplaceGuidancePromptKept(AuditSession, name, birth_prompt)
        /\ LET before == AuditRecord(name)
               after == AuditRecordNext(name)
               was == AuditStatusOf(before)
               replaced == was = "GivenAtBirth" /\ birth_prompt
           IN /\ audit_breach' =
                     (IF ~replaced /\ after # before
                      THEN {"ReplacementChangedWhatThePromptDidNotHold"} ELSE {})
                     \cup (IF replaced
                              /\ after # << before[1], before[2], "DeferredAwaitingRunStart", None >>
                           THEN {"ReplacedBirthTextNotOwedOnce"} ELSE {})
                     \cup (IF ~AuditOthersKept(name) THEN {"AnotherGuidanceTouched"} ELSE {})
              /\ witnessed' =
                     (IF replaced /\ after # before THEN {"ReplacedBirthTextOwedOnce"} ELSE {})
                     \cup (IF was = "GivenAtRunStart" /\ birth_prompt /\ after = before
                           THEN {"RunStartGivenKeptAcrossAReplacement"} ELSE {})

AuditNext ==
    \/ AuditSeed
    \/ AuditBuild
    \/ AuditClose
    \/ AuditRunStart
    \/ AuditFold
    \/ AuditFork
    \/ AuditReplace

AuditSpec == AuditInit /\ [][AuditNext]_audit_all_vars

AuditGivenAtARunStartOnlyByAFreshResolvedRunStart ==
    "GivenAtARunStartOffAFreshResolvedRunStart" \notin audit_breach
AuditADueTextIsGivenAtAFreshResolvedRunStart == "DueTextNotGiven" \notin audit_breach
AuditAClosedRoadGivesAnOldSessionNothing ==
    "ClosedRoadChangedAnOldSessionsText" \notin audit_breach
AuditGivenAtBirthOnlyByABornBuild == "GivenAtBirthWithoutABornBuild" \notin audit_breach
AuditAGivenTextIsKept == "GivenTextNotKept" \notin audit_breach
AuditANewTextIsDueOnTheOpenRoad == "NewTextNotDue" \notin audit_breach
AuditAClosedRoadNeverDefers == "ClosedRoadDeferred" \notin audit_breach
AuditACreatedSessionIsOwedAtItsFirstRun == "CreatedNotOwedAtFirstRun" \notin audit_breach
AuditFirstRunIsOwedOnlyToACreatedSession == "FirstRunOwedToAnOldSession" \notin audit_breach
AuditABuildWritesTheObservedText == "BuildWroteAnotherText" \notin audit_breach
AuditARunStartKeepsVersionAndDigest ==
    "RunStartChangedMoreThanADeferredStatus" \notin audit_breach
AuditAClosedRoadClosesWhatIsDueToAnOldSession == "ClosedRoadLeftATextDue" \notin audit_breach
AuditACloseKeepsEverythingElse == "CloseChangedWhatTheRoadDoesNotClose" \notin audit_breach
AuditAFoldTouchesOnlyARunStartGiven ==
    /\ "FoldTouchedMoreThanARunStartGiven" \notin audit_breach
    /\ "FoldLeftARunStartGiven" \notin audit_breach
AuditARunStartRecordsItsRendering == "DidNotRecordTheGivenRendering" \notin audit_breach
AuditARecoveryKeepsItsRecords == "ChangedRecoveredRecord" \notin audit_breach
AuditOneGuidanceAtATime == "AnotherGuidanceTouched" \notin audit_breach
AuditARecoveryHoldsTheStatedCount == "RecoveredAnotherCount" \notin audit_breach
AuditAForkKeepsWhatItsRowsHold == "ForkChangedWhatItsRowsHold" \notin audit_breach
AuditAForkIsOwedOnceWhatItsRowsDropped == "ForkNotOwedOnce" \notin audit_breach
AuditAReplacementKeepsWhatThePromptDidNotHold ==
    "ReplacementChangedWhatThePromptDidNotHold" \notin audit_breach
AuditAReplacedBirthTextIsOwedOnce == "ReplacedBirthTextNotOwedOnce" \notin audit_breach

\* Reachability goals, checked as expected violations.
NotAuditWitnessRecoveredLegacyGiven == "RecoveredLegacyGiven" \notin witnessed
NotAuditWitnessRecoveredTwoRenderings == "RecoveredTwoRenderings" \notin witnessed
NotAuditWitnessBornWithTheText == "BornWithTheText" \notin witnessed
NotAuditWitnessGivenAtARunStart == "GivenAtARunStart" \notin witnessed
NotAuditWitnessGivenAgainAfterAFold == "GivenAgainAfterAFold" \notin witnessed
NotAuditWitnessNewTextDueAgain == "NewTextDueAgain" \notin witnessed
NotAuditWitnessKeptOnAClosedRoad == "KeptOnAClosedRoad" \notin witnessed
NotAuditWitnessFoldKeptAcrossABuild == "FoldKeptAcrossABuild" \notin witnessed
NotAuditWitnessGovernedHostUnavailable == "GovernedHostUnavailable" \notin witnessed
NotAuditWitnessSkillsUnavailable == "SkillsUnavailable" \notin witnessed
NotAuditWitnessNotApplicable == "NotApplicable" \notin witnessed
NotAuditWitnessUnresolved == "Unresolved" \notin witnessed
NotAuditWitnessResumedRunGivenNothing == "ResumedRunGivenNothing" \notin witnessed
NotAuditWitnessFolded == "Folded" \notin witnessed
NotAuditWitnessBirthGivenNotFolded == "BirthGivenNotFolded" \notin witnessed
NotAuditWitnessForkOwedOnce == "ForkOwedOnce" \notin witnessed
NotAuditWitnessForkKeptGiven == "ForkKeptGiven" \notin witnessed
NotAuditWitnessReplacedBirthTextOwedOnce == "ReplacedBirthTextOwedOnce" \notin witnessed
NotAuditWitnessRunStartGivenKeptAcrossAReplacement ==
    "RunStartGivenKeptAcrossAReplacement" \notin witnessed
NotAuditWitnessCreatedOwedAtFirstRunOnAGovernedRoad ==
    "CreatedOwedAtFirstRunOnAGovernedRoad" \notin witnessed
NotAuditWitnessFirstRunKeptAcrossAGovernedBuild ==
    "FirstRunKeptAcrossAGovernedBuild" \notin witnessed
NotAuditWitnessFirstRunGivenOnAGovernedRoad == "FirstRunGivenOnAGovernedRoad" \notin witnessed
NotAuditWitnessClosedOnAGovernedRoad == "ClosedOnAGovernedRoad" \notin witnessed
NotAuditWitnessFirstRunKeptOnAGovernedRoad == "FirstRunKeptOnAGovernedRoad" \notin witnessed
====
