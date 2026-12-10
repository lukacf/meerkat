//! Rows for the launch preview's naming of Core's answers: each verdict
//! Core's MobMachine can give a declaration has one word and is its own
//! reason, an owed seat is named by the session Core observed it would
//! resume, a session's standing is read from Core's records, and where Core
//! gave no verdict or a record did not read the answer is unknown.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::Arc;

use meerkat_core::types::SessionId;
use meerkat_mob::DeclaredEntryVerdict as Verdict;

use super::SessionBridge;
use super::launch_preview::{
    Decided, LaunchChangeKind as Kind, LaunchChangeReason as Reason, LaunchPreviewEntry,
    LaunchSessionReason as Why, LaunchSessionState as State, NextSession, RowSession, StoredLife,
    StoredMember, StoredResume, change_of, entry_of, next_session, standing_of, stored_life,
};
use crate::identity_first::bridge::{
    BridgeDelivery, DeclaredIdentityResume, MemberRuntimeBinding, ResumeSessionOutcome,
};
use crate::identity_first::local_lease::LocalLeaseProvider;
use crate::identity_first::local_store::LocalContinuityStore;
use crate::identity_first::types::AgentBuildDraft;
use crate::identity_first::{
    AgentAddressability, AgentIdentity, AgentRuntimeId, BridgeError, CoreIdentityEntry,
    DeclaredIdentityPreview, DurabilityPolicy, DurableAgentSpec, IdentityRuntime,
    IdentityRuntimeConfig, SessionSnapshot, StoredSessionStanding,
};

fn id(name: &str) -> AgentIdentity {
    AgentIdentity::parse(name).expect("valid identity")
}

fn spec(name: &str, profile: &str) -> DurableAgentSpec {
    DurableAgentSpec {
        identity: id(name),
        profile: profile.into(),
        addressability: AgentAddressability::Addressable,
        display_name: None,
        labels: BTreeMap::new(),
        context: None,
        additional_instructions: Vec::new(),
        initial_message: None,
        runtime_mode_override: None,
        backend: None,
        binding: None,
        placement: None,
    }
}

fn verdict(verdict: Verdict) -> Decided {
    Decided::Core(DeclaredIdentityPreview::Verdict(verdict))
}

/// A member seated under `role` on `session`.
fn seated(role: &str, session: Option<SessionId>) -> StoredLife {
    StoredLife {
        member: Some(StoredMember {
            role: role.to_owned(),
            session,
            broken: false,
        }),
        ..StoredLife::default()
    }
}

/// No member, and a seat that would resume `session`, last built under
/// `role`.
fn resuming(session: &SessionId, role: Option<&str>) -> StoredLife {
    StoredLife {
        resume: Some(StoredResume {
            session: session.clone(),
            last_built_under: role.map(str::to_owned),
        }),
        ..StoredLife::default()
    }
}

/// Every verdict Core's MobMachine can give a declaration has one word, and
/// is the entry's reason itself. The match is closed: a verdict Core adds
/// fails to compile here, and in the mapping, until it is named.
#[test]
fn every_core_verdict_has_its_word_and_is_its_own_reason() {
    let all = [
        Verdict::Kept,
        Verdict::SeatOwed,
        Verdict::HostedOnFirstUse,
        Verdict::AwaitHeldCreation,
        Verdict::PreparationPending,
        Verdict::RuntimeModeRestamp,
        Verdict::RoleMigrate,
        Verdict::RoleRotate,
        Verdict::RoleMigrationHeld,
        Verdict::LifecycleInFlight,
        Verdict::NameHeldByWorker,
        Verdict::HostAdopted,
        Verdict::RecordOnly,
    ];
    for core in all {
        let expected = match core {
            Verdict::Kept => (Kind::Keep, Reason::Kept),
            // With no session to resume, the start makes the agent.
            Verdict::SeatOwed => (Kind::Create, Reason::SeatOwed),
            Verdict::HostedOnFirstUse => (Kind::Create, Reason::HostedOnFirstUse),
            Verdict::AwaitHeldCreation => (Kind::Create, Reason::AwaitHeldCreation),
            Verdict::PreparationPending => (Kind::Create, Reason::PreparationPending),
            Verdict::RuntimeModeRestamp => (Kind::Keep, Reason::RuntimeModeRestamp),
            Verdict::RoleMigrate => (Kind::ChangeRole, Reason::RoleMigrate),
            // Core's entry of the name did not read here, so the role the
            // member is seated under is not known: see the rotation's row.
            Verdict::RoleRotate => (Kind::Unknown, Reason::RoleRotate),
            Verdict::RoleMigrationHeld => (Kind::ChangeRole, Reason::RoleMigrationHeld),
            Verdict::LifecycleInFlight => (Kind::Unknown, Reason::LifecycleInFlight),
            Verdict::NameHeldByWorker => (Kind::Refused, Reason::NameHeldByWorker),
            Verdict::HostAdopted => (Kind::Refused, Reason::HostAdopted),
            Verdict::RecordOnly => (Kind::Unknown, Reason::RecordOnly),
        };
        assert_eq!(
            change_of(&verdict(core), &StoredLife::default(), "worker"),
            expected,
            "{core:?}"
        );
    }
}

