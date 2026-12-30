---- MODULE live_close_replay_audit ----
\* Hand-written bounded audit of the replay a live channel's close detaches.
\*
\* The generated MeerkatMachine model's ci profile never binds a live channel
\* (its string domains are empty), so it reaches neither BeginLiveCloseReplay
\* nor EndLiveCloseReplay. This audit keeps the generated model's variables,
\* Init, actions and invariants unchanged. A deterministic prefix registers a
\* session and binds its runtime. Everything after the prefix is explored
\* exhaustively over one session and two channels, in the Attached phase and,
\* once a run starts (PrepareAttached), in Running: admitting a live open,
\* beginning a close's replay, recording the close, abandoning the open, and
\* ending the replay with each outcome through both arms of the end (the
\* channel gone, the channel still bound).
\*
\* It checks every generated invariant (the two of the replay among them:
\* live_close_replay_running_channel_is_bound_or_revoked and
\* live_close_replay_outcome_is_of_a_gone_channel_whose_replay_ended) plus
\* five action properties of its own:
\*   AuditRunningEntersOnlyWhileBound: a channel enters the running set only
\*     while it is bound to the session, so before its close is recorded;
\*   AuditNewOutcomeRequiresRunningReplay: only a replay that was running
\*     can leave an outcome for its channel;
\*   AuditOutcomeIsWrittenOnce: an outcome kept for a channel never changes
\*     and never goes away;
\*   AuditEndKeepsAnOutcomeOnlyForAGoneChannel: a channel that leaves the
\*     running set gets an outcome exactly when it is gone;
\*   AuditSubjectIsTheChannelAdmittedLast: the subject channel changes only
\*     at an admitted open, to the channel that open bound.
\*
\* The TLC config is DERIVED from the generated ci.cfg by
\* live_close_replay_audit.sh (every generated constant and invariant plus
\* the audit values, properties and step bound). The script also proves each
\* goal below reachable (it checks the goal's negation and requires a
\* counterexample) and each arm firing (for every Never* action property it
\* requires TLC to report a violation), and with --mutants it requires a
\* model with one seeded defect to be refused by the named invariant or
\* property.
\*
\* That the close begins the replay BEFORE it records the close is the
\* host's order, not the machine's: the machine refuses a begin for a channel
\* that is not bound (AuditRunningEntersOnlyWhileBound), and the host's rows
\* show the shipped close begins first.
EXTENDS model

CONSTANT AuditMaxSteps

AuditSession == "session_1"
AuditChannels == {"channel_1", "channel_2"}
AuditRuntime == "runtime_1"
\* Use one generated structural identity without widening this audit's domain.
ASSUME SessionLlmIdentityValuesDeep # {}
AuditIdentity == CHOOSE identity \in SessionLlmIdentityValuesDeep : TRUE
AuditIdentityValues == {AuditIdentity}
AuditRun == "run_1"
AuditOutcomes == {"Clean", "RowsUnrecorded", "Interrupted"}
AuditPrefixLength == 3

AuditPrefix ==
    \/ model_step_count = 0 /\ Initialize
    \/ model_step_count = 1 /\ RegisterSessionIdle(AuditSession, None, {})
    \/ model_step_count = 2 /\ PrepareBindingsIdle(AuditRuntime, 1, Some(1), None, AuditSession, "Session")

AuditOpen ==
    \E c \in AuditChannels :
        \/ ResolveLiveOpenAdmissionAcceptedAttached(AuditSession, c, AuditIdentity, None)
        \/ ResolveLiveOpenAdmissionAcceptedRunning(AuditSession, c, AuditIdentity, None)
AuditClose ==
    \E c \in AuditChannels :
        \/ RecordLiveCloseClosedAttached(AuditSession, c, 1)
        \/ RecordLiveCloseClosedRunning(AuditSession, c, 1)
AuditAbandon ==
    \E c \in AuditChannels :
        \/ AbandonLiveOpenAdmissionAttached(AuditSession, c)
        \/ AbandonLiveOpenAdmissionRunning(AuditSession, c)

AuditBeginAttached == \E c \in AuditChannels : BeginLiveCloseReplayAttached(AuditSession, c)
AuditBeginRunning == \E c \in AuditChannels : BeginLiveCloseReplayRunning(AuditSession, c)
AuditEndGoneAttached ==
    \E c \in AuditChannels : \E o \in AuditOutcomes :
        EndLiveCloseReplayChannelGoneAttached(AuditSession, c, o)
AuditEndGoneRunning ==
    \E c \in AuditChannels : \E o \in AuditOutcomes :
        EndLiveCloseReplayChannelGoneRunning(AuditSession, c, o)
AuditEndStillBoundAttached ==
    \E c \in AuditChannels : \E o \in AuditOutcomes :
        EndLiveCloseReplayChannelStillBoundAttached(AuditSession, c, o)
AuditEndStillBoundRunning ==
    \E c \in AuditChannels : \E o \in AuditOutcomes :
        EndLiveCloseReplayChannelStillBoundRunning(AuditSession, c, o)

AuditReplay ==
    \/ AuditBeginAttached \/ AuditBeginRunning
    \/ AuditEndGoneAttached \/ AuditEndGoneRunning
    \/ AuditEndStillBoundAttached \/ AuditEndStillBoundRunning

\* A run starts on the attached session; the arms then run in Running.
AuditRunLifecycle == PrepareAttached(AuditSession, AuditRun)

AuditNext ==
    \/ AuditPrefix
    \/ (model_step_count >= AuditPrefixLength
        /\ (AuditOpen \/ AuditClose \/ AuditAbandon \/ AuditReplay \/ AuditRunLifecycle))

