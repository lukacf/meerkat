//! The preview of a mob's next start ([`IdentityRuntime::launch_preview`]):
//! what the roster this launch holds would do with each of its agents, read
//! from Core without declaring anything.
//!
//! A preview promises nothing about a later start. It names the agents this
//! launch registered (the ones its roster lists, and the ones served from
//! their own records) and no other: a stored agent the roster no longer
//! lists is not in it.
//!
//! The decision is Core's. Each roster agent is declared to Core's preview
//! of the declared apply ([`SessionBridge::preview_declared_roster`]), which
//! decides it by MobMachine's own verdict rule on a copy of the mob's state:
//! as after its resume, for a mob that reads stopped, which stays stopped.
//! This module names that verdict in one of three words (create, keep,
//! change role), says that it is none of them (refused), or says that it
//! cannot be told (unknown). The verdict itself is the entry's reason. The
//! one verdict that names no word by itself, an owed seat, is named by the
//! observation Core decided it over: the session the seat would resume and
//! the role that session was last built under, or none.
//!
//! One answer is not told by Core's verdict alone. An agent owed its seat on
//! the session of the launch's pending first-boot row is seated at a start
//! only if Core can resume that session: Core seats an agent on a fresh
//! session in place of a lost one only where the lost session is the one it
//! archived for the agent. A row's session that is the row's alone, and of
//! which the session store holds no durable copy, is the row's refusal of
//! the agent at the start ([`IdentityRuntimeError::FirstBootRowRefused`]),
//! and the preview answers the agent refused, as the start does
//! ([`lost_row_session`]).
//!
//! Where an agent's session stands is read from Core's records too: the
//! session Core holds the agent's member on, or the one its seat would
//! resume; whether a build ever created it; and whether Core holds a durable
//! copy of it ([`SessionBridge::stored_session_standing`]). No session is
//! opened and no agent is woken.
//!
//! Nothing here decides for the mob, and nothing else may read a preview as
//! a decision: where Core gave no verdict or a fact did not read, the answer
//! is unknown, with its reason.

use std::collections::BTreeMap;

use meerkat_core::types::SessionId;
use serde::Serialize;

use super::super::bridge::{
    CoreIdentityEntry, DeclaredIdentity, DeclaredIdentityPreview, DeclaredIdentityResume,
    DeclaredRosterRequest, StoredSessionStanding,
};
use super::super::types::{AgentIdentity, DurableAgentSpec};
use super::declare::{FirstBootRowCarry, first_boot_row_carry};
use super::{IdentityRuntime, IdentityRuntimeError, SessionBridge, refuse_runtime_plane_creation};

/// What the next start of the mob would do with the agents this launch
/// registered ([`IdentityRuntime::launch_preview`]). It promises nothing
/// about a later start, and it names the listed agents only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct LaunchPreview {
    /// One entry for each agent the launch's roster lists and for each one
    /// it serves from its own record, in name order.
    pub identities: Vec<LaunchPreviewEntry>,
}

/// One agent of a [`LaunchPreview`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct LaunchPreviewEntry {
    /// The agent's name.
    pub name: AgentIdentity,
    /// What the start would do with the agent.
    pub change: LaunchChange,
    /// The role the stored mob holds the agent under, and the role the
    /// roster names.
    pub role: LaunchRole,
    /// Where the agent's session stands.
    pub session: LaunchSession,
}

/// What a start would do with one agent: a word, why, and a sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct LaunchChange {
    /// The word.
    pub kind: LaunchChangeKind,
    /// Why: Core's verdict for the agent's declaration, or the cause that
    /// kept Core from giving one.
    pub reason: LaunchChangeReason,
    /// The reason, as a sentence.
    pub detail: String,
}

/// What a start would do with one agent, in a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LaunchChangeKind {
    /// The stored mob holds no life of the agent to continue: the start
    /// makes it.
    Create,
    /// The stored mob holds the agent under the role the roster names: the
    /// start keeps it.
    Keep,
    /// The stored mob holds the agent under another role than the roster
    /// names.
    ChangeRole,
    /// The start would refuse the agent.
    Refused,
    /// It cannot be told before the start.
    Unknown,
}