/// A rotation moves the member to a fresh session for a role move, and for
/// a change of runtime mode alone, which keeps the role. The role Core
/// seats the member under tells which word it is, and with that role not
/// read the word is unknown.
#[test]
fn a_rotation_is_named_by_the_role_core_seats_the_member_under() {
    let rotated = verdict(Verdict::RoleRotate);
    let session = SessionId::new();
    assert_eq!(
        change_of(&rotated, &seated("lead", Some(session.clone())), "worker"),
        (Kind::ChangeRole, Reason::RoleRotate)
    );
    assert_eq!(
        change_of(&rotated, &seated("worker", Some(session.clone())), "worker"),
        (Kind::Keep, Reason::RoleRotate)
    );
    assert_eq!(
        change_of(&rotated, &StoredLife::default(), "worker"),
        (Kind::Unknown, Reason::RoleRotate)
    );
    // Either way the member starts on a fresh session.
    for stored in [
        seated("lead", Some(session.clone())),
        seated("worker", Some(session)),
    ] {
        let entry = entry_of(&spec("rotated", "worker"), &rotated, &stored, None);
        assert_eq!(
            (entry.session.state, entry.session.reason),
            (State::Fresh, Why::Rotation)
        );
    }
}

/// An owed seat is named by the session Core observed its seat would
/// resume: none is an agent the start makes, one built under the roster's
/// role (or one that records no role) is the agent it keeps, and one built
/// under another role is a role change, which Core admits as an owed seat
/// only with the migration declared.
#[test]
fn an_owed_seat_is_named_by_the_session_core_would_resume() {
    let session = SessionId::new();
    let owed = verdict(Verdict::SeatOwed);
    assert_eq!(
        change_of(&owed, &StoredLife::default(), "worker"),
        (Kind::Create, Reason::SeatOwed)
    );
    assert_eq!(
        change_of(&owed, &resuming(&session, Some("worker")), "worker"),
        (Kind::Keep, Reason::SeatOwed)
    );
    assert_eq!(
        change_of(&owed, &resuming(&session, None), "worker"),
        (Kind::Keep, Reason::SeatOwed)
    );
    assert_eq!(
        change_of(&owed, &resuming(&session, Some("lead")), "worker"),
        (Kind::ChangeRole, Reason::SeatOwed)
    );
    // The roles of the entry: the one the stored session was built under,
    // and the one the roster names.
    let entry = entry_of(
        &spec("moved", "worker"),
        &owed,
        &resuming(&session, Some("lead")),
        Some(StoredSessionStanding::Held),
    );
    assert_eq!(entry.role.stored.as_deref(), Some("lead"));
    assert_eq!(entry.role.requested, "worker");
}