AuditSpec == Init /\ [][AuditNext]_vars

AuditStateConstraint == model_step_count <= AuditMaxSteps

AuditBound(c) ==
    /\ c \in DOMAIN live_channel_session_by_channel
    /\ live_channel_session_by_channel[c] = AuditSession

\* A channel enters the running set only while it is bound to the session:
\* the machine records a replay before the channel's close, never after.
AuditRunningEntersOnlyWhileBound ==
    [][\A c \in live_close_replay_running_channels' \ live_close_replay_running_channels :
        AuditBound(c)]_vars

\* Check the first write directly. The generated state invariant can see
\* that the channel is gone and no replay runs now, but only the preceding
\* state tells us whether the replay was running before this step.
AuditNewOutcomeRequiresRunningReplay ==
    [][\A c \in (DOMAIN live_close_replay_outcome_by_channel') \ (DOMAIN live_close_replay_outcome_by_channel) :
        c \in live_close_replay_running_channels]_vars

\* An outcome kept for a channel never changes and never goes away.
AuditOutcomeIsWrittenOnce ==
    [][\A c \in DOMAIN live_close_replay_outcome_by_channel :
        /\ c \in DOMAIN live_close_replay_outcome_by_channel'
        /\ live_close_replay_outcome_by_channel'[c] = live_close_replay_outcome_by_channel[c]]_vars

\* A channel that leaves the running set gets an outcome exactly when it is
\* gone: the end of a replay whose close was not recorded keeps none.
AuditEndKeepsAnOutcomeOnlyForAGoneChannel ==
    [][\A c \in live_close_replay_running_channels \ live_close_replay_running_channels' :
        (c \in DOMAIN live_channel_session_by_channel)
            = (c \notin DOMAIN live_close_replay_outcome_by_channel')]_vars

\* The subject channel changes only at an admitted open, to the channel that
\* open bound.
AuditSubjectIsTheChannelAdmittedLast ==
    [][/\ \A c \in (DOMAIN live_channel_session_by_channel') \ (DOMAIN live_channel_session_by_channel) :
            live_close_replay_subject_channel' = Some(c)
       /\ (live_close_replay_subject_channel' # live_close_replay_subject_channel =>
            (DOMAIN live_channel_session_by_channel') \ (DOMAIN live_channel_session_by_channel) # {})]_vars

\* Reachability goals: the script checks each negation and requires a
\* counterexample, proving the state is reachable within the bound.
\* A channel is closed and its replay has not ended.
GoalRunningAfterTheClose ==
    \E c \in live_close_replay_running_channels : c \notin DOMAIN live_channel_session_by_channel
\* Each outcome is kept for a channel.
GoalEndedClean ==
    \E c \in DOMAIN live_close_replay_outcome_by_channel :
        live_close_replay_outcome_by_channel[c] = "Clean"
GoalEndedRowsUnrecorded ==
    \E c \in DOMAIN live_close_replay_outcome_by_channel :
        live_close_replay_outcome_by_channel[c] = "RowsUnrecorded"
GoalEndedInterrupted ==
    \E c \in DOMAIN live_close_replay_outcome_by_channel :
        live_close_replay_outcome_by_channel[c] = "Interrupted"
\* The channel admitted last is gone with no replay begun for it and none
\* running: what a read answers as "none begun".
GoalNoneBegun ==
    \E c \in AuditChannels :
        /\ live_close_replay_subject_channel = Some(c)
        /\ c \notin DOMAIN live_channel_session_by_channel
        /\ c \notin DOMAIN live_close_replay_outcome_by_channel
        /\ live_close_replay_running_channels = {}
\* An earlier channel holds an outcome while the channel admitted last is
\* gone with none: the earlier outcome stays with its channel.
GoalEarlierOutcomeStaysWithItsChannel ==
    \E c \in DOMAIN live_close_replay_outcome_by_channel : \E d \in AuditChannels :
        /\ d # c
        /\ live_close_replay_subject_channel = Some(d)
        /\ d \notin DOMAIN live_channel_session_by_channel
        /\ d \notin DOMAIN live_close_replay_outcome_by_channel
        /\ live_close_replay_running_channels = {}
\* An earlier close's replay is still running while a later channel is open.
GoalEarlierReplayRunsBesideALaterChannel ==
    \E c \in live_close_replay_running_channels : \E d \in DOMAIN live_channel_session_by_channel :
        d # c
NotGoalRunningAfterTheClose == ~GoalRunningAfterTheClose
NotGoalEndedClean == ~GoalEndedClean
NotGoalEndedRowsUnrecorded == ~GoalEndedRowsUnrecorded
NotGoalEndedInterrupted == ~GoalEndedInterrupted
NotGoalNoneBegun == ~GoalNoneBegun
NotGoalEarlierOutcomeStaysWithItsChannel == ~GoalEarlierOutcomeStaysWithItsChannel
NotGoalEarlierReplayRunsBesideALaterChannel == ~GoalEarlierReplayRunsBesideALaterChannel

\* Firing: each arm of the two inputs must fire in the explored space. The
\* script checks every action property below and requires TLC to report it
\* violated, so an arm that never fires fails the audit instead of reading as
\* coverage.
NeverBeginAttached == [][~AuditBeginAttached]_vars
NeverBeginRunning == [][~AuditBeginRunning]_vars
NeverEndGoneAttached == [][~AuditEndGoneAttached]_vars
NeverEndGoneRunning == [][~AuditEndGoneRunning]_vars
NeverEndStillBoundAttached == [][~AuditEndStillBoundAttached]_vars
NeverEndStillBoundRunning == [][~AuditEndStillBoundRunning]_vars
====
