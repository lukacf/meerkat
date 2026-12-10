//! A dormant member woken by a sender in another process.
//!
//! The member's mob runs in a child process (this test binary again) whose
//! sessions use socket comms, so its member `a1` has a signed TCP listener
//! of its own while it is built. The member holds an external edge to the
//! sender's key and is made Dormant: its listener is gone with its runtime,
//! so nothing in that process answers at its address. The sender is a comms
//! endpoint of the parent process that no member of the mob shares a
//! process with.
//!
//! The rows read what each process can see from outside: the sender's
//! receipt in the parent, and in the child the member's residency and how
//! many of its transcript rows hold the sent text.
//!
//! Two limits of the fixture, which the rows are written around:
//!
//! - Socket comms serve one member in a process (the second member is
//!   refused: a mob admits a comms key for one member). So every mob process
//!   spawns one member, a row that needs several members behind a contact
//!   starts one mob process for each, and "an edge of another member of the
//!   same mob links nobody" is a row of the machine
//!   (`mob_machine_peer_wake_admission` in meerkat-machine-schema), not of
//!   this file.
//! - "Nobody woke" is read for a fixed window ([`QUIET`]): no fact tells that
//!   a wake will not come, only that none came while the row watched. A wake
//!   that an ask causes shows within a fraction of a second here; one that
//!   came later than the window would pass, and in the replay row the ask
//!   that follows the window would hide it. What is exact there is the unit
//!   row of the responder's claim (`a_served_wake_ask_is_claimed_once`).

#![cfg(all(
    feature = "test-support",
    not(target_arch = "wasm32"),
    any(target_os = "linux", target_os = "macos")
))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods
)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use meerkat_core::SendReceipt;
use meerkat_core::comms::{PeerDeliveryOutcome, TrustedPeerDescriptor};
use meerkat_mob::machines::mob_machine::MemberMaterializationPhase;
use meerkat_mob::{AgentIdentity, SpawnMemberSpec};
use support::{
    ControllingMob, REAL_COMMS_TEST_LOCK, create_controlling_mob, reserve_loopback_port,
    send_peer_text, spawn_peer_comms_endpoint, use_socket_member_comms_in_this_process,
};

/// The directory the two processes exchange files in; set for the child only.
const ROOT_ENV: &str = "MEERKAT_DORMANT_WAKE_ROOT";
/// The child process's libtest path.
const CHILD_TEST: &str = "the_mob_process_of_a_dormant_member";
/// The dormant member. The fixture's sessions use socket comms, which serve
/// one member in a process, so each mob process spawns this one member.
const MEMBER: &str = "a1";
/// The file that names the scene the child sets up; see [`Scene`].
const SCENE: &str = "scene";

/// How the child leaves its member before the rows send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scene {
    /// Dormant, with an external edge to the sender the parent names.
    Wired,
    /// Dormant, with no external edge at all.
    Unwired,
    /// Retired, after its endpoint was read.
    Retired,
}

impl Scene {
    fn word(self) -> &'static str {
        match self {
            Self::Wired => "wired",
            Self::Unwired => "unwired",
            Self::Retired => "retired",
        }
    }

    fn from_word(word: &str) -> Self {
        match word {
            "wired" => Self::Wired,
            "unwired" => Self::Unwired,
            "retired" => Self::Retired,
            other => panic!("unknown scene `{other}`"),
        }
    }
}
const WAIT: Duration = Duration::from_mins(1);
/// How long the child lives when its parent never tells it to stop.
const CHILD_LIFETIME: Duration = Duration::from_mins(5);
const POLL: Duration = Duration::from_millis(25);
/// How long a row watches for a wake that must not come. A wake an ask
/// causes shows within a fraction of a second in these rows.
const QUIET: Duration = Duration::from_secs(3);

fn identity(name: &str) -> AgentIdentity {
    AgentIdentity::from(name)
}

