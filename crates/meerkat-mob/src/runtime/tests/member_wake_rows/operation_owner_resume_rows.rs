//! A member held because its operation owner ended, at a wake and at an
//! explicit resume.
//!
//! A member seated through `MobHandle::spawn_spec_with_generated_owner_context`
//! reports its dispatched work to the session that seated it. When that
//! session's member is retired the reporting member is marked as one whose
//! operation owner ended, and it stays so until its host releases it from
//! that owner. The rows here read what the hold does while the member is
//! being woken, and what an explicit resume of the mob does with a held
//! member that is live and with one that is dormant.

use super::*;

/// The member seated under a seating member's session, live with its
/// registration landed, and that seating member.
async fn member_under_a_seating_member(fixture: &WakeFixture) -> (AgentIdentity, AgentIdentity) {
    let seating = fixture.spawn("seating").await;
    let seating_session = fixture.session(&seating).await;
    let member = AgentIdentity::from(format!("reporting-{}", Uuid::new_v4().simple()));
    let mut spec = SpawnMemberSpec::new("worker", member.clone());
    spec.continuity_intent = SpawnContinuityIntent::DurableIdentity {
        continuity_key: member.to_string(),
    };
    tokio::time::timeout(
        WAIT,
        fixture
            .handle
            .spawn_spec_with_generated_owner_context(spec, seating_session),
    )
    .await
    .expect("the spawn answers")
    .expect("the member is seated under the seating member's session");
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    fixture.wait_binding_landed(&member).await;
    (seating, member)
}

/// Retire the seating member: the reporting member's operation owner ends.
async fn end_the_owner(fixture: &WakeFixture, seating: &AgentIdentity) {
    tokio::time::timeout(WAIT, fixture.handle.retire(seating.clone()))
        .await
        .expect("the retire answers")
        .expect("the seating member retires");
}

/// Whether MobMachine holds `member` as one whose operation owner ended,
/// and as one its host released from it.
fn owner_facts(fixture: &WakeFixture, member: &AgentIdentity) -> (bool, bool) {
    let identity = mob_dsl::AgentIdentity::from_domain(member);
    let state = fixture.handle.machine_state_watch_rx.borrow();
    (
        state.member_operation_owner_ended.contains(&identity),
        state.member_released_from_owner.contains(&identity),
    )
}

fn answered(answer: &Result<crate::runtime::MemberReleaseDetail, MobError>) -> String {
    match answer {
        Ok(detail) => format!("{detail:?}"),
        Err(error) => format!("refused ({error})"),
    }
}

/// Which release is asked while the member's wake is held at its build
/// step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AskedDuringTheWake {
    Nothing,
    OwnerByName,
    OwnerAtScope,
    Resting,
}

/// What a wake that was admitted before the member's operation owner ended
/// did once the member was marked, and what a release asked during it got.
struct WokenWhileMarked {
    /// Marked, released once the owner ended, while the wake's step is held.
    held: (bool, bool),
    /// The member's phase while the release is asked.
    phase_while_asked: Option<mob_dsl::MemberMaterializationPhase>,
    /// Whether the release answered within the look while the wake's step
    /// was held (`None`: no release was asked).
    answered_while_held: Option<bool>,
    /// Marked, released when the look ended.
    facts_while_held: (bool, bool),
    /// What the wake answered once its step was let go.
    wake: WakeAnswer,
    /// What the release answered after it (`None`: no release was asked).
    release: Option<String>,
    /// The member's phase after the wake and the release.
    phase_after: Option<mob_dsl::MemberMaterializationPhase>,
    /// Marked, released after the wake and the release.
    facts_after: (bool, bool),
    /// What a wake asked by the host then answers, and the phase after it.
    next_wake: WakeAnswer,
    phase_after_next_wake: Option<mob_dsl::MemberMaterializationPhase>,
}

