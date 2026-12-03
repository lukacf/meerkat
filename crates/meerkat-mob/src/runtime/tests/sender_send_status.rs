//! A sender reads, later, what became of its own send, through the comms
//! tools its model calls: real members of a mob, real comms between their
//! sessions and the real runtime under each.
//!
//! A member sends a wired peer a plain message with `send_message` and keeps
//! the envelope id the receipt carries. With that id alone it asks
//! `send_status`:
//!
//! - when it sent the message (its own clock, recorded at the send);
//! - while the peer has not run the message, that it is queued and for how
//!   long, by the peer's own clocks;
//! - once a run of the peer took the message and finished with it, that it
//!   finished; when the run failed, that it failed.
//!
//! The answer is a view of the row the peer's runtime already keeps for the
//! input it admitted. Asking is a read of the sender's own send and no
//! message to the peer: nothing is delivered to the receiving member,
//! nothing is queued for it, and its inbox and its input ledger are the
//! same after the question as before it.
//!
//! A peer that cannot be asked is not guessed about. After an unwire the
//! read carries the last state the sender recorded and says the peer is not
//! reachable. A receiver the mob retires answers, once, that what waited
//! there ended before any run took it; the sender's record takes that end,
//! and the read says it after the receiver is gone.
//!
//! A member that did not make the send reads nothing of it: its session has
//! no record under that id, and it is answered exactly as for an id nobody
//! ever sent.

use super::*;

/// Bound for steps that must happen promptly; it only turns a hang into a
/// failure.
const STEP: Duration = Duration::from_secs(15);

const SENDER: &str = "l-status-sender";
const RECEIVER: &str = "l-status-receiver";
const BYSTANDER: &str = "l-status-bystander";

const BODY: &str = "review the draft when you get to it";

struct Trio {
    handle: MobHandle,
    service: Arc<RuntimeBackedRealCommsSessionService>,
    sid_receiver: SessionId,
    receiver_comms: Arc<meerkat_comms::CommsRuntime>,
    sender_comms: Arc<meerkat_comms::CommsRuntime>,
    bystander_comms: Arc<meerkat_comms::CommsRuntime>,
    /// The receiver's peer id as the sender's `peers` tool lists it.
    receiver_peer_id: String,
}

async fn spawn_lead(handle: &MobHandle, identity: &str) -> SessionId {
    handle
        .spawn(
            ProfileName::from("lead"),
            AgentIdentity::from(identity),
            None,
        )
        .await
        .unwrap_or_else(|error| panic!("spawn {identity}: {error}"))
        .bridge_session_id()
        .expect("session-backed")
        .clone()
}

/// Three members, kicked off and idle: the sender, the receiver, and a
/// bystander wired to both of them.
async fn wired_trio() -> Trio {
    let (handle, service) =
        create_test_mob_with_runtime_backed_real_comms(sample_definition()).await;
    service.set_keep_alive_turns_complete_immediately(true);
    let sid_sender = spawn_lead(&handle, SENDER).await;
    let sid_receiver = spawn_lead(&handle, RECEIVER).await;
    let sid_bystander = spawn_lead(&handle, BYSTANDER).await;
    for (a, b) in [
        (SENDER, RECEIVER),
        (BYSTANDER, RECEIVER),
        (BYSTANDER, SENDER),
    ] {
        handle
            .wire(AgentIdentity::from(a), AgentIdentity::from(b))
            .await
            .unwrap_or_else(|error| panic!("wire {a} and {b}: {error}"));
    }
    handle
        .wait_for_ready(Some(Duration::from_secs(5)))
        .await
        .expect("the mob is ready");
    handle
        .wait_for_members_kickoff_complete(
            &[
                AgentIdentity::from(SENDER),
                AgentIdentity::from(RECEIVER),
                AgentIdentity::from(BYSTANDER),
            ],
            Some(Duration::from_secs(5)),
        )
        .await
        .expect("the kickoff turns settle");
    let sender_comms = service
        .real_comms(&sid_sender)
        .await
        .expect("the sender's comms");
    let bystander_comms = service
        .real_comms(&sid_bystander)
        .await
        .expect("the bystander's comms");
    let receiver_comms = service
        .real_comms(&sid_receiver)
        .await
        .expect("the receiver's comms");
    let receiver_peer_id = mcp_peer_id_for(&sender_comms, &test_comms_name("lead", RECEIVER)).await;
    Trio {
        handle,
        service,
        sid_receiver,
        receiver_comms,
        sender_comms,
        bystander_comms,
        receiver_peer_id,
    }
}