/// Why a start would do what [`LaunchChangeKind`] says. A closed vocabulary:
/// Core's verdict for the agent's declaration, Core's refusal or note of
/// it, or the cause that kept Core from deciding it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LaunchChangeReason {
    /// Core's verdict: the agent's member keeps its seat.
    Kept,
    /// Core's verdict: the agent is owed its seat.
    SeatOwed,
    /// Core's verdict: the agent is hosted on its first use.
    HostedOnFirstUse,
    /// Core's verdict: the agent awaits its held creation.
    AwaitHeldCreation,
    /// Core's verdict: the agent, never seated, awaits its host's
    /// preparation.
    PreparationPending,
    /// Core's verdict: the member is restamped with its declared runtime
    /// mode on its own session.
    RuntimeModeRestamp,
    /// Core's verdict: the member is restamped under its declared role on
    /// its own session.
    RoleMigrate,
    /// Core's verdict: the member moves to a fresh session under its
    /// declared role and runtime mode, since its session lives in memory
    /// only.
    RoleRotate,
    /// Core's verdict: the role move is held, since the launch declares no
    /// migration from the agent's role.
    RoleMigrationHeld,
    /// Core's verdict: a lifecycle operation of the member is in flight.
    LifecycleInFlight,
    /// Core's verdict: a worker member holds the name.
    NameHeldByWorker,
    /// Core's verdict: a host adopted the agent into its own management.
    HostAdopted,
    /// Core's verdict for a record that is the whole change: no roster
    /// declaration is given it.
    RecordOnly,
    /// Core's refusal: the roster declares the agent more than once.
    DuplicateDeclaration,
    /// Core's refusal: the name is a removed agent's.
    NameRemoved,
    /// Core's refusal: the name's record is one this build cannot read.
    NameUnreadable,
    /// The agent's record is its own row in the mob's identity store: the
    /// roster's listing of it changes nothing.
    OwnedByStore,
    /// The launch's first-boot row of the agent cannot be carried out. It
    /// contradicts Core's record of the agent, and the launch refuses the
    /// agent before Core is asked; or it resumes the agent on a session of
    /// its own that Core holds no durable copy of, and Core refuses the
    /// agent's seat on it.
    FirstBootRowRefused,
    /// The name is reserved for the runtime: it is never a member of the
    /// mob.
    ReservedName,
    /// Core gave no verdict for the agent's declaration.
    Undecided,
}

/// The role the stored mob holds an agent under, and the role the roster
/// names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct LaunchRole {
    /// The role of the agent's stored member or, with none seated, the role
    /// the session its seat would resume was last built under. Absent where
    /// the stored mob records neither, or the record did not read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stored: Option<String>,
    /// The role the roster names.
    pub requested: String,
}

/// Where an agent's session stands: a word, why, and a sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct LaunchSession {
    /// The word.
    pub state: LaunchSessionState,
    /// Why.
    pub reason: LaunchSessionReason,
    /// The reason, as a sentence.
    pub detail: String,
}

/// Where an agent's session stands, in a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LaunchSessionState {
    /// Core holds a durable copy of the session the agent would continue
    /// on.
    Resumable,
    /// The agent would start on a session with no history.
    Fresh,
    /// The session the agent was on cannot be continued.
    Unrestorable,
    /// It cannot be told before the start.
    UnknownUntilLaunch,
}

/// Why an agent's session stands where [`LaunchSessionState`] says. A
/// closed vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LaunchSessionReason {
    /// Core holds a durable copy of the agent's stored session.
    DurableCopyHeld,
    /// The agent's stored session was named by its seat and no build has
    /// created it yet: its first run creates it.
    SessionNeverBuilt,
    /// The stored mob records no session for the agent to continue on.
    NoStoredSession,
    /// The launch's first-boot row starts the agent on a fresh session.
    FirstBootFresh,
    /// The start moves the agent's member onto a fresh session.
    Rotation,
    /// A build created the agent's stored session, and Core holds no
    /// durable copy of it.
    DurableCopyMissing,
    /// Core holds the agent's member broken: it could not restore it.
    MemberBroken,
    /// The agent's member is bound to no session of this host.
    NoLocalSession,
    /// The agent's stored session could not be read.
    SessionNotRead,
    /// What the start would do with the agent is refused or unknown, so
    /// nothing is said of its session.
    NotDecided,
}

/// Core's records of one agent's stored life, as a preview read them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct StoredLife {
    /// The member Core's mob holds the agent's name seated for: its role,
    /// its session, and whether Core holds it broken. `None` when no member
    /// holds the name, and when Core's entry of the name did not read.
    pub(super) member: Option<StoredMember>,
    /// The session Core's entry of the name records as archived, while no
    /// member holds it. Read for an agent served from its own record, whose
    /// declaration Core's preview is not asked.
    pub(super) archived_session: Option<SessionId>,
    /// The session Core's preview observed the agent's seat would resume,
    /// with the role it was last built under.
    pub(super) resume: Option<StoredResume>,
    /// The launch's pending first-boot row of the agent starts its fresh
    /// life.
    pub(super) fresh_row: bool,
    /// How the stored mob's record of the agent holds the session the
    /// launch's pending first-boot row has the start resume the agent on.
    /// `None` when no pending row of the agent carries a resume.
    pub(super) row_session: Option<RowSession>,
}

/// How the stored mob's record of an agent holds the session the launch's
/// pending first-boot row has the start resume the agent on.
///
/// It tells what a start does with the agent where the session store holds
/// no durable copy of that session: Core lets go of a lost session it
/// archived for the agent and seats the agent on a fresh one, and it refuses
/// the agent's seat on any other lost session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowSession {
    /// The session is the one the stored mob archived for the agent: the
    /// row resumes the life the agent's seat would resume without it.
    Archived,
    /// The stored mob archived no session for the agent: the session is the
    /// row's alone.
    RowAlone,
    /// The record does not tell that the session is either: Core's entry of
    /// the agent did not read, or it archives another session than the row
    /// names.
    NotTold,
}

