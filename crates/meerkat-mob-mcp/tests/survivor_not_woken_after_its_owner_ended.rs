//! A member whose operation owner ended is woken by nothing until its host
//! releases it from that owner: not by a message from a peer, not by a
//! keyed send, not by a fired schedule's send, not by a wake after its live
//! session went away, and not by a resume of its mob.
//!
//! The member (the survivor) is seated in a mob its host created, through
//! `MobHandle::spawn_spec_with_generated_owner_context` (the function the
//! member spawn tools end in), under the session of the seating member, so
//! its dispatches report to the seating member's operation registry. The
//! seating member is then retired through `MobMcpState::mob_retire`, and a
//! send to the survivor is refused (`operation owner is retired`). Every
//! row starts there.
//!
//! - The peer row: the host is shut down and started again over the same
//!   stores. A third member, wired to the survivor, sends it a message
//!   through its own comms runtime. The message is refused as
//!   `host_preparation_pending`, the model is asked nothing for it, and
//!   after the host's release of the survivor the next message from the
//!   peer is delivered once.
//! - The keyed row: after the same start, a keyed send to the survivor
//!   (`MobMcpState::mob_member_send_keyed`) is accepted with a pending
//!   receipt and held: the model is asked nothing for it. After the host's
//!   release it is delivered once. The second lifetime's delivery owner is
//!   armed by the row over an inbox of its own, because the first
//!   lifetime's owner is detached and still holds the fixture's inbox, and
//!   a second arming on one inbox is refused.
//! - The schedule row: after the same start, the send a fired schedule
//!   makes into the survivor
//!   (`MobMcpState::mob_member_send_with_external_identity`, called by the
//!   mob schedule host's `member_send`: a sender that is no member, with a
//!   delivery identity of its own) is refused as a member whose operation
//!   owner ended and the model is asked nothing.
//! - The teardown row: with no restart, the survivor's live session is
//!   discarded (`PersistentSessionService::discard_live_session`; the row
//!   reads that no live registration is left), and a send then has to wake
//!   it. The send is refused as a member whose operation owner ended and
//!   the model is asked nothing.
//! - The resume rows: with no restart, the survivor's mob is stopped and
//!   resumed (`MobMcpState::mob_stop`, `MobMcpState::mob_resume`), once
//!   with the survivor's session still live in the host's process and once
//!   with it discarded between the stop and the resume, so that the resume
//!   finds it not running (each row reads the live registration: present
//!   before the send in the first, gone after the discard in the second).
//!   A send after the resume is refused as a member whose operation owner
//!   ended and the model is asked nothing.
//! - The load row: the host is started so that it loads no mob until one
//!   is addressed, and the row stages the survivor's stored session made
//!   live outside the mob before that
//!   (`meerkat::surface::materialize_session`), with no turn run on it. The
//!   load of the mob that follows finds the session live: it answers,
//!   another member of the mob is served, and a send to the survivor
//!   through the mob is refused as a member whose operation owner ended
//!   and the model is asked nothing for it.
//! - The input row: with no restart, the survivor's live session is
//!   discarded and an input through the host's human input seam
//!   (`MobHandle::submit_host_human_input_for_identity_bounded`) then has
//!   to wake it. The input is refused as a member whose operation owner
//!   ended, as any other wake is, and the model is asked nothing.
//! - The live row: with no restart the survivor is still live when its
//!   operation owner ends. A peer's message needs no wake and no dispatch
//!   to reach a live session, and it is delivered. A person's input through
//!   the host's human input seam
//!   (`MobHandle::submit_host_human_input_for_identity_bounded`, which
//!   submits a work command to the mob's actor) is still taken by the live
//!   member, while the same work through the member send is refused. This
//!   row releases nothing.
//!
//! Every other row then releases the survivor through
//! `MobMcpState::mob_release_member_reporting`, which answers `Released`,
//! and asserts that the work it expects after the release is done once,
//! with the work the survivor did before its owner ended in the request,
//! and that the refused work reached the model in no request.
//!
//! The host is `CouncilFixture::new`: a `MobMcpState` over a persistent
//! session service that supplies its own runtime, with a scripted model.
//! The restart is `CouncilFixture::restart_cold_with`: a clean shutdown,
//! with the runtime store kept as the same in-memory object.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat_client::LlmRequest;
use meerkat_contracts::WireContinuationStatus;
use meerkat_core::agent::CommsRuntime as CoreCommsRuntime;
use meerkat_core::comms::{CommsCommand, PeerRoute, PeerWakeRefusal, SendError};
use meerkat_core::{ContentInput, HandlingMode, SessionId};
use meerkat_mob::{
    AgentIdentity, MobDefinition, MobError, MobId, MobRuntimeMode, PeerTarget, ProfileBinding,
    ProfileName, SpawnMemberSpec,
};
use meerkat_mob_mcp::MobMcpState;
use support::{CouncilFixture, FixtureContinuations, ScriptedTurn};

/// The profile every member is seated under.
const ROLE: &str = "participant";
/// The member the survivor is seated under, which is then retired.
const SEATING: &str = "seating";
/// The member seated under the seating member's session.
const SURVIVOR: &str = "survivor";
/// A member the host seated, wired to the survivor.
const PEER: &str = "peer";
/// What every work mark starts with.
const WORK: &str = "QUAL-WORK-";
/// What every reply mark starts with.
const DONE: &str = "QUAL-DONE-";
/// Work the survivor does before the seating member is retired.
const WORK_A: &str = "QUAL-WORK-A";
/// The send refused after the seating member is retired.
const WORK_B: &str = "QUAL-WORK-B";
/// The released text of the refusal.
const REFUSAL: &str = "operation owner is retired";

type PersistentService = meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>;

/// The bound of every wait on a verb or a send.
fn bound() -> Duration {
    Duration::from_mins(1)
}

/// How long a row waits for work it expects done to reach the model.
fn served_wait() -> Duration {
    Duration::from_secs(30)
}