/// The sentence of an owed seat names the session the agent comes back on
/// only where that session can be continued, as the entry's own session
/// word says. A session the store holds, and one no build created yet, is
/// the session the start seats the agent on again. A session that cannot be
/// continued is not promised: it is the one the stored mob archived for the
/// agent, and the start seats the agent on a fresh session, with the notice
/// that its history is unavailable. The sentence names no first-boot row:
/// an agent whose lost session is its pending row's alone is answered by
/// the row, in a row of its own below. A session whose standing did not read
/// is promised only if the store still holds it, and the sentence says
/// nothing of what the start does otherwise. The same holds for an owed
/// seat that changes the role.
#[test]
fn an_owed_seats_sentence_promises_its_session_only_where_it_can_be_continued() {
    let session = SessionId::new();
    let owed = verdict(Verdict::SeatOwed);
    let read = |built_under: &str, standing: Option<StoredSessionStanding>| {
        let entry = entry_of(
            &spec("owed", "worker"),
            &owed,
            &resuming(&session, Some(built_under)),
            standing,
        );
        (entry.change.kind, entry.session.state, entry.change.detail)
    };
    for (built_under, kind) in [("worker", Kind::Keep), ("lead", Kind::ChangeRole)] {
        for standing in [StoredSessionStanding::Held, StoredSessionStanding::Unborn] {
            let (read_kind, _, sentence) = read(built_under, Some(standing));
            assert_eq!(read_kind, kind, "{sentence}");
            assert!(
                sentence.ends_with("on that session."),
                "{standing:?}: a session that can be continued is the one the agent is seated \
                 on: {sentence}"
            );
        }

        let (read_kind, state, sentence) = read(built_under, Some(StoredSessionStanding::Absent));
        assert_eq!(
            (read_kind, state),
            (kind, State::Unrestorable),
            "{sentence}"
        );
        assert!(
            !sentence.contains("on that session"),
            "a session that cannot be continued is not promised: {sentence}"
        );
        assert!(
            sentence.contains("on a fresh session") && sentence.contains("history is unavailable"),
            "{sentence}"
        );
        assert!(
            !sentence.contains("first-boot") && !sentence.contains("refuses"),
            "the lost session of an agent with no pending first-boot row is its archived one, \
             and has one end: {sentence}"
        );

        let (read_kind, state, sentence) = read(built_under, None);
        assert_eq!(
            (read_kind, state),
            (kind, State::UnknownUntilLaunch),
            "{sentence}"
        );
        assert!(
            sentence.contains("on that session if the session store still holds it"),
            "a session whose standing did not read is promised only if it is still held: \
             {sentence}"
        );
        assert!(
            sentence.ends_with("what it does otherwise is known at the start.")
                && !sentence.contains("fresh"),
            "nothing is said of a session that is not held: {sentence}"
        );
    }
}

/// An owed seat on the session of the launch's pending first-boot row, where
/// the session store holds no durable copy of that session, is answered by
/// what the stored mob's record tells of the session. The row's session
/// alone: the start refuses the agent by its row, and the preview answers
/// `refused`, `first_boot_row_refused`, says nothing of the session, and
/// promises no seat. The session the stored mob archived for the agent: Core
/// lets it go and seats the agent on a fresh one, as it does without the
/// row. A record that does not tell which: the preview answers unknown and
/// promises neither end. While the row's session can be continued, or its
/// standing did not read, the row changes nothing: the agent is owed its
/// seat on that session. A verdict that seats nothing is not the row's to
/// answer.
///
/// RED: leave an owed seat's lost session to Core's verdict alone
/// (`lost_row_session` answering `None`): the row's session alone reads
/// `keep`, `seat_owed`, on an `unrestorable` session, with the sentence of a
/// fresh seat the start does not give.
#[test]
fn an_owed_seat_on_a_first_boot_rows_lost_session_is_answered_by_the_row() {
    let session = SessionId::new();
    let owed = verdict(Verdict::SeatOwed);
    let read = |row: RowSession, standing: Option<StoredSessionStanding>| {
        entry_of(
            &spec("owed", "worker"),
            &owed,
            &StoredLife {
                row_session: Some(row),
                ..resuming(&session, None)
            },
            standing,
        )
    };

    let refused = read(RowSession::RowAlone, Some(StoredSessionStanding::Absent));
    assert_eq!(
        (refused.change.kind, refused.change.reason),
        (Kind::Refused, Reason::FirstBootRowRefused),
        "{refused:?}"
    );
    assert_eq!(
        (refused.session.state, refused.session.reason),
        (State::UnknownUntilLaunch, Why::NotDecided),
        "nothing is said of a refused agent's session: {refused:?}"
    );
    let sentence = &refused.change.detail;
    assert!(
        sentence.contains("first-boot row")
            && sentence.contains("no durable copy")
            && sentence.contains("the start refuses the agent"),
        "{sentence}"
    );
    assert!(
        !sentence.contains("seats") && !sentence.contains("on that session"),
        "a refused agent is promised no seat: {sentence}"
    );

    let revived = read(RowSession::Archived, Some(StoredSessionStanding::Absent));
    assert_eq!(
        (revived.change.kind, revived.change.reason),
        (Kind::Keep, Reason::SeatOwed),
        "{revived:?}"
    );
    assert_eq!(
        (revived.session.state, revived.session.reason),
        (State::Unrestorable, Why::DurableCopyMissing),
        "{revived:?}"
    );
    assert!(
        revived.change.detail.contains("on a fresh session")
            && revived.change.detail.contains("history is unavailable"),
        "the archived session is let go, as without the row: {revived:?}"
    );

    let not_told = read(RowSession::NotTold, Some(StoredSessionStanding::Absent));
    assert_eq!(
        (not_told.change.kind, not_told.change.reason),
        (Kind::Unknown, Reason::SeatOwed),
        "{not_told:?}"
    );
    assert_eq!(
        (not_told.session.state, not_told.session.reason),
        (State::UnknownUntilLaunch, Why::NotDecided),
        "{not_told:?}"
    );
    assert!(
        not_told.change.detail.ends_with("is known at the start."),
        "neither end is promised: {not_told:?}"
    );

    // The row's session can be continued, or its standing did not read: the
    // row changes nothing, whatever the record tells of the session.
    for row in [
        RowSession::RowAlone,
        RowSession::Archived,
        RowSession::NotTold,
    ] {
        for (standing, state) in [
            (Some(StoredSessionStanding::Held), State::Resumable),
            (Some(StoredSessionStanding::Unborn), State::Fresh),
            (None, State::UnknownUntilLaunch),
        ] {
            let entry = read(row, standing);
            assert_eq!(
                (entry.change.kind, entry.change.reason, entry.session.state),
                (Kind::Keep, Reason::SeatOwed, state),
                "{row:?} {standing:?}: {entry:?}"
            );
        }
    }

    // A held role move seats nothing, so the start asks Core for no seat on
    // the row's session: the entry stays Core's verdict.
    let held = entry_of(
        &spec("held", "worker"),
        &verdict(Verdict::RoleMigrationHeld),
        &StoredLife {
            row_session: Some(RowSession::RowAlone),
            ..resuming(&session, Some("lead"))
        },
        Some(StoredSessionStanding::Absent),
    );
    assert_eq!(
        (held.change.kind, held.change.reason, held.session.state),
        (
            Kind::ChangeRole,
            Reason::RoleMigrationHeld,
            State::Unrestorable
        ),
        "{held:?}"
    );
}

