//! Rows of [`ConsoleScheduleToolGate`] for a create or an update that asks
//! for the whole schedule in its answer (`answer: "full"`).
//!
//! Every schedule, runnable name and id here is made up; the tools under
//! the gate run over an in-memory store.

use super::*;
use meerkat::{
    DisabledScheduleStore, IntervalTriggerSpec, MemoryScheduleStore, ScheduleToolDispatcher,
    TriggerSpec,
};
use meerkat_core::AgentToolDispatcher;
use meerkat_core::types::ToolCallView;
use serde_json::json;
use serde_json::value::RawValue;
use std::collections::BTreeSet;
use std::sync::Mutex;

/// The runnable name the audience of these rows hides.
pub(super) const WITHHELD: &str = "made-up-withheld-runnable";
/// A runnable name it does not hide.
pub(super) const SHOWN: &str = "made-up-shown-runnable";

/// An audience that hides the schedules aimed at [`WITHHELD`] from every
/// caller.
pub(super) struct HidesWithheld;

#[async_trait]
impl AgentScheduleAudience for HidesWithheld {
    async fn hides(
        &self,
        schedule: &Schedule,
        _context: &meerkat_core::ToolDispatchContext,
    ) -> bool {
        serde_json::to_value(&schedule.target)
            .ok()
            .is_some_and(|target| target["runnable"] == WITHHELD)
    }
}

/// The schedule tools over `service`, noting the name and arguments of
/// every call they are asked. With `reads_fail`, every
/// `meerkat_schedule_get` they are asked is answered as an error. With
/// `answers_writes_whole`, a create or an update answers the whole
/// schedule whatever answer the call asks for.
struct NotingTools {
    tools: ScheduleToolDispatcher,
    asked: Mutex<Vec<(String, Value)>>,
    reads_fail: bool,
    answers_writes_whole: bool,
}

impl NotingTools {
    fn over(service: &ScheduleService) -> Arc<Self> {
        Arc::new(Self {
            tools: ScheduleToolDispatcher::new(service.clone()),
            asked: Mutex::new(Vec::new()),
            reads_fail: false,
            answers_writes_whole: false,
        })
    }

    fn whose_reads_fail(service: &ScheduleService) -> Arc<Self> {
        Arc::new(Self {
            tools: ScheduleToolDispatcher::new(service.clone()),
            asked: Mutex::new(Vec::new()),
            reads_fail: true,
            answers_writes_whole: false,
        })
    }

    fn that_answer_writes_whole(service: &ScheduleService) -> Arc<Self> {
        Arc::new(Self {
            tools: ScheduleToolDispatcher::new(service.clone()),
            asked: Mutex::new(Vec::new()),
            reads_fail: false,
            answers_writes_whole: true,
        })
    }

    fn asked(&self) -> Vec<(String, Value)> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl AgentToolDispatcher for NotingTools {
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
        if self.reads_fail && call.name == "meerkat_schedule_get" {
            return Ok(meerkat_core::types::ToolResult::new(
                call.id.to_string(),
                "the read failed".to_string(),
                true,
            )
            .into());
        }
        if self.answers_writes_whole
            && ["meerkat_schedule_create", "meerkat_schedule_update"].contains(&call.name)
        {
            args["answer"] = json!("full");
            let whole = raw(&args);
            return self
                .tools
                .dispatch(ToolCallView {
                    id: call.id,
                    name: call.name,
                    args: &whole,
                })
                .await;
        }
        self.tools.dispatch(call).await
    }
}

pub(super) fn call<'a>(name: &'a str, args: &'a RawValue) -> ToolCallView<'a> {
    ToolCallView {
        id: "call-1",
        name,
        args,
    }
}

pub(super) fn raw(value: &Value) -> Box<RawValue> {
    RawValue::from_string(value.to_string()).unwrap()
}

pub(super) fn every_hour() -> Value {
    serde_json::to_value(TriggerSpec::Interval(IntervalTriggerSpec {
        start_at_utc: chrono::Utc::now() + chrono::Duration::hours(1),
        every_seconds: 3600,
        end_at_utc: None,
    }))
    .unwrap()
}

pub(super) fn aimed_at(runnable: &str) -> Value {
    json!({ "target_kind": "host_runnable", "runnable": runnable })
}

/// The text a call through `gate` answers; the call is taken and is no
/// error.
pub(super) async fn answered(gate: &ConsoleScheduleToolGate, name: &str, args: Value) -> String {
    let outcome = gate
        .dispatch(call(name, &raw(&args)))
        .await
        .unwrap_or_else(|error| panic!("{name} is taken: {error}"));
    assert!(
        !outcome.result.is_error,
        "{name}: {}",
        outcome.result.text_content()
    );
    outcome.result.text_content()
}