/// How long a row gives refused or held work, in which it must not reach
/// the model.
fn held_wait() -> Duration {
    Duration::from_millis(750)
}

/// The text of every model request, in order, over both lifetimes of a host.
type Requests = Arc<Mutex<Vec<String>>>;

/// The reply to a request: the reply mark of the latest work it holds.
fn reply_for(text: &str) -> String {
    let tag = text.rfind(WORK).map_or("P", |at| {
        let tag = &text[at + WORK.len()..];
        let end = tag
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(tag.len());
        &tag[..end]
    });
    format!("{DONE}{tag}")
}

/// A model that records each request and answers with the mark of the
/// latest work the request holds.
fn script(requests: Requests) -> impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static {
    move |request: &LlmRequest| {
        let text = format!("{:?}", request.messages);
        let reply = reply_for(&text);
        requests.lock().expect("the requests lock").push(text);
        ScriptedTurn::Text(reply)
    }
}

/// The stored messages of `session`, when the session service reads it.
async fn stored_text(service: &PersistentService, session: &SessionId) -> Option<String> {
    <PersistentService as meerkat_mob::MobSessionService>::load_persisted_session(service, session)
        .await
        .ok()
        .flatten()
        .map(|stored| format!("{:?}", stored.messages()))
}

/// How one send or input to a member was answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SendKind {
    Admitted,
    /// Refused with the typed refusal of a member whose operation owner
    /// ended.
    OwnerEnded,
    /// Refused with any other error.
    Refused,
    /// No answer within the bound.
    NoAnswer,
}

/// How a send or an input was answered, with `taken` as the word for an
/// admitted one.
fn answer_kind<T>(
    answered: Result<Result<T, MobError>, tokio::time::error::Elapsed>,
    taken: &str,
) -> (String, SendKind) {
    match answered {
        Ok(Ok(_)) => (taken.to_string(), SendKind::Admitted),
        Ok(Err(error)) => {
            let kind = match error.without_shared_lifecycle_wrapper() {
                MobError::MemberOperationOwnerEnded => SendKind::OwnerEnded,
                _ => SendKind::Refused,
            };
            (format!("refused ({error})"), kind)
        }
        Err(_) => ("no answer within the bound".to_string(), SendKind::NoAnswer),
    }
}

/// What one send of work to a member answered, and what the model was asked
/// for it.
struct SendRead {
    answer: String,
    kind: SendKind,
    /// The model requests that hold the work, and whether one of them holds
    /// work A, which the survivor did before its operation owner ended.
    requests: usize,
    with_a: bool,
}

impl SendRead {
    fn admitted(&self) -> bool {
        self.kind == SendKind::Admitted
    }

    /// The send was refused with the typed refusal of a member whose
    /// operation owner ended.
    fn owner_ended(&self) -> bool {
        self.kind == SendKind::OwnerEnded
    }
}

/// A host whose mob holds the survivor after its seating member's
/// retirement, and a peer wired to the survivor.
struct Host {
    fixture: CouncilFixture,
    mob: MobId,
    requests: Requests,
}

impl Host {
    /// The seating member and the peer are seated by the host; the seating
    /// member seated the survivor under its own session; the peer and the
    /// survivor are wired; the survivor did work A; the seating member was
    /// retired, and a send of work B to the survivor was refused.
    async fn between() -> Self {
        let requests = Requests::default();
        let fixture = CouncilFixture::new(script(Arc::clone(&requests)));
        let mob = fixture.source_mob_id();
        let mut profile = support::participant_profile(ROLE);
        profile.external_addressable = true;
        let mut definition = MobDefinition::explicit(mob.clone());
        definition.profiles.insert(
            ProfileName::from(ROLE),
            ProfileBinding::Inline(Box::new(profile)),
        );
        fixture
            .seed_source_mob_from(definition, &[SEATING, PEER])
            .await;
        let host = Self {
            fixture,
            mob,
            requests,
        };
        host.done(SEATING, "QUAL-WORK-P").await;

        let owner = host.session_of(SEATING).await;
        let handle = host.state().handle_for(&host.mob).await;
        let handle = handle.expect("setup: the mob is hosted");
        let mut spec = SpawnMemberSpec::new(ROLE, SURVIVOR);
        spec.runtime_mode = Some(MobRuntimeMode::TurnDriven);
        let spawning = handle.spawn_spec_with_generated_owner_context(spec, owner);
        tokio::time::timeout(bound(), spawning)
            .await
            .expect("setup: the spawn answers within the bound")
            .expect("setup: the survivor is seated under its seating member's session");
        let wiring = host.state().mob_wire(
            &host.mob,
            AgentIdentity::from(PEER),
            PeerTarget::Local(AgentIdentity::from(SURVIVOR)),
        );
        tokio::time::timeout(bound(), wiring)
            .await
            .expect("setup: the wiring answers within the bound")
            .expect("setup: the peer and the survivor are wired");
        host.done(SURVIVOR, WORK_A).await;

        let retiring = host
            .state()
            .mob_retire(&host.mob, AgentIdentity::from(SEATING));
        let retired = tokio::time::timeout(bound(), retiring)
            .await
            .expect("setup: the retire of the seating member answers within the bound");
        assert!(
            retired.is_ok(),
            "setup: the seating member is retired: {:?}",
            retired.err()
        );
        let refused = host.send(SURVIVOR, WORK_B).await;
        assert!(
            !refused.admitted() && refused.answer.contains(REFUSAL),
            "setup: the survivor is not refused for its retired operation owner: work B was {}",
            refused.answer
        );
        host
    }

    fn state(&self) -> &Arc<MobMcpState> {
        &self.fixture.state
    }

    /// Whether the session service holds a live registration of `session`.
    async fn live(&self, session: &SessionId) -> String {
        meerkat_mob::MobSessionService::live_session_actor_registered(
            self.fixture.service.as_ref(),
            session,
        )
        .await
        .map_or_else(|error| format!("error ({error})"), |live| live.to_string())
    }

