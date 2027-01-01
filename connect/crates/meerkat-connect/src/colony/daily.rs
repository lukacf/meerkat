//! One explicit daily trigger per reviewed workflow. Core keeps its schedule
//! and occurrences. A keyed Meta run can deliver to the local studio only
//! under separate destination approval for that deployment.
mod host;
mod runner;
#[cfg(any(unix, windows))]
mod studio;

#[cfg(any(unix, windows))]
pub(super) use studio::studio_eligible;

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
    sync::{Arc, Mutex},
};

/// One suggestion from the local Forge launch. Operator retries and team
/// rebuilds share this slot. Nothing about the suggestion is persisted.
#[derive(Clone, Default)]
pub(super) struct Draft(Arc<Mutex<Option<String>>>);

impl Draft {
    pub(super) fn from_local(team: &crate::PortableTeam, fields: &[String]) -> Result<Self> {
        if fields.is_empty() {
            return Ok(Self::default());
        }
        let invalid = "expected --review-daily HH:MM TIMEZONE FLOW for a workflow in this team";
        // Each argv value must be a single token. In particular the workflow
        // name cannot carry a fourth field containing activation parameters.
        if fields.len() != 3
            || !fields[1]
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
            || fields[1].split('/').any(str::is_empty)
            || fields
                .iter()
                .any(|s| s.is_empty() || s.chars().any(|c| c.is_whitespace() || c.is_control()))
        {
            return Err(invalid.into());
        }
        let args = fields.join(" ");
        let review = Review {
            flows: operator::Workflows::from_team(team)?,
            ..Default::default()
        };
        // Validate now, but build the actual schedule only after the host
        // has bound the reviewed team, destination and any additions.
        parse(&review, &args).ok_or(invalid)?;
        Ok(Self(Arc::new(Mutex::new(Some(args)))))
    }

    pub(super) fn take(&self) -> io::Result<Option<String>> {
        Ok(self
            .0
            .lock()
            .map_err(|_| io::Error::other("Daily draft unavailable"))?
            .take())
    }
}

pub(super) enum Action {
    List,
    Remove(ScheduleId),
    Create(Box<CreateScheduleRequest>),
}

fn name() -> HostRunnableName {
    HostRunnableName::parse("portable.reviewed_flow").expect("static runnable name")
}

pub(super) fn bindings(inputs: &reload::Inputs<'_>) -> (String, Vec<String>) {
    let digest = ContentDigest::of_bytes;
    let team = digest(inputs.team);
    let destination = inputs.destination.map(digest);
    let additions: Vec<_> = inputs.additions.iter().map(|b| digest(b)).collect();
    // An append preserves the reviewed team, destination, and ordered prefix.
    // Keep the original wire format for existing Core calendar entries.
    let binding = |n| {
        let files = json!({
            "team": team,
            "destination": destination,
            "additions": &additions[..n],
        });
        digest(files.to_string().as_bytes()).to_string()
    };
    (
        binding(additions.len()),
        (0..additions.len()).map(binding).collect(),
    )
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
    let name = req["flow_id"].as_str()?;
    let flow = review.flows.reviewed.get(name)?;
    if operator::Workflows::reserved_inputs(&req["params"], review.studio_flow(name)) {
        return None;
    }
    let args = req["params"].as_object()?;
    let exact = flow.request(args.clone());
    (payload(review, &exact)? == stored).then_some(exact)
}

fn parse(review: &Review, args: &str) -> Option<CreateScheduleRequest> {
    let (clock, rest) = args.split_once(' ')?;
    let (zone, flow_args) = rest.trim_start().split_once(' ')?;
    let (_, req) = review.flows.request(flow_args.trim_start())?;
    schedule(review, clock, zone, req)
}