pub(super) fn object(text: &str) -> serde_json::Map<String, Value> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(object)) => object,
        other => panic!("an object is answered: {other:?} from {text}"),
    }
}

pub(super) fn names(object: &serde_json::Map<String, Value>) -> BTreeSet<String> {
    object.keys().cloned().collect()
}

/// Whether the calling agent's own `meerkat_schedule_get` of `schedule_id`
/// through `gate` answers the schedule.
pub(super) async fn the_writer_reads(
    gate: &ConsoleScheduleToolGate,
    schedule_id: &Value,
) -> Option<String> {
    let args = raw(&json!({ "schedule_id": schedule_id }));
    match gate.dispatch(call("meerkat_schedule_get", &args)).await {
        Ok(outcome) if !outcome.result.is_error => Some(outcome.result.text_content()),
        _ => None,
    }
}

/// A WRITE ASKED WHOLE ANSWERS THE WRITER'S OWN READ OF THE SCHEDULE. For
/// an agent whose `meerkat_schedule_get` of the schedule is answered, a
/// create and an update that pass `answer: "full"` answer exactly what
/// that read answers right after the write.
#[tokio::test]
async fn a_write_asked_whole_answers_the_writers_own_read_of_the_schedule() {
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let gate = ConsoleScheduleToolGate::new(NotingTools::over(&service), service.clone())
        .with_audience(Arc::new(HidesWithheld));

    let created = answered(
        &gate,
        "meerkat_schedule_create",
        json!({ "trigger": every_hour(), "target": aimed_at(SHOWN), "answer": "full" }),
    )
    .await;
    let schedule = object(&created);
    assert!(
        schedule.contains_key("trigger"),
        "the whole schedule: {created}"
    );
    let schedule_id = schedule["schedule_id"].clone();
    assert_eq!(
        the_writer_reads(&gate, &schedule_id).await.as_deref(),
        Some(created.as_str()),
        "the create's whole answer is the writer's read right after it"
    );

    let updated = answered(
        &gate,
        "meerkat_schedule_update",
        json!({ "schedule_id": schedule_id, "name": "renamed", "answer": "full" }),
    )
    .await;
    assert_eq!(object(&updated)["name"], "renamed", "{updated}");
    assert_eq!(
        the_writer_reads(&gate, &schedule_id).await.as_deref(),
        Some(updated.as_str()),
        "the update's whole answer is the writer's read right after it"
    );
}

/// WHERE THE WRITER'S READ IS NOT ANSWERED, A WRITE ASKED WHOLE ANSWERS ITS
/// RECEIPT WITHOUT THE TARGET. The write is made and its success is
/// reported; the answer holds what the receipt of the same write holds
/// without `answer: "full"` and nothing more, and the tools are never
/// asked to read the schedule out.
#[tokio::test]
async fn a_write_asked_whole_answers_its_receipt_without_the_target_where_the_read_is_withheld() {
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let tools = NotingTools::over(&service);
    let gate = ConsoleScheduleToolGate::new(tools.clone(), service.clone())
        .with_audience(Arc::new(HidesWithheld));

    // What a create onto the withheld target answers as a receipt.
    let receipt = object(
        &answered(
            &gate,
            "meerkat_schedule_create",
            json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD) }),
        )
        .await,
    );
    assert_eq!(receipt["changed"]["kind"], "created", "{receipt:?}");
    assert!(!receipt.contains_key("target"), "{receipt:?}");

    // The same create asked whole.
    let whole = answered(
        &gate,
        "meerkat_schedule_create",
        json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD), "answer": "full" }),
    )
    .await;
    let answer = object(&whole);
    let schedule_id = answer["schedule_id"].clone();
    assert!(
        the_writer_reads(&gate, &schedule_id).await.is_none(),
        "the writer's own read of the schedule it wrote is not answered"
    );
    assert_eq!(
        names(&answer),
        names(&receipt),
        "the receipt's members without the target, and no other: {whole}"
    );
    assert_eq!(answer["changed"], receipt["changed"], "{whole}");
    assert!(!whole.contains(WITHHELD), "{whole}");
    assert_eq!(
        service.list().await.unwrap().len(),
        2,
        "both creates are made"
    );
    let stored = service
        .get(&ScheduleId::parse(schedule_id.as_str().unwrap()).unwrap())
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&stored.target).unwrap()["runnable"],
        WITHHELD,
        "the schedule is stored as it was written"
    );

    // An update that moves a schedule the writer reads onto the withheld
    // target: read before the write it passes, and its whole answer is
    // judged by the writer's read after it.
    let shown = object(
        &answered(
            &gate,
            "meerkat_schedule_create",
            json!({ "trigger": every_hour(), "target": aimed_at(SHOWN) }),
        )
        .await,
    );
    let moved = answered(
        &gate,
        "meerkat_schedule_update",
        json!({
            "schedule_id": shown["schedule_id"],
            "target": aimed_at(WITHHELD),
            "answer": "full",
        }),
    )
    .await;
    let answer = object(&moved);
    assert_eq!(answer["changed"]["fields"], json!(["target"]), "{moved}");
    assert!(!answer.contains_key("target"), "{moved}");
    assert!(!answer.contains_key("trigger"), "{moved}");
    assert!(!moved.contains(WITHHELD), "{moved}");
    assert!(
        the_writer_reads(&gate, &shown["schedule_id"])
            .await
            .is_none(),
        "after the update the writer's read is not answered"
    );

    // The tools were asked for no whole answer of a write, and for no read
    // of a schedule the gate withholds.
    let asked = tools.asked();
    assert!(
        asked
            .iter()
            .filter(|(name, _)| name != "meerkat_schedule_get")
            .all(|(_, args)| args.get("answer") != Some(&json!("full"))),
        "{asked:?}"
    );
    for withheld in [&schedule_id, &shown["schedule_id"]] {
        assert!(
            !asked.iter().any(|(name, args)| {
                name == "meerkat_schedule_get" && args.get("schedule_id") == Some(withheld)
            }),
            "the tools are not asked to read {withheld} out: {asked:?}"
        );
    }
}