async fn wait_until<F, Fut>(what: &str, mut predicate: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    tokio::time::timeout(WAIT, async {
        loop {
            if predicate().await {
                return;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

/// Write `text` to `path` so a reader never sees half of it.
fn publish(path: &Path, text: &str) {
    let staged = path.with_extension("staged");
    std::fs::write(&staged, text).expect("write the staged file");
    std::fs::rename(&staged, path).expect("publish the file");
}

fn receipt_proves_admission(receipt: &SendReceipt) -> bool {
    match receipt {
        SendReceipt::PeerMessageSent { delivery, .. } => match delivery {
            PeerDeliveryOutcome::Acked => true,
            PeerDeliveryOutcome::DurablyResolved { outcome } => outcome.is_durable_admission(),
            _ => false,
        },
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// The child: the mob's process
// ---------------------------------------------------------------------------

/// How many of the member's transcript rows, other than its own answers,
/// hold `text`.
async fn transcript_rows_holding(controlling: &ControllingMob, text: &str) -> usize {
    let Ok(page) = controlling
        .handle
        .member_history(
            meerkat_mob::MobControlPrincipal::Owner,
            identity(MEMBER),
            None,
            None,
        )
        .await
    else {
        return 0;
    };
    page.page
        .messages
        .iter()
        .filter_map(|row| serde_json::to_value(row).ok())
        .filter(|row| row["role"] != "block_assistant" && row.to_string().contains(text))
        .count()
}

/// The member's residency, as one word; `none` when the mob has no such
/// member.
fn phase_word(controlling: &ControllingMob) -> &'static str {
    match controlling
        .handle
        .member_materialization_for_test(&identity(MEMBER))
    {
        Some(MemberMaterializationPhase::Dormant) => "dormant",
        Some(MemberMaterializationPhase::Waking) => "waking",
        Some(MemberMaterializationPhase::Live) => "live",
        None => "none",
    }
}

/// What the child tells the parent about the member, as it stands when asked.
async fn member_report(controlling: &ControllingMob, text: &str) -> String {
    serde_json::json!({
        "phase": phase_word(controlling),
        "rows_holding_text": transcript_rows_holding(controlling, text).await,
    })
    .to_string()
}

/// The mob's process. It spawns the member, leaves it as the scene says (by
/// default: with an external edge to the sender the parent names, Dormant),
/// publishes the member's endpoint, and then answers the parent's questions
/// until told to stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_mob_process_of_a_dormant_member() {
    let Some(root) = std::env::var_os(ROOT_ENV).map(PathBuf::from) else {
        return;
    };
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let sender: TrustedPeerDescriptor = serde_json::from_str(
        &std::fs::read_to_string(root.join("sender.json")).expect("the sender's descriptor"),
    )
    .expect("the sender's descriptor parses");
    let text = std::fs::read_to_string(root.join("text")).expect("the text to count");
    let scene =
        Scene::from_word(&std::fs::read_to_string(root.join(SCENE)).expect("the scene to set up"));

    // A fixed loopback port, so the member listens at the same address
    // again once it is woken. The fixture keeps the port for this process,
    // so nothing else is handed it while the member is not listening.
    let member_address = std::net::SocketAddr::from(([127, 0, 0, 1], reserve_loopback_port()));
    use_socket_member_comms_in_this_process(member_address);
    let controlling = create_controlling_mob("dormant-wake").await;
    controlling
        .handle
        .spawn_spec(SpawnMemberSpec::new("worker", MEMBER))
        .await
        .expect("spawn the member");
    if scene == Scene::Wired {
        controlling
            .handle
            .wire(identity(MEMBER), meerkat_mob::PeerTarget::External(sender))
            .await
            .expect("the member wires the sender as an external peer");
        wait_until("the external route install to settle", || async {
            controlling
                .handle
                .route_installs()
                .await
                .is_ok_and(|installs| installs.complete && installs.outstanding_external.is_empty())
        })
        .await;
    }
    let published = controlling
        .handle
        .member_peer_endpoint(&identity(MEMBER))
        .await
        .expect("read the member's endpoint")
        .expect("the member publishes an endpoint");
    let endpoint = published.descriptor;
    let wake_contact = published.wake_contact;
    assert!(
        endpoint.address.to_string().starts_with("tcp://"),
        "another process must be able to dial the member: {endpoint:?}"
    );

    if scene == Scene::Retired {
        controlling
            .handle
            .retire(identity(MEMBER))
            .await
            .expect("retire the member");
        wait_until("the retired member to be gone", || async {
            controlling
                .handle
                .member_materialization_for_test(&identity(MEMBER))
                .is_none()
        })
        .await;
    } else {
        make_dormant(&controlling).await;
    }
    publish(
        &root.join("member.json"),
        &serde_json::json!({ "member": endpoint, "wake_contact": wake_contact }).to_string(),
    );

    let started = Instant::now();
    let mut answered = 0u32;
    let mut released = 0u32;
    while !root.join("stop").exists() && started.elapsed() < CHILD_LIFETIME {
        let next = answered + 1;
        if root.join(format!("ask-{next}")).exists() {
            publish(
                &root.join(format!("report-{next}.json")),
                &member_report(&controlling, &text).await,
            );
            answered = next;
        }
        let next = released + 1;
        if root.join(format!("release-{next}")).exists() {
            make_dormant(&controlling).await;
            publish(&root.join(format!("released-{next}")), "done");
            released = next;
        }
        tokio::time::sleep(POLL).await;
    }
    drop(controlling);
}

/// Release the member and wait until it is Dormant.
async fn make_dormant(controlling: &ControllingMob) {
    wait_until("the member to be released", || async {
        controlling
            .handle
            .release_member(&identity(MEMBER))
            .await
            .is_ok()
    })
    .await;
    wait_until("the member to be Dormant", || async {
        controlling
            .handle
            .member_materialization_for_test(&identity(MEMBER))
            == Some(MemberMaterializationPhase::Dormant)
    })
    .await;
}

// ---------------------------------------------------------------------------
// The parent: the sender's process
// ---------------------------------------------------------------------------

/// What the child reported about the member.
#[derive(Debug, PartialEq, Eq)]
struct MemberReport {
    phase: String,
    rows_holding_text: u64,
}

/// What the mob gives a peer it wired to the member: the member's endpoint
/// and the mob's wake contact.
#[derive(Debug, Clone, serde::Deserialize)]
struct MemberContact {
    member: TrustedPeerDescriptor,
    wake_contact: Option<TrustedPeerDescriptor>,
}

impl MemberContact {
    fn contact(&self) -> TrustedPeerDescriptor {
        self.wake_contact
            .clone()
            .expect("the mob gives a wake contact with the member's endpoint")
    }

    /// Install what the mob gave on `endpoint`, as a peer that received it
    /// does: trust the member, and record the wake contact beside it.
    async fn install_on(&self, endpoint: &support::PeerCommsEndpoint) {
        install_hold(endpoint, &self.member, &self.contact()).await;
    }
}

/// Give `endpoint` the same hold on `target` that a wired peer has on the
/// member: a trust row for it, and `contact` as its wake contact. The
/// contact is not trusted: a row that hands a frame of its own to the
/// contact through the endpoint's router trusts it there, by name.
async fn install_hold(
    endpoint: &support::PeerCommsEndpoint,
    target: &TrustedPeerDescriptor,
    contact: &TrustedPeerDescriptor,
) {
    endpoint.trust(target.clone()).await;
    endpoint
        .runtime
        .router()
        .set_peer_wake_contact(target.peer_id, Some(contact.clone()));
}

/// A descriptor for a key nobody holds, at `address`.
fn nobody_at(address: &meerkat_core::comms::PeerAddress) -> TrustedPeerDescriptor {
    let key = meerkat_comms::Keypair::generate().public_key();
    TrustedPeerDescriptor::unsigned_with_pubkey(
        "dormant-wake-nobody",
        key.to_peer_id().to_string(),
        *key.as_bytes(),
        address.to_string(),
    )
    .expect("a descriptor for a key nobody holds")
}

/// The child process and the directory it shares with the parent.
struct MobProcess {
    root: tempfile::TempDir,
    child: std::process::Child,
    asked: u32,
    released: u32,
}

impl MobProcess {
    /// Start the mob's process for `sender` and wait until its member is
    /// Dormant, wired to `sender`, and its endpoint is published.
    async fn start(sender: &TrustedPeerDescriptor, text: &str) -> (Self, MemberContact) {
        Self::start_scene(sender, text, Scene::Wired).await
    }

    /// Start the mob's process and wait until its member stands as `scene`
    /// says and its endpoint is published.
    async fn start_scene(
        sender: &TrustedPeerDescriptor,
        text: &str,
        scene: Scene,
    ) -> (Self, MemberContact) {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            root.path().join("sender.json"),
            serde_json::to_string(sender).expect("the sender's descriptor serializes"),
        )
        .expect("write the sender's descriptor");
        std::fs::write(root.path().join("text"), text).expect("write the text");
        std::fs::write(root.path().join(SCENE), scene.word()).expect("write the scene");
        let log = std::fs::File::create(root.path().join("child.log")).expect("child log");
        let child = std::process::Command::new(std::env::current_exe().expect("current_exe"))
            .args(["--exact", CHILD_TEST, "--nocapture", "--test-threads=1"])
            .env(ROOT_ENV, root.path())
            .stdout(log.try_clone().expect("child log"))
            .stderr(log)
            .spawn()
            .expect("spawn the mob's process");
        let mut process = Self {
            root,
            child,
            asked: 0,
            released: 0,
        };
        let published = process.wait_for_file("member.json").await;
        let member = serde_json::from_str(&published).expect("the member's endpoint parses");
        (process, member)
    }

    fn child_log(&self) -> String {
        std::fs::read_to_string(self.root.path().join("child.log")).unwrap_or_default()
    }

    /// The text of `name` once the child published it. The child ending
    /// first, or the wait running out, fails the row with the child's log.
    async fn wait_for_file(&mut self, name: &str) -> String {
        let path = self.root.path().join(name);
        let started = Instant::now();
        loop {
            if let Ok(text) = std::fs::read_to_string(&path) {
                return text;
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                panic!(
                    "the mob's process ended ({status}) before it published {name}: {}",
                    self.child_log()
                );
            }
            assert!(
                started.elapsed() <= WAIT,
                "the mob's process never published {name}: {}",
                self.child_log()
            );
            tokio::time::sleep(POLL).await;
        }
    }

    /// Ask the child how the member stands now.
    async fn ask(&mut self) -> MemberReport {
        self.asked += 1;
        let asked = self.asked;
        std::fs::write(self.root.path().join(format!("ask-{asked}")), "").expect("ask the child");
        let answer = self.wait_for_file(&format!("report-{asked}.json")).await;
        let answer: serde_json::Value = serde_json::from_str(&answer).expect("the report parses");
        MemberReport {
            phase: answer["phase"].as_str().unwrap_or_default().to_string(),
            rows_holding_text: answer["rows_holding_text"].as_u64().unwrap_or(u64::MAX),
        }
    }

    /// Ask until the member stands in `phase`; the wait running out fails
    /// the row with the last report.
    async fn wait_for_phase(&mut self, phase: &str) -> MemberReport {
        let started = Instant::now();
        loop {
            let report = self.ask().await;
            if report.phase == phase {
                return report;
            }
            assert!(
                started.elapsed() < WAIT,
                "the member never stood as `{phase}`; it stands as {report:?}; the mob's \
                 log: {}",
                self.child_log()
            );
            tokio::time::sleep(POLL).await;
        }
    }

    /// Ask again and again for `window`: the first report that differs from
    /// `expected`, or `None` when every one equalled it.
    async fn first_report_other_than(
        &mut self,
        expected: &MemberReport,
        window: Duration,
    ) -> Option<MemberReport> {
        let started = Instant::now();
        while started.elapsed() < window {
            let report = self.ask().await;
            if &report != expected {
                return Some(report);
            }
            tokio::time::sleep(POLL).await;
        }
        None
    }

    /// Ask until the member is Live and a row of it holds the text, then go
    /// on asking for `QUIET`, and answer the first report that differs, or
    /// that one when none does. A send's receipt says the member's inbox
    /// took the envelope; the member's transcript takes the message when
    /// its turn does, so one reading right after the receipt can come
    /// before the row. The window after it shows a second copy. The wait
    /// running out answers the report it ended on.
    async fn report_after_a_delivery(&mut self) -> MemberReport {
        self.report_after_deliveries(1).await
    }

    /// The same for the delivery that makes `count` rows hold the text.
    async fn report_after_deliveries(&mut self, count: u64) -> MemberReport {
        let started = Instant::now();
        let mut report = self.ask().await;
        while !(report.phase == "live" && report.rows_holding_text >= count)
            && started.elapsed() < WAIT
        {
            tokio::time::sleep(POLL).await;
            report = self.ask().await;
        }
        self.first_report_other_than(&report, QUIET)
            .await
            .unwrap_or(report)
    }

    /// Tell the child to release the member, and wait until it is Dormant
    /// again.
    async fn release_member(&mut self) {
        self.released += 1;
        let released = self.released;
        std::fs::write(self.root.path().join(format!("release-{released}")), "")
            .expect("ask the child to release the member");
        self.wait_for_file(&format!("released-{released}")).await;
    }

    /// Tell the child to stop and wait for it.
    fn stop(mut self) {
        let _ = std::fs::write(self.root.path().join("stop"), "");
        let _ = self.child.wait();
    }
}

impl Drop for MobProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn dormant_and_untouched() -> MemberReport {
    MemberReport {
        phase: "dormant".to_string(),
        rows_holding_text: 0,
    }
}

/// The mob has no such member, and no row of it holds the text.
fn gone_and_untouched() -> MemberReport {
    MemberReport {
        phase: "none".to_string(),
        rows_holding_text: 0,
    }
}

/// The member is Live and holds the text once.
fn live_with_the_text_once() -> MemberReport {
    MemberReport {
        phase: "live".to_string(),
        rows_holding_text: 1,
    }
}

/// `answer` with every envelope id replaced by a fixed word. Each send has
/// an id of its own, which its answer repeats; two answers are compared
/// without it.
fn without_envelope_ids(answer: &str) -> String {
    let is_id = |word: &str| {
        word.len() == 36
            && word.char_indices().all(|(at, ch)| match at {
                8 | 13 | 18 | 23 => ch == '-',
                _ => ch.is_ascii_hexdigit(),
            })
    };
    answer
        .split(' ')
        .map(|word| {
            let core = word.trim_end_matches([',', ')', '}']);
            if is_id(core) {
                word.replacen(core, "<envelope id>", 1)
            } else {
                word.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A peer the member's mob wired, sending from another process, wakes the
/// dormant member, and the member takes the message once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wired_sender_in_another_process_wakes_a_dormant_member_and_delivers_once() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: one message from another process";
    let sender = Arc::new(spawn_peer_comms_endpoint("dormant-wake-wired-sender", true, None).await);
    let (mut mob, contact) = MobProcess::start(&sender.self_descriptor(), text).await;
    contact.install_on(&sender).await;
    assert_eq!(
        mob.ask().await,
        dormant_and_untouched(),
        "the member is Dormant and holds nothing before the send"
    );

    let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = sender.runtime.clone();
    let sent =
        tokio::time::timeout(WAIT, send_peer_text(&runtime, contact.member.peer_id, text)).await;
    let after = mob.report_after_a_delivery().await;
    let log = mob.child_log();
    mob.stop();

    assert!(
        matches!(&sent, Ok(Ok(receipt)) if receipt_proves_admission(receipt)),
        "the send must be admitted by the woken member, got {sent:?}; the mob's process \
         reports {after:?}; its log: {log}"
    );
    assert_eq!(
        after,
        live_with_the_text_once(),
        "the member is Live and holds the message exactly once"
    );
}

/// A sender no edge of any mob names reads one answer whatever is behind the
/// key it addresses, and wakes nobody: the answer does not tell whether a
/// member is there. Four keys: a dormant member's whose mob wired it to
/// another peer, a dormant member's that holds no external edge, a retired
/// member's, and a key nobody holds at the first member's address. Each
/// member is the one socket member of a mob process of its own. The sender
/// holds for each key what a wired peer holds for its member, the mob's wake
/// contact included, and asks it in every send: the contact does not answer
/// a sender no edge names, as an address where nothing listens does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unwired_sender_reads_one_answer_for_a_dormant_member_and_for_nobody() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: a sender the mob never wired";
    let another = spawn_peer_comms_endpoint("dormant-wake-wired-idle", true, None)
        .await
        .self_descriptor();
    let ((mut wired_mob, wired_to_another), (mut unwired_mob, unwired), (mut retired_mob, retired)) = tokio::join!(
        MobProcess::start_scene(&another, text, Scene::Wired),
        MobProcess::start_scene(&another, text, Scene::Unwired),
        MobProcess::start_scene(&another, text, Scene::Retired),
    );
    let scenes = [
        (
            "a dormant member wired to another peer",
            wired_to_another.member.clone(),
            wired_to_another.contact(),
        ),
        (
            "a dormant member no edge names",
            unwired.member.clone(),
            unwired.contact(),
        ),
        (
            "a retired member",
            retired.member.clone(),
            retired.contact(),
        ),
        (
            "nobody",
            nobody_at(&wired_to_another.member.address),
            wired_to_another.contact(),
        ),
    ];

    let stranger = Arc::new(spawn_peer_comms_endpoint("dormant-wake-stranger", true, None).await);
    for (_, target, contact) in &scenes {
        install_hold(&stranger, target, contact).await;
        // The row also hands the ask itself to each contact, through the
        // stranger's router, so the stranger trusts the contacts here.
        stranger.trust(contact.clone()).await;
    }
    let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = stranger.runtime.clone();
    let answers = futures::future::join_all(scenes.iter().map(|(_, target, _)| {
        let runtime = runtime.clone();
        let to = target.peer_id;
        async move { tokio::time::timeout(WAIT, send_peer_text(&runtime, to, text)).await }
    }))
    .await;
    // The ask itself, handed to each key's contact by the same sender: what
    // the contact returns to it at the hand-over is compared, and no ask
    // wakes anybody.
    let mut asked = Vec::new();
    for (scene, target, contact) in &scenes {
        let answer = tokio::time::timeout(
            WAIT,
            stranger.runtime.router().send_with_id(
                contact.peer_id,
                uuid::Uuid::new_v4(),
                wake_ask(target.peer_id),
                None,
            ),
        )
        .await
        .unwrap_or_else(|_| panic!("the ask for {scene} never ended"));
        asked.push(without_envelope_ids(&format!("{answer:?}")));
    }
    let quiet = (
        wired_mob
            .first_report_other_than(&dormant_and_untouched(), QUIET)
            .await,
        unwired_mob
            .first_report_other_than(&dormant_and_untouched(), QUIET)
            .await,
        retired_mob
            .first_report_other_than(&gone_and_untouched(), QUIET)
            .await,
    );
    let after = (
        wired_mob.ask().await,
        unwired_mob.ask().await,
        retired_mob.ask().await,
    );
    wired_mob.stop();
    unwired_mob.stop();
    retired_mob.stop();

    let answers: Vec<String> = scenes
        .iter()
        .zip(answers)
        .map(|((scene, _, _), answer)| {
            let answer = answer.unwrap_or_else(|_| panic!("the send to {scene} never ended"));
            assert!(
                answer.is_err(),
                "a sender the mob never wired is not admitted by {scene}: {answer:?}"
            );
            without_envelope_ids(&format!("{answer:?}"))
        })
        .collect();
    for ((scene, _, _), answer) in scenes.iter().zip(&answers) {
        assert_eq!(
            answer, &answers[0],
            "the answer for {scene} is the answer for the dormant member wired to another peer"
        );
    }
    for ((scene, _, _), answer) in scenes.iter().zip(&asked) {
        assert_eq!(
            answer, &asked[0],
            "the contact's answer to an ask for {scene} is its answer to an ask for the \
             dormant member wired to another peer"
        );
    }
    assert_eq!(
        quiet,
        (None, None, None),
        "an ask of an unwired sender wakes nobody"
    );
    assert_eq!(
        after,
        (
            dormant_and_untouched(),
            dormant_and_untouched(),
            gone_and_untouched()
        ),
        "an unwired sender wakes nobody and leaves nothing"
    );
}

/// Only content wakes. A lifecycle notice from the wired sender, and a
/// connection that carries no signed envelope at all, find nothing listening
/// at the member's address and leave the member Dormant: the sender asks
/// nobody on their behalf.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lifecycle_notice_and_a_bare_connection_wake_nobody() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: nothing here is content";
    let sender =
        Arc::new(spawn_peer_comms_endpoint("dormant-wake-notice-sender", true, None).await);
    let (mut mob, contact) = MobProcess::start(&sender.self_descriptor(), text).await;
    contact.install_on(&sender).await;

    let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = sender.runtime.clone();
    let notice = tokio::time::timeout(
        WAIT,
        runtime.send(meerkat_core::comms::CommsCommand::PeerLifecycle {
            to: meerkat_core::PeerRoute::new(contact.member.peer_id),
            kind: meerkat_core::comms::PeerLifecycleKind::PeerAdded,
            params: serde_json::json!({}),
        }),
    )
    .await
    .expect("the lifecycle notice's send ends");
    let address = contact.member.address.to_string();
    let bare = std::net::TcpStream::connect(address.trim_start_matches("tcp://"));
    let after = mob
        .first_report_other_than(&dormant_and_untouched(), QUIET)
        .await;
    mob.stop();

    assert!(
        notice.is_err(),
        "a lifecycle notice to a dormant member is not delivered: {notice:?}"
    );
    assert!(
        bare.is_err(),
        "nothing listens at the dormant member's address: {bare:?}"
    );
    assert_eq!(
        after, None,
        "neither a lifecycle notice nor a bare connection wakes the member"
    );
}

/// The wired sender hands the same envelope over twice, with the same id:
/// the first wakes the member and is admitted, and the member holds the
/// message once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_envelope_handed_over_twice_is_admitted_once() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: the same envelope twice";
    let sender = Arc::new(spawn_peer_comms_endpoint("dormant-wake-twice-sender", true, None).await);
    let (mut mob, contact) = MobProcess::start(&sender.self_descriptor(), text).await;
    contact.install_on(&sender).await;

    let envelope_id = uuid::Uuid::new_v4();
    let message = || meerkat_comms::MessageKind::Message {
        body: text.to_string(),
        blocks: None,
        content_taint: None,
        handling_mode: None,
        objective_id: None,
        in_reply_to: None,
    };
    let router = sender.runtime.router();
    let first = tokio::time::timeout(
        WAIT,
        router.send_with_id(contact.member.peer_id, envelope_id, message(), None),
    )
    .await;
    let second = tokio::time::timeout(
        WAIT,
        router.send_with_id(contact.member.peer_id, envelope_id, message(), None),
    )
    .await;
    let after = mob.report_after_a_delivery().await;
    let log = mob.child_log();
    mob.stop();

    assert!(
        matches!(&first, Ok(Ok(_))),
        "the first hand-over wakes the member and is admitted, got {first:?}; the second \
         answered {second:?}; the mob's process reports {after:?}; its log: {log}"
    );
    assert_eq!(
        after,
        live_with_the_text_once(),
        "the member holds the message once; the second hand-over answered {second:?}"
    );
}

/// A supervisor bridge command that is not a wake ask, from the one family
/// the mob's inbox serves: it claims to come from the member and asks the
/// mob to retire that member.
fn bridge_command_in_the_members_name() -> meerkat_comms::MessageKind {
    use meerkat_contracts::wire::supervisor_bridge::{
        BridgeCommand, BridgeMemberOperatorPayload, BridgeProtocolVersion, MemberOperatorOp,
    };
    let command = BridgeCommand::MemberOperatorRequest(BridgeMemberOperatorPayload {
        agent_identity: MEMBER.to_string(),
        requester_generation: 1,
        requester_fence_token: 1,
        requester_host_id: "host-a".to_string(),
        requester_host_binding_generation: 1,
        requester_member_session_id: "member-session-a".to_string(),
        request_id: "dormant-wake-other-command".to_string(),
        op: MemberOperatorOp::RetireMember {
            member_id: MEMBER.to_string(),
        },
        protocol_version: BridgeProtocolVersion::V4,
    });
    meerkat_comms::MessageKind::Request {
        intent: meerkat_core::comms::SUPERVISOR_BRIDGE_INTENT.to_string(),
        params: serde_json::to_value(command).expect("the bridge command serializes"),
        blocks: None,
        reply_endpoint: None,
        content_taint: None,
        handling_mode: None,
        objective_id: None,
    }
}

/// The wake contact gives a wired peer the wake of its own member and
/// nothing else. A supervisor bridge command it sends to the contact reads
/// the answer a sender no edge names reads for the same command, and does
/// nothing. Its send to a key nobody holds, through the same contact, is not
/// admitted. Its own member it then wakes, through the same contact, after
/// all of that. (That an edge of another member of the same mob links
/// nobody is a row of the machine: a process with socket comms spawns one
/// socket member, so no second member stands behind one contact here.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wired_sender_gets_the_wake_of_its_own_member_and_nothing_else() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: only the sender's own member";
    let wired = Arc::new(spawn_peer_comms_endpoint("dormant-wake-own-sender", true, None).await);
    let (mut mob, contact) = MobProcess::start(&wired.self_descriptor(), text).await;
    let wake_contact = contact.contact();
    let nobody = nobody_at(&contact.member.address);
    contact.install_on(&wired).await;
    install_hold(&wired, &nobody, &wake_contact).await;
    // Both senders hand a bridge command of their own to the contact, so
    // both trust it here.
    wired.trust(wake_contact.clone()).await;
    let stranger =
        Arc::new(spawn_peer_comms_endpoint("dormant-wake-own-stranger", true, None).await);
    stranger.trust(wake_contact.clone()).await;

    let command_from_wired = tokio::time::timeout(
        WAIT,
        wired.runtime.router().send_with_id(
            wake_contact.peer_id,
            uuid::Uuid::new_v4(),
            bridge_command_in_the_members_name(),
            None,
        ),
    )
    .await
    .expect("the wired sender's bridge command ends");
    let command_from_stranger = tokio::time::timeout(
        WAIT,
        stranger.runtime.router().send_with_id(
            wake_contact.peer_id,
            uuid::Uuid::new_v4(),
            bridge_command_in_the_members_name(),
            None,
        ),
    )
    .await
    .expect("the stranger's bridge command ends");

    let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = wired.runtime.clone();
    let to_nobody = tokio::time::timeout(WAIT, send_peer_text(&runtime, nobody.peer_id, text))
        .await
        .expect("the send to nobody's key ends");
    let between = mob.ask().await;

    // The mob serves its inbox in order: this wake is served after the two
    // bridge commands and the ask for nobody's key.
    let to_member =
        tokio::time::timeout(WAIT, send_peer_text(&runtime, contact.member.peer_id, text)).await;
    let after = mob.report_after_a_delivery().await;
    let log = mob.child_log();
    mob.stop();

    assert_eq!(
        without_envelope_ids(&format!("{command_from_wired:?}")),
        without_envelope_ids(&format!("{command_from_stranger:?}")),
        "a wired peer's bridge command reads what a stranger's reads"
    );
    assert!(
        to_nobody.is_err(),
        "a key nobody holds admits nothing through the contact: {to_nobody:?}"
    );
    assert_eq!(
        between,
        dormant_and_untouched(),
        "neither the bridge commands nor the ask for nobody's key changed anything"
    );
    assert!(
        matches!(&to_member, Ok(Ok(receipt)) if receipt_proves_admission(receipt)),
        "the sender's own member is woken and admits the send, got {to_member:?}; the mob's \
         process reports {after:?}; its log: {log}"
    );
    assert_eq!(
        after,
        live_with_the_text_once(),
        "the sender's own member is still a member, Live, with the message once"
    );
}

/// A wake contact at an address where nothing answers is no better and no
/// worse than no contact. The mob's identity listens at a new port after a
/// restart unless its bind address is fixed, so a contact a peer stored
/// before the restart is such a contact. The wired sender that holds one
/// reads a typed failure, the one a sender without any contact reads, and
/// the member stays Dormant.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_contact_nothing_answers_at_reads_the_answer_of_no_contact() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: a contact from before a restart";
    let wired = Arc::new(spawn_peer_comms_endpoint("dormant-wake-stale-sender", true, None).await);
    let (mut mob, contact) = MobProcess::start(&wired.self_descriptor(), text).await;
    // The fixture keeps this port for the row's process and never listens
    // at it.
    let unused_port = reserve_loopback_port();
    let mut stale = contact.contact();
    stale.address =
        meerkat_core::comms::PeerAddress::parse(format!("tcp://127.0.0.1:{unused_port}"))
            .expect("the stale contact's address parses");
    install_hold(&wired, &contact.member, &stale).await;
    let without_contact =
        Arc::new(spawn_peer_comms_endpoint("dormant-wake-no-contact", true, None).await);
    without_contact.trust(contact.member.clone()).await;

    let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = wired.runtime.clone();
    let with_stale =
        tokio::time::timeout(WAIT, send_peer_text(&runtime, contact.member.peer_id, text))
            .await
            .expect("the send with a stale contact ends");
    let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = without_contact.runtime.clone();
    let with_none =
        tokio::time::timeout(WAIT, send_peer_text(&runtime, contact.member.peer_id, text))
            .await
            .expect("the send without a contact ends");
    let after = mob
        .first_report_other_than(&dormant_and_untouched(), QUIET)
        .await;
    mob.stop();

    assert!(
        with_stale.is_err(),
        "a send that woke nobody is a typed failure, never a success: {with_stale:?}"
    );
    assert_eq!(
        without_envelope_ids(&format!("{with_stale:?}")),
        without_envelope_ids(&format!("{with_none:?}")),
        "a stale contact reads the answer of no contact"
    );
    assert_eq!(after, None, "a contact nothing answers at wakes nobody");
}

// ---------------------------------------------------------------------------
// The ask on the wire
// ---------------------------------------------------------------------------

/// The tags of the supervisor bridge commands of release 0.9.19.
const RELEASED_BRIDGE_COMMAND_TAGS: [&str; 39] = [
    "bind_member",
    "authorize_supervisor",
    "revoke_supervisor",
    "deliver_member_input",
    "observe_member",
    "interrupt_member",
    "hard_cancel_member",
    "cancel_tracked_member_input",
    "stop_member_run",
    "hold_run_starts",
    "release_run_starts",
    "retire_member",
    "destroy_member",
    "wire_member",
    "unwire_member",
    "declare_member_outbound_taint",
    "read_member_history",
    "poll_member_events",
    "open_member_live_channel",
    "close_member_live_channel",
    "member_live_channel_status",
    "control_member_live_channel",
    "bind_host",
    "rebind_host",
    "revoke_host",
    "materialize_member",
    "release_member",
    "install_peer_trust",
    "remove_peer_trust",
    "host_status",
    "issue_host_binding_descriptor",
    "member_operator_request",
    "observe_supervisor_rotation",
    "create_forked_participant",
    "revoke_forked_participant",
    "host_features",
    "read_member_visible_tools",
    "record_member_instruction_target",
    "release_member_instruction_target",
];

/// The supervisor bridge command enum of release 0.9.19, reduced to what
/// selects a command: the `command` member and the released variant names.
/// Each variant takes any other members, so this copy reads everything the
/// released enum reads; what it refuses, the released enum refuses.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
enum ReleasedBridgeCommand {
    BindMember,
    AuthorizeSupervisor,
    RevokeSupervisor,
    DeliverMemberInput,
    ObserveMember,
    InterruptMember,
    HardCancelMember,
    CancelTrackedMemberInput,
    StopMemberRun,
    HoldRunStarts,
    ReleaseRunStarts,
    RetireMember,
    DestroyMember,
    WireMember,
    UnwireMember,
    DeclareMemberOutboundTaint,
    ReadMemberHistory,
    PollMemberEvents,
    OpenMemberLiveChannel,
    CloseMemberLiveChannel,
    MemberLiveChannelStatus,
    ControlMemberLiveChannel,
    BindHost,
    RebindHost,
    RevokeHost,
    MaterializeMember,
    ReleaseMember,
    InstallPeerTrust,
    RemovePeerTrust,
    HostStatus,
    IssueHostBindingDescriptor,
    MemberOperatorRequest,
    ObserveSupervisorRotation,
    CreateForkedParticipant,
    RevokeForkedParticipant,
    HostFeatures,
    ReadMemberVisibleTools,
    RecordMemberInstructionTarget,
    ReleaseMemberInstructionTarget,
}

/// A wake ask as it is sent.
fn a_wake_ask() -> serde_json::Value {
    serde_json::to_value(meerkat_core::comms::PeerWakeAsk::PeerWake {
        recipient: meerkat_core::comms::PeerId::from_ed25519_pubkey(&[7u8; 32]),
        envelope_id: uuid::Uuid::new_v4(),
    })
    .expect("the ask serializes")
}

/// A wake ask is no supervisor bridge command: a mob that does not know the
/// ask, release 0.9.19 included, cannot act on it as a command. It carries
/// no `command` member, so the released command enum refuses it, and so
/// does this build's decode; both responders of release 0.9.19 answer a
/// command they cannot decode with a rejection whose cause is Unsupported.
#[test]
fn a_wake_ask_decodes_as_no_supervisor_bridge_command() {
    let ask = a_wake_ask();
    let mut members: Vec<&str> = ask
        .as_object()
        .expect("the ask is an object")
        .keys()
        .map(String::as_str)
        .collect();
    members.sort_unstable();
    assert_eq!(members, ["ask", "envelope_id", "recipient"]);
    assert_eq!(ask["ask"], "peer_wake");

    let released = serde_json::from_value::<ReleasedBridgeCommand>(ask.clone());
    assert!(
        released.is_err(),
        "the released command enum must refuse the ask, read {released:?}"
    );
    let current = meerkat_contracts::decode_bridge_command(ask);
    assert!(
        matches!(
            current,
            Err(meerkat_contracts::wire::supervisor_bridge::BridgeCommandDecodeError::Invalid(_))
        ),
        "this build's command decode must refuse the ask as invalid, read {current:?}"
    );
}

/// No supervisor bridge command is a wake ask: whatever else it carries, a
/// request with a `command` member is never read as an ask, and one without
/// an `ask` member is not either. So which rule judges a request under the
/// bridge intent follows from its typed form alone.
#[test]
fn no_supervisor_bridge_command_decodes_as_a_wake_ask() {
    use meerkat_core::comms::PeerWakeAsk;
    for tag in RELEASED_BRIDGE_COMMAND_TAGS {
        let bare = serde_json::json!({ "command": tag });
        assert!(
            serde_json::from_value::<ReleasedBridgeCommand>(bare.clone()).is_ok(),
            "`{tag}` is a released command tag"
        );
        let current = meerkat_contracts::decode_bridge_command(bare.clone())
            .expect_err("a command with no payload is refused");
        assert!(
            !current.to_string().contains("unknown variant"),
            "`{tag}` is a command tag of this build: {current}"
        );
        assert!(
            serde_json::from_value::<PeerWakeAsk>(bare).is_err(),
            "the command `{tag}` is no ask"
        );

        // The most an ask can share with a command: every member of an ask,
        // and the command's tag beside them.
        let mut both = a_wake_ask();
        both["command"] = serde_json::json!(tag);
        let read = serde_json::from_value::<PeerWakeAsk>(both);
        assert!(
            read.is_err(),
            "an ask that also names the command `{tag}` is refused, read {read:?}"
        );
    }

    let mut untagged = a_wake_ask();
    untagged
        .as_object_mut()
        .expect("the ask is an object")
        .remove("ask");
    assert!(
        serde_json::from_value::<PeerWakeAsk>(untagged).is_err(),
        "a request without the ask's tag is no ask"
    );
}

// ---------------------------------------------------------------------------
// The ask at the contact
// ---------------------------------------------------------------------------

/// A wake ask for `recipient`, as a sender's router makes one.
fn wake_ask(recipient: meerkat_core::comms::PeerId) -> meerkat_comms::MessageKind {
    meerkat_comms::MessageKind::Request {
        intent: meerkat_core::comms::SUPERVISOR_BRIDGE_INTENT.to_string(),
        params: serde_json::to_value(meerkat_core::comms::PeerWakeAsk::PeerWake {
            recipient,
            envelope_id: uuid::Uuid::new_v4(),
        })
        .expect("the ask serializes"),
        blocks: None,
        reply_endpoint: None,
        content_taint: None,
        handling_mode: None,
        objective_id: None,
    }
}

/// The same signed ask handed to the contact a second time wakes nobody.
/// The wired sender's ask wakes its member; the member is made Dormant
/// again; the same ask, with the same id and the same bytes, is handed over
/// once more (by its sender here; anyone who saw it on the way could) and
/// the member stays Dormant. A new ask of the same sender still wakes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_ask_handed_to_the_contact_twice_wakes_once() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: one ask, handed over twice";
    let wired = Arc::new(spawn_peer_comms_endpoint("dormant-wake-replay-sender", true, None).await);
    let (mut mob, contact) = MobProcess::start(&wired.self_descriptor(), text).await;
    contact.install_on(&wired).await;
    let wake_contact = contact.contact();
    // The row hands the ask itself to the contact, through the sender's
    // router, so the sender trusts the contact here.
    wired.trust(wake_contact.clone()).await;
    let router = wired.runtime.router();

    let ask = wake_ask(contact.member.peer_id);
    let ask_id = uuid::Uuid::new_v4();
    let first = tokio::time::timeout(
        WAIT,
        router.send_with_id(wake_contact.peer_id, ask_id, ask.clone(), None),
    )
    .await;
    mob.wait_for_phase("live").await;
    mob.release_member().await;

    let second = tokio::time::timeout(
        WAIT,
        router.send_with_id(wake_contact.peer_id, ask_id, ask, None),
    )
    .await;
    let after_the_second = mob
        .first_report_other_than(&dormant_and_untouched(), QUIET)
        .await;

    let fresh = tokio::time::timeout(
        WAIT,
        router.send_with_id(
            wake_contact.peer_id,
            uuid::Uuid::new_v4(),
            wake_ask(contact.member.peer_id),
            None,
        ),
    )
    .await;
    let woken_by_the_fresh_ask = mob.wait_for_phase("live").await;
    mob.stop();

    assert!(
        matches!(&first, Ok(Ok(_))),
        "the contact takes the wired sender's ask: {first:?}"
    );
    assert_eq!(
        after_the_second, None,
        "the same ask handed over again wakes nobody; its second hand-over answered \
         {second:?}"
    );
    assert!(
        matches!(&fresh, Ok(Ok(_))),
        "the contact takes a new ask of the same sender: {fresh:?}"
    );
    assert_eq!(woken_by_the_fresh_ask.phase, "live");
}

/// A descriptor for a sender that is only a key the row holds: no runtime
/// listens for it, so the row makes every frame of that sender by hand.
fn key_only_sender(key: &meerkat_comms::Keypair) -> TrustedPeerDescriptor {
    let public = key.public_key();
    TrustedPeerDescriptor::unsigned_with_pubkey(
        "dormant-wake-key-only-sender",
        public.to_peer_id().to_string(),
        *public.as_bytes(),
        "tcp://127.0.0.1:9",
    )
    .expect("a descriptor for the row's own key")
}

/// One wake ask for `recipient` as a frame for the contact whose key is
/// `to`: it names the key `from` as its sender and carries the signature of
/// `signer`.
fn ask_frame(
    from: [u8; 32],
    to: [u8; 32],
    signer: &meerkat_comms::Keypair,
    recipient: meerkat_core::comms::PeerId,
) -> tokio_util::bytes::BytesMut {
    use tokio_util::codec::Encoder as _;

    let mut envelope = meerkat_comms::Envelope {
        id: uuid::Uuid::new_v4(),
        from: meerkat_comms::PubKey::new(from),
        to: meerkat_comms::PubKey::new(to),
        kind: wake_ask(recipient),
        sig: meerkat_comms::Signature::new([0u8; 64]),
    };
    envelope.sig = signer.sign(&envelope.signable_bytes());
    assert_eq!(
        envelope.verify(),
        *signer.public_key().as_bytes() == from,
        "the frame's signature verifies exactly when the named sender's key made it"
    );
    let mut frame = tokio_util::bytes::BytesMut::new();
    meerkat_comms::TransportCodec::new(1 << 20)
        .encode(
            meerkat_comms::EnvelopeFrame::from_envelope(envelope),
            &mut frame,
        )
        .expect("the envelope encodes");
    frame
}

/// The same ask as a frame that carries no signature: the zero bytes a
/// sender that does not sign leaves in the envelope.
fn unsigned_ask_frame(
    from: [u8; 32],
    to: [u8; 32],
    recipient: meerkat_core::comms::PeerId,
) -> tokio_util::bytes::BytesMut {
    use tokio_util::codec::Encoder as _;

    let envelope = meerkat_comms::Envelope {
        id: uuid::Uuid::new_v4(),
        from: meerkat_comms::PubKey::new(from),
        to: meerkat_comms::PubKey::new(to),
        kind: wake_ask(recipient),
        sig: meerkat_comms::Signature::new([0u8; 64]),
    };
    assert!(!envelope.verify(), "the zero bytes are no signature");
    let mut frame = tokio_util::bytes::BytesMut::new();
    meerkat_comms::TransportCodec::new(1 << 20)
        .encode(
            meerkat_comms::EnvelopeFrame::from_envelope(envelope),
            &mut frame,
        )
        .expect("the envelope encodes");
    frame
}

/// Write `bytes` on a connection of its own to the contact's listener, and
/// read what the contact sends back until it closes or a short wait ends.
async fn write_to_the_contact(address: &str, bytes: &[u8]) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let mut stream = tokio::net::TcpStream::connect(address)
        .await
        .expect("the contact's own listener takes a connection while the member is dormant");
    stream.write_all(bytes).await.expect("write to the contact");
    let mut answer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut answer)).await;
}