/// What a wake answered, as far as the rows judge it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WakeAnswer {
    EndedLive,
    /// Refused because the wake it joined ended without making the member
    /// ready (the retryable refusal named after the wake bound).
    NotMadeReady,
    /// Refused because the member's operation owner ended.
    OperationOwnerEnded,
    Other,
}

impl WakeAnswer {
    fn of<T>(answer: &Result<T, MobError>) -> Self {
        match answer {
            Ok(_) => Self::EndedLive,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::WakeTimedOut,
                ..
            }) => Self::NotMadeReady,
            Err(MobError::MemberOperationOwnerEnded) => Self::OperationOwnerEnded,
            Err(_) => Self::Other,
        }
    }
}

/// How long a release asked during a held wake step is watched for an
/// answer. The wake's step is let go right after it.
const LOOK: Duration = Duration::from_secs(2);

/// Put a member under a seating member, release it to dormant, hold its
/// next wake at the build step, retire the seating member (the wake was
/// admitted before the mark), ask `asked`, watch it for `LOOK`, then let
/// the wake's step go and read what the wake and the release answer.
/// Every call made while the step is held has a limit of its own.
async fn woken_while_marked(label: &str, asked: AskedDuringTheWake) -> WokenWhileMarked {
    let fixture = WakeFixture::new(label).await;
    let (seating, member) = member_under_a_seating_member(&fixture).await;
    fixture.release(&member).await;
    fixture.preparer.close_gate();
    let wake = tokio::spawn({
        let handle = fixture.handle.clone();
        let member = member.clone();
        async move { handle.ensure_member_live(&member).await }
    });
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Waking))
        .await;
    end_the_owner(&fixture, &seating).await;
    let held = owner_facts(&fixture, &member);
    let scope = fixture.handle.capture_member_delivery_scope(&member).await;
    let phase_while_asked = fixture.residency(&member);

    let release = match asked {
        AskedDuringTheWake::Nothing => None,
        AskedDuringTheWake::OwnerByName => Some(tokio::spawn({
            let handle = fixture.handle.clone();
            let member = member.clone();
            async move { handle.release_member_from_operation_owner(&member).await }
        })),
        AskedDuringTheWake::OwnerAtScope => Some(tokio::spawn({
            let handle = fixture.handle.clone();
            let scope = scope.expect("the member sits on a session");
            async move {
                handle
                    .release_member_from_operation_owner_at_scope(&scope)
                    .await
            }
        })),
        AskedDuringTheWake::Resting => Some(tokio::spawn({
            let handle = fixture.handle.clone();
            let member = member.clone();
            async move { handle.release_member_detailed(&member).await }
        })),
    };
    let answered_while_held = match release.as_ref() {
        Some(release) => {
            tokio::time::sleep(LOOK).await;
            Some(release.is_finished())
        }
        None => None,
    };
    let facts_while_held = owner_facts(&fixture, &member);

    fixture.preparer.open_gate();
    let (wake, wake_answer) = match tokio::time::timeout(WAIT, wake).await {
        Ok(Ok(answer)) => (
            match &answer {
                Ok(()) => "ended live".to_string(),
                Err(error) => format!("refused ({error})"),
            },
            WakeAnswer::of(&answer),
        ),
        Ok(Err(error)) => (format!("its task failed ({error})"), WakeAnswer::Other),
        Err(_) => ("not answered".to_string(), WakeAnswer::Other),
    };
    let release = match release {
        Some(release) => Some(match tokio::time::timeout(WAIT, release).await {
            Ok(Ok(answer)) => answered(&answer),
            Ok(Err(error)) => format!("its task failed ({error})"),
            Err(_) => "not answered".to_string(),
        }),
        None => None,
    };
    let phase_after = fixture.residency(&member);
    let facts_after = owner_facts(&fixture, &member);
    let (next_wake, next_wake_answer) =
        match tokio::time::timeout(WAIT, fixture.handle.ensure_member_live(&member)).await {
            Ok(answer) => (
                match &answer {
                    Ok(()) => "ended live".to_string(),
                    Err(error) => format!("refused ({error})"),
                },
                WakeAnswer::of(&answer),
            ),
            Err(_) => ("not answered".to_string(), WakeAnswer::Other),
        };
    let phase_after_next_wake = fixture.residency(&member);
    println!(
        "WAKE ADMITTED BEFORE THE MARK | asked during it: {asked:?} | marked, released once the \
         owner ended: {held:?} | the member while it is asked: {phase_while_asked:?} | the \
         release answered within {LOOK:?} of the held step={answered_while_held:?} | marked, \
         released then: {facts_while_held:?} | the wake {wake} | the release then: {release:?} | \
         the member after both: {phase_after:?}, marked, released {facts_after:?} | a wake asked \
         by the host then {next_wake}, the member {phase_after_next_wake:?}"
    );
    fixture.finish().await;
    WokenWhileMarked {
        held,
        phase_while_asked,
        answered_while_held,
        facts_while_held,
        wake: wake_answer,
        release,
        phase_after,
        facts_after,
        next_wake: next_wake_answer,
        phase_after_next_wake,
    }
}

