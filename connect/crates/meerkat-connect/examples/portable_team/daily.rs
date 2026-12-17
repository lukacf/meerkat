//! One explicit daily trigger per reviewed workflow. Core keeps its schedule
//! and occurrences. The scheduled effect is a keyed Meta run, never a write.
mod host;
mod runner;

use super::{
    ContentDigest, Result,
    operator::{self, Review},
    reload,
};
use meerkat::{
    CalendarFieldSpec, CalendarTriggerSpec, CreateScheduleRequest, HostRunnableName,
    HostRunnableParams, HostRunnableTargetBinding, OccurrencePhase, ScheduleDeliveryIdentity,
    ScheduleId, TargetBinding, TriggerSpec,
};
use meerkat_mob::{FlowId, MobId, RunId};
use meerkat_mobkit::UnifiedRuntime;
use serde_json::{Value, json};
use std::{
    fmt::Write,
    io::{self, BufRead},
    path::Path,
    sync::Arc,
};

pub(super) enum Action {
    List,
    Remove(ScheduleId),
    Create(Box<CreateScheduleRequest>),
}

fn name() -> HostRunnableName {
    HostRunnableName::parse("portable.reviewed_flow").expect("static runnable name")
}

pub(super) fn binding(inputs: &reload::Inputs<'_>) -> String {
    let digest = ContentDigest::of_bytes;
    let files = json!({
        "team": digest(inputs.team),
        "destination": inputs.destination.map(digest),
        "additions": inputs.additions.iter().map(|b| digest(b)).collect::<Vec<_>>()
    });
    digest(files.to_string().as_bytes()).to_string()
}

fn payload(review: &Review, request: &Value) -> Option<Value> {
    let flow = review.flows.reviewed.get(request["flow_id"].as_str()?)?;
    Some(json!({
        "project": review.flows.project,
        "deployment": review.flows.binding,
        "definition": flow.definition_digest(),
        "request": request,
    }))
}

// Rebuild the request from the approved team before consuming stored inputs.
// Never accept role overrides, alternate owners or preselected run keys.
fn request(review: &Review, params: &str) -> Option<Value> {
    let stored: Value = serde_json::from_str(params).ok()?;
    let req = &stored["request"];
    let flow = review.flows.reviewed.get(req["flow_id"].as_str()?)?;
    let args = req["params"].as_object()?;
    let exact = flow.request(args.clone());
    (payload(review, &exact)? == stored).then_some(exact)
}

fn parse(review: &Review, args: &str) -> Option<CreateScheduleRequest> {
    let (clock, rest) = args.split_once(' ')?;
    let (zone, flow_args) = rest.trim_start().split_once(' ')?;
    let (hour, minute) = clock.split_once(':')?;
    if hour.len() != 2
        || minute.len() != 2
        || !hour
            .bytes()
            .chain(minute.bytes())
            .all(|b| b.is_ascii_digit())
        || zone.len() > 128
        || zone.is_empty()
        || !zone
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_+-".contains(&b))
    {
        return None;
    }
    let hour = hour.parse::<u32>().ok().filter(|h| *h < 24)?;
    let minute = minute.parse::<u32>().ok().filter(|m| *m < 60)?;
    let (id, req) = review.flows.request(flow_args.trim_start())?;
    let params = HostRunnableParams::try_from(payload(review, &req)?).ok()?;
    Some(CreateScheduleRequest {
        name: Some(id.to_owned()),
        description: None,
        trigger: TriggerSpec::Calendar(CalendarTriggerSpec {
            timezone: zone.into(),
            hour: CalendarFieldSpec::Values(vec![hour]),
            minute: CalendarFieldSpec::Values(vec![minute]),
            day_of_month: Default::default(),
            month: Default::default(),
            day_of_week: Default::default(),
            year: None,
        }),
        target: TargetBinding::host_runnable(HostRunnableTargetBinding {
            runnable: name(),
            params: Some(params),
        }),
        misfire_policy: meerkat::MisfirePolicy::Skip,
        overlap_policy: meerkat::OverlapPolicy::AllowConcurrent,
        missing_target_policy: Default::default(),
        labels: Default::default(),
        planning_horizon_days: None,
        planning_horizon_occurrences: None,
    })
}

pub(super) enum Prompt {
    Apply(Action),
    Cancelled,
    Invalid,
}

