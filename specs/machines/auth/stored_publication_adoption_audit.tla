---- MODULE stored_publication_adoption_audit ----
\* Hand-written bounded audit of the AuthMachine's stored-publication
\* adoption: the read-only classifier ResolveStoredPublicationAdoption, which
\* decides whether a lease takes a stored record of its credential that it
\* did not publish itself (a sign-in another process stored), and the
\* restore of a lease from a stored record.
\*
\* A shell that read the credential's stored record asks the classifier with
\* the record's publication time and restores the lease from the record only
\* on Take. Take is answered for one case: the lease requires a new sign-in
\* (ReauthRequired) for a credential it holds, and the record was published
\* strictly after that credential. The restore makes the record's time the
\* lease's own, so when the record's credential is refused in turn the same
\* record is no longer later: a record is taken at most once.
\*
\* This audit keeps the generated AuthMachine model unchanged and explores
\* every generated action over two publication times (1, 2), with OAuth flow
\* membership left out by the state constraint (no flow action reads or
\* writes the publication time). Properties:
\*
\*   AuditAdoptionVerdict (invariant): in every reachable state and for
\*     every stored time, exactly one verdict is enabled, and it is Take
\*     exactly when the lease is ReauthRequired, holds a credential, records
\*     its own publication time, and that time is strictly earlier.
\*   AuditRecordTakenAtMostOnce (invariant): in every reachable state, no
\*     record published at or before the lease's own publication time is
\*     taken. A record the lease was restored from is such a record.
\*   AuditRestoreSetsOwnTime (action property): a restore of a refused
\*     lease from a record makes the record's publication time the lease's
\*     own.
\*   AuditRefusalKeepsPublication (action property): a refusal of the
\*     credential a lease holds keeps its publication, time and generation.
\*     With the two properties above the record a lease took stays out
\*     after its credential is refused in turn.
\*   AuditReplacingRestoreAdvancesGeneration (action property): a restore
\*     that gives a lease another publication than the last one it carried
\*     (the credential it holds, or the one it last withdrew) advances the
\*     lease's generation, as a publication made in the same process does.
\*     A refusal that names the earlier publication's generation and
\*     arrives after the restore therefore names a superseded publication
\*     (the MarkPublicationRefused guard compares generations), whether the
\*     lease was refused, live or had withdrawn its credential.
\*
\* AuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous: a refused lease
\* for which a later record is taken, and a lease that moved from a refused
\* credential to a later publication and was refused again (the state in
\* which the record it took must stay out). With --mutants the runner seeds
\* six defects, one at a time, into a copy of the generated model and
\* requires TLC to refuse each by one named property, so every property is
\* shown to fail on its own defect:
\*   the Take arm without its strict order (AuditRecordTakenAtMostOnce);
\*   the Keep arm of a refused lease without the record at the lease's own
\*     time, so that no verdict answers it (AuditAdoptionVerdict);
\*   a restore that keeps the lease's own publication time
\*     (AuditRestoreSetsOwnTime);
\*   a refusal that advances the generation
\*     (AuditRefusalKeepsPublication);
\*   a restore that keeps the generation
\*     (AuditReplacingRestoreAdvancesGeneration);
\*   a restore that advances the generation only over a held credential,
\*     not over a withdrawn one (AuditReplacingRestoreAdvancesGeneration).
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* stored_publication_adoption_audit.sh. Run a deeper bound by hand with:
\*   specs/machines/auth/stored_publication_adoption_audit.sh 6
EXTENDS model

CONSTANT AuditMaxSteps

VARIABLES
    audit_later_taken,  \* a refused lease moved to a later publication
    audit_taken_refused \* and that publication was refused in turn

auditVars == <<audit_later_taken, audit_taken_refused>>

AuditLive == {"Valid", "Expiring", "Expired", "Refreshing"}

\* Every publication time a lease can hold here: the stored times the
\* classifier is asked about (NatValues, 1 and 2) and 0, which a publication
\* can carry.
AuditTimes == 0..2

\* The lease's publication time is `t`.
AuditPublishedAt(t) == credential_published_at_millis = Some(t)

