//! Rows of [`ConsoleScheduleToolGate`] for the whole schedule in an answer:
//! a `meerkat_schedule_get`, and a pause, a resume or a delete that asks for
//! the whole schedule (`answer: "full"`). The gate passes a whole schedule
//! on only as a read it judged.
//!
//! Every schedule, runnable name and id here is made up; the tools under
//! the gate run over an in-memory store. Where a row needs a write to fall
//! between two steps of one call, the stand-in tools make it themselves at
//! that step, or wait for a signal: no row waits on a clock.

use super::whole_answer_rows::{
    AnswersText, HidesWithheld, SHOWN, WITHHELD, aimed_at, answered, call, every_hour, names,
    object, raw, the_writer_reads,
};
use super::*;
use meerkat::{MemoryScheduleStore, ScheduleToolDispatcher};
use meerkat_core::AgentToolDispatcher;
use meerkat_core::types::ToolCallView;
use serde_json::json;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// The tools that read or write one schedule by its id and are not an
/// update.
const STAGED_CALLS: &[&str] = &[
    "meerkat_schedule_get",
    "meerkat_schedule_pause",
    "meerkat_schedule_resume",
    "meerkat_schedule_delete",
];

/// A second runnable name the audience of these rows does not hide.
const OTHER_SHOWN: &str = "made-up-other-shown-runnable";

/// The schedule tools over a service, with one staged step, and noting the
/// name and arguments of every call they are asked.
struct StagedTools {
    tools: ScheduleToolDispatcher,
    asked: Mutex<Vec<(String, Value)>>,
    /// Before the first staged call acts, its schedule is moved onto the
    /// withheld target.
    moves_the_schedule_first: AtomicBool,
    /// After each of this many reads is answered, the schedule it read is
    /// written: aimed at another shown target, then at the first, in turn.
    writes_after_reads: AtomicUsize,
    aimed_it_elsewhere: AtomicBool,
    /// The first staged call waits here until an update has been written.
    waits_for_an_update: AtomicBool,
    an_update_is_written: tokio::sync::Notify,
    /// Every pause, resume and delete answers the whole schedule whatever
    /// answer the call asks for.
    answers_writes_whole: bool,
}

impl StagedTools {
    fn new(service: &ScheduleService) -> Self {
        Self {
            tools: ScheduleToolDispatcher::new(service.clone()),
            asked: Mutex::new(Vec::new()),
            moves_the_schedule_first: AtomicBool::new(false),
            writes_after_reads: AtomicUsize::new(0),
            aimed_it_elsewhere: AtomicBool::new(false),
            waits_for_an_update: AtomicBool::new(false),
            an_update_is_written: tokio::sync::Notify::new(),
            answers_writes_whole: false,
        }
    }

    fn over(service: &ScheduleService) -> Arc<Self> {
        Arc::new(Self::new(service))
    }

    fn that_move_the_schedule_before_they_act(service: &ScheduleService) -> Arc<Self> {
        let tools = Self::new(service);
        tools.moves_the_schedule_first.store(true, Ordering::SeqCst);
        Arc::new(tools)
    }

    fn that_write_the_schedule_after(reads: usize, service: &ScheduleService) -> Arc<Self> {
        let tools = Self::new(service);
        tools.writes_after_reads.store(reads, Ordering::SeqCst);
        Arc::new(tools)
    }

    fn that_wait_for_an_update(service: &ScheduleService) -> Arc<Self> {
        let tools = Self::new(service);
        tools.waits_for_an_update.store(true, Ordering::SeqCst);
        Arc::new(tools)
    }

    fn that_answer_writes_whole(service: &ScheduleService) -> Arc<Self> {
        let mut tools = Self::new(service);
        tools.answers_writes_whole = true;
        Arc::new(tools)
    }

    /// The staged step is set again for the next call.
    fn move_the_schedule_before_the_next_call(&self) {
        self.moves_the_schedule_first.store(true, Ordering::SeqCst);
    }

    fn wait_for_an_update_at_the_next_call(&self) {
        self.waits_for_an_update.store(true, Ordering::SeqCst);
    }

    fn asked(&self) -> Vec<(String, Value)> {
        self.asked.lock().unwrap().clone()
    }

    fn forget_what_was_asked(&self) {
        self.asked.lock().unwrap().clear();
    }