impl RowSession {
    /// How `entry`, Core's entry of an agent where it read, holds `session`,
    /// the session the agent's pending first-boot row resumes it on.
    pub(super) fn of(session: &SessionId, entry: Option<&CoreIdentityEntry>) -> Self {
        match entry.map(|entry| entry.archived_session.as_ref()) {
            Some(None) => Self::RowAlone,
            Some(Some(archived)) if archived == session => Self::Archived,
            Some(Some(_)) | None => Self::NotTold,
        }
    }
}

/// The member Core's mob holds a name seated for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StoredMember {
    pub(super) role: String,
    pub(super) session: Option<SessionId>,
    pub(super) broken: bool,
}

/// The session an agent's seat would resume, with the role it was last
/// built under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StoredResume {
    pub(super) session: SessionId,
    pub(super) last_built_under: Option<String>,
}

impl StoredResume {
    fn of(resume: &DeclaredIdentityResume) -> Self {
        Self {
            session: resume.session_id.clone(),
            last_built_under: resume
                .last_built_under
                .as_ref()
                .map(|role| role.as_str().to_owned()),
        }
    }
}

/// What Core answered the preview of one agent's declaration, or why Core
/// was not asked.
#[derive(Debug)]
pub(super) enum Decided {
    /// Core's preview of the declaration.
    Core(DeclaredIdentityPreview),
    /// The agent's record is its own row: the roster does not declare it.
    OwnedByStore,
    /// The launch refuses the agent before Core is asked.
    RefusedBeforeCore(LaunchChangeReason),
    /// Core was not asked, or gave no answer for the agent.
    NotAsked,
}

/// The word and the reason for what Core answered.
pub(super) fn change_of(
    decided: &Decided,
    stored: &StoredLife,
    requested: &str,
) -> (LaunchChangeKind, LaunchChangeReason) {
    use LaunchChangeKind as Kind;
    use LaunchChangeReason as Reason;
    use meerkat_mob::DeclaredEntryRefusal as Refusal;
    use meerkat_mob::DeclaredEntryVerdict as Verdict;
    let verdict = match decided {
        Decided::Core(DeclaredIdentityPreview::Verdict(verdict)) => *verdict,
        Decided::Core(DeclaredIdentityPreview::Refused(refusal)) => {
            return match refusal {
                Refusal::NameHeldByWorker => (Kind::Refused, Reason::NameHeldByWorker),
                Refusal::HostAdopted => (Kind::Refused, Reason::HostAdopted),
                Refusal::DuplicateDeclaration => (Kind::Refused, Reason::DuplicateDeclaration),
                Refusal::NameTombstoned => (Kind::Refused, Reason::NameRemoved),
                Refusal::NameUnreadable => (Kind::Refused, Reason::NameUnreadable),
                // A refusal a preview does not answer (a candidate's own,
                // which the preview answers with its verdict; a first-boot
                // request for an agent the roster does not declare, which
                // this launch never sends), or one this build does not
                // know: no verdict was given.
                _ => (Kind::Unknown, Reason::Undecided),
            };
        }
        Decided::Core(DeclaredIdentityPreview::Noted(
            meerkat_mob::DeclaredEntryNote::OwnedByStore,
        ))
        | Decided::OwnedByStore => return (Kind::Keep, Reason::OwnedByStore),
        Decided::RefusedBeforeCore(reason) => return (Kind::Refused, *reason),
        // A note or an answer this build does not know, an undecided
        // declaration, and an agent Core was not asked about.
        Decided::Core(_) | Decided::NotAsked => return (Kind::Unknown, Reason::Undecided),
    };
    match verdict {
        Verdict::Kept => (Kind::Keep, Reason::Kept),
        Verdict::RuntimeModeRestamp => (Kind::Keep, Reason::RuntimeModeRestamp),
        // An owed seat names no word by itself: it resumes the session Core
        // observed for it, under the role that session was built under or
        // moved from it by the migration the launch declares; with no
        // session to resume the start makes the agent.
        Verdict::SeatOwed => {
            let kind = match &stored.resume {
                None => Kind::Create,
                Some(resume)
                    if resume
                        .last_built_under
                        .as_deref()
                        .is_some_and(|role| role != requested) =>
                {
                    Kind::ChangeRole
                }
                Some(_) => Kind::Keep,
            };
            (kind, Reason::SeatOwed)
        }
        Verdict::HostedOnFirstUse => (Kind::Create, Reason::HostedOnFirstUse),
        Verdict::AwaitHeldCreation => (Kind::Create, Reason::AwaitHeldCreation),
        Verdict::PreparationPending => (Kind::Create, Reason::PreparationPending),
        Verdict::RoleMigrate => (Kind::ChangeRole, Reason::RoleMigrate),
        // A rotation moves the member to a fresh session: for a role move,
        // and for a change of runtime mode alone, which keeps the role, of
        // a member whose session lives in memory only. The role Core seats
        // the member under tells which.
        Verdict::RoleRotate => {
            let kind = match &stored.member {
                Some(member) if member.role == requested => Kind::Keep,
                Some(_) => Kind::ChangeRole,
                // Core's entry of the name did not read.
                None => Kind::Unknown,
            };
            (kind, Reason::RoleRotate)
        }
        Verdict::RoleMigrationHeld => (Kind::ChangeRole, Reason::RoleMigrationHeld),
        Verdict::LifecycleInFlight => (Kind::Unknown, Reason::LifecycleInFlight),
        Verdict::NameHeldByWorker => (Kind::Refused, Reason::NameHeldByWorker),
        Verdict::HostAdopted => (Kind::Refused, Reason::HostAdopted),
        Verdict::RecordOnly => (Kind::Unknown, Reason::RecordOnly),
    }
}