    /// The session `member` is bound to.
    async fn session_of(&self, member: &str) -> SessionId {
        let member = AgentIdentity::from(member);
        let resolving = self
            .state()
            .mob_resolve_bridge_session_id(&self.mob, &member);
        resolving
            .await
            .expect("setup: resolve the member's session")
            .expect("setup: the member is bound to a session")
    }

    /// One send of `work` to `member` through `MobMcpState::mob_member_send`,
    /// read with its typed answer. An admitted send is given the time to
    /// reach the model; then every send is given a moment, in which refused
    /// work must not reach it and a second request for admitted work would
    /// show.
    async fn send(&self, member: &str, work: &str) -> SendRead {
        let identity = AgentIdentity::from(member);
        let content = ContentInput::Text(work.to_string());
        let sending =
            self.state()
                .mob_member_send(&self.mob, identity, content, HandlingMode::Queue, None);
        let (answer, kind) = answer_kind(tokio::time::timeout(bound(), sending).await, "admitted");
        self.read(work, answer, kind).await
    }

    /// One input of `work` to `member` through the host's human input seam
    /// (`MobHandle::submit_host_human_input_for_identity_bounded`), under
    /// the delivery key `key` and id `id`, read as a send is read.
    async fn human_input(&self, member: &str, work: &str, key: &str, id: &str) -> SendRead {
        let handle = self.state().handle_for(&self.mob).await;
        let handle = handle.expect("the mob is hosted");
        let delivery =
            meerkat_mob::store::MobDeliveryIdentity::new(key, id).expect("a delivery identity");
        let submitting = handle.submit_host_human_input_for_identity_bounded(
            AgentIdentity::from(member),
            meerkat_mob::WorkSpec::new(
                ContentInput::Text(work.to_string()),
                meerkat_mob::WorkOrigin::External,
            ),
            HandlingMode::Queue,
            delivery,
            meerkat_core::time_compat::Instant::now() + bound(),
        );
        let (answer, kind) = answer_kind(tokio::time::timeout(bound(), submitting).await, "taken");
        self.read(work, answer, kind).await
    }

    /// What the model was asked for `work` once its send or input was
    /// answered. An admitted one is given the time to reach the model; then
    /// each is given a moment, in which refused work must not reach it and
    /// a second request for admitted work would show.
    async fn read(&self, work: &str, answer: String, kind: SendKind) -> SendRead {
        if kind == SendKind::Admitted {
            self.await_request(work, served_wait()).await;
        }
        tokio::time::sleep(held_wait()).await;
        let holding = self.requests_holding(work);
        SendRead {
            answer,
            kind,
            requests: holding.len(),
            with_a: holding.iter().any(|request| request.contains(WORK_A)),
        }
    }

    /// A send the setup needs admitted and done: the model answered a
    /// request that holds `work`, and the session of `member` stored the
    /// reply.
    async fn done(&self, member: &str, work: &str) {
        let sent = self.send(member, work).await;
        assert!(
            sent.admitted() && sent.requests > 0,
            "setup: the send of {work} to {member} was {}, model requests holding it={}",
            sent.answer,
            sent.requests
        );
        let session = self.session_of(member).await;
        let reply = work.replace(WORK, DONE);
        assert!(
            self.stored_within(&session, &reply, bound()).await,
            "setup: the session of {member} did not store the reply to {work}"
        );
    }

    /// The requests so far that hold `work`.
    fn requests_holding(&self, work: &str) -> Vec<String> {
        let requests = self.requests.lock().expect("the requests lock");
        requests
            .iter()
            .filter(|request| request.contains(work))
            .cloned()
            .collect()
    }

    /// How many model requests there were so far.
    fn requests_total(&self) -> usize {
        self.requests.lock().expect("the requests lock").len()
    }