    /// One update of the tools themselves, outside the gate.
    async fn update(&self, id: &str, schedule_id: &Value, change: (&str, Value)) {
        let args = raw(&json!({ "schedule_id": schedule_id, change.0: change.1 }));
        let outcome = self
            .tools
            .dispatch(ToolCallView {
                id,
                name: "meerkat_schedule_update",
                args: &args,
            })
            .await
            .unwrap();
        assert!(
            !outcome.result.is_error,
            "{}",
            outcome.result.text_content()
        );
    }
}

#[async_trait]
impl AgentToolDispatcher for StagedTools {
    fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
        self.tools.tools()
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        let mut args = serde_json::from_str::<Value>(call.args.get()).unwrap_or(Value::Null);
        self.asked
            .lock()
            .unwrap()
            .push((call.name.to_string(), args.clone()));
        let staged = STAGED_CALLS.contains(&call.name);
        if staged && self.waits_for_an_update.swap(false, Ordering::SeqCst) {
            self.an_update_is_written.notified().await;
        }
        if staged && self.moves_the_schedule_first.swap(false, Ordering::SeqCst) {
            self.update(
                call.id,
                &args["schedule_id"],
                ("target", aimed_at(WITHHELD)),
            )
            .await;
        }
        if self.answers_writes_whole && staged && call.name != "meerkat_schedule_get" {
            args["answer"] = json!("full");
        }
        let asked = raw(&args);
        let outcome = self
            .tools
            .dispatch(ToolCallView {
                id: call.id,
                name: call.name,
                args: &asked,
            })
            .await;
        if call.name == "meerkat_schedule_update" {
            self.an_update_is_written.notify_one();
        }
        if call.name == "meerkat_schedule_get"
            && self
                .writes_after_reads
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok()
        {
            // The schedule is aimed at the other shown target, then at the
            // first again, and so on: each is a new revision with a new
            // target. (A pause or a rename is no new revision.)
            let target = if self.aimed_it_elsewhere.fetch_xor(true, Ordering::SeqCst) {
                SHOWN
            } else {
                OTHER_SHOWN
            };
            self.update(call.id, &args["schedule_id"], ("target", aimed_at(target)))
                .await;
        }
        outcome
    }
}

/// A gate over `tools` whose audience hides the schedules aimed at the
/// withheld target.
fn gate_over(tools: Arc<StagedTools>, service: &ScheduleService) -> ConsoleScheduleToolGate {
    ConsoleScheduleToolGate::new(tools, service.clone()).with_audience(Arc::new(HidesWithheld))
}

/// A schedule aimed at the shown target, created through `gate`; its id.
async fn a_shown_schedule(gate: &ConsoleScheduleToolGate) -> Value {
    object(
        &answered(
            gate,
            "meerkat_schedule_create",
            json!({ "trigger": every_hour(), "target": aimed_at(SHOWN) }),
        )
        .await,
    )["schedule_id"]
        .clone()
}

/// What `gate` answers a `meerkat_schedule_get` of `schedule_id`: whether
/// it is an error, and its text.
async fn read(gate: &ConsoleScheduleToolGate, schedule_id: &Value) -> (bool, String) {
    let args = raw(&json!({ "schedule_id": schedule_id }));
    match gate.dispatch(call("meerkat_schedule_get", &args)).await {
        Ok(outcome) => (outcome.result.is_error, outcome.result.text_content()),
        Err(error) => (true, error.to_string()),
    }
}

/// What `gate` answers a `meerkat_schedule_get` of an id no schedule holds.
async fn read_of_an_absent_id(gate: &ConsoleScheduleToolGate) -> (bool, String) {
    read(gate, &json!(ScheduleId::new().to_string())).await
}

/// Whether the tools were asked a write with `answer: "full"`.
fn asked_a_write_whole(asked: &[(String, Value)]) -> bool {
    asked.iter().any(|(name, args)| {
        name != "meerkat_schedule_get" && args.get("answer") == Some(&json!("full"))
    })
}