pub(super) fn schedule(
    review: &Review,
    clock: &str,
    zone: &str,
    req: Value,
) -> Option<CreateScheduleRequest> {
    let id = req["flow_id"].as_str()?;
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

pub(super) fn workflow(target: &TargetBinding) -> Option<&str> {
    match target {
        TargetBinding::HostRunnable(binding) if binding.runnable == name() => {
            Some(binding.params.as_ref()?.get())
        }
        _ => None,
    }
}

pub(super) fn current(review: &Review, target: &TargetBinding) -> bool {
    workflow(target).and_then(|p| request(review, p)).is_some()
}

// Only inspect the live Core owner. Profiles never carry copied triggers
// or schedule IDs and cannot restore a removed schedule.
async fn require_current(service: &meerkat::ScheduleService, review: &Review) -> Result<()> {
    let mut active = false;
    for row in service.list().await? {
        if row.phase != meerkat::SchedulePhase::Active {
            continue;
        }
        if !current(review, &row.target) {
            return Err(
                "A schedule does not match this deployment. Review /schedules before serving."
                    .into(),
            );
        }
        active = true;
    }
    if !active {
        return Err("No active workflow schedules. Review /schedules before serving.".into());
    }
    Ok(())
}

pub(super) async fn calendar(
    generation: &Path,
    unattended: Option<&Review>,
) -> Result<meerkat::ScheduleService> {
    let path = generation.join("reviewed-flows.sqlite");
    if unattended.is_some() && !path.symlink_metadata()?.is_file() {
        return Err("Expected an existing Core calendar".into());
    }
    let service = host::open(&path).await?;
    if let Some(review) = unattended {
        require_current(&service, review).await?;
    }
    Ok(service)
}

impl Daily {
    pub(super) fn running(&self) -> bool {
        self.0.running()
    }

    pub(super) async fn ready(&self, review: &Review) -> Result<()> {
        require_current(&self.0.service, review).await
    }

    pub(super) fn start(
        runtime: &Arc<UnifiedRuntime>,
        review: Arc<Review>,
        calendar: meerkat::ScheduleService,
    ) -> Result<Self> {
        if !runtime.speaks_for_composition() {
            return Err("only the active host can start schedules".into());
        }
        let runner = runner::Runner {
            runtime: Arc::downgrade(runtime),
            flows: review,
        };
        Ok(Self(host::start(calendar, Arc::new(runner))?))
    }

    pub(super) async fn shutdown(self) -> Result<()> {
        self.0.shutdown().await
    }

    pub(super) async fn list(&self) -> Result<Vec<meerkat::Schedule>> {
        Ok(self.0.service.list().await?)
    }

    #[cfg(any(unix, windows))]
    pub(super) async fn next_due(&self, id: &ScheduleId) -> Result<Option<String>> {
        Ok(self
            .0
            .service
            .list_occurrences_filtered(id, false)
            .await?
            .into_iter()
            .filter(|row| row.phase == OccurrencePhase::Pending)
            .map(|row| row.due_at_utc)
            .min()
            .map(|time| time.to_rfc3339()))
    }

    pub(super) async fn create(&self, spec: CreateScheduleRequest) -> Result<Option<ScheduleId>> {
        if self
            .list()
            .await?
            .iter()
            .any(|s| s.config.name == spec.name)
        {
            return Ok(None);
        }
        Ok(Some(self.0.service.create(spec).await?.schedule_id))
    }

    pub(super) async fn remove(
        &self,
        id: &ScheduleId,
        revision: Option<meerkat::ScheduleRevision>,
    ) -> Result<bool> {
        if !self
            .list()
            .await?
            .iter()
            .any(|s| &s.schedule_id == id && revision.is_none_or(|expected| expected == s.revision))
        {
            return Ok(false);
        }
        self.0.service.delete(id).await?;
        Ok(true)
    }

    pub(super) async fn execute(
        &self,
        runtime: &UnifiedRuntime,
        review: &Review,
        action: Action,
    ) -> Result<String> {
        let service = &self.0.service;
        match action {
            Action::Create(spec) => {
                let Some(id) = self.create(*spec).await? else {
                    return Ok(
                        "Already scheduled. Check /schedules before changing this workflow.".into(),
                    );
                };
                let handoff = if cfg!(unix) {
                    "Use /background to keep the team running after you close Forge."
                } else {
                    "Use /service NEW_FILE to run under a supervisor."
                };
                Ok(format!(
                    "Schedule {id} saved. Keep this operator open for daily runs. {handoff}"
                ))
            }
            Action::Remove(id) => {
                if !self.remove(&id, None).await? {
                    return Ok("Unknown schedule. Check /schedules.".into());
                }
                Ok("Removed. An admitted run can still finish.".into())
            }
            Action::List => {
                let live = self.list().await?;
                let mut report = String::new();
                // Bound optional Meta reads across the entire listing. A busy
                // actor must not prevent access to Core's calendar.
                let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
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
                    // Core records an intentional skip as a completed callback.
                    // An improvement without a unique leader starts no Meta run.
                    #[cfg(any(unix, windows))]
                    let may_skip = flow_id == "improve"
                        && studio_eligible(&review.flows, &review.publications);
                    #[cfg(not(any(unix, windows)))]
                    let may_skip = false;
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
                        if may_skip {
                            writeln!(
                                report,
                                "Occurrence completed for {}. If an improvement started, use /status {run}",
                                last.due_at_utc
                            )?;
                        } else {
                            writeln!(
                                report,
                                "Run {run} completed for {}. Use /status {run}",
                                last.due_at_utc
                            )?;
                        }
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
                        // Never offer a previous build while a newer occurrence
                        // is underway or failed. The calendar alone cannot
                        // establish that a proposal has a direct review.
                        if last.phase == OccurrencePhase::Completed
                            && !review.publications.is_empty()
                        {
                            let run = run_id(last);
                            let record = super::release_run::record(runtime, &run);
                            match tokio::time::timeout_at(deadline, record).await {
                                Ok(Ok(value)) if value["flow_id"] == flow_id => {
                                    for command in super::release_run::review_commands(
                                        review, &run, &value, None,
                                    ) {
                                        writeln!(report, "{command}")?;
                                    }
                                }
                                _ if may_skip => writeln!(
                                    report,
                                    "No verified improvement. The studio skips builds without a fresh, unique leader."
                                )?,
                                _ => writeln!(
                                    report,
                                    "Could not verify this build. Check /status {run}"
                                )?,
                            }
                        }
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
    fn local_draft_accepts_only_three_literal_fields_for_a_known_flow() {
        let team = crate::PortableTeam::parse(
            "launch-desk",
            include_bytes!("../../tests/fixtures/portable/briefing.json"),
        )
        .unwrap();
        assert!(
            Draft::from_local(&team, &[])
                .unwrap()
                .take()
                .unwrap()
                .is_none()
        );
        for fields in [
            ["9:03", "UTC", "briefing"],
            ["24:00", "UTC", "briefing"],
            ["09:60", "UTC", "briefing"],
            ["09:00", "UTC\n", "briefing"],
            ["09:00", "+0200", "briefing"],
            ["09:00", "Europe//Stockholm", "briefing"],
            ["09:00", "bad!", "briefing"],
            ["09:00", "UTC", "missing"],
            ["09:00", "UTC", "briefing {}"],
            ["09:00", "UTC", "briefing\t{}"],
            ["09:00", "UTC", "briefing\n/quit"],
            ["09:00", "UTC briefing", "{}"],
        ] {
            assert!(
                Draft::from_local(&team, &fields.map(str::to_owned)).is_err(),
                "{fields:?}"
            );
        }
    }

    #[test]
    fn local_draft_uses_the_live_daily_challenge_once_even_on_cancellation() {
        let team = crate::PortableTeam::parse(
            "launch-desk",
            include_bytes!("../../tests/fixtures/portable/briefing.json"),
        )
        .unwrap();
        let fields = ["09:03", "Europe/Stockholm", "briefing"].map(str::to_owned);
        let expected = parse(&reviewed(), &fields.join(" ")).unwrap();
        let TargetBinding::HostRunnable(target) = &expected.target else {
            panic!()
        };
        let args = target.params.as_ref().unwrap().get();
        assert_eq!(request(&reviewed(), args).unwrap()["params"], json!({}));
        let bytes = serde_json::to_vec_pretty(&expected).unwrap();
        let confirmation = format!("daily {}", ContentDigest::of_bytes(&bytes));
        for answer in ["", "daily stale", confirmation.as_str()] {
            let draft = Draft::from_local(&team, &fields).unwrap();
            let applied = std::cell::Cell::new(0);
            for script in [format!("{answer}\n/quit\ntail"), "/quit\ntail".to_owned()] {
                let mut input = script.as_bytes();
                let review = Review {
                    daily_draft: draft.clone(),
                    ..reviewed()
                };
                operator::run_local(
                    "research:main",
                    &review,
                    &mut input,
                    |_| panic!("unexpected chat"),
                    |_, _| panic!("unexpected account command"),
                    |_, _, _, _| panic!("unexpected addition"),
                    |action, _| {
                        let operator::Local::Daily(Action::Create(spec)) = action else {
                            panic!("unexpected operator action")
                        };
                        assert_eq!(*spec, expected);
                        applied.set(applied.get() + 1);
                        Ok(())
                    },
                )
                .unwrap();
                assert_eq!(input, b"tail");
            }
            assert_eq!(applied.get(), i32::from(answer == confirmation));
        }
    }

    #[tokio::test]
    async fn service_only_resumes_a_live_matching_calendar() {
        let dir = tempfile::tempdir().unwrap();
        let mut review = reviewed();
        assert!(calendar(dir.path(), Some(&review)).await.is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        let owner = calendar(dir.path(), None).await.unwrap();
        assert!(require_current(&owner, &review).await.is_err());
        let spec = parse(&review, "09:03 Europe/Stockholm briefing {}").unwrap();
        owner.create(spec).await.unwrap();
        drop(owner);
        drop(calendar(dir.path(), Some(&review)).await.unwrap());
        review.flows.binding = "second".into();
        assert!(calendar(dir.path(), Some(&review)).await.is_err());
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
        changed["request"]["params"]["studio"] = json!("recording studio");
        assert!(request(&review, &changed.to_string()).is_some());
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