/// What every form of the row holds: while the wake's step is held the
/// member is marked, it is being woken, and a release asked then has not
/// answered when the look ends, with the hold standing; once the step is
/// let go, the wake that was admitted before the mark does not make the
/// marked member ready, and the member is dormant.
fn assert_waits_behind_the_wake(seen: &WokenWhileMarked, asked: AskedDuringTheWake) {
    assert_eq!(
        seen.held,
        (true, false),
        "the member is held once its owner ended"
    );
    assert_eq!(
        seen.phase_while_asked,
        Some(mob_dsl::MemberMaterializationPhase::Waking),
        "the member is being woken while the release is asked"
    );
    assert_eq!(
        seen.answered_while_held,
        (asked != AskedDuringTheWake::Nothing).then_some(false),
        "a release asked while the wake's step is in flight is not answered during it"
    );
    assert_eq!(
        seen.facts_while_held,
        (true, false),
        "and the hold stands while it waits"
    );
    assert_eq!(
        (seen.wake, seen.phase_after),
        (
            WakeAnswer::OperationOwnerEnded,
            Some(mob_dsl::MemberMaterializationPhase::Dormant)
        ),
        "the wake admitted before the mark does not make the marked member ready, and its \
         caller is told that the member's operation owner ended"
    );
}

/// The hold stands after the wake and the release, and a wake asked by
/// the host is refused because the member's operation owner ended.
fn assert_still_held(seen: &WokenWhileMarked) {
    assert_eq!(seen.facts_after, (true, false), "the hold stands");
    assert_eq!(
        (seen.next_wake, seen.phase_after_next_wake),
        (
            WakeAnswer::OperationOwnerEnded,
            Some(mob_dsl::MemberMaterializationPhase::Dormant)
        ),
        "a wake asked by the host is refused and the member stays dormant"
    );
}

// A wake that was admitted before the member's operation owner ended, with
// no release asked: once the member is marked the wake does not make it
// ready, the member is dormant and held, and a wake asked by its host is
// refused because its operation owner ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_admitted_before_the_owner_ended_does_not_make_the_marked_member_ready() {
    let asked = AskedDuringTheWake::Nothing;
    let seen = woken_while_marked("owner-ended-during-wake", asked).await;
    assert_waits_behind_the_wake(&seen, asked);
    assert_still_held(&seen);
}