/// The role the stored mob holds the agent under: its seated member's, or
/// the one the session its seat would resume was last built under.
pub(super) fn stored_role(stored: &StoredLife) -> Option<String> {
    stored
        .member
        .as_ref()
        .map(|member| member.role.clone())
        .or_else(|| {
            stored
                .resume
                .as_ref()
                .and_then(|resume| resume.last_built_under.clone())
        })
}

/// The session a start would have an agent on, as far as Core's records
/// tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NextSession {
    /// The agent continues on this stored session when Core still holds it:
    /// its standing is read.
    Stored(SessionId),
    /// The standing is told by the records alone.
    Told(LaunchSessionState, LaunchSessionReason),
}

/// The session a start would have the agent on, for what Core answered
/// (`reason`) and Core's records of the agent (`stored`).
pub(super) fn next_session(reason: LaunchChangeReason, stored: &StoredLife) -> NextSession {
    use LaunchChangeReason as Reason;
    use LaunchSessionReason as Why;
    use LaunchSessionState as State;
    let fresh = |why| NextSession::Told(State::Fresh, why);
    let unknown = |why| NextSession::Told(State::UnknownUntilLaunch, why);
    // The session of the member Core holds seated for the agent.
    let seated = || match &stored.member {
        Some(member) if member.broken => NextSession::Told(State::Unrestorable, Why::MemberBroken),
        Some(StoredMember {
            session: Some(session),
            ..
        }) => NextSession::Stored(session.clone()),
        Some(_) => unknown(Why::NoLocalSession),
        None => unknown(Why::SessionNotRead),
    };
    match reason {
        // The member keeps its seat and its session, unless the launch's
        // first-boot row starts its fresh life.
        Reason::Kept | Reason::RuntimeModeRestamp | Reason::RoleMigrate => {
            if stored.fresh_row {
                fresh(Why::FirstBootFresh)
            } else {
                seated()
            }
        }
        // A held role move keeps the member on its session, and keeps an
        // agent no member holds off the session its seat would resume.
        Reason::RoleMigrationHeld => {
            if stored.member.is_some() {
                if stored.fresh_row {
                    fresh(Why::FirstBootFresh)
                } else {
                    seated()
                }
            } else {
                match &stored.resume {
                    Some(resume) => NextSession::Stored(resume.session.clone()),
                    None => unknown(Why::SessionNotRead),
                }
            }
        }
        Reason::RoleRotate => fresh(Why::Rotation),
        // An owed seat resumes the session Core observed for it, or is a
        // fresh one.
        Reason::SeatOwed => match &stored.resume {
            Some(resume) => NextSession::Stored(resume.session.clone()),
            None if stored.fresh_row => fresh(Why::FirstBootFresh),
            None => fresh(Why::NoStoredSession),
        },
        // An agent never seated starts on a session of its own.
        Reason::AwaitHeldCreation | Reason::PreparationPending => fresh(Why::NoStoredSession),
        // Its host creates its member, on a session this host does not
        // hold.
        Reason::HostedOnFirstUse => unknown(Why::NoLocalSession),
        // An agent served from its own record: its seated member's session,
        // or the one its entry records as archived.
        Reason::OwnedByStore => {
            if stored.member.is_some() {
                seated()
            } else {
                match &stored.archived_session {
                    Some(session) => NextSession::Stored(session.clone()),
                    None => fresh(Why::NoStoredSession),
                }
            }
        }
        Reason::LifecycleInFlight
        | Reason::NameHeldByWorker
        | Reason::HostAdopted
        | Reason::RecordOnly
        | Reason::DuplicateDeclaration
        | Reason::NameRemoved
        | Reason::NameUnreadable
        | Reason::FirstBootRowRefused
        | Reason::ReservedName
        | Reason::Undecided => unknown(Why::NotDecided),
    }
}