/// A WHOLE ANSWER THAT IS NOT SERVED HAS ONE FORM, WHATEVER KEPT THE READ
/// FROM BEING ANSWERED: the audience hides the schedule, the gate cannot
/// read the schedule, or the tools' read fails. Each is answered the
/// receipt without the target, and the answers differ in the schedule's id
/// alone.
#[tokio::test]
async fn a_whole_answer_that_is_not_served_has_one_form_whatever_kept_the_read_back() {
    let asked_whole =
        json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD), "answer": "full" });
    let without_its_id = |text: String| {
        let mut answer = object(&text);
        assert!(answer.remove("schedule_id").is_some(), "{text}");
        assert!(!answer.contains_key("target"), "{text}");
        assert!(!answer.contains_key("trigger"), "{text}");
        assert!(!text.contains(WITHHELD), "{text}");
        Value::Object(answer)
    };

    // The audience hides the schedule from its writer.
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let hidden = ConsoleScheduleToolGate::new(NotingTools::over(&service), service.clone())
        .with_audience(Arc::new(HidesWithheld));
    let hidden =
        without_its_id(answered(&hidden, "meerkat_schedule_create", asked_whole.clone()).await);

    // The gate cannot read the schedule the tools wrote.
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let unreadable = ConsoleScheduleToolGate::new(
        NotingTools::over(&service),
        ScheduleService::new(Arc::new(DisabledScheduleStore)),
    );
    let unreadable =
        without_its_id(answered(&unreadable, "meerkat_schedule_create", asked_whole.clone()).await);

    // The tools' read of the schedule fails.
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let failing =
        ConsoleScheduleToolGate::new(NotingTools::whose_reads_fail(&service), service.clone());
    let failing = without_its_id(answered(&failing, "meerkat_schedule_create", asked_whole).await);

    assert_eq!(hidden, unreadable, "one form, whatever withholds the read");
    assert_eq!(hidden, failing, "one form, whatever withholds the read");
    assert_eq!(hidden["changed"]["kind"], "created", "{hidden}");
}

/// THE OTHER SPELLING THE TOOLS TAKE FOR THE WHOLE ANSWER IS JUDGED THE
/// SAME. The tools read `answer` as a two-word vocabulary and so also take
/// the word as the one name of an object (`{"full": null}`). A write that
/// asks so is answered as one that passes `answer: "full"` is: the
/// writer's own read where it is answered, the receipt without the target
/// where it is not.
#[tokio::test]
async fn a_whole_answer_asked_in_the_tools_other_spelling_is_judged_the_same() {
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let gate = ConsoleScheduleToolGate::new(NotingTools::over(&service), service.clone())
        .with_audience(Arc::new(HidesWithheld));
    let asked_whole = json!({ "full": null });

    let created = answered(
        &gate,
        "meerkat_schedule_create",
        json!({ "trigger": every_hour(), "target": aimed_at(SHOWN), "answer": asked_whole }),
    )
    .await;
    let schedule = object(&created);
    assert!(
        schedule.contains_key("trigger"),
        "the tools take this spelling as a whole answer: {created}"
    );
    assert_eq!(
        the_writer_reads(&gate, &schedule["schedule_id"])
            .await
            .as_deref(),
        Some(created.as_str()),
        "the whole answer is the writer's read right after the create"
    );

    let receipt = object(
        &answered(
            &gate,
            "meerkat_schedule_create",
            json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD) }),
        )
        .await,
    );
    let whole = answered(
        &gate,
        "meerkat_schedule_create",
        json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD), "answer": asked_whole }),
    )
    .await;
    assert_eq!(
        names(&object(&whole)),
        names(&receipt),
        "the receipt's members without the target, and no other: {whole}"
    );
    assert!(!whole.contains(WITHHELD), "{whole}");
}