/// Only an ask its sender signed wakes. The sender is a key the row holds,
/// and every frame is made by hand and written to the contact's own
/// listener (the member's is gone). Bytes that are no envelope wake nobody.
/// The sender's ask under a signature another key made wakes nobody, and
/// neither does the same ask with no signature at all. The
/// same ask, built by the same function under the sender's own key, wakes
/// the member: so what the contact refused was the signature, not the
/// frame's form. A listener that did not require peer auth would take the
/// named key for the signer and wake at the forged frame.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forged_ask_and_a_bare_connection_at_the_contact_wake_nobody() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: nothing here is signed by the sender";
    let sender_key = meerkat_comms::Keypair::generate();
    let sender = key_only_sender(&sender_key);
    let (mut mob, contact) = MobProcess::start(&sender, text).await;
    let wake_contact = contact.contact();
    let contact_address = wake_contact.address.to_string();
    let contact_address = contact_address.trim_start_matches("tcp://");

    write_to_the_contact(contact_address, b"wake the member").await;
    let forged = ask_frame(
        sender.pubkey,
        wake_contact.pubkey,
        &meerkat_comms::Keypair::generate(),
        contact.member.peer_id,
    );
    write_to_the_contact(contact_address, &forged).await;
    // The sender's ask with no signature at all: the contact's own listener
    // requires one, whatever the sender's setting is.
    write_to_the_contact(
        contact_address,
        &unsigned_ask_frame(sender.pubkey, wake_contact.pubkey, contact.member.peer_id),
    )
    .await;
    let after_the_forgery = mob
        .first_report_other_than(&dormant_and_untouched(), QUIET)
        .await;

    let signed = ask_frame(
        sender.pubkey,
        wake_contact.pubkey,
        &sender_key,
        contact.member.peer_id,
    );
    write_to_the_contact(contact_address, &signed).await;
    let woken_by_the_signed_ask = mob.wait_for_phase("live").await;
    mob.stop();

    assert_eq!(
        after_the_forgery, None,
        "neither bytes that are no envelope, nor a forged ask, nor an unsigned one wake the member"
    );
    assert_eq!(woken_by_the_signed_ask.phase, "live");
}