/// The word and the reason for a stored session whose standing Core
/// answered, or could not.
pub(super) fn standing_of(
    standing: Option<StoredSessionStanding>,
) -> (LaunchSessionState, LaunchSessionReason) {
    use LaunchSessionReason as Why;
    use LaunchSessionState as State;
    match standing {
        Some(StoredSessionStanding::Held) => (State::Resumable, Why::DurableCopyHeld),
        Some(StoredSessionStanding::Unborn) => (State::Fresh, Why::SessionNeverBuilt),
        Some(StoredSessionStanding::Absent) => (State::Unrestorable, Why::DurableCopyMissing),
        // A read that failed.
        None => (State::UnknownUntilLaunch, Why::SessionNotRead),
    }
}

/// The sentence of an owed seat: the agent comes back on the session the
/// stored mob holds for it (`kind` keeps the role, or changes it from
/// `from`), or the start makes it.
///
/// The sentence names that session as the one the agent is seated on only
/// as far as `session`, the entry's own session word, says it can be
/// continued. A session that cannot be continued is here the one the stored
/// mob archived for the agent: Core lets it go and seats the agent on a
/// fresh one, with the notice that its history is unavailable (the declared
/// migration then has no session to move). A lost session that is a pending
/// first-boot row's alone has another end, and is no owed seat's sentence:
/// [`lost_row_session`] answers it before this one is written. Where the
/// session's standing did not read, the sentence says what the start does if
/// the store still holds it, and no more.
fn owed_seat_detail(
    kind: LaunchChangeKind,
    session: LaunchSessionState,
    from: &str,
    requested: &str,
) -> String {
    use LaunchSessionState as State;
    // What the stored mob holds, what the start does with the agent, and the
    // migration a role change moves the session by.
    let (held, seats, by_migration) = match kind {
        LaunchChangeKind::Keep => (
            "The stored mob holds a session of the agent's earlier life and no member for it"
                .to_owned(),
            "the start seats the agent again".to_owned(),
            "",
        ),
        LaunchChangeKind::ChangeRole => (
            format!(
                "The stored mob holds a session of the agent's earlier life under the role \
                 {from} and no member for it"
            ),
            format!("the start seats the agent under the role {requested}"),
            ", by the migration the launch declares,",
        ),
        _ => {
            return "The stored mob holds no member of the agent and no session for it to \
                    continue on: the start seats it on a fresh session."
                .to_owned();
        }
    };
    match session {
        // Held, or named by its seat and not built yet.
        State::Resumable | State::Fresh => {
            format!("{held}: {seats}{by_migration} on that session.")
        }
        State::Unrestorable => format!(
            "{held}, and that session cannot be continued: {seats} on a fresh session, with \
             the notice that its history is unavailable."
        ),
        State::UnknownUntilLaunch => format!(
            "{held}: {seats}{by_migration} on that session if the session store still holds \
             it; what it does otherwise is known at the start."
        ),
    }
}

/// The sentence of a change. `session` is the entry's own session word,
/// which the sentence of an owed seat follows ([`owed_seat_detail`]).
fn change_detail(
    reason: LaunchChangeReason,
    kind: LaunchChangeKind,
    session: LaunchSessionState,
    stored: Option<&str>,
    requested: &str,
) -> String {
    use LaunchChangeReason as Reason;
    let from = stored.unwrap_or("another role");
    match reason {
        Reason::Kept => format!(
            "The stored mob seats the agent under the role {requested}: the start keeps it."
        ),
        Reason::SeatOwed => owed_seat_detail(kind, session, from, requested),
        Reason::HostedOnFirstUse => {
            "The stored mob holds no member of the agent, which is placed on another host or \
             bound to an external runtime: its host creates it on its first use."
                .to_owned()
        }
        Reason::AwaitHeldCreation => {
            "The agent was never created and the host holds its creation: it is created when \
             the host completes it."
                .to_owned()
        }
        Reason::PreparationPending => {
            "The agent was never seated and awaits its host's preparation: it is seated when \
             the host settles it."
                .to_owned()
        }
        Reason::RuntimeModeRestamp => format!(
            "The stored mob seats the agent under the role {requested} in another runtime mode: \
             the start keeps it on its session and restamps the mode."
        ),
        Reason::RoleMigrate => format!(
            "The stored mob seats the agent under the role {from}, and the launch declares the \
             migration: the start moves it to the role {requested} on its own session."
        ),
        Reason::RoleRotate => match kind {
            LaunchChangeKind::Keep => format!(
                "The stored mob seats the agent under the role {requested} in another runtime \
                 mode, and its session lives in memory only: the start keeps the agent and \
                 moves it to a fresh session."
            ),
            LaunchChangeKind::ChangeRole => format!(
                "The stored mob seats the agent under the role {from}, and its session lives \
                 in memory only: the start moves it to the role {requested} on a fresh session."
            ),
            _ => "The start moves the agent's member to a fresh session; the role the stored \
                  mob seats it under could not be read."
                .to_owned(),
        },
        Reason::RoleMigrationHeld => format!(
            "The stored mob holds the agent under the role {from}, the roster names the role \
             {requested}, and the launch declares no migration from {from}: the start holds \
             the agent until a launch declares the migration or restores the role."
        ),
        Reason::LifecycleInFlight => {
            "A spawn, wake, retirement or removal of the agent's member is in flight: the start \
             decides the agent once it has ended."
                .to_owned()
        }
        Reason::NameHeldByWorker => {
            "A member that is no long-term agent holds the name: the start refuses the agent."
                .to_owned()
        }
        Reason::HostAdopted => {
            "A host adopted the agent into its own management: the roster does not drive it."
                .to_owned()
        }
        Reason::RecordOnly => {
            "The agent's record is the whole change: no start acts on its member.".to_owned()
        }
        Reason::DuplicateDeclaration => {
            "The roster lists the agent more than once: the start refuses it.".to_owned()
        }
        Reason::NameRemoved => {
            "The name is a removed agent's: it is never an agent again.".to_owned()
        }
        Reason::NameUnreadable => {
            "The mob's record of the name is one this build cannot read: nothing acts on it."
                .to_owned()
        }
        Reason::OwnedByStore => {
            "The agent is served from its own record in the mob's identity store, not from the \
             roster: the start leaves it as that record has it."
                .to_owned()
        }
        Reason::FirstBootRowRefused => {
            "The launch's first-boot row of the agent contradicts the stored mob's record of \
             it: the start refuses the agent."
                .to_owned()
        }
        Reason::ReservedName => {
            "The name is reserved for the runtime: it is never a member of the mob.".to_owned()
        }
        Reason::Undecided => {
            "The stored mob gave no verdict for the agent: what the start does with it is \
             known at the start."
                .to_owned()
        }
    }
}