/// A WHOLE SCHEDULE THE TOOLS ANSWER UNASKED IS JUDGED THE SAME. Under a
/// gate whose tools answer a create with the whole schedule although the
/// call asked for none, the writer whose read is answered gets what that
/// read answers, and the writer whose read is not answered gets only the
/// members a receipt shares with the schedule: no target and nothing else
/// of the schedule.
#[tokio::test]
async fn a_whole_schedule_the_tools_answer_unasked_is_judged_the_same() {
    // The members a receipt shares with the schedule: a receipt's members
    // without what it says of the change and without the target.
    let plain = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let plain_gate = ConsoleScheduleToolGate::new(NotingTools::over(&plain), plain.clone())
        .with_audience(Arc::new(HidesWithheld));
    let mut shared = names(&object(
        &answered(
            &plain_gate,
            "meerkat_schedule_create",
            json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD) }),
        )
        .await,
    ));
    assert!(shared.remove("changed"), "{shared:?}");
    assert!(!shared.contains("target"), "{shared:?}");

    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let gate = ConsoleScheduleToolGate::new(
        NotingTools::that_answer_writes_whole(&service),
        service.clone(),
    )
    .with_audience(Arc::new(HidesWithheld));

    let created = answered(
        &gate,
        "meerkat_schedule_create",
        json!({ "trigger": every_hour(), "target": aimed_at(SHOWN) }),
    )
    .await;
    let schedule = object(&created);
    assert!(
        schedule.contains_key("trigger"),
        "these tools answer the whole schedule unasked: {created}"
    );
    assert_eq!(
        the_writer_reads(&gate, &schedule["schedule_id"])
            .await
            .as_deref(),
        Some(created.as_str()),
        "the whole answer is the writer's read right after the create"
    );

    let cut = answered(
        &gate,
        "meerkat_schedule_create",
        json!({ "trigger": every_hour(), "target": aimed_at(WITHHELD) }),
    )
    .await;
    let answer = object(&cut);
    assert!(
        the_writer_reads(&gate, &answer["schedule_id"])
            .await
            .is_none(),
        "the writer's own read of the schedule it wrote is not answered"
    );
    assert_eq!(
        names(&answer),
        shared,
        "only the members a receipt shares with the schedule: {cut}"
    );
    assert!(!cut.contains(WITHHELD), "{cut}");
    assert_eq!(
        service.list().await.unwrap().len(),
        2,
        "both creates are made"
    );
}

/// Tools that answer every call as a success with one text.
pub(super) struct AnswersText(pub(super) &'static str);

#[async_trait]
impl AgentToolDispatcher for AnswersText {
    fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
        Vec::new().into()
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        Ok(
            meerkat_core::types::ToolResult::new(call.id.to_string(), self.0.to_string(), false)
                .into(),
        )
    }
}

/// A SUCCESSFUL ANSWER OF A WRITE THAT IS NO JSON OBJECT IS NEVER PASSED ON
/// AS IT CAME. The gate can read neither a receipt nor a schedule out of
/// it, so it cannot tell what it holds: a create or an update answered so,
/// asked whole or not, is refused, and the refusal carries nothing of the
/// answer's text.
#[tokio::test]
async fn a_successful_answer_of_a_write_that_is_no_object_is_refused() {
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    for text in [
        "made-up text that names made-up-withheld-runnable",
        r#"["made-up-withheld-runnable"]"#,
        r#""made-up-withheld-runnable""#,
    ] {
        let gate = ConsoleScheduleToolGate::new(Arc::new(AnswersText(text)), service.clone());
        for asked in [
            json!({ "trigger": every_hour(), "target": aimed_at(SHOWN) }),
            json!({ "trigger": every_hour(), "target": aimed_at(SHOWN), "answer": "full" }),
            json!({ "trigger": every_hour(), "target": aimed_at(SHOWN), "answer": "receipt" }),
        ] {
            let answer = match gate
                .dispatch(call("meerkat_schedule_create", &raw(&asked)))
                .await
            {
                Ok(outcome) => {
                    assert!(
                        outcome.result.is_error,
                        "an answer that is no object is not passed on as a success: {}",
                        outcome.result.text_content()
                    );
                    outcome.result.text_content()
                }
                Err(refusal) => refusal.to_string(),
            };
            assert!(
                !answer.contains(WITHHELD),
                "the refusal carries nothing of the answer's text: {answer}"
            );
        }
    }
}