/// One message with `body` for the key `to`, as a frame the key `signer`
/// names itself the sender of and signs.
fn message_frame(
    signer: &meerkat_comms::Keypair,
    to: [u8; 32],
    body: &str,
) -> tokio_util::bytes::BytesMut {
    use tokio_util::codec::Encoder as _;

    let mut envelope = meerkat_comms::Envelope {
        id: uuid::Uuid::new_v4(),
        from: signer.public_key(),
        to: meerkat_comms::PubKey::new(to),
        kind: meerkat_comms::MessageKind::Message {
            body: body.to_string(),
            blocks: None,
            content_taint: None,
            handling_mode: None,
            objective_id: None,
            in_reply_to: None,
        },
        sig: meerkat_comms::Signature::new([0u8; 64]),
    };
    envelope.sig = signer.sign(&envelope.signable_bytes());
    assert!(envelope.verify(), "the frame is signed by its sender");
    let mut frame = tokio_util::bytes::BytesMut::new();
    meerkat_comms::TransportCodec::new(1 << 20)
        .encode(
            meerkat_comms::EnvelopeFrame::from_envelope(envelope),
            &mut frame,
        )
        .expect("the envelope encodes");
    frame
}

/// Write `bytes` on a connection of its own to the listener at `address`
/// (a `tcp://` address), and read what it sends back until it closes or a
/// short wait ends.
async fn write_to_a_listener(address: &meerkat_core::comms::PeerAddress, bytes: &[u8]) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let address = address.to_string();
    let mut stream = tokio::net::TcpStream::connect(address.trim_start_matches("tcp://"))
        .await
        .expect("the listener takes a connection");
    stream
        .write_all(bytes)
        .await
        .expect("write to the listener");
    let mut answer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut answer)).await;
}