/// What the stored mob's record tells of a pending first-boot row's session
/// is read from Core's entry of the agent: an entry that archives no session
/// makes the session the row's alone, one that archives the same session
/// makes it the agent's archived one, and an entry that archives another
/// session, or one that did not read, tells neither.
#[test]
fn a_first_boot_rows_session_is_read_against_the_entrys_archived_session() {
    let session = SessionId::new();
    assert_eq!(
        RowSession::of(&session, Some(&CoreIdentityEntry::entry())),
        RowSession::RowAlone
    );
    assert_eq!(
        RowSession::of(
            &session,
            Some(&CoreIdentityEntry::entry().with_archived_session(session.clone()))
        ),
        RowSession::Archived
    );
    assert_eq!(
        RowSession::of(
            &session,
            Some(&CoreIdentityEntry::entry().with_archived_session(SessionId::new()))
        ),
        RowSession::NotTold
    );
    assert_eq!(RowSession::of(&session, None), RowSession::NotTold);
}

/// A session bridge that reads no entry of Core's mob: its `identity_entry`
/// is the trait's default, which answers that the read is not supported.
struct EntryUnread;

#[async_trait::async_trait]
impl SessionBridge for EntryUnread {
    async fn deliver_admitted(
        &self,
        _runtime_id: &AgentRuntimeId,
        _delivery: BridgeDelivery,
    ) -> Result<SessionId, BridgeError> {
        Err(BridgeError::Mob("no delivery in this test".to_string()))
    }

    async fn checkpoint_session(
        &self,
        _runtime_id: &AgentRuntimeId,
        _session_id: &SessionId,
    ) -> Result<SessionSnapshot, BridgeError> {
        Err(BridgeError::Mob("no checkpoint in this test".to_string()))
    }

    async fn create_session(
        &self,
        _identity: &AgentIdentity,
        _spec: &DurableAgentSpec,
        _draft: &AgentBuildDraft,
    ) -> Result<MemberRuntimeBinding, BridgeError> {
        Err(BridgeError::Mob(
            "no member is created in this test".to_string(),
        ))
    }