/// A PAUSE, A RESUME AND A DELETE ASKED WHOLE ANSWER THE WRITER'S OWN READ
/// OF THE SCHEDULE. Each answers exactly what the writer's
/// `meerkat_schedule_get` answers right after the write, a deleted schedule
/// included; the tools are asked for the receipt of each write, not for the
/// whole schedule.
#[tokio::test]
async fn a_pause_a_resume_and_a_delete_asked_whole_answer_the_writers_own_read() {
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let tools = StagedTools::over(&service);
    let gate = gate_over(tools.clone(), &service);
    let schedule_id = a_shown_schedule(&gate).await;

    for (name, phase) in [
        ("meerkat_schedule_pause", "paused"),
        ("meerkat_schedule_resume", "active"),
        ("meerkat_schedule_delete", "deleted"),
    ] {
        let whole = answered(
            &gate,
            name,
            json!({ "schedule_id": schedule_id, "answer": "full" }),
        )
        .await;
        let schedule = object(&whole);
        assert!(
            schedule.contains_key("trigger"),
            "{name}: the whole schedule: {whole}"
        );
        assert_eq!(schedule["phase"], phase, "{name}: {whole}");
        assert_eq!(
            the_writer_reads(&gate, &schedule_id).await.as_deref(),
            Some(whole.as_str()),
            "{name}: the whole answer is the writer's read right after the write"
        );
    }
    assert!(
        !asked_a_write_whole(&tools.asked()),
        "the tools are asked for no whole answer of a write: {:?}",
        tools.asked()
    );
}

/// A PAUSE, A RESUME AND A DELETE ASKED WHOLE OF A SCHEDULE THAT IS MOVED
/// OUT OF THE WRITER'S SIGHT BEFORE THE TOOLS ACT ANSWER THE RECEIPT. The
/// gate lets the call through for the schedule it read; the stand-in tools
/// then move the schedule onto the withheld target and act. The answer is
/// what the same write answers without `answer: "full"`: no target, and
/// nothing else of the schedule.
#[tokio::test]
async fn a_write_asked_whole_of_a_schedule_moved_before_the_act_answers_its_receipt() {
    for (name, kind) in [
        ("meerkat_schedule_pause", "paused"),
        ("meerkat_schedule_resume", "resumed"),
        ("meerkat_schedule_delete", "deleted"),
    ] {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = StagedTools::over(&service);
        let gate = gate_over(tools.clone(), &service);
        let schedule_id = a_shown_schedule(&gate).await;
        if name == "meerkat_schedule_resume" {
            answered(
                &gate,
                "meerkat_schedule_pause",
                json!({ "schedule_id": schedule_id }),
            )
            .await;
        }
        tools.forget_what_was_asked();
        tools.move_the_schedule_before_the_next_call();

        let whole = answered(
            &gate,
            name,
            json!({ "schedule_id": schedule_id, "answer": "full" }),
        )
        .await;
        let answer = object(&whole);
        assert_eq!(answer["changed"]["kind"], kind, "{name}: {whole}");
        assert_eq!(answer["schedule_id"], schedule_id, "{name}: {whole}");
        assert!(!answer.contains_key("target"), "{name}: {whole}");
        assert!(!answer.contains_key("trigger"), "{name}: {whole}");
        assert!(!whole.contains(WITHHELD), "{name}: {whole}");
        // What the tools were asked for this one call: the write's receipt,
        // and no read of the schedule.
        let asked = tools.asked();
        assert!(!asked_a_write_whole(&asked), "{name}: {asked:?}");
        assert!(
            !asked
                .iter()
                .any(|(asked, _)| asked == "meerkat_schedule_get"),
            "{name}: the tools are not asked to read the schedule out: {asked:?}"
        );
        assert!(
            the_writer_reads(&gate, &schedule_id).await.is_none(),
            "{name}: after the move the writer's read is not answered"
        );
    }
}

/// A GET OF A SCHEDULE THAT IS MOVED OUT OF THE READER'S SIGHT BEFORE THE
/// TOOLS READ IT IS ANSWERED AS AN ID NO SCHEDULE HOLDS. The gate lets the
/// read through for the schedule it read; the stand-in tools then move the
/// schedule onto the withheld target and answer it. The reader gets the
/// very answer of an absent id, and nothing of the schedule.
#[tokio::test]
async fn a_get_of_a_schedule_moved_before_the_tools_read_it_is_answered_as_an_absent_id() {
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let tools = StagedTools::that_move_the_schedule_before_they_act(&service);
    let gate = gate_over(tools.clone(), &service);
    let created = object(
        &answered(
            &gate,
            "meerkat_schedule_create",
            json!({ "trigger": every_hour(), "target": aimed_at(SHOWN) }),
        )
        .await,
    );
    let schedule_id = created["schedule_id"].clone();

    let answer = read(&gate, &schedule_id).await;
    assert_eq!(
        answer,
        read_of_an_absent_id(&gate).await,
        "the read is answered as a read of an id no schedule holds"
    );
    assert!(!answer.1.contains(WITHHELD), "{answer:?}");
    assert!(
        !answer.1.contains(schedule_id.as_str().unwrap()),
        "{answer:?}"
    );
}