/// What a sender does with a wake contact: it sends it one ask for a send
/// whose peer refused the connection, and nothing else, and it does not
/// trust it. The contact here is a listener and a key the row holds; the
/// peer is a key nobody holds at a port nothing listens at.
///
/// Each of two sends hands the contact one frame: a request under the
/// supervisor bridge intent whose params are the ask for that peer, signed
/// by the sender, without the message's text. A message the contact's key
/// then signs and writes to the sender's own listener is not admitted. The
/// same message under a key the sender does trust is: so what the sender
/// refused was the contact, not the frame's form.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_contact_is_sent_one_ask_for_each_send_and_is_trusted_with_nothing() {
    use futures::StreamExt as _;

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: what a contact is sent";
    let sender =
        Arc::new(spawn_peer_comms_endpoint("dormant-wake-contact-sender", true, None).await);
    let sender_descriptor = sender.self_descriptor();

    let contact_key = meerkat_comms::Keypair::generate();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the row's contact listens");
    let contact = TrustedPeerDescriptor::unsigned_with_pubkey(
        "dormant-wake-row-contact",
        contact_key.public_key().to_peer_id().to_string(),
        *contact_key.public_key().as_bytes(),
        format!(
            "tcp://{}",
            listener.local_addr().expect("the contact's address")
        ),
    )
    .expect("a descriptor for the row's contact");
    let taken = Arc::new(tokio::sync::Mutex::new(
        Vec::<meerkat_comms::Envelope>::new(),
    ));
    let frames = Arc::clone(&taken);
    // The contact reads every frame of a connection, answers nothing, and
    // closes it once no further frame came for a moment.
    let accepting = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let mut framed = tokio_util::codec::FramedRead::new(
                stream,
                meerkat_comms::TransportCodec::new(1 << 20),
            );
            while let Ok(Some(Ok(frame))) =
                tokio::time::timeout(Duration::from_millis(500), framed.next()).await
            {
                frames.lock().await.push(frame.envelope);
            }
        }
    });

    let nowhere = meerkat_core::comms::PeerAddress::parse(format!(
        "tcp://127.0.0.1:{}",
        reserve_loopback_port()
    ))
    .expect("an address nothing listens at");
    let nobody = nobody_at(&nowhere);
    install_hold(&sender, &nobody, &contact).await;
    let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = sender.runtime.clone();
    let first = tokio::time::timeout(WAIT, send_peer_text(&runtime, nobody.peer_id, text))
        .await
        .expect("the first send ends");
    let second = tokio::time::timeout(WAIT, send_peer_text(&runtime, nobody.peer_id, text))
        .await
        .expect("the second send ends");

    let from_the_contact = "dormant wake: a message the contact signed";
    write_to_a_listener(
        &sender_descriptor.address,
        &message_frame(&contact_key, sender_descriptor.pubkey, from_the_contact),
    )
    .await;
    tokio::time::sleep(QUIET).await;
    let admitted_from_the_contact = sender.drain_message_bodies().await;

    let trusted_key = meerkat_comms::Keypair::generate();
    sender.trust(key_only_sender(&trusted_key)).await;
    let from_a_trusted_key = "dormant wake: a message a trusted key signed";
    write_to_a_listener(
        &sender_descriptor.address,
        &message_frame(&trusted_key, sender_descriptor.pubkey, from_a_trusted_key),
    )
    .await;
    let admitted_from_a_trusted_key = sender.wait_for_message_body(from_a_trusted_key, WAIT).await;
    accepting.abort();
    let taken = taken.lock().await.clone();

    assert!(
        first.is_err() && second.is_err(),
        "a contact that wakes nobody leaves the send's refusal: {first:?}, {second:?}"
    );
    assert_eq!(
        taken.len(),
        2,
        "the contact is sent one frame for each send and nothing else: {taken:?}"
    );
    for frame in &taken {
        assert!(
            frame.verify() && frame.from.as_bytes() == &sender_descriptor.pubkey,
            "the ask is signed by the sender: {frame:?}"
        );
        let meerkat_comms::MessageKind::Request { intent, params, .. } = &frame.kind else {
            panic!("the contact is sent a request, got {frame:?}");
        };
        assert_eq!(intent, meerkat_core::comms::SUPERVISOR_BRIDGE_INTENT);
        assert!(
            matches!(
                serde_json::from_value::<meerkat_core::comms::PeerWakeAsk>(params.clone()),
                Ok(meerkat_core::comms::PeerWakeAsk::PeerWake { recipient, .. })
                    if recipient == nobody.peer_id
            ),
            "the request's params are the ask for the peer: {params}"
        );
        assert!(
            !format!("{frame:?}").contains(text),
            "the ask does not hold the message's text"
        );
    }
    assert_eq!(
        admitted_from_the_contact,
        Vec::<String>::new(),
        "the sender admits nothing the contact's key signs"
    );
    assert!(
        admitted_from_a_trusted_key.is_ok(),
        "the same frame under a trusted key is admitted: {admitted_from_a_trusted_key:?}"
    );
}

/// An acknowledgement of the envelope `in_reply_to` for the key `to`, signed
/// by `signer`.
fn ack_envelope(
    signer: &meerkat_comms::Keypair,
    to: meerkat_comms::PubKey,
    in_reply_to: uuid::Uuid,
) -> meerkat_comms::Envelope {
    let mut envelope = meerkat_comms::Envelope {
        id: uuid::Uuid::new_v4(),
        from: signer.public_key(),
        to,
        kind: meerkat_comms::MessageKind::Ack { in_reply_to },
        sig: meerkat_comms::Signature::new([0u8; 64]),
    };
    envelope.sig = signer.sign(&envelope.signable_bytes());
    envelope
}