/// The sentence of a session's standing.
fn session_detail(reason: LaunchSessionReason) -> &'static str {
    use LaunchSessionReason as Why;
    match reason {
        Why::DurableCopyHeld => {
            "The session store holds a durable copy of the agent's stored session."
        }
        Why::SessionNeverBuilt => {
            "The agent's stored session was named by its seat and never built: its first run \
             creates it."
        }
        Why::NoStoredSession => "The stored mob records no session for the agent to continue on.",
        Why::FirstBootFresh => "The launch's first-boot row starts the agent on a fresh session.",
        Why::Rotation => "The start moves the agent's member to a fresh session.",
        Why::DurableCopyMissing => {
            "The agent's stored session was built, and the session store holds no durable copy \
             of it."
        }
        Why::MemberBroken => {
            "The stored mob holds the agent's member broken: its session could not be restored."
        }
        Why::NoLocalSession => "The agent's member is bound to no session of this host.",
        Why::SessionNotRead => "The agent's stored session could not be read.",
        Why::NotDecided => {
            "What the start does with the agent is refused or unknown, so nothing is said of \
             its session."
        }
    }
}

/// The word, the reason and the sentence of an agent whose owed seat its
/// pending first-boot row decides, and not Core's verdict alone: `reason`
/// owes the agent its seat on the session the row has the start resume it
/// on, and `state` says that session cannot be continued (the session store
/// holds no durable copy of it). `None` for every other agent, and for a
/// row's session the stored mob archived for the agent, which Core lets go
/// as it does without the row ([`owed_seat_detail`]).
///
/// The start asks Core for the agent's seat on that session. Core seats an
/// agent on a fresh session in place of a lost one only where it archived
/// the lost session for the agent. It refuses the seat on a session that is
/// the row's alone, and the launch answers that refusal as the row's, for
/// good ([`IdentityRuntimeError::FirstBootRowRefused`]): no fresh life is
/// started for the agent. Where the stored mob's record does not tell which
/// of the two the session is, neither end is promised.
fn lost_row_session(
    reason: LaunchChangeReason,
    state: LaunchSessionState,
    stored: &StoredLife,
) -> Option<(LaunchChangeKind, LaunchChangeReason, &'static str)> {
    if reason != LaunchChangeReason::SeatOwed || state != LaunchSessionState::Unrestorable {
        return None;
    }
    match stored.row_session? {
        RowSession::Archived => None,
        RowSession::RowAlone => Some((
            LaunchChangeKind::Refused,
            LaunchChangeReason::FirstBootRowRefused,
            "The launch's pending first-boot row resumes the agent on a session the session \
             store holds no durable copy of, and the stored mob archived no session for the \
             agent: the start refuses the agent and starts no fresh life for it.",
        )),
        RowSession::NotTold => Some((
            LaunchChangeKind::Unknown,
            LaunchChangeReason::SeatOwed,
            "The launch's pending first-boot row resumes the agent on a session the session \
             store holds no durable copy of. The start seats the agent on a fresh session only \
             if that session is the one the stored mob archived for the agent, and the stored \
             mob's record of the agent does not tell that it is: what the start does with the \
             agent is known at the start.",
        )),
    }
}