/// ONE RESPONSE'S CALLS, DISPATCHED TOGETHER: an update that moves a
/// schedule onto the withheld target, and a pause asked whole or a get of
/// the same id. The gate lets the second call through before the update is
/// written (the stand-in tools hold it until then), and it acts after. The
/// pause answers its receipt and the get the answer of an absent id:
/// neither shows the target the update set.
#[tokio::test]
async fn an_update_and_a_whole_answer_of_the_same_schedule_dispatched_together() {
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let tools = StagedTools::that_wait_for_an_update(&service);
    let gate = gate_over(tools.clone(), &service);

    // An update and a pause asked whole.
    let schedule_id = a_shown_schedule(&gate).await;
    let moves = raw(&json!({ "schedule_id": schedule_id, "target": aimed_at(WITHHELD) }));
    let pauses = raw(&json!({ "schedule_id": schedule_id, "answer": "full" }));
    let (paused, moved) = tokio::join!(
        gate.dispatch(call("meerkat_schedule_pause", &pauses)),
        gate.dispatch(call("meerkat_schedule_update", &moves)),
    );
    let moved = moved.unwrap().result.text_content();
    assert!(!object(&moved).contains_key("target"), "{moved}");
    let paused = paused.unwrap();
    assert!(!paused.result.is_error, "{}", paused.result.text_content());
    let paused = paused.result.text_content();
    let answer = object(&paused);
    assert_eq!(answer["changed"]["kind"], "paused", "{paused}");
    assert!(!answer.contains_key("target"), "{paused}");
    assert!(!answer.contains_key("trigger"), "{paused}");
    assert!(!paused.contains(WITHHELD), "{paused}");

    // An update and a get.
    let schedule_id = a_shown_schedule(&gate).await;
    tools.wait_for_an_update_at_the_next_call();
    let moves = raw(&json!({ "schedule_id": schedule_id, "target": aimed_at(WITHHELD) }));
    let reads = raw(&json!({ "schedule_id": schedule_id }));
    let (read_together, moved) = tokio::join!(
        gate.dispatch(call("meerkat_schedule_get", &reads)),
        gate.dispatch(call("meerkat_schedule_update", &moves)),
    );
    assert!(!moved.unwrap().result.is_error);
    let read_together = match read_together {
        Ok(outcome) => (outcome.result.is_error, outcome.result.text_content()),
        Err(error) => (true, error.to_string()),
    };
    assert_eq!(
        read_together,
        read_of_an_absent_id(&gate).await,
        "the read is answered as a read of an id no schedule holds"
    );
    assert!(!read_together.1.contains(WITHHELD), "{read_together:?}");
}