/// A member that was just woken can take a connection a moment before it
/// holds the sender's trust row, and closes it without an answer. The
/// sender hands the same envelope over again and the member takes it: one
/// send, one envelope id, no failure for the sender.
///
/// The contact and the peer are listeners and keys the row holds. The peer
/// listens only once the contact was asked, closes the first hand-over
/// unanswered and acknowledges the second.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hand_over_the_woken_peer_closes_unanswered_is_made_again() {
    use futures::{SinkExt as _, StreamExt as _};

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: handed over again";
    let sender = Arc::new(spawn_peer_comms_endpoint("dormant-wake-again-sender", true, None).await);

    let peer_key = meerkat_comms::Keypair::generate();
    let peer_port = reserve_loopback_port();
    let peer = TrustedPeerDescriptor::unsigned_with_pubkey(
        "dormant-wake-row-peer",
        peer_key.public_key().to_peer_id().to_string(),
        *peer_key.public_key().as_bytes(),
        format!("tcp://127.0.0.1:{peer_port}"),
    )
    .expect("a descriptor for the row's peer");
    let contact_key = meerkat_comms::Keypair::generate();
    let contact_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the row's contact listens");
    let contact = TrustedPeerDescriptor::unsigned_with_pubkey(
        "dormant-wake-row-contact",
        contact_key.public_key().to_peer_id().to_string(),
        *contact_key.public_key().as_bytes(),
        format!(
            "tcp://{}",
            contact_listener
                .local_addr()
                .expect("the contact's address")
        ),
    )
    .expect("a descriptor for the row's contact");
    install_hold(&sender, &peer, &contact).await;

    let serving = tokio::spawn(async move {
        let codec = || meerkat_comms::TransportCodec::new(1 << 20);
        // The contact acknowledges the one ask; only then does the peer
        // listen.
        let (stream, _) = contact_listener
            .accept()
            .await
            .expect("the ask's connection");
        let mut framed = tokio_util::codec::Framed::new(stream, codec());
        let ask = framed
            .next()
            .await
            .expect("the contact is sent a frame")
            .expect("the ask decodes")
            .envelope;
        framed
            .send(meerkat_comms::EnvelopeFrame::from_envelope(ack_envelope(
                &contact_key,
                ask.from,
                ask.id,
            )))
            .await
            .expect("the contact acknowledges the ask");
        let peer_listener = tokio::net::TcpListener::bind(("127.0.0.1", peer_port))
            .await
            .expect("the peer listens once it was asked for");
        // The first hand-over is read and closed without an answer.
        let (stream, _) = peer_listener.accept().await.expect("the first hand-over");
        let mut framed = tokio_util::codec::Framed::new(stream, codec());
        let first = framed
            .next()
            .await
            .expect("the first hand-over holds a frame")
            .expect("the first hand-over decodes")
            .envelope;
        drop(framed);
        // The second is acknowledged.
        let (stream, _) = peer_listener.accept().await.expect("the second hand-over");
        let mut framed = tokio_util::codec::Framed::new(stream, codec());
        let second = framed
            .next()
            .await
            .expect("the second hand-over holds a frame")
            .expect("the second hand-over decodes")
            .envelope;
        framed
            .send(meerkat_comms::EnvelopeFrame::from_envelope(ack_envelope(
                &peer_key,
                second.from,
                second.id,
            )))
            .await
            .expect("the peer acknowledges the second hand-over");
        (first.id, second.id)
    });

    let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = sender.runtime.clone();
    let sent = tokio::time::timeout(WAIT, send_peer_text(&runtime, peer.peer_id, text)).await;
    let handed = tokio::time::timeout(QUIET, serving).await;

    assert!(
        matches!(&sent, Ok(Ok(receipt)) if receipt_proves_admission(receipt)),
        "the send is acknowledged by the hand-over that was made again, got {sent:?}; the \
         peer saw {handed:?}"
    );
    assert!(
        matches!(&handed, Ok(Ok((first, second))) if first == second),
        "the same envelope, under the same id, is handed over twice: {handed:?}"
    );
}

/// A peer that closes every hand-over unanswered. The sender goes on
/// handing the same envelope over, under the same id, until the send's own
/// wait is used up, and then reads the typed ambiguous delivery: it is
/// never told the message arrived and never told nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hand_over_that_stays_unanswered_reads_an_ambiguous_delivery_when_the_wait_ends() {
    use futures::{SinkExt as _, StreamExt as _};

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: never answered";
    let sender =
        Arc::new(spawn_peer_comms_endpoint("dormant-wake-unanswered-sender", true, None).await);

    let peer_key = meerkat_comms::Keypair::generate();
    let peer_port = reserve_loopback_port();
    let peer = TrustedPeerDescriptor::unsigned_with_pubkey(
        "dormant-wake-row-silent-peer",
        peer_key.public_key().to_peer_id().to_string(),
        *peer_key.public_key().as_bytes(),
        format!("tcp://127.0.0.1:{peer_port}"),
    )
    .expect("a descriptor for the row's peer");
    let contact_key = meerkat_comms::Keypair::generate();
    let contact_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the row's contact listens");
    let contact = TrustedPeerDescriptor::unsigned_with_pubkey(
        "dormant-wake-row-contact",
        contact_key.public_key().to_peer_id().to_string(),
        *contact_key.public_key().as_bytes(),
        format!(
            "tcp://{}",
            contact_listener
                .local_addr()
                .expect("the contact's address")
        ),
    )
    .expect("a descriptor for the row's contact");
    install_hold(&sender, &peer, &contact).await;

    let handed = Arc::new(tokio::sync::Mutex::new(Vec::<uuid::Uuid>::new()));
    let seen = Arc::clone(&handed);
    let serving = tokio::spawn(async move {
        let codec = || meerkat_comms::TransportCodec::new(1 << 20);
        let (stream, _) = contact_listener
            .accept()
            .await
            .expect("the ask's connection");
        let mut framed = tokio_util::codec::Framed::new(stream, codec());
        let ask = framed
            .next()
            .await
            .expect("the contact is sent a frame")
            .expect("the ask decodes")
            .envelope;
        framed
            .send(meerkat_comms::EnvelopeFrame::from_envelope(ack_envelope(
                &contact_key,
                ask.from,
                ask.id,
            )))
            .await
            .expect("the contact acknowledges the ask");
        let peer_listener = tokio::net::TcpListener::bind(("127.0.0.1", peer_port))
            .await
            .expect("the peer listens once it was asked for");
        // Every hand-over is read and closed without an answer.
        while let Ok((stream, _)) = peer_listener.accept().await {
            let mut framed = tokio_util::codec::Framed::new(stream, codec());
            if let Some(Ok(frame)) = framed.next().await {
                seen.lock().await.push(frame.envelope.id);
            }
        }
    });

    let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = sender.runtime.clone();
    let sent = tokio::time::timeout(WAIT, send_peer_text(&runtime, peer.peer_id, text)).await;
    serving.abort();
    let handed = handed.lock().await.clone();

    assert!(
        matches!(
            &sent,
            Ok(Err(meerkat_core::SendError::AmbiguousDelivery { .. }))
        ),
        "a send whose every hand-over stayed unanswered reads an ambiguous delivery, got \
         {sent:?}"
    );
    assert!(
        handed.len() > 1 && handed.iter().all(|id| Some(id) == handed.first()),
        "the same envelope is handed over again and again under one id: {handed:?}"
    );
}

/// Only a hand-over that got no answer is made again. A peer that answers
/// the hand-over with a frame that is not its acknowledgement has answered:
/// the send ends there with a failure and the envelope is handed over once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hand_over_answered_with_no_acknowledgement_is_final() {
    use futures::{SinkExt as _, StreamExt as _};

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: answered, not acknowledged";
    let sender =
        Arc::new(spawn_peer_comms_endpoint("dormant-wake-answered-sender", true, None).await);

    let peer_key = meerkat_comms::Keypair::generate();
    let peer_port = reserve_loopback_port();
    let peer = TrustedPeerDescriptor::unsigned_with_pubkey(
        "dormant-wake-row-answering-peer",
        peer_key.public_key().to_peer_id().to_string(),
        *peer_key.public_key().as_bytes(),
        format!("tcp://127.0.0.1:{peer_port}"),
    )
    .expect("a descriptor for the row's peer");
    let contact_key = meerkat_comms::Keypair::generate();
    let contact_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the row's contact listens");
    let contact = TrustedPeerDescriptor::unsigned_with_pubkey(
        "dormant-wake-row-contact",
        contact_key.public_key().to_peer_id().to_string(),
        *contact_key.public_key().as_bytes(),
        format!(
            "tcp://{}",
            contact_listener
                .local_addr()
                .expect("the contact's address")
        ),
    )
    .expect("a descriptor for the row's contact");
    install_hold(&sender, &peer, &contact).await;

    let handed = Arc::new(tokio::sync::Mutex::new(Vec::<uuid::Uuid>::new()));
    let seen = Arc::clone(&handed);
    let serving = tokio::spawn(async move {
        let codec = || meerkat_comms::TransportCodec::new(1 << 20);
        let (stream, _) = contact_listener
            .accept()
            .await
            .expect("the ask's connection");
        let mut framed = tokio_util::codec::Framed::new(stream, codec());
        let ask = framed
            .next()
            .await
            .expect("the contact is sent a frame")
            .expect("the ask decodes")
            .envelope;
        framed
            .send(meerkat_comms::EnvelopeFrame::from_envelope(ack_envelope(
                &contact_key,
                ask.from,
                ask.id,
            )))
            .await
            .expect("the contact acknowledges the ask");
        let peer_listener = tokio::net::TcpListener::bind(("127.0.0.1", peer_port))
            .await
            .expect("the peer listens once it was asked for");
        // Every hand-over is answered with an acknowledgement of another
        // envelope: an answer, and not this envelope's acknowledgement.
        while let Ok((stream, _)) = peer_listener.accept().await {
            let mut framed = tokio_util::codec::Framed::new(stream, codec());
            if let Some(Ok(frame)) = framed.next().await {
                seen.lock().await.push(frame.envelope.id);
                let _ = framed
                    .send(meerkat_comms::EnvelopeFrame::from_envelope(ack_envelope(
                        &peer_key,
                        frame.envelope.from,
                        uuid::Uuid::new_v4(),
                    )))
                    .await;
            }
        }
    });

    let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = sender.runtime.clone();
    let sent = tokio::time::timeout(WAIT, send_peer_text(&runtime, peer.peer_id, text)).await;
    tokio::time::sleep(QUIET).await;
    serving.abort();
    let handed = handed.lock().await.clone();

    assert!(
        matches!(&sent, Ok(Err(_))),
        "an answer that is no acknowledgement fails the send: {sent:?}"
    );
    assert_eq!(
        handed.len(),
        1,
        "an answered hand-over is not made again: {handed:?}"
    );
}

/// The fixture endpoint's acknowledgement wait: the one wait of a send.
const SENDS_WAIT: Duration = Duration::from_secs(30);