    /// Wait, up to `wait`, for a model request that holds `work`.
    async fn await_request(&self, work: &str, wait: Duration) {
        let deadline = std::time::Instant::now() + wait;
        while self.requests_holding(work).is_empty() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// Wait, up to `wait`, until the stored messages of `session` hold `text`.
    async fn stored_within(&self, session: &SessionId, text: &str, wait: Duration) -> bool {
        let deadline = std::time::Instant::now() + wait;
        loop {
            let stored = stored_text(self.fixture.service.as_ref(), session).await;
            if stored.is_some_and(|stored| stored.contains(text)) {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// A shutdown of the host and a start over the same stores.
    async fn restart(&mut self) {
        let relaunch = script(Arc::clone(&self.requests));
        self.fixture
            .restart_cold_with(relaunch, |state, _| state)
            .await;
    }

    /// The host's release of the survivor
    /// (`MobMcpState::mob_release_member_reporting`), once it is idle: what
    /// the release answered.
    async fn release_survivor(&self) -> String {
        let identity = AgentIdentity::from(SURVIVOR);
        let released = tokio::time::timeout(bound(), async {
            loop {
                let releasing = self
                    .state()
                    .mob_release_member_reporting(&self.mob, &identity);
                match releasing.await {
                    Err(MobError::LifecycleOperationPending { .. }) => {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                    Ok(released) => break format!("{:?}", released.release),
                    Err(error) => break format!("error ({error})"),
                }
            }
        })
        .await;
        released.unwrap_or_else(|_| "no answer within the bound".to_string())
    }

    /// One message from `from` to `to` through the comms runtime of
    /// `from`, as a member's own send goes: what the send answered, and
    /// whether it was refused because the recipient could not be woken
    /// until its host acts.
    async fn peer_message(&self, from: &str, to: &str, body: &str) -> (String, bool) {
        let session = self.session_of(from).await;
        let comms: Arc<dyn CoreCommsRuntime> = self
            .state()
            .session_service()
            .comms_runtime(&session)
            .await
            .expect("setup: the sending member is live and has a comms runtime");
        let peers = comms.peers().await;
        let entry = peers
            .iter()
            .find(|entry| entry.name.as_str().contains(to))
            .unwrap_or_else(|| panic!("setup: {from} lists no peer named for {to}: {peers:?}"));
        let route = PeerRoute::with_display_name(entry.peer_id, entry.name.clone());
        let sending = CoreCommsRuntime::send(
            &*comms,
            CommsCommand::PeerMessage {
                objective_id: None,
                content_taint: None,
                to: route,
                body: body.to_string(),
                blocks: None,
                handling_mode: HandlingMode::Queue,
                in_reply_to: None,
            },
        );
        match tokio::time::timeout(bound(), sending).await {
            Ok(Ok(_)) => ("sent".to_string(), false),
            Ok(Err(error)) => {
                let pending = matches!(
                    &error,
                    SendError::PeerWakeRefused {
                        refusal: PeerWakeRefusal::HostPreparationPending,
                        ..
                    }
                );
                (format!("refused ({error})"), pending)
            }
            Err(_) => ("no answer within the bound".to_string(), false),
        }
    }

    /// Destroy the host's mobs, within the bound.
    async fn finish(self) {
        let _ = tokio::time::timeout(bound(), self.fixture.teardown()).await;
    }
}

/// What every row asserts of a send to the survivor before its host
/// released it: refused as a member whose operation owner ended, and the
/// model asked nothing for the work.
fn assert_refused(sent: &SendRead, when: &str) {
    assert!(
        sent.owner_ended(),
        "a send to the survivor {when}, before its host released it, is refused as a member \
         whose operation owner ended: {}",
        sent.answer
    );
    assert_eq!(
        sent.requests, 0,
        "the model is asked nothing for the refused work"
    );
}

/// What every row asserts after the host's release of the survivor: the
/// release answered `Released`, work sent after it was admitted and done once with
/// work A in its request, and the refused work reached the model in no
/// request (`refused_requests`, read after the served work was done).
fn assert_served(released: &str, served: &SendRead, refused_requests: usize) {
    assert_eq!(
        released, "Released",
        "the host's release of the survivor answers that it released it"
    );
    assert!(
        served.admitted(),
        "work sent after the host's release is admitted: {}",
        served.answer
    );
    assert_eq!(served.requests, 1, "one model request holds that work");
    assert!(served.with_a, "that request holds work A");
    assert_eq!(
        refused_requests, 0,
        "the refused work reached the model in no request"
    );
}

/// After a start, a message from a peer does not wake the survivor: the
/// peer's send is refused as `host_preparation_pending` and the model is
/// asked nothing for it. After the host's release the peer's next message
/// is delivered once. The same message to a survivor that is still live
/// when its operation owner ends is delivered:
/// `a_live_member_whose_operation_owner_ended_still_hears_a_peer_and_a_person`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_start_a_peer_message_does_not_wake_a_member_whose_operation_owner_ended() {
    const TIED: &str = "QUAL-WORK-M0";
    const FIRST: &str = "QUAL-WORK-M1";
    const SECOND: &str = "QUAL-WORK-M2";
    let mut host = Host::between().await;
    host.restart().await;
    // The peer is woken by a send of its own, so that it has a comms
    // runtime to send from.
    host.done(PEER, "QUAL-WORK-W1").await;

    let at_the_message = host.requests_total();
    let (first, pending) = host.peer_message(PEER, SURVIVOR, FIRST).await;
    tokio::time::sleep(held_wait()).await;
    let first_requests = host.requests_holding(FIRST).len();
    let since = host.requests_total() - at_the_message;
    // The fact the row stands on, read after the peer's message so that
    // it changes nothing of what the message meets: a send from the host
    // to the survivor is refused as a member whose operation owner ended.
    let tied = host.send(SURVIVOR, TIED).await;

    let released = host.release_survivor().await;
    let (second, _) = host.peer_message(PEER, SURVIVOR, SECOND).await;
    host.await_request(SECOND, served_wait()).await;
    // A moment more, in which a second delivery of the one message would
    // show.
    tokio::time::sleep(held_wait()).await;
    let second_requests = host.requests_holding(SECOND);
    let with_a = second_requests
        .iter()
        .any(|request| request.contains(WORK_A));
    let first_after = host.requests_holding(FIRST).len();
    println!(
        "PEER MESSAGE AFTER A START | the peer's message before the release: {first} | typed as \
         host_preparation_pending={pending} | model requests holding it={first_requests} | model \
         requests since the message={since} | a send from the host before the release: {} | \
         typed as member_operation_owner_ended={} | model requests holding it={} | the release \
         answered: {released} | the peer's message after the release: {second} | model requests \
         holding it={}, with work A={with_a} | model requests holding the first message after \
         the release={first_after}",
        tied.answer,
        tied.owner_ended(),
        tied.requests,
        second_requests.len()
    );
    host.finish().await;
    assert!(
        pending,
        "a peer's message to a member whose operation owner ended is refused as \
         host_preparation_pending: {first}"
    );
    assert_eq!(
        first_requests, 0,
        "the model is asked nothing for the refused message"
    );
    assert_eq!(
        since, 0,
        "no model request was made for the refused message"
    );
    assert_refused(&tied, "after a start");
    assert_eq!(
        released, "Released",
        "the host's release of the survivor answers that it released it"
    );
    assert_eq!(
        second, "sent",
        "the peer's message after the release is sent"
    );
    assert_eq!(
        second_requests.len(),
        1,
        "one model request holds the message sent after the release"
    );
    assert!(with_a, "that request holds work A");
    assert_eq!(
        first_after, 0,
        "the refused message reached the model in no request"
    );
}

/// The other side of the peer row
/// (`after_a_start_a_peer_message_does_not_wake_a_member_whose_operation_owner_ended`):
/// with no restart the survivor is still live when its operation owner
/// ends. A peer's message needs no wake and no dispatch to reach a live
/// session: sent through the peer's own comms runtime, it is delivered and
/// the model is asked once for it. A person's input through the host's
/// human input seam
/// (`MobHandle::submit_host_human_input_for_identity_bounded`, which
/// submits a work command to the mob's actor) is still taken by the live
/// member and the model is asked once for it, while the same work through
/// the member send (`MobMcpState::mob_member_send`) is refused as a member
/// whose operation owner ended. The same seam for a member that is not live
/// is not this row's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_member_whose_operation_owner_ended_still_hears_a_peer_and_a_person() {
    const FROM_PEER: &str = "QUAL-WORK-L1";
    const FROM_PERSON: &str = "QUAL-WORK-L2";
    const DISPATCHED: &str = "QUAL-WORK-L3";
    let host = Host::between().await;

    let (peer_sent, _) = host.peer_message(PEER, SURVIVOR, FROM_PEER).await;
    host.await_request(FROM_PEER, served_wait()).await;
    // A moment more, in which a second request for the one message would
    // show.
    tokio::time::sleep(held_wait()).await;
    let peer_requests = host.requests_holding(FROM_PEER).len();

    let handle = host.state().handle_for(&host.mob).await;
    let handle = handle.expect("the mob is hosted");
    let delivery = meerkat_mob::store::MobDeliveryIdentity::new(
        "survivor-person-input-1",
        "5f0c2f6e-9a53-4c1b-8a55-2b7f3d6e9c42",
    )
    .expect("a delivery identity");
    let submitting = handle.submit_host_human_input_for_identity_bounded(
        AgentIdentity::from(SURVIVOR),
        meerkat_mob::WorkSpec::new(
            ContentInput::Text(FROM_PERSON.to_string()),
            meerkat_mob::WorkOrigin::External,
        ),
        HandlingMode::Queue,
        delivery,
        meerkat_core::time_compat::Instant::now() + bound(),
    );
    let person_taken = match tokio::time::timeout(bound(), submitting).await {
        Ok(Ok(_)) => "taken".to_string(),
        Ok(Err(error)) => format!("refused ({error})"),
        Err(_) => "no answer within the bound".to_string(),
    };
    host.await_request(FROM_PERSON, served_wait()).await;
    tokio::time::sleep(held_wait()).await;
    let person_requests = host.requests_holding(FROM_PERSON).len();

    let dispatched = host.send(SURVIVOR, DISPATCHED).await;
    println!(
        "LIVE MEMBER, OWNER ENDED | a peer's message: {peer_sent} | model requests holding \
         it={peer_requests} | a person's input through the host's human input seam: \
         {person_taken} | model requests holding it={person_requests} | the same work through \
         the member send: {} | typed as member_operation_owner_ended={} | model requests holding \
         it={}",
        dispatched.answer,
        dispatched.owner_ended(),
        dispatched.requests
    );
    host.finish().await;
    assert_eq!(
        peer_sent, "sent",
        "a peer's message to the live member is delivered"
    );
    assert_eq!(
        peer_requests, 1,
        "the model is asked once for the peer's message"
    );
    assert_eq!(
        person_taken, "taken",
        "a person's input through the host's human input seam is taken by the live member"
    );
    assert_eq!(
        person_requests, 1,
        "the model is asked once for the person's input"
    );
    assert_refused(&dispatched, "while it is live");
}

/// The delivery owner of the host's second lifetime, bound to the started
/// state and armed the way the product surfaces arm theirs: it subscribes
/// to attachment commits, run settlements and source changes. Its inbox is
/// its own: the first lifetime's owner is detached and still holds the
/// fixture's inbox, and a second arming on one inbox is refused.
fn arm_second_lifetime(host: &Host) -> FixtureContinuations {
    let machine = meerkat_mob::MobSessionService::acquire_runtime_adapter(
        host.fixture.service.as_ref(),
        None,
    )
    .expect("setup: acquire the session service's runtime")
    .expect("setup: the persistent session service owns its runtime");
    let continuations = FixtureContinuations::arm_over(
        &host.fixture.service,
        &machine,
        meerkat_runtime::RuntimeDeliveryInbox::new(Arc::new(
            meerkat_runtime::InMemoryRuntimeStore::new(),
        )),
        true,
    );
    continuations.bind(host.state());
    continuations
}

/// How a keyed send's receipt reads.
fn receipt_shown(
    receipt: &Result<meerkat_contracts::WireContinuationReceipt, MobError>,
) -> (String, bool) {
    match receipt {
        Ok(receipt) => (
            format!(
                "accepted, delivery {} {:?}",
                receipt.delivery_id, receipt.status
            ),
            receipt.status == WireContinuationStatus::Pending,
        ),
        Err(error) => (format!("refused ({error})"), false),
    }
}

/// After a start, a keyed send to the survivor is accepted with a pending
/// receipt and held: the model is asked nothing for it, and a replay of the
/// key answers the same delivery, still pending. After the host's release
/// it is delivered once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_start_a_keyed_send_to_a_member_whose_operation_owner_ended_is_held() {
    const TIED: &str = "QUAL-WORK-K0";
    const KEYED: &str = "QUAL-WORK-K1";
    const KEY: &str = "survivor-keyed-send-1";
    let mut host = Host::between().await;
    host.restart().await;
    let _continuations = arm_second_lifetime(&host);

    let keyed = |host: &Host| {
        let state = Arc::clone(host.state());
        let mob = host.mob.clone();
        async move {
            let sending = state.mob_member_send_keyed(
                &mob,
                AgentIdentity::from(SURVIVOR),
                ContentInput::Text(KEYED.to_string()),
                HandlingMode::Queue,
                KEY,
            );
            tokio::time::timeout(bound(), sending)
                .await
                .expect("the keyed send answers within the bound")
        }
    };
    let first = keyed(&host).await;
    tokio::time::sleep(held_wait()).await;
    let held_requests = host.requests_holding(KEYED).len();
    let replay = keyed(&host).await;
    let (first_shown, first_pending) = receipt_shown(&first);
    let (replay_shown, replay_pending) = receipt_shown(&replay);
    let same_delivery = match (&first, &replay) {
        (Ok(first), Ok(replay)) => first.delivery_id == replay.delivery_id,
        _ => false,
    };
    // The fact the row stands on, read while the keyed send is held so
    // that it changes nothing of what the keyed send meets: a send from the
    // host to the survivor is refused as a member whose operation owner
    // ended.
    let tied = host.send(SURVIVOR, TIED).await;

    let released_at = std::time::Instant::now();
    let released = host.release_survivor().await;
    host.await_request(KEYED, served_wait()).await;
    let delivered_after = released_at.elapsed();
    // A moment more, in which a second delivery of the one send would show.
    tokio::time::sleep(held_wait()).await;
    let delivered = host.requests_holding(KEYED);
    let with_a = delivered.iter().any(|request| request.contains(WORK_A));
    let after = keyed(&host).await;
    let (after_shown, _) = receipt_shown(&after);
    println!(
        "KEYED SEND AFTER A START | the keyed send before the release: {first_shown} | model \
         requests holding it while held={held_requests} | a replay of the key: {replay_shown}, \
         the same delivery={same_delivery} | a send from the host before the release: {} | typed \
         as member_operation_owner_ended={} | model requests holding it={} | the release \
         answered: {released} | model requests holding it after the release={}, with work \
         A={with_a}, first seen {} ms after the release was asked | a replay after the release: \
         {after_shown}",
        tied.answer,
        tied.owner_ended(),
        tied.requests,
        delivered.len(),
        delivered_after.as_millis()
    );
    host.finish().await;
    assert!(
        first_pending,
        "a keyed send to a member whose operation owner ended is accepted with a pending \
         receipt: {first_shown}"
    );
    assert_eq!(
        held_requests, 0,
        "the model is asked nothing for the held send"
    );
    assert!(
        replay_pending && same_delivery,
        "a replay of the key answers the same delivery, still pending: {replay_shown}"
    );
    assert_refused(&tied, "after a start");
    assert_eq!(
        released, "Released",
        "the host's release of the survivor answers that it released it"
    );
    assert_eq!(
        delivered.len(),
        1,
        "the held send is delivered once after the release"
    );
    assert!(with_a, "its request holds work A");
}

/// After a start, the send a fired schedule makes into the survivor through
/// its mob (`MobMcpState::mob_member_send_with_external_identity`, called
/// by the mob schedule host's `member_send`: a sender that is no member,
/// with a delivery identity of its own) does not wake it: the send is
/// refused as a member whose operation owner ended and the model is asked
/// nothing; after the host's release the survivor is served.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_start_a_fired_schedules_send_does_not_wake_a_member_whose_operation_owner_ended() {
    const REFUSED: &str = "QUAL-WORK-H1";
    const SERVED: &str = "QUAL-WORK-H2";
    let mut host = Host::between().await;
    host.restart().await;

    let delivery = meerkat_mob::MobExternalDeliveryIdentity::new(
        "survivor-schedule-send-1",
        "5f0c2f6e-9a53-4c1b-8a55-2b7f3d6e9c41",
    )
    .expect("an external delivery identity");
    let sending = host.state().mob_member_send_with_external_identity(
        &host.mob,
        AgentIdentity::from(SURVIVOR),
        ContentInput::Text(REFUSED.to_string()),
        HandlingMode::Queue,
        None,
        delivery,
    );
    let (answer, owner_ended) = match tokio::time::timeout(bound(), sending).await {
        Ok(Ok(_)) => ("admitted".to_string(), false),
        Ok(Err(error)) => (
            format!("refused ({error})"),
            matches!(
                error.without_shared_lifecycle_wrapper(),
                MobError::MemberOperationOwnerEnded
            ),
        ),
        Err(_) => ("no answer within the bound".to_string(), false),
    };
    if answer == "admitted" {
        host.await_request(REFUSED, served_wait()).await;
    } else {
        tokio::time::sleep(held_wait()).await;
    }
    let refused_requests = host.requests_holding(REFUSED).len();

    let released = host.release_survivor().await;
    let served = host.send(SURVIVOR, SERVED).await;
    println!(
        "FIRED SCHEDULE'S SEND AFTER A START | the schedule's send before the release: {answer} | typed as \
         member_operation_owner_ended={owner_ended} | model requests holding it={refused_requests} \
         | the release answered: {released} | a send after the release: {} | model requests \
         holding it={}, with work A={}",
        served.answer, served.requests, served.with_a
    );
    let after = host.requests_holding(REFUSED).len();
    host.finish().await;
    assert!(
        owner_ended,
        "a fired schedule's send to the survivor after a start, before its host released it, is refused \
         as a member whose operation owner ended: {answer}"
    );
    assert_eq!(
        refused_requests, 0,
        "the model is asked nothing for the refused send"
    );
    assert_served(&released, &served, after);
}

/// With no restart: the survivor's live session is discarded, the row reads
/// that no live registration is left, and a send then has to wake it. The
/// send is refused as a member whose operation owner ended and the model is
/// asked nothing; after the host's release the survivor is served.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_after_its_live_session_went_away_does_not_serve_a_member_whose_operation_owner_ended()
 {
    const REFUSED: &str = "QUAL-WORK-T1";
    const SERVED: &str = "QUAL-WORK-T2";
    let host = Host::between().await;
    let session = host.session_of(SURVIVOR).await;
    let live_before = host.live(&session).await;
    let discarded = host.fixture.service.discard_live_session(&session).await;
    let discarded = match discarded {
        Ok(()) => "ok".to_string(),
        Err(error) => format!("error ({error})"),
    };
    let live_after = host.live(&session).await;

    let refused = host.send(SURVIVOR, REFUSED).await;
    let released = host.release_survivor().await;
    let served = host.send(SURVIVOR, SERVED).await;
    println!(
        "WAKE AFTER THE LIVE SESSION WENT AWAY | the survivor's session live before the \
         discard: {live_before} | the discard of the survivor's live session: {discarded} | \
         live after the discard: {live_after} | a send before the release: {} | typed as \
         member_operation_owner_ended={} | model requests holding it={} | the release answered: \
         {released} | a send after the release: {} | model requests holding it={}, with work \
         A={}",
        refused.answer,
        refused.owner_ended(),
        refused.requests,
        served.answer,
        served.requests,
        served.with_a
    );
    let after = host.requests_holding(REFUSED).len();
    host.finish().await;
    assert_eq!(discarded, "ok", "the survivor's live session is discarded");
    assert_eq!(
        live_after, "false",
        "no live registration of the survivor's session is left after the discard"
    );
    assert_refused(&refused, "after its live session went away");
    assert_served(&released, &served, after);
}

/// The host's human input seam for a survivor that is not live
/// (`MobHandle::submit_host_human_input_for_identity_bounded`, which
/// submits a work command to the mob's actor). With no restart the
/// survivor's live session is discarded, the row reads that no live
/// registration is left, and the input then has to wake the member: it is
/// refused as a member whose operation owner ended, as any other wake is,
/// and the model is asked nothing. After the host's release the same seam
/// is taken and the model is asked once. The seam for a survivor that is
/// still live is taken:
/// `a_live_member_whose_operation_owner_ended_still_hears_a_peer_and_a_person`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hosts_human_input_does_not_wake_a_member_whose_operation_owner_ended() {
    const REFUSED: &str = "QUAL-WORK-I1";
    const SERVED: &str = "QUAL-WORK-I2";
    let host = Host::between().await;
    let session = host.session_of(SURVIVOR).await;
    let discarded = match host.fixture.service.discard_live_session(&session).await {
        Ok(()) => "ok".to_string(),
        Err(error) => format!("error ({error})"),
    };
    let live_after = host.live(&session).await;