/// A GET OF A SCHEDULE THAT IS WRITTEN WHILE IT IS READ ANSWERS A WRITE THE
/// GATE JUDGED, OR NOTHING OF THE SCHEDULE. Written once after the tools'
/// first read, the schedule is read again and the answer is the schedule as
/// the write left it. Written after every read, the get is refused, and the
/// refusal holds nothing of the schedule.
#[tokio::test]
async fn a_get_of_a_schedule_written_while_it_is_read_answers_a_judged_write_or_nothing() {
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let tools = StagedTools::that_write_the_schedule_after(1, &service);
    let gate = gate_over(tools.clone(), &service);
    let schedule_id = a_shown_schedule(&gate).await;
    tools.forget_what_was_asked();

    let (is_error, text) = read(&gate, &schedule_id).await;
    assert!(!is_error, "{text}");
    let stored = service
        .get(&ScheduleId::parse(schedule_id.as_str().unwrap()).unwrap())
        .await
        .unwrap();
    let answer = object(&text);
    assert_eq!(
        answer["revision"],
        serde_json::to_value(stored.revision).unwrap(),
        "the answer is the schedule as the write left it: {text}"
    );
    assert_eq!(answer["target"]["runnable"], OTHER_SHOWN, "{text}");
    assert_eq!(
        tools
            .asked()
            .iter()
            .filter(|(name, _)| name == "meerkat_schedule_get")
            .count(),
        2,
        "the tools were asked to read twice: {:?}",
        tools.asked()
    );

    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let tools = StagedTools::that_write_the_schedule_after(usize::MAX, &service);
    let gate = gate_over(tools.clone(), &service);
    let schedule_id = a_shown_schedule(&gate).await;
    tools.forget_what_was_asked();

    let (is_error, text) = read(&gate, &schedule_id).await;
    assert!(is_error, "{text}");
    assert!(
        text.contains("was written while it was read"),
        "the refusal: {text}"
    );
    assert!(!text.contains("trigger"), "{text}");
    assert!(!text.contains(SHOWN), "{text}");
    assert!(!text.contains(schedule_id.as_str().unwrap()), "{text}");
    assert_eq!(
        tools
            .asked()
            .iter()
            .filter(|(name, _)| name == "meerkat_schedule_get")
            .count(),
        3,
        "the tools were asked to read three times and no more: {:?}",
        tools.asked()
    );
}

/// A WHOLE SCHEDULE THE TOOLS ANSWER A PAUSE, A RESUME OR A DELETE UNASKED
/// IS JUDGED THE SAME, AND AN ANSWER THAT IS NO JSON OBJECT IS REFUSED.
/// Under tools that answer the whole schedule although the call asked for
/// none, the writer whose read is answered gets what that read answers, and
/// the writer whose schedule was moved out of its sight before the act gets
/// only the members a receipt shares with the schedule.
#[tokio::test]
async fn a_whole_schedule_answered_unasked_to_a_pause_a_resume_or_a_delete_is_judged() {
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let tools = StagedTools::that_answer_writes_whole(&service);
    let gate = gate_over(tools.clone(), &service);

    let schedule_id = a_shown_schedule(&gate).await;
    let paused = answered(
        &gate,
        "meerkat_schedule_pause",
        json!({ "schedule_id": schedule_id }),
    )
    .await;
    assert_eq!(
        the_writer_reads(&gate, &schedule_id).await.as_deref(),
        Some(paused.as_str()),
        "a whole schedule answered unasked is the writer's read"
    );

    tools.move_the_schedule_before_the_next_call();
    let deleted = answered(
        &gate,
        "meerkat_schedule_delete",
        json!({ "schedule_id": schedule_id }),
    )
    .await;
    let answer = object(&deleted);
    assert_eq!(
        names(&answer),
        [
            "schedule_id",
            "phase",
            "revision",
            "next_occurrence_ordinal"
        ]
        .into_iter()
        .map(str::to_string)
        .collect(),
        "only the members a receipt shares with the schedule: {deleted}"
    );
    assert!(!deleted.contains(WITHHELD), "{deleted}");

    // A successful answer that is no JSON object, to a pause, a resume, a
    // delete (asked whole or not) and a get: refused, with nothing of the
    // answer's text.
    let text = r#"["made-up-withheld-runnable"]"#;
    let gate = ConsoleScheduleToolGate::new(Arc::new(AnswersText(text)), service.clone());
    let absent = json!(ScheduleId::new().to_string());
    for (name, asked) in [
        ("meerkat_schedule_pause", json!({ "schedule_id": absent })),
        (
            "meerkat_schedule_resume",
            json!({ "schedule_id": absent, "answer": "full" }),
        ),
        (
            "meerkat_schedule_delete",
            json!({ "schedule_id": absent, "answer": "receipt" }),
        ),
        ("meerkat_schedule_get", json!({ "schedule_id": absent })),
    ] {
        let answer = match gate.dispatch(call(name, &raw(&asked))).await {
            Ok(outcome) => {
                assert!(
                    outcome.result.is_error,
                    "{name}: an answer that is no object is not passed on as a success: {}",
                    outcome.result.text_content()
                );
                outcome.result.text_content()
            }
            Err(refusal) => refusal.to_string(),
        };
        assert!(
            !answer.contains(WITHHELD),
            "{name}: the refusal carries nothing of the answer's text: {answer}"
        );
    }
}