/// Hold the receiver's run starts, as its host does while it recovers the
/// session: what is sent to it is admitted and stays queued, and no run
/// takes it.
async fn hold_the_receivers_run_starts(trio: &Trio) {
    trio.service
        .runtime_adapter
        .hold_run_starts(
            &trio.sid_receiver,
            meerkat_runtime::RunStartHoldReason::HostRecovery,
        )
        .await
        .expect("the receiver's run starts are held");
}

async fn release_the_receivers_run_starts(trio: &Trio) {
    trio.service
        .runtime_adapter
        .release_run_starts(
            &trio.sid_receiver,
            meerkat_runtime::RunStartHoldReason::HostRecovery,
        )
        .await
        .expect("the receiver's run starts are released");
}

/// The sender's model calls `send_message`; the envelope id of its receipt.
async fn send_message_by_tool(trio: &Trio) -> String {
    send_by_tool(
        trio,
        "send_message",
        serde_json::json!({
            "peer_id": trio.receiver_peer_id,
            "body": BODY,
            "handling_mode": "queue",
        }),
    )
    .await
}

/// The sender's model calls `send_request`; the envelope id of its receipt.
async fn send_request_by_tool(trio: &Trio) -> String {
    send_by_tool(
        trio,
        "send_request",
        serde_json::json!({
            "peer_id": trio.receiver_peer_id,
            "intent": "checksum_token",
            "params": { "subject": "alpha beta gamma" },
            "handling_mode": "queue",
        }),
    )
    .await
}

async fn send_by_tool(trio: &Trio, tool: &str, args: serde_json::Value) -> String {
    let ctx = mcp_tool_context_for(&trio.sender_comms);
    let sent = tokio::time::timeout(STEP, meerkat_comms::handle_tools_call(&ctx, tool, &args))
        .await
        .unwrap_or_else(|_| panic!("{tool} returns"))
        .unwrap_or_else(|error| panic!("{tool} is accepted: {error}"));
    assert_eq!(sent["status"], "sent", "the send's answer: {sent}");
    sent["receipt"]["envelope_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the receipt carries an envelope id: {sent}"))
        .to_string()
}

/// A member's model calls `send_status` with an envelope id.
async fn send_status_by_tool(
    comms: &Arc<meerkat_comms::CommsRuntime>,
    envelope_id: &str,
) -> serde_json::Value {
    let ctx = mcp_tool_context_for(comms);
    tokio::time::timeout(
        STEP,
        meerkat_comms::handle_tools_call(
            &ctx,
            "send_status",
            &serde_json::json!({ "envelope_id": envelope_id }),
        ),
    )
    .await
    .expect("send_status returns")
    .unwrap_or_else(|error| panic!("send_status answers: {error}"))
}

/// What the receiving member holds: its inbox as its comms runtime
/// snapshots it (entries, claims and every counter), the inputs its runtime
/// has admitted and not ended, and how many prompts its runs were shown.
#[derive(Debug, PartialEq)]
struct ReceiverSurface {
    inbox: meerkat_core::interaction::PeerIngressQueueSnapshot,
    active_inputs: Vec<meerkat_core::InputId>,
    prompts_shown: usize,
}

async fn receiver_surface(trio: &Trio) -> ReceiverSurface {
    use meerkat_runtime::service_ext::SessionServiceRuntimeExt as _;
    let inbox = CoreCommsRuntime::peer_ingress_queue_snapshot(&*trio.receiver_comms)
        .await
        .expect("the receiver's inbox is readable");
    let mut active_inputs = trio
        .service
        .runtime_adapter
        .list_active_inputs(&trio.sid_receiver)
        .await
        .expect("the receiver's ledger is readable");
    active_inputs.sort_by_key(ToString::to_string);
    let prompts_shown = trio
        .service
        .applied_runtime_prompts(&trio.sid_receiver)
        .await
        .len();
    ReceiverSurface {
        inbox,
        active_inputs,
        prompts_shown,
    }
}