    async fn resume_session(
        &self,
        _identity: &AgentIdentity,
        _spec: &DurableAgentSpec,
        _draft: &AgentBuildDraft,
        _session_id: &SessionId,
        _resume_from_role: Option<&meerkat_mob::ProfileName>,
    ) -> Result<ResumeSessionOutcome, BridgeError> {
        Err(BridgeError::Mob(
            "no member is resumed in this test".to_string(),
        ))
    }

    async fn retire_member(&self, _runtime_id: &AgentRuntimeId) -> Result<(), BridgeError> {
        Ok(())
    }
}

/// Core's entry of an agent that did not read tells nothing of the session
/// the agent's pending first-boot row resumes it on. The stored life then
/// holds that session as not told, never as the row's alone, so a lost row
/// session reads unknown: the row's refusal is never answered on a record
/// nobody read. A row that starts the agent's fresh life, and no row at all,
/// carry no resume to read.
///
/// RED: read the row's session against an unread entry as against one that
/// archives no session: the agent reads `refused`, `first_boot_row_refused`.
#[tokio::test]
async fn an_entry_that_did_not_read_never_answers_the_rows_refusal() {
    let session = SessionId::new();
    let owed = id("owed");
    let resume = DeclaredIdentityResume::new(session.clone(), None);
    let request = meerkat_mob::FirstBootRequest::Resume {
        session_id: session.clone(),
    };

    let stored = stored_life(&EntryUnread, &owed, Some(&resume), Some(&request)).await;
    assert_eq!(stored.row_session, Some(RowSession::NotTold), "{stored:?}");
    assert!(!stored.fresh_row, "{stored:?}");
    let entry = entry_of(
        &spec("owed", "worker"),
        &verdict(Verdict::SeatOwed),
        &stored,
        Some(StoredSessionStanding::Absent),
    );
    assert_eq!(
        (entry.change.kind, entry.change.reason),
        (Kind::Unknown, Reason::SeatOwed),
        "{entry:?}"
    );

    let fresh = stored_life(
        &EntryUnread,
        &owed,
        None,
        Some(&meerkat_mob::FirstBootRequest::Fresh),
    )
    .await;
    assert_eq!(
        (fresh.row_session, fresh.fresh_row),
        (None, true),
        "{fresh:?}"
    );
    let no_row = stored_life(&EntryUnread, &owed, Some(&resume), None).await;
    assert_eq!(
        (no_row.row_session, no_row.fresh_row),
        (None, false),
        "{no_row:?}"
    );
}

/// Core's refusals and notes are named as Core gave them; an answer that is
/// no verdict (an undecided declaration, a refusal a preview does not
/// answer, an agent Core was not asked about) is unknown, never a guess.
#[test]
fn an_answer_that_is_no_verdict_is_unknown_and_a_refusal_is_cores() {
    use meerkat_mob::DeclaredEntryRefusal as Refusal;
    let stored = seated("worker", Some(SessionId::new()));
    let refused = |refusal| Decided::Core(DeclaredIdentityPreview::Refused(refusal));
    for (refusal, reason) in [
        (Refusal::NameHeldByWorker, Reason::NameHeldByWorker),
        (Refusal::HostAdopted, Reason::HostAdopted),
        (Refusal::DuplicateDeclaration, Reason::DuplicateDeclaration),
        (Refusal::NameTombstoned, Reason::NameRemoved),
        (Refusal::NameUnreadable, Reason::NameUnreadable),
    ] {
        assert_eq!(
            change_of(&refused(refusal), &stored, "worker"),
            (Kind::Refused, reason),
            "{refusal:?}"
        );
    }
    let no_verdict = [
        refused(Refusal::UndeclaredFirstBootRequest),
        refused(Refusal::NonAuthoritative {
            would_be: Verdict::Kept,
        }),
        Decided::Core(DeclaredIdentityPreview::Undecided {
            error: BridgeError::Mob("an observation did not read".to_owned()),
        }),
        Decided::NotAsked,
    ];
    for decided in no_verdict {
        // The records name a seated member under the roster's role: the
        // answer is still unknown, since Core gave no verdict.
        assert_eq!(
            change_of(&decided, &stored, "worker"),
            (Kind::Unknown, Reason::Undecided),
            "{decided:?}"
        );
        let entry = entry_of(&spec("undecided", "worker"), &decided, &stored, None);
        assert_eq!(
            (entry.session.state, entry.session.reason),
            (State::UnknownUntilLaunch, Why::NotDecided),
            "{decided:?}"
        );
    }
    assert_eq!(
        change_of(
            &Decided::Core(DeclaredIdentityPreview::Noted(
                meerkat_mob::DeclaredEntryNote::OwnedByStore
            )),
            &stored,
            "worker"
        ),
        (Kind::Keep, Reason::OwnedByStore)
    );
    assert_eq!(
        change_of(&Decided::OwnedByStore, &stored, "worker"),
        (Kind::Keep, Reason::OwnedByStore)
    );
    assert_eq!(
        change_of(
            &Decided::RefusedBeforeCore(Reason::FirstBootRowRefused),
            &stored,
            "worker"
        ),
        (Kind::Refused, Reason::FirstBootRowRefused)
    );
}