    let refused = host
        .human_input(
            SURVIVOR,
            REFUSED,
            "survivor-person-input-2",
            "5f0c2f6e-9a53-4c1b-8a55-2b7f3d6e9c43",
        )
        .await;
    let released = host.release_survivor().await;
    let served = host
        .human_input(
            SURVIVOR,
            SERVED,
            "survivor-person-input-3",
            "5f0c2f6e-9a53-4c1b-8a55-2b7f3d6e9c44",
        )
        .await;
    println!(
        "HOST'S HUMAN INPUT, MEMBER NOT LIVE | the discard of the survivor's live session: \
         {discarded} | live after the discard: {live_after} | an input before the release: {} | \
         typed as member_operation_owner_ended={} | model requests holding it={} | the release \
         answered: {released} | an input after the release: {} | model requests holding it={}, \
         with work A={}",
        refused.answer,
        refused.owner_ended(),
        refused.requests,
        served.answer,
        served.requests,
        served.with_a
    );
    let after = host.requests_holding(REFUSED).len();
    host.finish().await;
    assert_eq!(discarded, "ok", "the survivor's live session is discarded");
    assert_eq!(
        live_after, "false",
        "no live registration of the survivor's session is left after the discard"
    );
    assert!(
        refused.owner_ended(),
        "an input through the host's human input seam to a survivor that is not live, before \
         its host released it, is refused as a member whose operation owner ended: {}",
        refused.answer
    );
    assert_eq!(
        refused.requests, 0,
        "the model is asked nothing for the refused input"
    );
    assert_served(&released, &served, after);
}