/// The preview's entry of `spec`'s agent, for what Core answered and Core's
/// records of it. `standing` is where the session it would continue on
/// stands, when the caller read it.
///
/// The word and the reason are Core's verdict, named by [`change_of`], but
/// for an owed seat on a pending first-boot row's own session that cannot be
/// continued: that agent's entry is the row's ([`lost_row_session`]), and
/// nothing is said of its session.
pub(super) fn entry_of(
    spec: &DurableAgentSpec,
    decided: &Decided,
    stored: &StoredLife,
    standing: Option<StoredSessionStanding>,
) -> LaunchPreviewEntry {
    let requested = spec.profile.as_str();
    let (kind, reason) = change_of(decided, stored, requested);
    let stored_role = stored_role(stored);
    let (state, why) = match next_session(reason, stored) {
        NextSession::Told(state, why) => (state, why),
        NextSession::Stored(_) => standing_of(standing),
    };
    let (change, state, why) = match lost_row_session(reason, state, stored) {
        Some((kind, reason, detail)) => (
            LaunchChange {
                kind,
                reason,
                detail: detail.to_owned(),
            },
            LaunchSessionState::UnknownUntilLaunch,
            LaunchSessionReason::NotDecided,
        ),
        None => (
            LaunchChange {
                kind,
                reason,
                detail: change_detail(reason, kind, state, stored_role.as_deref(), requested),
            },
            state,
            why,
        ),
    };
    LaunchPreviewEntry {
        name: spec.identity.clone(),
        change,
        role: LaunchRole {
            stored: stored_role,
            requested: requested.to_owned(),
        },
        session: LaunchSession {
            state,
            reason: why,
            detail: session_detail(why).to_owned(),
        },
    }
}

impl IdentityRuntime {
    /// What the next start of the mob would do with each agent this launch
    /// registered, read without starting anything. It promises nothing
    /// about a later start, and it names the listed agents only: a stored
    /// agent the roster no longer lists is not in it.
    ///
    /// For each agent: whether the start would create it, keep it or change
    /// its role (or refuse it, or cannot tell), by Core's own verdict for
    /// the agent's declaration over the stored mob
    /// ([`SessionBridge::preview_declared_roster`]); and where its session
    /// stands (resumable, fresh, unrestorable, or unknown until the start),
    /// by Core's records. A mob that reads stopped is previewed as after
    /// its resume and stays stopped.
    ///
    /// A read. Nothing is declared, seated, moved, journaled or woken, no
    /// build is composed and no host callback runs, no first-boot row is
    /// carried out or settled, and no registration changes. It answers on
    /// every launch, a candidate included, and whatever the mob's phase.
    /// The one thing it may move is in this process alone: a launch that
    /// has not read its first-boot manifest yet reads it here, as its
    /// roster pass would, and its bootstrap status then lists the
    /// manifest's pending rows.
    ///
    /// `Err` only when the launch's first-boot manifest cannot be read:
    /// which agents it covers is then unknown.
    pub async fn launch_preview(&self) -> Result<LaunchPreview, IdentityRuntimeError> {
        self.launch_preview_of(&|_| true).await
    }