\* The step is a restore of the lease from a stored record of a credential
\* published at `t`: one of the restore arms, each into its own phase. The
\* arguments a restore copies into the state are read back from the step's
\* next state, so only the record's generation ranges over the generated
\* Next's domain. An in-host Acquire is not such a step unless it is also
\* one of these arms' steps.
\*
\* The audit ranges over records that hold a credential. That is every
\* record a handle restores: a restore is built from a stored record's
\* marker, which a record without a credential does not carry. The
\* ReauthRequired and Released restore arms also accept a record without
\* one; over a lease that holds a credential such a restore would drop it
\* without recording its publication time as the withdrawn one (a clear
\* and a release record it), and the generation rule would then read the
\* lease as one that never carried a publication. No handle sends it, and
\* nothing here checks it.
AuditRestores(t) ==
    \E g \in 0..2 :
        \/ RestoreAuthoritySnapshotValid(
                "Valid", expires_at', last_refresh', refresh_attempt', TRUE, g, Some(t))
        \/ RestoreAuthoritySnapshotExpiring(
                "Expiring", expires_at', last_refresh', refresh_attempt', TRUE, g, Some(t))
        \/ RestoreAuthoritySnapshotRefreshing(
                "Refreshing", expires_at', last_refresh', refresh_attempt', TRUE, g, Some(t))
        \/ RestoreAuthoritySnapshotExpired(
                "Expired", expires_at', last_refresh', refresh_attempt', TRUE, g, Some(t))
        \/ RestoreAuthoritySnapshotReauthRequired(
                "ReauthRequired", expires_at', last_refresh', refresh_attempt', TRUE, g, Some(t))

\* Such a restore of a lease that requires a new sign-in.
AuditRestoresOverRefused(t) ==
    /\ phase = "ReauthRequired"
    /\ AuditRestores(t)

\* The last publication the lease carried is another one than a record
\* published at `t`: the credential it holds, or, when it holds none, the
\* one it last withdrew.
AuditCarriedOther(t) ==
    \/ /\ credential_present
       /\ credential_published_at_millis # Some(t)
    \/ /\ ~credential_present
       /\ released_publication_at_millis # None
       /\ released_publication_at_millis # Some(t)

\* A restore from a refused lease that holds a credential to a live lease
\* whose publication is strictly later: the act a Take verdict asks for.
AuditTakesLater ==
    /\ phase = "ReauthRequired"
    /\ credential_present
    /\ phase' \in AuditLive
    /\ \E a \in AuditTimes : \E b \in NatValues :
        /\ AuditPublishedAt(a)
        /\ a < b
        /\ AuditRestoresOverRefused(b)

\* The step is a refusal of the credential a live lease holds: the
\* unconditional mark, or a consumer's refusal of the publication the
\* lease carries.
AuditRefusal ==
    /\ phase \in AuditLive
    /\ phase' = "ReauthRequired"
    /\ \/ MarkReauthRequiredFromValid
       \/ MarkReauthRequiredFromExpiring
       \/ MarkReauthRequiredFromExpired
       \/ MarkReauthRequiredFromRefreshing
       \/ \E g \in 0..2 : \E f \in OptionStringValues :
           \/ MarkPublicationRefusedFromValid(g, f)
           \/ MarkPublicationRefusedFromExpiring(g, f)
           \/ MarkPublicationRefusedFromExpired(g, f)
           \/ MarkPublicationRefusedFromRefreshing(g, f)

\* A step that refuses the credential a live lease holds.
AuditRefuses ==
    /\ credential_present
    /\ AuditRefusal

AuditInit ==
    /\ Init
    /\ audit_later_taken = FALSE
    /\ audit_taken_refused = FALSE

AuditNext ==
    /\ Next
    /\ audit_later_taken' = (audit_later_taken \/ AuditTakesLater)
    /\ audit_taken_refused' = (audit_taken_refused \/ (audit_later_taken /\ AuditRefuses))

AuditSpec == AuditInit /\ [][AuditNext]_<<vars, auditVars>>

AuditStateConstraint ==
    /\ model_step_count <= AuditMaxSteps
    /\ oauth_outstanding_flow_count = 0

\* The classifier's arms, one per phase (the per_phase expansion of the
\* catalog transitions).
AuditVerdictTake(t) ==
    ENABLED ResolveStoredPublicationAdoptionTakeReauthRequired(t)

AuditVerdictKeep(t) ==
    \/ ENABLED ResolveStoredPublicationAdoptionKeepRefusedReauthRequired(t)
    \/ ENABLED ResolveStoredPublicationAdoptionKeepValid(t)
    \/ ENABLED ResolveStoredPublicationAdoptionKeepExpiring(t)
    \/ ENABLED ResolveStoredPublicationAdoptionKeepExpired(t)
    \/ ENABLED ResolveStoredPublicationAdoptionKeepRefreshing(t)
    \/ ENABLED ResolveStoredPublicationAdoptionKeepReleased(t)

\* The lease requires a new sign-in for a credential it holds, published
\* strictly before `t`.
AuditRefusedBefore(t) ==
    /\ phase = "ReauthRequired"
    /\ credential_present
    /\ \E own \in AuditTimes : AuditPublishedAt(own) /\ own < t

AuditAdoptionVerdict ==
    \A t \in NatValues :
        /\ AuditVerdictTake(t) # AuditVerdictKeep(t)
        /\ AuditVerdictTake(t) = AuditRefusedBefore(t)

AuditRecordTakenAtMostOnce ==
    \A t \in NatValues :
        (\E own \in AuditTimes : AuditPublishedAt(own) /\ t <= own)
            => ~AuditVerdictTake(t)

\* Both restore properties are written as "no step is a restore that breaks
\* the rule", with the cheap tests of the step first (the state before it,
\* then what the step left), so the restore arms are asked only for a step
\* that could break it.
AuditRestoreSetsOwnTime ==
    [][\A t \in NatValues :
        ~(/\ phase = "ReauthRequired"
          /\ credential_published_at_millis' # Some(t)
          /\ AuditRestores(t))]_<<vars, auditVars>>

AuditRefusalKeepsPublication ==
    [][AuditRefusal
        => /\ credential_published_at_millis' = credential_published_at_millis
           /\ credential_generation' = credential_generation]_<<vars, auditVars>>

AuditReplacingRestoreAdvancesGeneration ==
    [][\A t \in NatValues :
        ~(/\ credential_generation' <= credential_generation
          /\ credential_published_at_millis' = Some(t)
          /\ AuditCarriedOther(t)
          /\ AuditRestores(t))]_<<vars, auditVars>>

\* Reachability goals, each checked as an expected violation of its negation.

\* A refused lease for which some later record is taken.
AuditWitnessLaterRecordTaken ==
    \E t \in NatValues : AuditVerdictTake(t)

\* A lease that took a later publication and was refused again: the record
\* it took is the one it carries.
AuditWitnessTakenRecordRefused ==
    /\ audit_taken_refused
    /\ phase = "ReauthRequired"

NotAuditWitnessLaterRecordTaken == ~AuditWitnessLaterRecordTaken
NotAuditWitnessTakenRecordRefused == ~AuditWitnessTakenRecordRefused
====