/// A sender that holds a key nobody holds, at an address nothing listens
/// at, with `contact` as that key's wake contact.
async fn a_sender_whose_peer_never_listens(
    name: &str,
    contact: &TrustedPeerDescriptor,
) -> (Arc<support::PeerCommsEndpoint>, TrustedPeerDescriptor) {
    let sender = Arc::new(spawn_peer_comms_endpoint(name, true, None).await);
    let nowhere = meerkat_core::comms::PeerAddress::parse(format!(
        "tcp://127.0.0.1:{}",
        reserve_loopback_port()
    ))
    .expect("an address nothing listens at");
    let nobody = nobody_at(&nowhere);
    install_hold(&sender, &nobody, contact).await;
    (sender, nobody)
}

/// Send `text` to `peer` and say what the send answered and how long it
/// took. A send that is still running after two waits is given up.
async fn send_and_time(
    sender: &Arc<support::PeerCommsEndpoint>,
    peer: meerkat_core::comms::PeerId,
    text: &str,
) -> (
    Result<Result<SendReceipt, meerkat_core::SendError>, tokio::time::error::Elapsed>,
    Duration,
) {
    let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = sender.runtime.clone();
    let started = Instant::now();
    let sent = tokio::time::timeout(SENDS_WAIT * 2, send_peer_text(&runtime, peer, text)).await;
    (sent, started.elapsed())
}

/// A descriptor for a contact whose key the row holds, at `address`.
fn a_contact_at(
    key: &meerkat_comms::Keypair,
    address: std::net::SocketAddr,
) -> TrustedPeerDescriptor {
    TrustedPeerDescriptor::unsigned_with_pubkey(
        "dormant-wake-row-contact",
        key.public_key().to_peer_id().to_string(),
        *key.public_key().as_bytes(),
        format!("tcp://{address}"),
    )
    .expect("a descriptor for the row's contact")
}

/// The ask and the redial share the send's one wait, which begins when the
/// peer's address refused the connection. The contact here acknowledges the
/// ask only after two thirds of that wait, and nothing ever listens at the
/// peer's address: the send ends with its failure when that one wait is
/// used up, not a second whole wait after the contact answered.
///
/// The connect to the contact runs under the same deadline in the code. This
/// row does not exercise it: its contact takes the connection at once.
/// `a_contact_that_takes_no_connection_leaves_the_sends_failure_within_its_wait`
/// does, on Linux.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_contact_does_not_lengthen_the_sends_wait() {
    use futures::{SinkExt as _, StreamExt as _};

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let contact_key = meerkat_comms::Keypair::generate();
    let contact_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the row's contact listens");
    let contact = a_contact_at(
        &contact_key,
        contact_listener
            .local_addr()
            .expect("the contact's address"),
    );
    let (sender, nobody) =
        a_sender_whose_peer_never_listens("dormant-wake-slow-sender", &contact).await;

    let serving = tokio::spawn(async move {
        let (stream, _) = contact_listener
            .accept()
            .await
            .expect("the ask's connection");
        let mut framed =
            tokio_util::codec::Framed::new(stream, meerkat_comms::TransportCodec::new(1 << 20));
        let ask = framed
            .next()
            .await
            .expect("the contact is sent a frame")
            .expect("the ask decodes")
            .envelope;
        tokio::time::sleep(SENDS_WAIT * 2 / 3).await;
        let _ = framed
            .send(meerkat_comms::EnvelopeFrame::from_envelope(ack_envelope(
                &contact_key,
                ask.from,
                ask.id,
            )))
            .await;
        // The connection stays open until the row ends.
        tokio::time::sleep(WAIT).await;
    });

    let (sent, took) = send_and_time(&sender, nobody.peer_id, "dormant wake: a slow contact").await;
    serving.abort();

    assert!(
        matches!(&sent, Ok(Err(_))),
        "a send that woke nobody reads its failure: {sent:?}"
    );
    assert!(
        took < SENDS_WAIT + Duration::from_secs(8),
        "the send ended {took:?} after it began; the ask and the redial share one wait of \
         {SENDS_WAIT:?}"
    );
}

/// A contact that takes the connection and the ask and answers nothing
/// leaves the send its failure within the send's one wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_contact_that_answers_nothing_leaves_the_sends_failure_within_its_wait() {
    use futures::StreamExt as _;

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let contact_key = meerkat_comms::Keypair::generate();
    let contact_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the row's contact listens");
    let contact = a_contact_at(
        &contact_key,
        contact_listener
            .local_addr()
            .expect("the contact's address"),
    );
    let (sender, nobody) =
        a_sender_whose_peer_never_listens("dormant-wake-silent-sender", &contact).await;

    let serving = tokio::spawn(async move {
        let (stream, _) = contact_listener
            .accept()
            .await
            .expect("the ask's connection");
        let mut framed =
            tokio_util::codec::Framed::new(stream, meerkat_comms::TransportCodec::new(1 << 20));
        let _ask = framed.next().await;
        // The ask is read, never answered, and the connection stays open.
        tokio::time::sleep(SENDS_WAIT * 3).await;
    });

    let (sent, took) =
        send_and_time(&sender, nobody.peer_id, "dormant wake: a silent contact").await;
    serving.abort();

    assert!(
        matches!(&sent, Ok(Err(_))),
        "a send whose contact answered nothing reads its failure: {sent:?}"
    );
    assert!(
        took < SENDS_WAIT + Duration::from_secs(8),
        "the send ended {took:?} after it began; its one wait is {SENDS_WAIT:?}"
    );
}

/// A contact whose address takes no connection at all (the connect neither
/// succeeds nor is refused) leaves the send its failure within the send's
/// one wait. The address is a listener whose queue the row has filled and
/// never empties, so a further connect is left waiting.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_contact_that_takes_no_connection_leaves_the_sends_failure_within_its_wait() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let contact_key = meerkat_comms::Keypair::generate();
    let socket = tokio::net::TcpSocket::new_v4().expect("a socket for the row's contact");
    socket
        .bind(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
        .expect("bind the row's contact");
    let full = socket.listen(1).expect("the row's contact listens");
    let address = full.local_addr().expect("the contact's address");
    // Connections the listener never accepts fill its queue; the first one
    // that does not complete within a moment shows that the queue is full.
    let mut held = Vec::new();
    let mut is_full = false;
    for _ in 0..64 {
        match tokio::time::timeout(
            Duration::from_millis(500),
            tokio::net::TcpStream::connect(address),
        )
        .await
        {
            Ok(Ok(stream)) => held.push(stream),
            Ok(Err(error)) => panic!("the contact's listener refused a connection: {error}"),
            Err(_) => {
                is_full = true;
                break;
            }
        }
    }
    assert!(
        is_full,
        "staging: a connect to the full listener is left waiting ({} taken)",
        held.len()
    );
    let contact = a_contact_at(&contact_key, address);
    let (sender, nobody) =
        a_sender_whose_peer_never_listens("dormant-wake-swallowed-sender", &contact).await;

    let (sent, took) =
        send_and_time(&sender, nobody.peer_id, "dormant wake: no connection taken").await;
    drop(held);
    drop(full);

    assert!(
        matches!(&sent, Ok(Err(_))),
        "a send whose contact took no connection reads its failure: {sent:?}"
    );
    assert!(
        took < SENDS_WAIT + Duration::from_secs(8),
        "the send ended {took:?} after it began; its one wait is {SENDS_WAIT:?}"
    );
}

/// The member this process's own mob spawns, in the rows whose sender is a
/// member of a mob.
const SENDING_MEMBER: &str = "s1";

/// A mob in this process with one member on socket comms, built.
async fn a_mob_with_a_sending_member(name: &str) -> ControllingMob {
    use_socket_member_comms_in_this_process(std::net::SocketAddr::from((
        [127, 0, 0, 1],
        reserve_loopback_port(),
    )));
    let sending = create_controlling_mob(name).await;
    sending
        .handle
        .spawn_spec(SpawnMemberSpec::new("worker", SENDING_MEMBER))
        .await
        .expect("spawn the sending member");
    sending
}

/// The sending member's own descriptor, as its mob publishes it.
async fn sending_member_descriptor(sending: &ControllingMob) -> TrustedPeerDescriptor {
    sending
        .handle
        .member_peer_endpoint(&identity(SENDING_MEMBER))
        .await
        .expect("read the sending member's endpoint")
        .expect("the sending member publishes an endpoint")
        .descriptor
}

/// Send `text` to `peer` as the sending member, from the comms runtime the
/// member holds now.
async fn send_as_the_sending_member(
    sending: &ControllingMob,
    peer: meerkat_core::comms::PeerId,
    text: &str,
) -> Result<Result<SendReceipt, meerkat_core::SendError>, tokio::time::error::Elapsed> {
    let session = sending.member_session_id(&identity(SENDING_MEMBER)).await;
    let runtime = sending.member_comms_runtime(&session).await;
    tokio::time::timeout(WAIT, send_peer_text(&runtime, peer, text)).await
}

/// The sender is a member of a mob in this process. Its mob wired it to the
/// dormant member of the mob in the other process, as a host does with the
/// endpoint that mob gave. Wired alone, its send reads the refusal it read
/// before and the other member stays Dormant. Once its mob recorded the
/// contact that came with the endpoint
/// (`MobHandle::record_external_peer_wake_contact`), its send wakes the
/// other member, which takes the message once.
///
/// The record outlives the sending member's own rest: both members are
/// released, the sending member is built again, and its next send wakes the
/// other member again, on the runtime it was built with.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_of_a_mob_wakes_a_dormant_member_of_another_mob_once_its_mob_recorded_the_contact()
{
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: from a member of another mob";
    let sending = a_mob_with_a_sending_member("dormant-wake-sending").await;
    let sender = sending_member_descriptor(&sending).await;
    let (mut mob, contact) = MobProcess::start(&sender, text).await;
    let peer = contact.member.clone();

    sending
        .handle
        .wire(
            identity(SENDING_MEMBER),
            meerkat_mob::PeerTarget::External(peer.clone()),
        )
        .await
        .expect("the sending member is wired to the other mob's member");
    wait_until("the sending member's external route to settle", || async {
        sending
            .handle
            .route_installs()
            .await
            .is_ok_and(|installs| installs.complete && installs.outstanding_external.is_empty())
    })
    .await;

    let wired_alone = send_as_the_sending_member(&sending, peer.peer_id, text).await;
    let after_wired_alone = mob
        .first_report_other_than(&dormant_and_untouched(), QUIET)
        .await;

    sending
        .handle
        .record_external_peer_wake_contact(
            &identity(SENDING_MEMBER),
            peer.name.as_str(),
            Some(contact.contact()),
        )
        .await
        .expect("the sending mob records the contact of its member's peer");
    let with_the_contact = send_as_the_sending_member(&sending, peer.peer_id, text).await;
    let after_the_contact = mob.report_after_a_delivery().await;

    // Both members rest; the sending member is built again.
    mob.release_member().await;
    wait_until("the sending member to be released", || async {
        sending
            .handle
            .release_member(&identity(SENDING_MEMBER))
            .await
            .is_ok()
    })
    .await;
    wait_until("the sending member to be Dormant", || async {
        sending
            .handle
            .member_materialization_for_test(&identity(SENDING_MEMBER))
            == Some(MemberMaterializationPhase::Dormant)
    })
    .await;
    sending
        .handle
        .ensure_member_live(&identity(SENDING_MEMBER))
        .await
        .expect("the sending member is built again");
    let built_again = send_as_the_sending_member(&sending, peer.peer_id, text).await;
    let after_built_again = mob.report_after_deliveries(2).await;
    let log = mob.child_log();
    mob.stop();

    assert!(
        matches!(&wired_alone, Ok(Err(_))),
        "wired alone, the send reads a refusal: {wired_alone:?}"
    );
    assert_eq!(
        after_wired_alone, None,
        "wired alone, the send wakes nobody"
    );
    assert!(
        matches!(&with_the_contact, Ok(Ok(receipt)) if receipt_proves_admission(receipt)),
        "with the contact recorded the other member admits the send, got \
         {with_the_contact:?}; its mob reports {after_the_contact:?}; its log: {log}"
    );
    assert_eq!(after_the_contact, live_with_the_text_once());
    assert!(
        matches!(&built_again, Ok(Ok(receipt)) if receipt_proves_admission(receipt)),
        "built again, the sending member's send is admitted, got {built_again:?}; the other \
         mob reports {after_built_again:?}; its log: {log}"
    );
    assert_eq!(
        after_built_again,
        MemberReport {
            phase: "live".to_string(),
            rows_holding_text: 2,
        },
        "the other member took the second message once"
    );
}