pub(super) fn prompt(
    review: &Review,
    command: &str,
    args: &str,
    input: &mut impl BufRead,
) -> io::Result<Prompt> {
    let (action, expected) = match command {
        "/schedules" if args.is_empty() => return Ok(Prompt::Apply(Action::List)),
        "/unschedule" => {
            let Ok(id) = ScheduleId::parse(args) else {
                println!("Choose a schedule ID from /schedules.");
                return Ok(Prompt::Invalid);
            };
            let expected = format!("remove {id}");
            println!("An admitted run can still finish.");
            print!("Type {expected} to stop future runs > ");
            (Action::Remove(id), expected)
        }
        "/daily" if let Some(spec) = parse(review, args) => {
            let rendered = serde_json::to_string_pretty(&spec)?;
            let expected = format!("daily {}", ContentDigest::of_bytes(rendered.as_bytes()));
            println!(
                "Every day at {}. All steps receive these inputs. Dependencies share their full output. Late starts can be skipped. Runs can overlap.",
                args.split_whitespace()
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            println!("{rendered}");
            print!("Type {expected} to schedule, or press Enter to cancel > ");
            (Action::Create(Box::new(spec)), expected)
        }
        _ => {
            println!(
                "Use /daily HH:MM TIMEZONE FLOW_ID [JSON_OBJECT], /schedules or /unschedule ID."
            );
            return Ok(Prompt::Invalid);
        }
    };
    if operator::confirmed(input, &expected)? {
        Ok(Prompt::Apply(action))
    } else {
        println!("Cancelled.");
        Ok(Prompt::Cancelled)
    }
}

pub(super) struct Daily(host::Host);

impl Daily {
    pub(super) async fn start(
        runtime: &Arc<UnifiedRuntime>,
        review: Arc<Review>,
        path: &Path,
    ) -> Result<Self> {
        if !runtime.speaks_for_composition() {
            return Err("only the active host can start schedules".into());
        }
        let runner = runner::Runner {
            runtime: Arc::downgrade(runtime),
            flows: review,
        };
        Ok(Self(host::start(path, Arc::new(runner)).await?))
    }

    pub(super) async fn shutdown(self) -> Result<()> {
        self.0.shutdown().await
    }

    pub(super) async fn execute(&self, review: &Review, action: Action) -> Result<String> {
        let service = &self.0.service;
        let live = service.list().await?;
        match action {
            Action::Create(spec) => {
                if live.iter().any(|s| s.config.name == spec.name) {
                    return Ok(
                        "Already scheduled. Check /schedules before changing this workflow.".into(),
                    );
                }
                let schedule = service.create(*spec).await?;
                Ok(format!(
                    "Schedule {} saved. Keep this operator open for daily runs.",
                    schedule.schedule_id
                ))
            }
            Action::Remove(id) => {
                if !live.iter().any(|s| s.schedule_id == id) {
                    return Ok("Unknown schedule. Check /schedules.".into());
                }
                service.delete(&id).await?;
                Ok("Removed. An admitted run can still finish.".into())
            }
            Action::List => {
                let mut report = String::new();
                for schedule in live {
                    let id = schedule.schedule_id;
                    let label = schedule.config.name.as_deref().unwrap_or("unnamed");
                    let time = match &schedule.trigger {
                        TriggerSpec::Calendar(CalendarTriggerSpec {
                            timezone,
                            hour: CalendarFieldSpec::Values(h),
                            minute: CalendarFieldSpec::Values(m),
                            ..
                        }) if h.len() == 1 && m.len() == 1 => {
                            format!("{:02}:{:02} {timezone:?}", h[0], m[0])
                        }
                        _ => "unknown trigger".to_owned(),
                    };
                    writeln!(
                        report,
                        "Schedule {id} {label:?}   {time}   {:?}",
                        schedule.phase
                    )?;
                    let TargetBinding::HostRunnable(target) = schedule.target else {
                        continue;
                    };
                    let Some(req) = target
                        .params
                        .as_ref()
                        .filter(|_| target.runnable == name())
                        .and_then(|p| request(review, p.get()))
                    else {
                        writeln!(
                            report,
                            "The reviewed deployment changed. Remove this schedule before scheduling again."
                        )?;
                        continue;
                    };
                    let Some(flow_id) = req["flow_id"].as_str() else {
                        continue;
                    };
                    let rows = service.list_occurrences(&id).await?;
                    let run_id = |occurrence: &meerkat::Occurrence| {
                        let key = ScheduleDeliveryIdentity::for_occurrence(occurrence);
                        RunId::for_work_execution(
                            &MobId::from(review.flows.project.as_str()),
                            &FlowId::from(flow_id),
                            &key.idempotency_key,
                        )
                    };
                    for active in rows.iter().filter(|o| {
                        matches!(
                            o.phase,
                            OccurrencePhase::Dispatching | OccurrencePhase::AwaitingCompletion
                        )
                    }) {
                        writeln!(
                            report,
                            "Checking delivery for {}. Use /status {}",
                            active.due_at_utc,
                            run_id(active)
                        )?;
                    }
                    if let Some(next) = rows
                        .iter()
                        .filter(|o| o.phase == OccurrencePhase::Pending)
                        .map(|o| o.due_at_utc)
                        .min()
                    {
                        writeln!(report, "Next {next}")?;
                    }
                    if let Some(last) = rows
                        .iter()
                        .filter(|o| o.phase == OccurrencePhase::Completed)
                        .max_by_key(|o| o.due_at_utc)
                    {
                        let run = run_id(last);
                        writeln!(
                            report,
                            "Run {run} completed for {}. Use /status {run}",
                            last.due_at_utc
                        )?;
                    }
                    if let Some(last) = rows
                        .iter()
                        .filter(|o| o.phase != OccurrencePhase::Pending)
                        .max_by_key(|o| o.due_at_utc)
                    {
                        writeln!(
                            report,
                            "Latest occurrence {} {:?}",
                            last.due_at_utc, last.phase
                        )?;
                        if last.phase == OccurrencePhase::DeliveryFailed {
                            writeln!(
                                report,
                                "Check /status {} for a possible run before retrying. An interrupted member turn can resume even when its workflow is canceled.",
                                run_id(last)
                            )?;
                        }
                    }
                }
                Ok(if report.is_empty() {
                    "No daily workflows.".into()
                } else {
                    report
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reviewed() -> Review {
        let team = crate::PortableTeam::parse(
            "launch-desk",
            include_bytes!("../../tests/fixtures/portable/briefing.json"),
        )
        .unwrap();
        let mut flows = operator::Workflows::from_team(&team).unwrap();
        flows.binding = "first".into();
        Review {
            flows,
            ..Default::default()
        }
    }

    #[test]
    fn schedule_preserves_zone_and_cannot_redirect_roles_or_override_the_key() {
        let review = reviewed();
        let spec = parse(
            &review,
            r#"09:03 Europe/Stockholm briefing {"topic":"trial"}"#,
        )
        .unwrap();
        let TriggerSpec::Calendar(calendar) = spec.trigger else {
            panic!()
        };
        assert_eq!(calendar.timezone, "Europe/Stockholm");
        assert_eq!(calendar.hour, CalendarFieldSpec::Values(vec![9]));
        assert_eq!(calendar.minute, CalendarFieldSpec::Values(vec![3]));
        assert_eq!(spec.overlap_policy, meerkat::OverlapPolicy::AllowConcurrent);
        assert_eq!(spec.misfire_policy, meerkat::MisfirePolicy::Skip);
        let TargetBinding::HostRunnable(binding) = spec.target else {
            panic!()
        };
        let params = binding.params.unwrap();
        let raw = params.get();
        let approved = request(&review, raw).unwrap();
        assert_eq!(approved["params"], json!({"topic":"trial"}));
        assert_eq!(
            approved["role_targets"]["research"],
            json!(["research:main"])
        );
        for path in [
            "/definition",
            "/deployment",
            "/project",
            "/request/flow_id",
            "/request/role_targets/research/0",
        ] {
            let mut changed: Value = serde_json::from_str(raw).unwrap();
            *changed.pointer_mut(path).unwrap() = json!("other");
            assert!(request(&review, &changed.to_string()).is_none(), "{path}");
        }
        let mut changed: Value = serde_json::from_str(raw).unwrap();
        changed["request"]["idempotency_key"] = json!("forged");
        assert!(request(&review, &changed.to_string()).is_none());
    }

    #[test]
    fn ambiguous_inputs_or_unknown_flows_never_prompt_for_a_schedule() {
        let review = reviewed();
        for args in [
            "24:00 UTC briefing",
            "09:60 UTC briefing",
            "09:00 UTC other",
            "09:00 UTC briefing []",
            "09:00 bad! briefing",
            r#"09:00 UTC briefing {"a":{"x":1,"x":2}}"#,
        ] {
            assert!(parse(&review, args).is_none(), "{args}");
        }
        let mut input = io::Cursor::new("daily stale\n");
        assert!(matches!(
            prompt(&review, "/daily", "09:00 UTC briefing", &mut input).unwrap(),
            Prompt::Cancelled
        ));
        let id = ScheduleId::new().to_string();
        let mut input = io::Cursor::new(format!("remove {id}"));
        assert!(matches!(
            prompt(&review, "/unschedule", &id, &mut input).unwrap(),
            Prompt::Cancelled
        ));
    }
}