/// The session a start would have an agent on follows Core's answer and
/// Core's records: a kept or migrated member stays on its session, a
/// rotation and a first-boot fresh row start a fresh one, an owed seat
/// resumes the session Core observed or starts fresh, a held role move
/// keeps an agent no member holds off the session its seat would resume,
/// and a refused or unknown change says nothing of the session.
#[test]
fn the_session_follows_cores_answer_and_cores_records() {
    let session = SessionId::new();
    let member = seated("worker", Some(session.clone()));
    for reason in [
        Reason::Kept,
        Reason::RuntimeModeRestamp,
        Reason::RoleMigrate,
    ] {
        assert_eq!(
            next_session(reason, &member),
            NextSession::Stored(session.clone()),
            "{reason:?}"
        );
        assert_eq!(
            next_session(
                reason,
                &StoredLife {
                    fresh_row: true,
                    ..member.clone()
                }
            ),
            NextSession::Told(State::Fresh, Why::FirstBootFresh),
            "{reason:?}"
        );
    }
    assert_eq!(
        next_session(Reason::RoleRotate, &member),
        NextSession::Told(State::Fresh, Why::Rotation)
    );
    assert_eq!(
        next_session(Reason::RoleMigrationHeld, &member),
        NextSession::Stored(session.clone())
    );
    assert_eq!(
        next_session(Reason::RoleMigrationHeld, &resuming(&session, Some("lead"))),
        NextSession::Stored(session.clone())
    );
    assert_eq!(
        next_session(Reason::SeatOwed, &resuming(&session, Some("worker"))),
        NextSession::Stored(session.clone())
    );
    assert_eq!(
        next_session(Reason::SeatOwed, &StoredLife::default()),
        NextSession::Told(State::Fresh, Why::NoStoredSession)
    );
    assert_eq!(
        next_session(
            Reason::SeatOwed,
            &StoredLife {
                fresh_row: true,
                ..StoredLife::default()
            }
        ),
        NextSession::Told(State::Fresh, Why::FirstBootFresh)
    );
    for reason in [Reason::AwaitHeldCreation, Reason::PreparationPending] {
        assert_eq!(
            next_session(reason, &StoredLife::default()),
            NextSession::Told(State::Fresh, Why::NoStoredSession),
            "{reason:?}"
        );
    }
    assert_eq!(
        next_session(Reason::HostedOnFirstUse, &StoredLife::default()),
        NextSession::Told(State::UnknownUntilLaunch, Why::NoLocalSession)
    );
    // An agent served from its own record: its member's session, the one
    // its entry records as archived, or none.
    assert_eq!(
        next_session(Reason::OwnedByStore, &member),
        NextSession::Stored(session.clone())
    );
    assert_eq!(
        next_session(
            Reason::OwnedByStore,
            &StoredLife {
                archived_session: Some(session.clone()),
                ..StoredLife::default()
            }
        ),
        NextSession::Stored(session)
    );
    assert_eq!(
        next_session(Reason::OwnedByStore, &StoredLife::default()),
        NextSession::Told(State::Fresh, Why::NoStoredSession)
    );
    for reason in [
        Reason::LifecycleInFlight,
        Reason::NameHeldByWorker,
        Reason::HostAdopted,
        Reason::RecordOnly,
        Reason::DuplicateDeclaration,
        Reason::NameRemoved,
        Reason::NameUnreadable,
        Reason::FirstBootRowRefused,
        Reason::ReservedName,
        Reason::Undecided,
    ] {
        assert_eq!(
            next_session(reason, &member),
            NextSession::Told(State::UnknownUntilLaunch, Why::NotDecided),
            "{reason:?}"
        );
    }
}