    /// [`Self::launch_preview`] of the registered agents `shown` answers
    /// true for, each asked as its registered record reads it. Nothing is
    /// read of any other agent and Core is asked of none of them, so the
    /// answer is the one a launch that registered the shown agents alone
    /// would give. A surface whose caller may view some agents only passes
    /// that caller's view here.
    pub(crate) async fn launch_preview_of(
        &self,
        shown: &(dyn Fn(&DurableAgentSpec) -> bool + Send + Sync),
    ) -> Result<LaunchPreview, IdentityRuntimeError> {
        // The agents this launch registered, with whether each one's record
        // is its own row. The table is in name order.
        let registered: Vec<(DurableAgentSpec, bool)> = self
            .entries
            .read()
            .await
            .values()
            .filter(|entry| shown(&entry.spec))
            .map(|entry| (entry.spec.clone(), entry.created))
            .collect();
        let Some(bridge) = self.bridge.clone() else {
            // No Core mob to ask: nothing is decided.
            return Ok(LaunchPreview {
                identities: registered
                    .iter()
                    .map(|(spec, _)| {
                        entry_of(spec, &Decided::NotAsked, &StoredLife::default(), None)
                    })
                    .collect(),
            });
        };

        // The launch's pending first-boot rows, as a declaration carries
        // them. Nothing is settled.
        self.load_first_boot_manifest().await?;
        let rows = self.pending_first_boot_rows_snapshot();
        let rows_listed = registered
            .iter()
            .any(|(spec, created)| !created && rows.contains_key(&spec.identity));
        // Core's member history tells a listed row's state, as it does for
        // a declaration: read only when a row is listed.
        let history = if rows_listed {
            match bridge.member_binding_history().await {
                Ok(history) => Some(history),
                Err(error) => {
                    tracing::debug!(
                        %error,
                        "the launch preview could not read Core's member history: an agent \
                         with a pending first-boot row reads unknown"
                    );
                    None
                }
            }
        } else {
            None
        };

        let mut requests: BTreeMap<AgentIdentity, meerkat_mob::FirstBootRequest> = BTreeMap::new();
        let mut before_core: BTreeMap<AgentIdentity, Decided> = BTreeMap::new();
        let mut declared = Vec::new();
        let held_pass = self.held_create_pass();
        for (spec, created) in &registered {
            let identity = &spec.identity;
            if *created {
                before_core.insert(identity.clone(), Decided::OwnedByStore);
                continue;
            }
            if refuse_runtime_plane_creation(identity).is_err() {
                before_core.insert(
                    identity.clone(),
                    Decided::RefusedBeforeCore(LaunchChangeReason::ReservedName),
                );
                continue;
            }
            if let Some(row) = rows.get(identity) {
                // A row whose state Core's history could not tell: the
                // agent's declaration is not asked.
                let Some(history) = history.as_ref() else {
                    before_core.insert(identity.clone(), Decided::NotAsked);
                    continue;
                };
                match first_boot_row_carry(identity, row, history) {
                    FirstBootRowCarry::Request(request) => {
                        requests.insert(identity.clone(), request);
                    }
                    // Carried out already, and nothing to carry: a
                    // declaration settles the row, a preview leaves it.
                    FirstBootRowCarry::Settled => {}
                    FirstBootRowCarry::Refused(_) => {
                        before_core.insert(
                            identity.clone(),
                            Decided::RefusedBeforeCore(LaunchChangeReason::FirstBootRowRefused),
                        );
                        continue;
                    }
                }
            }
            let held = self.host_holds(identity)
                || held_pass.as_ref().is_some_and(|pass| pass.covers(identity));
            declared.push(DeclaredIdentity::facts_only(spec.clone()).with_held_creation(held));
        }

        // Core's preview of the roster's declarations. A partial roster: the
        // preview decides the listed agents only, and nothing is unlisted.
        let mut roster = DeclaredRosterRequest::partial(declared);
        for (identity, request) in &requests {
            roster = roster.with_first_boot_request(identity.clone(), request.clone());
        }
        let (mut previews, resumes) = match bridge.preview_declared_roster(roster).await {
            Ok(answer) => (answer.identities, answer.resumes),
            Err(error) => {
                tracing::debug!(
                    %error,
                    "Core gave no preview of the launch's roster: every agent it would decide \
                     reads unknown"
                );
                (BTreeMap::new(), BTreeMap::new())
            }
        };

        let mut identities = Vec::with_capacity(registered.len());
        for (spec, _) in &registered {
            let identity = &spec.identity;
            let decided = match before_core.remove(identity) {
                Some(decided) => decided,
                None => previews
                    .remove(identity)
                    .map_or(Decided::NotAsked, Decided::Core),
            };
            let stored = stored_life(
                bridge.as_ref(),
                identity,
                resumes.get(identity),
                requests.get(identity),
            )
            .await;
            let (_, reason) = change_of(&decided, &stored, spec.profile.as_str());
            let standing = match next_session(reason, &stored) {
                NextSession::Stored(session) => {
                    match bridge.stored_session_standing(&session).await {
                        Ok(standing) => Some(standing),
                        Err(error) => {
                            tracing::debug!(
                                %identity,
                                %error,
                                "the launch preview could not read where the agent's stored \
                                 session stands"
                            );
                            None
                        }
                    }
                }
                NextSession::Told(..) => None,
            };
            identities.push(entry_of(spec, &decided, &stored, standing));
        }
        Ok(LaunchPreview { identities })
    }
}

/// Core's records of `identity`'s stored life: its entry in Core's mob (the
/// machine state the mob's actor published), the session Core's preview
/// observed its seat would resume, and what its pending first-boot row asks
/// (`request`, as a declaration carries the row): its fresh life, or a
/// resume, whose session is read against the one the entry records as
/// archived. An entry that did not read tells nothing of that session: it
/// is never read as an entry that archives none.
pub(super) async fn stored_life(
    bridge: &dyn SessionBridge,
    identity: &AgentIdentity,
    resume: Option<&DeclaredIdentityResume>,
    request: Option<&meerkat_mob::FirstBootRequest>,
) -> StoredLife {
    let entry: Option<CoreIdentityEntry> = match bridge.identity_entry(identity).await {
        Ok(entry) => Some(entry),
        Err(error) => {
            tracing::debug!(
                %identity,
                %error,
                "the launch preview could not read Core's entry of the agent"
            );
            None
        }
    };
    let member = entry
        .as_ref()
        .and_then(|entry| entry.member.as_ref())
        .map(|member| StoredMember {
            role: member.profile.as_str().to_owned(),
            session: member.session_id.clone(),
            broken: member.broken.is_some(),
        });
    let row_session = match request {
        Some(meerkat_mob::FirstBootRequest::Resume { session_id }) => {
            Some(RowSession::of(session_id, entry.as_ref()))
        }
        _ => None,
    };
    StoredLife {
        member,
        archived_session: entry.and_then(|entry| entry.archived_session),
        resume: resume.map(StoredResume::of),
        fresh_row: matches!(request, Some(meerkat_mob::FirstBootRequest::Fresh)),
        row_session,
    }
}