/// The receiver's surface once its runtime holds the sent message as its
/// one admitted input and its inbox is empty again.
async fn receiver_surface_with_the_message_admitted(trio: &Trio) -> ReceiverSurface {
    tokio::time::timeout(STEP, async {
        loop {
            let surface = receiver_surface(trio).await;
            if surface.active_inputs.len() == 1 && surface.inbox.total_count == 0 {
                break surface;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the receiver's runtime admits the message")
}

fn queued_for_ms(status: &serde_json::Value) -> u64 {
    status["queued_for_ms"]
        .as_u64()
        .unwrap_or_else(|| panic!("a queued send says for how long: {status}"))
}

/// QUEUED, THEN FINISHED. The receiver's run starts are held, so the message
/// is admitted and stays queued. The sender reads when it sent it and how
/// long it has been queued; once the hold is lifted and a run of the receiver
/// finished with the message, it reads that.
#[tokio::test]
async fn a_sender_reads_when_it_sent_how_long_its_message_is_queued_and_that_it_finished() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;

    let before = chrono::Utc::now();
    let envelope_id = send_message_by_tool(&trio).await;
    let after = chrono::Utc::now();
    let admitted = receiver_surface_with_the_message_admitted(&trio).await;

    let first = send_status_by_tool(&trio.sender_comms, &envelope_id).await;
    assert_eq!(first["envelope_id"], envelope_id.as_str(), "{first}");
    assert_eq!(first["peer_id"], trio.receiver_peer_id.as_str(), "{first}");
    assert_eq!(first["state"], "queued", "{first}");
    let sent_at = first["sent_at"]
        .as_str()
        .unwrap_or_else(|| panic!("the read says when the send happened: {first}"));
    let sent_at = chrono::DateTime::parse_from_rfc3339(sent_at)
        .unwrap_or_else(|error| panic!("sent_at is a timestamp ({error}): {first}"))
        .with_timezone(&chrono::Utc);
    // The read states the clock to the millisecond.
    assert!(
        before.timestamp_millis() <= sent_at.timestamp_millis()
            && sent_at.timestamp_millis() <= after.timestamp_millis(),
        "sent_at {sent_at} lies inside the send ({before} to {after})"
    );
    let first_age = queued_for_ms(&first);

    tokio::time::sleep(Duration::from_millis(30)).await;
    let second = send_status_by_tool(&trio.sender_comms, &envelope_id).await;
    assert_eq!(second["state"], "queued", "{second}");
    assert_eq!(
        second["sent_at"], first["sent_at"],
        "the send's clock does not move between reads"
    );
    assert!(
        queued_for_ms(&second) > first_age,
        "the queue age grows while the message waits: {first} then {second}"
    );
    // A read of the sender's own send, not a message to the peer: the two
    // questions delivered nothing to the receiving member and queued nothing
    // for it.
    assert_eq!(
        receiver_surface(&trio).await,
        admitted,
        "a status question leaves the receiver's inbox and input ledger as they were"
    );

    release_the_receivers_run_starts(&trio).await;
    let finished = tokio::time::timeout(STEP, async {
        loop {
            let status = send_status_by_tool(&trio.sender_comms, &envelope_id).await;
            if status["state"] == "finished" {
                break status;
            }
            assert_ne!(
                status["state"], "not_recorded",
                "the sender keeps its record while the peer works: {status}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a run of the receiver finishes with the message");
    assert_eq!(finished["sent_at"], first["sent_at"], "{finished}");
    assert!(
        finished.get("queued_for_ms").is_none(),
        "a finished send is not queued any more: {finished}"
    );
}

/// NOT ITS OWN. A member wired to both asks with the sender's envelope id.
/// Its session made no send under that id, so it reads nothing of it: no
/// state of the input, no clock, no peer. Its answer is, byte for byte, the
/// answer for an id nobody ever sent, so the read tells it nothing about
/// whether another member's send exists; and its question reaches nobody.
#[tokio::test]
async fn a_member_that_did_not_make_the_send_reads_nothing_of_it() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let envelope_id = send_message_by_tool(&trio).await;
    let admitted = receiver_surface_with_the_message_admitted(&trio).await;

    let own = send_status_by_tool(&trio.sender_comms, &envelope_id).await;
    assert_eq!(
        own["state"], "queued",
        "the sender reads its own send: {own}"
    );

    let other = send_status_by_tool(&trio.bystander_comms, &envelope_id).await;
    assert_eq!(
        other,
        serde_json::json!({ "state": "not_recorded" }),
        "a session without a record of the send learns no clock, peer or state"
    );
    let never_sent = uuid::Uuid::new_v4().to_string();
    let absent = send_status_by_tool(&trio.bystander_comms, &never_sent).await;
    assert_eq!(
        serde_json::to_vec(&other).expect("json"),
        serde_json::to_vec(&absent).expect("json"),
        "another member's send and no send at all answer byte-equal"
    );
    assert_eq!(
        receiver_surface(&trio).await,
        admitted,
        "the questions of a member that made no such send reach nobody"
    );
}

/// The sender's reads until its send is in a state that no longer changes
/// at the receiver.
async fn read_until_settled(trio: &Trio, envelope_id: &str) -> serde_json::Value {
    tokio::time::timeout(STEP, async {
        loop {
            let status = send_status_by_tool(&trio.sender_comms, envelope_id).await;
            if status["state"] != "queued" && status["state"] != "running" {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the send settles at the receiver")
}

/// RUNNING, THEN FAILED. A run of the receiver takes the message and is held
/// in its turn: the sender reads that a run has it, and no queue age. The
/// run then fails: the sender reads that the run failed, which is neither
/// "finished" nor "ended without a run".
#[tokio::test]
async fn a_sender_reads_that_a_run_took_its_message_and_that_the_run_failed() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    let run_has_it = trio
        .service
        .arm_runtime_turn_content_barrier(&trio.sid_receiver, BODY)
        .await;
    let envelope_id = send_message_by_tool(&trio).await;
    tokio::time::timeout(STEP, run_has_it.notified())
        .await
        .expect("a run of the receiver takes the message");

    let running = send_status_by_tool(&trio.sender_comms, &envelope_id).await;
    assert_eq!(running["state"], "running", "{running}");
    assert_eq!(running["answered_by"], "peer", "{running}");
    assert!(
        running.get("queued_for_ms").is_none(),
        "an input a run has taken is not queued: {running}"
    );

    // The held run fails, and so would any further attempt.
    trio.service
        .clear_runtime_turn_content_barrier(&trio.sid_receiver)
        .await;
    trio.service.set_fail_runtime_turns(true);
    trio.service.release_runtime_turns();
    let ended = read_until_settled(&trio, &envelope_id).await;
    trio.service.set_fail_runtime_turns(false);
    assert_eq!(ended["state"], "run_failed", "{ended}");
    assert_eq!(ended["answered_by"], "peer", "{ended}");
    assert_eq!(ended["sent_at"], running["sent_at"], "{ended}");
    assert!(ended.get("queued_for_ms").is_none(), "{ended}");
}

/// A REQUEST. The id a `send_request` returns reads like a message's: queued
/// with its age while the receiver has not run it, then finished once a run
/// of the receiver finished with the input. "Finished" is about that input:
/// whether the request was answered is the response's own fact.
#[tokio::test]
async fn a_sender_reads_a_request_it_sent_like_a_message() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let envelope_id = send_request_by_tool(&trio).await;
    let admitted = receiver_surface_with_the_message_admitted(&trio).await;

    let queued = send_status_by_tool(&trio.sender_comms, &envelope_id).await;
    assert_eq!(queued["envelope_id"], envelope_id.as_str(), "{queued}");
    assert_eq!(
        queued["peer_id"],
        trio.receiver_peer_id.as_str(),
        "{queued}"
    );
    assert_eq!(queued["state"], "queued", "{queued}");
    queued_for_ms(&queued);
    assert_eq!(
        receiver_surface(&trio).await,
        admitted,
        "a status question about a request leaves the receiver as it was"
    );

    release_the_receivers_run_starts(&trio).await;
    let finished = read_until_settled(&trio, &envelope_id).await;
    assert_eq!(finished["state"], "finished", "{finished}");
    assert_eq!(finished["sent_at"], queued["sent_at"], "{finished}");
}

/// AFTER AN UNWIRE. The sender and the receiver are unwired while the
/// message waits. The sender no longer asks the receiver anything: its read
/// carries the last state it recorded, says the peer is not reachable, and
/// guesses nothing ("unknown" for a send it never read before). The
/// receiver is not asked: its inbox and ledger stay as they were across the
/// reads.
#[tokio::test]
async fn after_an_unwire_the_sender_reads_its_last_recorded_state_and_asks_nobody() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let read_before = send_message_by_tool(&trio).await;
    let never_read = send_message_by_tool(&trio).await;
    tokio::time::timeout(STEP, async {
        while receiver_surface(&trio).await.active_inputs.len() != 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the receiver's runtime admits both messages");
    let wired = send_status_by_tool(&trio.sender_comms, &read_before).await;
    assert_eq!(wired["state"], "queued", "{wired}");
    assert_eq!(wired["answered_by"], "peer", "{wired}");

    trio.handle
        .unwire(AgentIdentity::from(SENDER), AgentIdentity::from(RECEIVER))
        .await
        .expect("the sender and the receiver are unwired");
    let before_the_reads = receiver_surface(&trio).await;

    let unwired = send_status_by_tool(&trio.sender_comms, &read_before).await;
    assert_eq!(
        unwired,
        serde_json::json!({
            "envelope_id": read_before,
            "peer_id": trio.receiver_peer_id,
            "sent_at": wired["sent_at"],
            "state": "queued",
            "answered_by": "last_recorded",
            "unanswered": "peer_not_reachable",
        }),
        "the last recorded state, said to be that, and no queue age"
    );
    let unread = send_status_by_tool(&trio.sender_comms, &never_read).await;
    assert_eq!(unread["state"], "unknown", "{unread}");
    assert_eq!(unread["answered_by"], "last_recorded", "{unread}");
    assert_eq!(unread["unanswered"], "peer_not_reachable", "{unread}");
    assert!(
        unread.get("sent_at").is_some(),
        "the sender's own clock is its own fact: {unread}"
    );
    assert_eq!(
        receiver_surface(&trio).await,
        before_the_reads,
        "an unwired sender's reads reach nobody"
    );
}

/// AFTER THE RECEIVER IS RETIRED. The mob retires the receiver while a
/// message the sender has read as queued, a message it never read and a
/// request all wait there. The receiver's runtime answers each sender once
/// that its input ended before any run took it, and then it is gone. The
/// sender's read cannot ask it any more: it says the peer is not reachable
/// and carries the end the peer answered, for all three, also for the send
/// no earlier read had a state for.
#[tokio::test]
async fn after_the_receiver_is_retired_the_sender_reads_the_end_it_answered() {
    let _serial = lock_real_comms_tests();
    let trio = wired_trio().await;
    hold_the_receivers_run_starts(&trio).await;
    let read_before = send_message_by_tool(&trio).await;
    let never_read = send_message_by_tool(&trio).await;
    let request = send_request_by_tool(&trio).await;
    tokio::time::timeout(STEP, async {
        while receiver_surface(&trio).await.active_inputs.len() != 3 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the receiver's runtime admits the three inputs");
    let before = send_status_by_tool(&trio.sender_comms, &read_before).await;
    assert_eq!(before["state"], "queued", "{before}");
    assert_eq!(before["answered_by"], "peer", "{before}");

    tokio::time::timeout(STEP, trio.handle.retire(AgentIdentity::from(RECEIVER)))
        .await
        .expect("the retire returns")
        .expect("the receiver is retired");

    for (what, envelope_id) in [
        ("the message read before", &read_before),
        ("the message never read", &never_read),
        ("the request", &request),
    ] {
        let after = tokio::time::timeout(STEP, async {
            loop {
                let status = send_status_by_tool(&trio.sender_comms, envelope_id).await;
                // The receiver may still answer for a moment after the
                // retire returns; the row waits for the read that can no
                // longer ask it.
                if status["state"] == "ended_without_run"
                    && status["answered_by"] == "last_recorded"
                {
                    break status;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{what} reads the end the receiver answered"));
        assert_eq!(after["answered_by"], "last_recorded", "{what}: {after}");
        assert_eq!(after["unanswered"], "peer_not_reachable", "{what}: {after}");
        assert_eq!(
            after["peer_id"],
            trio.receiver_peer_id.as_str(),
            "{what}: {after}"
        );
        assert!(after.get("queued_for_ms").is_none(), "{what}: {after}");
    }
    let after = send_status_by_tool(&trio.sender_comms, &read_before).await;
    assert_eq!(after["sent_at"], before["sent_at"], "{after}");
}