/// The survivor's stored session, made live outside the mob: the stored
/// session, a create request that defers its first turn, and the default
/// runtime executor (`meerkat::surface::materialize_session`, the facade's
/// surface module). No turn is run. What the attach answered.
async fn attach_outside_the_mob(host: &Host, session: &SessionId) -> String {
    let service = Arc::clone(&host.fixture.service);
    let stored =
        match <PersistentService as meerkat_mob::MobSessionService>::load_persisted_session(
            service.as_ref(),
            session,
        )
        .await
        {
            Ok(Some(stored)) => stored,
            Ok(None) => return "error (the session is not stored)".to_string(),
            Err(error) => return format!("error (the stored session is not read: {error})"),
        };
    let machine =
        match meerkat_mob::MobSessionService::acquire_runtime_adapter(service.as_ref(), None) {
            Ok(Some(machine)) => machine,
            Ok(None) => return "error (the session service owns no runtime)".to_string(),
            Err(error) => return format!("error (the runtime is not acquired: {error})"),
        };
    let request = meerkat_core::service::CreateSessionRequest {
        injected_context: Vec::new(),
        model: "claude-sonnet-4-5".to_string(),
        prompt: ContentInput::Text(String::new()),
        system_prompt: meerkat_core::SystemPromptOverride::Inherit,
        max_tokens: None,
        event_tx: None,
        initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
        deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
        build: Some(meerkat_core::service::SessionBuildOptions::default()),
        labels: None,
    };
    let service_for_executor = Arc::clone(&service);
    let machine_for_executor = Arc::clone(&machine);
    let attaching = Box::pin(meerkat::surface::materialize_session(
        &service,
        &machine,
        stored,
        request,
        move |session_id| {
            meerkat::surface::default_persistent_executor(
                service_for_executor,
                machine_for_executor,
                session_id,
            )
        },
    ));
    match tokio::time::timeout(bound(), attaching).await {
        Ok(Ok(_)) => "ok".to_string(),
        Ok(Err(error)) => format!("error ({error:?})"),
        Err(_) => "no answer within the bound".to_string(),
    }
}