/// A mob records a contact only for a peer its member is wired to, and
/// answers a typed wiring failure for any other name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mob_records_a_contact_only_for_a_peer_its_member_is_wired_to() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let sending = a_mob_with_a_sending_member("dormant-wake-recording").await;
    let contact = key_only_sender(&meerkat_comms::Keypair::generate());

    let unwired = sending
        .handle
        .record_external_peer_wake_contact(
            &identity(SENDING_MEMBER),
            "a-peer-nobody-wired",
            Some(contact),
        )
        .await;

    assert!(
        matches!(&unwired, Err(meerkat_mob::MobError::WiringError(_))),
        "a contact for a peer the member is not wired to is refused: {unwired:?}"
    );
}

/// A contact the row holds. It takes every connection, reads one frame,
/// counts it and closes the connection unanswered, so a send that asked it
/// reads its failure at once and the row reads how many asks it was sent.
struct CountingContact {
    descriptor: TrustedPeerDescriptor,
    asks: Arc<std::sync::atomic::AtomicUsize>,
    serving: tokio::task::JoinHandle<()>,
}

impl CountingContact {
    async fn start() -> Self {
        use futures::StreamExt as _;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the row's contact listens");
        let descriptor = a_contact_at(
            &meerkat_comms::Keypair::generate(),
            listener.local_addr().expect("the contact's address"),
        );
        let asks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&asks);
        let serving = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut framed = tokio_util::codec::Framed::new(
                    stream,
                    meerkat_comms::TransportCodec::new(1 << 20),
                );
                if matches!(framed.next().await, Some(Ok(_))) {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            }
        });
        Self {
            descriptor,
            asks,
            serving,
        }
    }

    fn asks(&self) -> usize {
        self.asks.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for CountingContact {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

/// A peer whose key nobody holds, at an address nothing listens at.
fn a_peer_nothing_listens_at() -> TrustedPeerDescriptor {
    nobody_at(
        &meerkat_core::comms::PeerAddress::parse(format!(
            "tcp://127.0.0.1:{}",
            reserve_loopback_port()
        ))
        .expect("an address nothing listens at"),
    )
}

/// Wire the sending member to `peer` and wait for its route.
async fn wire_the_sending_member(sending: &ControllingMob, peer: &TrustedPeerDescriptor) {
    sending
        .handle
        .wire(
            identity(SENDING_MEMBER),
            meerkat_mob::PeerTarget::External(peer.clone()),
        )
        .await
        .expect("the sending member is wired to the peer");
    wait_until("the sending member's external route to settle", || async {
        sending
            .handle
            .route_installs()
            .await
            .is_ok_and(|installs| installs.complete && installs.outstanding_external.is_empty())
    })
    .await;
}

/// Give the sending mob `contact` as the wake contact of its member's `peer`.
async fn record_the_contact(
    sending: &ControllingMob,
    peer: &TrustedPeerDescriptor,
    contact: &CountingContact,
) {
    sending
        .handle
        .record_external_peer_wake_contact(
            &identity(SENDING_MEMBER),
            peer.name.as_str(),
            Some(contact.descriptor.clone()),
        )
        .await
        .expect("the sending mob records the contact of its member's peer");
}

/// A contact that is not the supervisor of the mob that holds the peer wakes
/// nobody. The sending member is wired to the dormant member of the mob in
/// the other process, and its mob is given a contact of another mob: its own
/// supervisor, which holds no such member. That supervisor takes the ask and
/// serves nothing: the other member stays Dormant and the send reads its
/// failure. Given the contact that came with the member's endpoint, the same
/// member's next send wakes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_contact_of_a_mob_that_does_not_hold_the_peer_wakes_nobody() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: a contact of another mob";
    let sending = a_mob_with_a_sending_member("dormant-wake-other-contact").await;
    let sender = sending_member_descriptor(&sending).await;
    let (mut mob, contact) = MobProcess::start(&sender, text).await;
    let peer = contact.member.clone();
    wire_the_sending_member(&sending, &peer).await;

    let another_mobs_contact = sending
        .handle
        .member_peer_endpoint(&identity(SENDING_MEMBER))
        .await
        .expect("read the sending member's endpoint")
        .expect("the sending member publishes an endpoint")
        .wake_contact
        .expect("the sending mob gives a wake contact of its own");
    sending
        .handle
        .record_external_peer_wake_contact(
            &identity(SENDING_MEMBER),
            peer.name.as_str(),
            Some(another_mobs_contact),
        )
        .await
        .expect("the sending mob records the contact it was given");
    let through_another_mob = send_as_the_sending_member(&sending, peer.peer_id, text).await;
    let after_another_mob = mob
        .first_report_other_than(&dormant_and_untouched(), QUIET)
        .await;

    sending
        .handle
        .record_external_peer_wake_contact(
            &identity(SENDING_MEMBER),
            peer.name.as_str(),
            Some(contact.contact()),
        )
        .await
        .expect("the sending mob records the contact of its member's peer");
    let through_its_own_mob = send_as_the_sending_member(&sending, peer.peer_id, text).await;
    let after_its_own_mob = mob.report_after_a_delivery().await;
    let log = mob.child_log();
    mob.stop();

    assert!(
        matches!(&through_another_mob, Ok(Err(_))),
        "a send that asked another mob's contact reads its failure: {through_another_mob:?}"
    );
    assert_eq!(
        after_another_mob, None,
        "another mob's contact wakes nobody"
    );
    assert!(
        matches!(&through_its_own_mob, Ok(Ok(receipt)) if receipt_proves_admission(receipt)),
        "with the contact of the member's own mob the send is admitted, got \
         {through_its_own_mob:?}; its mob reports {after_its_own_mob:?}; its log: {log}"
    );
    assert_eq!(after_its_own_mob, live_with_the_text_once());
}

/// A contact ends with its edge. The sending member is wired to a peer
/// nothing listens at and its mob is given a contact: a send asks the
/// contact once. The member is unwired and wired to the same peer again,
/// with no contact given: the next send asks nobody. Given again, the
/// contact is asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_wired_again_without_a_contact_is_not_asked_through_the_old_one() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: an edge that ended";
    let sending = a_mob_with_a_sending_member("dormant-wake-edge-end").await;
    let peer = a_peer_nothing_listens_at();
    let contact = CountingContact::start().await;

    wire_the_sending_member(&sending, &peer).await;
    record_the_contact(&sending, &peer, &contact).await;
    let with_the_contact = send_as_the_sending_member(&sending, peer.peer_id, text).await;
    let asks_with_the_contact = contact.asks();

    sending
        .handle
        .unwire(
            identity(SENDING_MEMBER),
            meerkat_mob::PeerTarget::External(peer.clone()),
        )
        .await
        .expect("the sending member is unwired from the peer");
    wire_the_sending_member(&sending, &peer).await;
    let wired_again = send_as_the_sending_member(&sending, peer.peer_id, text).await;
    let asks_wired_again = contact.asks();

    record_the_contact(&sending, &peer, &contact).await;
    let given_again = send_as_the_sending_member(&sending, peer.peer_id, text).await;
    let asks_given_again = contact.asks();

    for sent in [&with_the_contact, &wired_again, &given_again] {
        assert!(
            matches!(sent, Ok(Err(_))),
            "a send to a peer nothing wakes reads its failure: {sent:?}"
        );
    }
    assert_eq!(asks_with_the_contact, 1, "the send asked the contact once");
    assert_eq!(
        asks_wired_again, 1,
        "wired again without a contact, the send asked nobody"
    );
    assert_eq!(
        asks_given_again, 2,
        "given again, the contact is asked again"
    );
}

/// The contact is a cache the host supplies: it does not outlive the mob's
/// process. After the mob starts again over the same stores the member is
/// still wired to its peer, and a send asks nobody until the host gives the
/// contact again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_restart_nothing_is_asked_through_a_contact_that_was_not_given_again() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let text = "dormant wake: a mob that started again";
    let sending = a_mob_with_a_sending_member("dormant-wake-restart").await;
    let peer = a_peer_nothing_listens_at();
    let contact = CountingContact::start().await;

    wire_the_sending_member(&sending, &peer).await;
    record_the_contact(&sending, &peer, &contact).await;
    let before = send_as_the_sending_member(&sending, peer.peer_id, text).await;
    let asks_before = contact.asks();

    let sending = sending.restart().await;
    sending
        .handle
        .ensure_member_live(&identity(SENDING_MEMBER))
        .await
        .expect("the sending member is built after the restart");
    wait_until(
        "the restarted member's external route to settle",
        || async {
            sending
                .handle
                .route_installs()
                .await
                .is_ok_and(|installs| installs.complete && installs.outstanding_external.is_empty())
        },
    )
    .await;
    let restarted = send_as_the_sending_member(&sending, peer.peer_id, text).await;
    let asks_restarted = contact.asks();

    record_the_contact(&sending, &peer, &contact).await;
    let given_again = send_as_the_sending_member(&sending, peer.peer_id, text).await;
    let asks_given_again = contact.asks();

    for sent in [&before, &restarted, &given_again] {
        assert!(
            matches!(sent, Ok(Err(_))),
            "a send to a peer nothing wakes reads its failure: {sent:?}"
        );
    }
    assert_eq!(asks_before, 1, "the send asked the contact once");
    assert_eq!(
        without_envelope_ids(&format!("{restarted:?}")),
        without_envelope_ids(&format!("{before:?}")),
        "after the restart the send reads the refusal of the peer's own address, as the send \
         whose contact answered nothing did"
    );
    assert_eq!(
        asks_restarted, 1,
        "after the restart the send asked nobody: the contact was not given again"
    );
    assert_eq!(
        asks_given_again, 2,
        "given again after the restart, the contact is asked again"
    );
}