/// Each of the four words a session can read, from Core's records: a
/// durable copy Core holds is resumable; a session no build created, and no
/// stored session, are fresh; a built session Core holds no copy of, and a
/// member Core holds broken, are unrestorable; a standing that did not
/// read, a member bound to no session of this host, and a member whose
/// entry did not read are unknown until the start.
#[test]
fn a_sessions_word_is_read_from_cores_records() {
    assert_eq!(
        standing_of(Some(StoredSessionStanding::Held)),
        (State::Resumable, Why::DurableCopyHeld)
    );
    assert_eq!(
        standing_of(Some(StoredSessionStanding::Unborn)),
        (State::Fresh, Why::SessionNeverBuilt)
    );
    assert_eq!(
        standing_of(Some(StoredSessionStanding::Absent)),
        (State::Unrestorable, Why::DurableCopyMissing)
    );
    assert_eq!(
        standing_of(None),
        (State::UnknownUntilLaunch, Why::SessionNotRead)
    );
    let session = SessionId::new();
    let word = |stored: &StoredLife, standing| {
        let entry = entry_of(
            &spec("agent", "worker"),
            &verdict(Verdict::Kept),
            stored,
            standing,
        );
        (entry.session.state, entry.session.reason)
    };
    let member = seated("worker", Some(session));
    assert_eq!(
        word(&member, Some(StoredSessionStanding::Held)),
        (State::Resumable, Why::DurableCopyHeld)
    );
    assert_eq!(
        word(&member, Some(StoredSessionStanding::Unborn)),
        (State::Fresh, Why::SessionNeverBuilt)
    );
    assert_eq!(
        word(&member, Some(StoredSessionStanding::Absent)),
        (State::Unrestorable, Why::DurableCopyMissing)
    );
    assert_eq!(
        word(&member, None),
        (State::UnknownUntilLaunch, Why::SessionNotRead)
    );
    let broken = StoredLife {
        member: Some(StoredMember {
            role: "worker".to_owned(),
            session: Some(SessionId::new()),
            broken: true,
        }),
        ..StoredLife::default()
    };
    // Core's own record of the failed restore decides: the session's
    // standing is not asked.
    assert_eq!(
        word(&broken, Some(StoredSessionStanding::Held)),
        (State::Unrestorable, Why::MemberBroken)
    );
    assert_eq!(
        word(&seated("worker", None), None),
        (State::UnknownUntilLaunch, Why::NoLocalSession)
    );
    // Core answered Kept and its entry of the name did not read.
    assert_eq!(
        word(&StoredLife::default(), None),
        (State::UnknownUntilLaunch, Why::SessionNotRead)
    );
}