/// A start of the host that loads none of its mobs until something
/// addresses one, with the survivor's stored session made live outside the
/// mob before its mob is loaded (`meerkat::surface::materialize_session`
/// with the default executor: a cold attach, registered with the runtime).
/// No turn is run on it: it is a direct operation on a session, outside the
/// mob. The load that follows finds that session live. It answers, another
/// member of the mob is served, and a send to the survivor through the mob
/// is refused as a member whose operation owner ended and the model is
/// asked nothing for it; after the host's release the survivor is served.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_load_that_finds_the_session_live_serves_the_mob_and_not_the_member_whose_operation_owner_ended()
 {
    const OTHER: &str = "QUAL-WORK-D2";
    const REFUSED: &str = "QUAL-WORK-D3";
    const SERVED: &str = "QUAL-WORK-D4";
    let mut host = Host::between().await;
    let session = host.session_of(SURVIVOR).await;
    let relaunch = script(Arc::clone(&host.requests));
    host.fixture
        .restart_cold_with(relaunch, |state, _| {
            state.with_mob_restore_policy(meerkat_mob_mcp::MobRestorePolicy::OnDemand)
        })
        .await;
    let at_the_start = host.requests_total();

    // No mob is loaded and nothing owns the session: the row makes it live
    // outside the mob.
    let direct = attach_outside_the_mob(&host, &session).await;
    let live_before_the_load = host.live(&session).await;
    let direct_requests = host.requests_total() - at_the_start;

    // The first address of the mob loads it.
    let other = host.send(PEER, OTHER).await;
    let refused = host.send(SURVIVOR, REFUSED).await;
    let released = host.release_survivor().await;
    let served = host.send(SURVIVOR, SERVED).await;
    println!(
        "SESSION LIVE AT THE LOAD | the attach of the survivor's session outside the mob: \
         {direct} | model requests made by the attach={direct_requests} | the session live \
         before the load: {live_before_the_load} | work for another member through the mob: {} \
         | model requests holding it={} | a send to the survivor through the mob: {} | answered \
         as {:?} | model requests holding it={} | the release answered: {released} | a send \
         after the release: {} | model requests holding it={}, with work A={}",
        other.answer,
        other.requests,
        refused.answer,
        refused.kind,
        refused.requests,
        served.answer,
        served.requests,
        served.with_a
    );
    let after = host.requests_holding(REFUSED).len();
    host.finish().await;
    assert_eq!(direct, "ok", "the survivor's session is attached");
    assert_eq!(direct_requests, 0, "the attach runs no turn");
    assert_eq!(
        live_before_the_load, "true",
        "the survivor's session is live before its mob is loaded"
    );
    assert!(
        other.admitted() && other.requests == 1,
        "the mob loads and serves another member: {}, model requests holding the work={}",
        other.answer,
        other.requests
    );
    assert_refused(
        &refused,
        "through the mob, at a load that finds its session live",
    );
    assert_served(&released, &served, after);
}