// A release addressed to a member whose wake has a step in flight is not
// answered during that step: it waits for the step and is judged after it.
// The three rows below ask one release each (the release from the
// operation owner by name, the one at a scope, the resting release) while
// the wake's build step is held, and read what it answers once the step is
// let go. The member is dormant by then. The release by name is recorded
// and lifts the hold, and the host's next wake makes the member live. The
// release at a scope and the resting release find nothing to release and
// record nothing: the hold stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_from_the_owner_by_name_asked_during_a_wake_step_is_judged_after_it() {
    let asked = AskedDuringTheWake::OwnerByName;
    let seen = woken_while_marked("owner-by-name-during-wake", asked).await;
    assert_waits_behind_the_wake(&seen, asked);
    assert_eq!(
        seen.release.as_deref(),
        Some("Released"),
        "the release by name is recorded once the wake's step ended"
    );
    assert_eq!(seen.facts_after, (false, true), "and the hold is lifted");
    assert_eq!(
        (seen.next_wake, seen.phase_after_next_wake),
        (
            WakeAnswer::EndedLive,
            Some(mob_dsl::MemberMaterializationPhase::Live)
        ),
        "the host's next wake makes the released member live"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_from_the_owner_at_scope_asked_during_a_wake_step_is_judged_after_it() {
    let asked = AskedDuringTheWake::OwnerAtScope;
    let seen = woken_while_marked("owner-at-scope-during-wake", asked).await;
    assert_waits_behind_the_wake(&seen, asked);
    assert_eq!(
        seen.release.as_deref(),
        Some("NothingToRelease"),
        "the release at a scope finds nothing to release once the wake's step ended"
    );
    assert_still_held(&seen);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resting_release_asked_during_a_wake_step_is_judged_after_it() {
    let asked = AskedDuringTheWake::Resting;
    let seen = woken_while_marked("resting-during-wake", asked).await;
    assert_waits_behind_the_wake(&seen, asked);
    assert_eq!(
        seen.release.as_deref(),
        Some("NothingToRelease"),
        "the resting release finds nothing to release once the wake's step ended"
    );
    assert_still_held(&seen);
}

// A reload of a held member's registration builds nothing for it and
// lifts no hold: the member is as it was, still held, and another member
// of the mob is woken as before. What the reload itself answers is printed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reload_of_a_held_member_builds_nothing_and_the_hold_stands() {
    let fixture = WakeFixture::new("owner-held-reload").await;
    let (seating, member) = member_under_a_seating_member(&fixture).await;
    let other = fixture.spawn("other").await;
    end_the_owner(&fixture, &seating).await;
    let held = owner_facts(&fixture, &member);
    let before = fixture.residency(&member);
    let prepared_before = fixture.preparer.prepared_count();
    let reload =
        tokio::time::timeout(WAIT, fixture.handle.reload_member_registration(&member)).await;
    let reloaded = match &reload {
        Ok(Ok(outcome)) => format!("ok ({:?})", outcome.disposition),
        Ok(Err(error)) => format!("refused ({error})"),
        Err(_) => "not answered".to_string(),
    };
    let prepared = fixture.preparer.prepared_count() - prepared_before;
    let after = fixture.residency(&member);
    let facts = owner_facts(&fixture, &member);
    let other_woken =
        match tokio::time::timeout(WAIT, fixture.handle.ensure_member_live(&other)).await {
            Ok(Ok(())) => "ended live".to_string(),
            Ok(Err(error)) => format!("refused ({error})"),
            Err(_) => "not answered".to_string(),
        };
    println!(
        "RELOAD OF A HELD MEMBER | marked, released before: {held:?} | the reload {reloaded} | \
         residency before {before:?}, after {after:?} | build preparations asked during \
         it={prepared} | marked, released after: {facts:?} | a wake of another member \
         {other_woken}"
    );
    assert_eq!(held, (true, false), "the member is held before the reload");
    assert!(reload.is_ok(), "the reload answers, got {reloaded}");
    assert_eq!(before, after, "the member's residency is as it was");
    assert_eq!(prepared, 0, "nothing is built for the held member");
    assert_eq!(facts, (true, false), "and the member is still held");
    assert_eq!(other_woken, "ended live", "another member is served");
    fixture.finish().await;
}

/// What an explicit resume of the mob left of `member`: its answer, the
/// member's residency before the stop and after the resume, whether the
/// resume's customizer was asked about it, whether a restore failure is
/// recorded for it, and its two operation owner facts.
async fn stopped_and_resumed(
    fixture: &WakeFixture,
    member: &AgentIdentity,
) -> (
    String,
    Option<mob_dsl::MemberMaterializationPhase>,
    Option<mob_dsl::MemberMaterializationPhase>,
    bool,
    bool,
    (bool, bool),
) {
    let before = fixture.residency(member);
    tokio::time::timeout(WAIT, fixture.handle.stop())
        .await
        .expect("the stop answers")
        .expect("the mob stops");
    let resumed = match tokio::time::timeout(WAIT, fixture.handle.resume()).await {
        Ok(Ok(())) => "ok".to_string(),
        Ok(Err(error)) => format!("refused ({error})"),
        Err(_) => "not answered".to_string(),
    };
    let customized = fixture
        .customizer
        .resumes()
        .iter()
        .any(|(identity, _, _)| identity == member);
    let restore_failed = fixture
        .handle
        .machine_state_watch_rx
        .borrow()
        .member_restore_failures
        .contains_key(&mob_dsl::AgentIdentity::from_domain(member));
    (
        resumed,
        before,
        fixture.residency(member),
        customized,
        restore_failed,
        owner_facts(fixture, member),
    )
}

// An explicit resume rebuilds the members of a stopped mob. A member held
// because its operation owner ended is left as it is: the resume answers
// ok, asks its customizer nothing about the member, records no restore
// failure for it, and the member is live as it was and still held. Its
// session is still live after the resume, and it still hears a peer wired
// to it before its owner ended: the peer's message reaches its transcript.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_live_member_is_left_as_it_is_by_an_explicit_resume() {
    let fixture = WakeFixture::new("owner-held-resume-live").await;
    let (seating, member) = member_under_a_seating_member(&fixture).await;
    let peer = fixture.spawn("peer").await;
    fixture.wire(&peer, &member).await;
    end_the_owner(&fixture, &seating).await;
    let held = owner_facts(&fixture, &member);
    let (resumed, before, after, customized, restore_failed, facts) =
        stopped_and_resumed(&fixture, &member).await;
    let session = fixture.session(&member).await;
    let live_after = live(&fixture, &session).await;
    let token = "heard-after-the-resume";
    let sent = match tokio::time::timeout(STEP, fixture.raw_peer_send(&peer, &member, token)).await
    {
        Ok(Ok(_)) => "ok".to_string(),
        Ok(Err(error)) => format!("refused ({error:?})"),
        Err(_) => "not answered".to_string(),
    };
    let heard = tokio::time::timeout(WAIT, async {
        loop {
            if fixture.transcript(&session).await.contains(token) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .is_ok();
    println!(
        "EXPLICIT RESUME OF A HELD LIVE MEMBER | marked, released before: {held:?} | the resume \
         {resumed} | residency before the stop {before:?}, after the resume {after:?} | the \
         customizer asked about it={customized} | a restore failure recorded={restore_failed} | \
         marked, released after: {facts:?} | its session live after the resume: {live_after} | \
         a peer's message to it after the resume: {sent}, in its transcript={heard}"
    );
    assert_eq!(held, (true, false), "the member is held before the stop");
    assert_eq!(resumed, "ok", "the resume answers");
    assert_eq!(
        (before, after),
        (
            Some(mob_dsl::MemberMaterializationPhase::Live),
            Some(mob_dsl::MemberMaterializationPhase::Live)
        ),
        "the held member is live before the stop and after the resume"
    );
    assert!(
        !customized && !restore_failed,
        "the resume neither rebuilds the held member nor records a failure for it"
    );
    assert_eq!(facts, (true, false), "and the member is still held");
    assert_eq!(
        (live_after.as_str(), sent.as_str(), heard),
        ("true", "ok", true),
        "its session is still live and it still hears a peer after the resume"
    );
    fixture.finish().await;
}

/// One call with a limit of its own, in words a row prints: `ok`, the
/// refusal, or `not answered`.
async fn within<T>(
    limit: Duration,
    call: impl std::future::Future<Output = Result<T, MobError>>,
) -> (String, Option<Result<T, MobError>>) {
    match tokio::time::timeout(limit, call).await {
        Ok(Ok(value)) => ("ok".to_string(), Some(Ok(value))),
        Ok(Err(error)) => (format!("refused ({error})"), Some(Err(error))),
        Err(_) => ("not answered".to_string(), None),
    }
}

/// Whether the session service holds a live registration of `session`.
async fn live(fixture: &WakeFixture, session: &SessionId) -> String {
    MobSessionService::live_session_actor_registered(&*fixture.service, session)
        .await
        .map_or_else(|error| format!("error ({error})"), |live| live.to_string())
}

// A held live member whose live session went away while the mob was
// stopped. The explicit resume of the mob answers ok. It finds the member
// without a live session and MobMachine records it dormant: it is dormant
// after the resume, nothing was built for it, and it is still held. Its
// wake is refused with the answer that its operation owner ended. A member
// beside it is woken as before. The host's release by name then lifts the
// hold, and the next wake brings the member back live on the session it
// sat on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_live_member_whose_session_went_away_is_dormant_and_held_after_an_explicit_resume() {
    let fixture = WakeFixture::new("owner-held-resume-session-gone").await;
    let (seating, member) = member_under_a_seating_member(&fixture).await;
    let beside = fixture.spawn("beside").await;
    end_the_owner(&fixture, &seating).await;
    let held = owner_facts(&fixture, &member);
    let session = fixture.session(&member).await;
    let before = fixture.residency(&member);
    let (stopped, _) = within(WAIT, fixture.handle.stop()).await;
    let discarded = match tokio::time::timeout(
        STEP,
        MobSessionService::discard_live_session(&*fixture.service, &session),
    )
    .await
    {
        Ok(Ok(())) => "ok".to_string(),
        Ok(Err(error)) => format!("error ({error})"),
        Err(_) => "not answered".to_string(),
    };
    let live_before_the_resume = live(&fixture, &session).await;
    let prepared_for_it = || {
        fixture
            .preparer
            .prepared()
            .iter()
            .filter(|build| build.identity == member)
            .count()
    };
    let prepared_before = prepared_for_it();
    let (resumed, _) = within(WAIT, fixture.handle.resume()).await;
    let prepared = prepared_for_it() - prepared_before;
    let after = fixture.residency(&member);
    let facts = owner_facts(&fixture, &member);
    let (woken, wake) = within(WAIT, fixture.handle.ensure_member_live(&member)).await;
    let wake_answer = wake.as_ref().map(WakeAnswer::of);
    let (beside_woken, _) = within(WAIT, fixture.handle.ensure_member_live(&beside)).await;
    let (released, release) = within(
        WAIT,
        fixture.handle.release_member_from_operation_owner(&member),
    )
    .await;
    let released_as = release.as_ref().map(answered);
    let facts_after_the_release = owner_facts(&fixture, &member);
    let (woken_after, _) = within(WAIT, fixture.handle.ensure_member_live(&member)).await;
    let phase_after_the_wake = fixture.residency(&member);
    let session_after_the_wake = fixture.session(&member).await;
    let live_after_the_wake = live(&fixture, &session_after_the_wake).await;
    println!(
        "EXPLICIT RESUME OF A HELD LIVE MEMBER WHOSE SESSION WENT AWAY | marked, released before: \
         {held:?} | residency before the stop {before:?} | the stop {stopped} | the discard of \
         its live session {discarded} | its session live before the resume: \
         {live_before_the_resume} | the resume {resumed} | build preparations asked for it \
         during the resume={prepared} | residency after the resume {after:?} | marked, released after: \
         {facts:?} | its wake {woken} ({wake_answer:?}) | a wake of the member beside it \
         {beside_woken} | the release by name {released} ({released_as:?}) | marked, released \
         after it: {facts_after_the_release:?} | its wake after the release {woken_after} | \
         residency then {phase_after_the_wake:?} | on the session it sat on={} | that session \
         live then: {live_after_the_wake}",
        session_after_the_wake == session
    );
    assert_eq!(held, (true, false), "the member is held before the stop");
    assert_eq!(
        (before, stopped.as_str(), discarded.as_str()),
        (Some(mob_dsl::MemberMaterializationPhase::Live), "ok", "ok"),
        "the member is live, the mob stops and the member's live session is discarded"
    );
    assert_eq!(
        live_before_the_resume, "false",
        "no live registration of the member's session is left before the resume"
    );
    assert_eq!(resumed, "ok", "the resume answers");
    assert_eq!(
        after,
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the held member the resume found without a live session is dormant"
    );
    assert_eq!(prepared, 0, "nothing is built for it");
    assert_eq!(facts, (true, false), "and the member is still held");
    assert_eq!(
        wake_answer,
        Some(WakeAnswer::OperationOwnerEnded),
        "its wake is refused with the answer that its operation owner ended, got {woken}"
    );
    assert_eq!(beside_woken, "ok", "the member beside it is served");
    assert_eq!(released, "ok", "the host's release by name is taken");
    assert_eq!(
        facts_after_the_release,
        (false, true),
        "the release lifts the hold"
    );
    assert_eq!(woken_after, "ok", "the released member is woken");
    assert_eq!(
        (
            phase_after_the_wake,
            session_after_the_wake == session,
            live_after_the_wake.as_str()
        ),
        (
            Some(mob_dsl::MemberMaterializationPhase::Live),
            true,
            "true"
        ),
        "it is live again on the session it sat on"
    );
    fixture.finish().await;
}

// For a held member that is dormant before the stop the resume builds nothing
// for it. It is dormant after the resume, no build preparation was asked
// for it, no restore failure is recorded, and it is still held.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_dormant_member_is_not_built_by_an_explicit_resume() {
    let fixture = WakeFixture::new("owner-held-resume-dormant").await;
    let (seating, member) = member_under_a_seating_member(&fixture).await;
    fixture.release(&member).await;
    end_the_owner(&fixture, &seating).await;
    let held = owner_facts(&fixture, &member);
    let prepared_before = fixture.preparer.prepared_count();
    let (resumed, before, after, customized, restore_failed, facts) =
        stopped_and_resumed(&fixture, &member).await;
    let prepared = fixture.preparer.prepared_count() - prepared_before;
    println!(
        "EXPLICIT RESUME OF A HELD DORMANT MEMBER | marked, released before: {held:?} | the \
         resume {resumed} | residency before the stop {before:?}, after the resume {after:?} | \
         build preparations asked during it={prepared} | the customizer asked about \
         it={customized} | a restore failure recorded={restore_failed} | marked, released \
         after: {facts:?}"
    );
    assert_eq!(held, (true, false), "the member is held before the stop");
    assert_eq!(resumed, "ok", "the resume answers");
    assert_eq!(
        (before, after),
        (
            Some(mob_dsl::MemberMaterializationPhase::Dormant),
            Some(mob_dsl::MemberMaterializationPhase::Dormant)
        ),
        "the held member is dormant before the stop and after the resume"
    );
    assert_eq!(prepared, 0, "no build is prepared for it");
    assert!(
        !customized && !restore_failed,
        "the resume neither rebuilds the held member nor records a failure for it"
    );
    assert_eq!(facts, (true, false), "and the member is still held");
    fixture.finish().await;
}