/// The entry's wire form: the name, the change (word, reason, sentence),
/// the roles and the session (word, reason, sentence), with every word and
/// reason in its documented token and the stored role left out where the
/// stored mob records none.
#[test]
fn an_entry_serializes_to_its_documented_form() {
    let session = SessionId::new();
    let kept = entry_of(
        &spec("kept", "worker"),
        &verdict(Verdict::Kept),
        &seated("worker", Some(session)),
        Some(StoredSessionStanding::Held),
    );
    let value = serde_json::to_value(&kept).expect("an entry serializes");
    assert_eq!(value["name"], "kept");
    assert_eq!(value["change"]["kind"], "keep");
    assert_eq!(value["change"]["reason"], "kept");
    assert_eq!(value["role"]["stored"], "worker");
    assert_eq!(value["role"]["requested"], "worker");
    assert_eq!(value["session"]["state"], "resumable");
    assert_eq!(value["session"]["reason"], "durable_copy_held");
    for sentence in [&value["change"]["detail"], &value["session"]["detail"]] {
        assert!(
            sentence.as_str().is_some_and(|text| !text.is_empty()),
            "{value}"
        );
    }

    let created: LaunchPreviewEntry = entry_of(
        &spec("new", "worker"),
        &verdict(Verdict::SeatOwed),
        &StoredLife::default(),
        None,
    );
    let value = serde_json::to_value(&created).expect("an entry serializes");
    assert_eq!(value["change"]["kind"], "create");
    assert_eq!(value["change"]["reason"], "seat_owed");
    assert!(
        value["role"].get("stored").is_none(),
        "no stored role: {value}"
    );
    assert_eq!(value["session"]["state"], "fresh");
    assert_eq!(value["session"]["reason"], "no_stored_session");

    let token = |value: serde_json::Value| value.as_str().map(str::to_owned);
    let kinds = [
        (Kind::Create, "create"),
        (Kind::Keep, "keep"),
        (Kind::ChangeRole, "change_role"),
        (Kind::Refused, "refused"),
        (Kind::Unknown, "unknown"),
    ];
    for (kind, expected) in kinds {
        assert_eq!(
            token(serde_json::to_value(kind).expect("a kind serializes")).as_deref(),
            Some(expected)
        );
    }
    let reasons = [
        (Reason::Kept, "kept"),
        (Reason::SeatOwed, "seat_owed"),
        (Reason::HostedOnFirstUse, "hosted_on_first_use"),
        (Reason::AwaitHeldCreation, "await_held_creation"),
        (Reason::PreparationPending, "preparation_pending"),
        (Reason::RuntimeModeRestamp, "runtime_mode_restamp"),
        (Reason::RoleMigrate, "role_migrate"),
        (Reason::RoleRotate, "role_rotate"),
        (Reason::RoleMigrationHeld, "role_migration_held"),
        (Reason::LifecycleInFlight, "lifecycle_in_flight"),
        (Reason::NameHeldByWorker, "name_held_by_worker"),
        (Reason::HostAdopted, "host_adopted"),
        (Reason::RecordOnly, "record_only"),
        (Reason::DuplicateDeclaration, "duplicate_declaration"),
        (Reason::NameRemoved, "name_removed"),
        (Reason::NameUnreadable, "name_unreadable"),
        (Reason::OwnedByStore, "owned_by_store"),
        (Reason::FirstBootRowRefused, "first_boot_row_refused"),
        (Reason::ReservedName, "reserved_name"),
        (Reason::Undecided, "undecided"),
    ];
    for (reason, expected) in reasons {
        assert_eq!(
            token(serde_json::to_value(reason).expect("a reason serializes")).as_deref(),
            Some(expected)
        );
    }
    let states = [
        (State::Resumable, "resumable"),
        (State::Fresh, "fresh"),
        (State::Unrestorable, "unrestorable"),
        (State::UnknownUntilLaunch, "unknown_until_launch"),
    ];
    for (state, expected) in states {
        assert_eq!(
            token(serde_json::to_value(state).expect("a state serializes")).as_deref(),
            Some(expected)
        );
    }
    let whys = [
        (Why::DurableCopyHeld, "durable_copy_held"),
        (Why::SessionNeverBuilt, "session_never_built"),
        (Why::NoStoredSession, "no_stored_session"),
        (Why::FirstBootFresh, "first_boot_fresh"),
        (Why::Rotation, "rotation"),
        (Why::DurableCopyMissing, "durable_copy_missing"),
        (Why::MemberBroken, "member_broken"),
        (Why::NoLocalSession, "no_local_session"),
        (Why::SessionNotRead, "session_not_read"),
        (Why::NotDecided, "not_decided"),
    ];
    for (why, expected) in whys {
        assert_eq!(
            token(serde_json::to_value(why).expect("a reason serializes")).as_deref(),
            Some(expected)
        );
    }
}

/// A runtime with no Core mob to ask decides nothing: each registered agent
/// reads unknown, with the reason that no verdict was given, and nothing is
/// said of its session.
#[tokio::test]
async fn a_runtime_with_no_core_mob_previews_every_agent_as_unknown() {
    let runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
        continuity_store: Arc::new(LocalContinuityStore::in_memory().expect("continuity store")),
        lease_provider: Arc::new(LocalLeaseProvider::new()),
        runtime_instance_id: "launch-preview-no-core".to_string(),
        has_runtime_store: true,
        durability_policy: DurabilityPolicy::SyncWriteThrough,
        bridge: None,
        default_timeout: None,
    }));
    for name in ["beta", "alpha"] {
        runtime
            .register(spec(name, "worker"))
            .await
            .expect("a registration with no Core mob");
    }
    let preview = runtime.launch_preview().await.expect("a preview");
    let read: Vec<_> = preview
        .identities
        .iter()
        .map(|entry| {
            (
                entry.name.as_str().to_owned(),
                entry.change.kind,
                entry.change.reason,
                entry.session.state,
                entry.session.reason,
            )
        })
        .collect();
    assert_eq!(
        read,
        vec![
            (
                "alpha".to_owned(),
                Kind::Unknown,
                Reason::Undecided,
                State::UnknownUntilLaunch,
                Why::NotDecided
            ),
            (
                "beta".to_owned(),
                Kind::Unknown,
                Reason::Undecided,
                State::UnknownUntilLaunch,
                Why::NotDecided
            ),
        ],
        "in name order"
    );
}