/// The survivor's mob is stopped and resumed, with no restart of the host.
/// With `session_gone` the survivor's live session is discarded between
/// the stop and the resume, so the resume finds its session not running.
/// The row reads the survivor's live registration before the resume and
/// before the send: without `session_gone` it is there before the send,
/// with it none is left after the discard. A send after the resume is
/// refused as a member whose operation owner ended and the model is asked
/// nothing; after the host's release the survivor is served.
async fn resume_row(row: &str, session_gone: bool) {
    const REFUSED: &str = "QUAL-WORK-U1";
    const SERVED: &str = "QUAL-WORK-U2";
    let host = Host::between().await;
    let session = host.session_of(SURVIVOR).await;
    let stopping = host.state().mob_stop(&host.mob);
    let stopped = match tokio::time::timeout(bound(), stopping).await {
        Ok(Ok(_)) => "ok".to_string(),
        Ok(Err(error)) => format!("error ({error})"),
        Err(_) => "no answer within the bound".to_string(),
    };
    let discarded = if session_gone {
        match host.fixture.service.discard_live_session(&session).await {
            Ok(()) => "ok".to_string(),
            Err(error) => format!("error ({error})"),
        }
    } else {
        "not made".to_string()
    };
    let live_before_the_resume = host.live(&session).await;
    let resuming = host.state().mob_resume(&host.mob);
    let resumed = match tokio::time::timeout(bound(), resuming).await {
        Ok(Ok(())) => "ok".to_string(),
        Ok(Err(error)) => format!("error ({error})"),
        Err(_) => "no answer within the bound".to_string(),
    };
    let live_before_the_send = host.live(&session).await;

    let refused = host.send(SURVIVOR, REFUSED).await;
    let released = host.release_survivor().await;
    let served = host.send(SURVIVOR, SERVED).await;
    println!(
        "{row} | the stop of the mob: {stopped} | the discard of the survivor's live session: \
         {discarded} | the survivor's session live before the resume: {live_before_the_resume} \
         | the resume: {resumed} | live before the send: {live_before_the_send} | a send before \
         the release: {} | typed as \
         member_operation_owner_ended={} | model requests holding it={} | the release answered: \
         {released} | a send after the release: {} | model requests holding it={}, with work \
         A={}",
        refused.answer,
        refused.owner_ended(),
        refused.requests,
        served.answer,
        served.requests,
        served.with_a
    );
    let after = host.requests_holding(REFUSED).len();
    host.finish().await;
    assert_eq!(stopped, "ok", "the mob is stopped");
    assert!(
        discarded == "ok" || !session_gone,
        "the survivor's live session is discarded: {discarded}"
    );
    assert_eq!(resumed, "ok", "the mob is resumed");
    if session_gone {
        assert_eq!(
            live_before_the_resume, "false",
            "no live registration of the survivor's session is left after the discard"
        );
        assert_eq!(
            live_before_the_send, "false",
            "the resume builds nothing for the survivor: its session is not live before the send"
        );
    } else {
        assert_eq!(
            live_before_the_send, "true",
            "the survivor's session is still live before the send"
        );
    }
    assert_refused(&refused, "after a resume of its mob");
    assert_served(&released, &served, after);
}

/// A resume of the survivor's mob while its session is still live in the
/// host's process.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resume_of_its_mob_does_not_serve_a_member_whose_operation_owner_ended() {
    resume_row("MOB RESUME", false).await;
}

/// A resume of the survivor's mob that finds the survivor's session not
/// running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resume_that_finds_its_session_not_running_does_not_serve_a_member_whose_operation_owner_ended()
 {
    resume_row("MOB RESUME, SESSION NOT RUNNING", true).await;
}
