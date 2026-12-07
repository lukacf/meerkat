//! An installed member's stored tool choice on Connect's own installed host,
//! over the real stdio driver: what the launch, the identity family and the
//! member's next build answer, printed as they fall.
//!
//! What is Connect's own here: the host (`ToolkitGatewayHost`, reopened cold
//! from its durable state), its member registration hook, and the launch (a
//! `meta/init` on the child's standard input, with `persistent_state`). The
//! caller of every request is the stdio host.
//!
//! What is the fixture's: the member's recorded tool surface is the artifact
//! this suite writes by hand (the five comms tools and the context probe), not
//! one the setup compiler wrote, and it names no `datetime`; the roster's
//! profile has the built-in family off; the model is scripted and is asked
//! nothing. So are these: what this suite's wrapper of the host adds to the
//! bootstrap (the default model client, process-bound child mob storage, the
//! default external tools provider that brings the context probe, the host
//! job source, and the binding of the native continuation); the installed
//! defaults `recovery_host` gives the host (the helper selection, the
//! proposal ceiling, the work backend, the limits and the work step); the
//! roster, which the parent answers on the roster callback; and `demo_llm` in
//! the init request's `runtime_options`. The child has its own empty home and
//! inherits no provider credentials.
//!
//! The host the driver runs is this suite's wrapper of `ToolkitGatewayHost`
//! (`Host`), under this row's `Observed`. `Observed` hands every hook of
//! `GatewayHostComposition` to that wrapper unchanged, so the driver runs
//! what the wrapper answers; which hooks the wrapper hands on to
//! `ToolkitGatewayHost` is its own impl's to say.
//!
//! The row writes an identity policy into the init request's
//! `runtime_options.identity_creation` (the stdio host may adopt a `worker` and
//! change its tools), then asks the family, in order: `get`, `adopt`, `get`,
//! `update` adding the one tool, `tools`. The child then makes the member
//! Dormant and wakes it, which builds it again, and the family is asked `tools`
//! and `get` once more. A request the family refuses ends the row there, with
//! the refusal as its print.
//!
//! What the member holds is read from its live session: the tools its model is
//! shown, and the session's catalog with how each entry shows. The warning of
//! a build that leaves native tools out (log target
//! `meerkat::tools::left_out`) is read from the child's standard error, which
//! the gateway's own subscriber writes; this crate installs none.
//!
//! What the row holds: the launch takes the policy; the installed member is
//! adopted and the tool choice is saved; the next build shows the member's
//! model exactly what the host recorded, and its session's catalog holds no
//! other entry, so the added tool is not in the build; at least one warning
//! of the member's session names the added tool among the native tools a
//! build left out, and no such warning names a tool the model is shown; and
//! the family's tools read says `resolved` on and `active` off for the
//! built-in unit, from the live member. A call of the tool is not made here.
//!
//! What else such a warning names, and how many names it holds, is not held
//! here: one added tool of the built-in unit makes the build mount the unit's
//! other tools too.
use super::*;
use crate::private_originals::{
    governed_submit::tests::first_input_tests::dedicated::{DedicatedFixture, DurableDedicated},
    setup_workflow::launch::tests::waiter_restore_tests::selected_fixture_then_close,
};
use meerkat_mob::MobSessionService;

const TEST: &str = concat!(
    module_path!(),
    "::an_installed_members_stored_tool_choice_meets_the_hosts_recorded_surface"
);
/// The one tool of the built-in family the row adds.
const TOOL: &str = "datetime";
/// The file the parent writes to ask the child for the member's next build.
const NEXT_BUILD: &str = "next-build";

/// The stdio driver's host, with the session service the runtime was bound
/// with kept for the row's reads. Every hook of the trait goes to the same
/// host unchanged: none is left at the trait's default here.
struct Observed {
    inner: Host,
    service: std::sync::Mutex<Option<Arc<dyn MobSessionService>>>,
}

#[async_trait::async_trait]
impl GatewayHostComposition for Observed {
    fn host_app_routes(
        &self,
        viewer: meerkat_mobkit::http_console::ConsoleViewerResolver,
    ) -> Result<Option<axum::Router>, GatewayHostError> {
        self.inner.host_app_routes(viewer)
    }
    fn compose_member_factory(
        &self,
        construction: &GatewayFactoryConstruction<'_>,
    ) -> Result<Option<GatewayMcpComposition>, GatewayHostError> {
        self.inner.compose_member_factory(construction)
    }
    async fn prepared_application(
        &self,
        request: Option<&PreparedApplicationRequest>,
    ) -> Result<Option<PreparedGatewayApplication>, GatewayHostError> {
        self.inner.prepared_application(request).await
    }
    async fn prepare_bootstrap(
        &self,
        spec: MobBootstrapSpec,
    ) -> Result<MobBootstrapSpec, GatewayHostError> {
        self.inner.prepare_bootstrap(spec).await
    }
    fn native_grant_work_configuration(
        &self,
    ) -> Result<Option<NativeGrantWorkConfiguration>, GatewayHostError> {
        self.inner.native_grant_work_configuration()
    }
    async fn bind_runtime(&self, runtime: &mut UnifiedRuntime) -> Result<(), GatewayHostError> {
        self.inner.bind_runtime(runtime).await?;
        *self.service.lock().unwrap() = runtime.mob_runtime().session_service().cloned();
        Ok(())
    }
    async fn bind_identity_runtime(
        &self,
        runtime: &mut UnifiedRuntime,
    ) -> Result<(), GatewayHostError> {
        self.inner.bind_identity_runtime(runtime).await
    }
    fn publish_bootstrap_ready(
        &self,
        ready: GatewayBootstrapReady<'_>,
    ) -> Result<(), GatewayHostError> {
        self.inner.publish_bootstrap_ready(ready)
    }
    fn begin_close(&self, reason: GatewayHostCloseReason) -> Result<(), GatewayHostError> {
        self.inner.begin_close(reason)
    }
    async fn join_close(&self) -> Result<(), GatewayHostError> {
        self.inner.join_close().await
    }
    async fn wait_closed(&self) {
        self.inner.wait_closed().await
    }
    fn provider_auth_persistence(
        &self,
    ) -> Result<Option<meerkat::ProviderAuthPersistence>, GatewayHostError> {
        self.inner.provider_auth_persistence()
    }
    fn compose_agent_customizer(
        &self,
        customizer: Option<Arc<dyn meerkat_mobkit::identity_first::AgentCustomizer>>,
    ) -> Result<Option<Arc<dyn meerkat_mobkit::identity_first::AgentCustomizer>>, GatewayHostError>
    {
        self.inner.compose_agent_customizer(customizer)
    }
    fn host_runnables(
        &self,
    ) -> Result<meerkat_mobkit::schedule_wiring::HostRunnables, GatewayHostError> {
        self.inner.host_runnables()
    }
    fn identity_bootstrap_hold(&self) -> Option<Duration> {
        self.inner.identity_bootstrap_hold()
    }
    async fn complete_held_identity_members(
        &self,
        members: Vec<meerkat_mobkit::identity_first::HeldIdentityMember>,
        completion: meerkat_mobkit::identity_first::HeldCompletion,
    ) -> Result<(), GatewayHostError> {
        self.inner
            .complete_held_identity_members(members, completion)
            .await
    }
    async fn identity_member_retired(
        &self,
        retired: &meerkat_mobkit::identity_first::RetiredIdentityMember,
    ) -> Result<(), GatewayHostError> {
        self.inner.identity_member_retired(retired).await
    }
    fn stop_admitting(&self, reason: GatewayHostCloseReason) -> Result<(), GatewayHostError> {
        self.inner.stop_admitting(reason)
    }
    fn host_app_routes_with_send_precheck(
        &self,
        viewer: meerkat_mobkit::http_console::ConsoleViewerResolver,
        send_precheck: meerkat_mobkit::http_console::ConsoleSendPrecheck,
    ) -> Result<Option<axum::Router>, GatewayHostError> {
        self.inner
            .host_app_routes_with_send_precheck(viewer, send_precheck)
    }
    fn operation_refusal_observer(
        &self,
        construction: &GatewayFactoryConstruction<'_>,
    ) -> Result<Option<Arc<dyn meerkat_core::OperationRefusalObserver>>, GatewayHostError> {
        self.inner.operation_refusal_observer(construction)
    }
    fn operation_review(
        &self,
        construction: &GatewayFactoryConstruction<'_>,
    ) -> Result<Option<Arc<meerkat_core::approval::review::BoundOperationReview>>, GatewayHostError>
    {
        self.inner.operation_review(construction)
    }
    fn identity_creation_policy(
        &self,
    ) -> Result<
        Option<meerkat_mobkit::identity_creation::IdentityCreationPolicy>,
        meerkat_mobkit::identity_creation::PolicyRefusal,
    > {
        self.inner.identity_creation_policy()
    }
    fn validate_identity_request(
        &self,
        request: &meerkat_mobkit::identity_creation::IdentityRequest,
    ) -> Result<(), meerkat_mobkit::identity_creation::ValidationRefusal> {
        self.inner.validate_identity_request(request)
    }
    fn identity_consequences(
        &self,
        request: &meerkat_mobkit::identity_creation::IdentityRequest,
    ) -> Result<
        Vec<meerkat_mobkit::identity_creation::ConsequenceLine>,
        meerkat_mobkit::identity_creation::HookRefusal,
    > {
        self.inner.identity_consequences(request)
    }
}

/// Wait, at most five times the driver's bound, until `predicate` holds.
async fn reached(mut predicate: impl FnMut() -> bool) -> bool {
    tokio::time::timeout(WAIT * 5, async {
        while !predicate() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok()
}

/// What a live session holds: the tools its model is shown, in order, and
/// its catalog with how each entry shows. A session that is not live, or a
/// read the service refuses, is said in its place.
async fn surface_of(service: &Arc<dyn MobSessionService>, session: &SessionId) -> Value {
    let shown = match service.live_visible_tool_defs(session).await {
        Ok(Some(tools)) => {
            let mut names = tools
                .iter()
                .map(|tool| tool.name.as_str().to_string())
                .collect::<Vec<_>>();
            names.sort_unstable();
            json!(names)
        }
        Ok(None) => json!("no live session"),
        Err(error) => json!(format!("not read: {error:?}")),
    };
    let catalog = match service.tool_catalog_view(session).await {
        Ok(Some(view)) => json!(
            view.entries
                .iter()
                .map(|entry| format!("{} {:?}", entry.name.as_str(), entry.visibility))
                .collect::<Vec<_>>()
        ),
        Ok(None) => json!("no live session"),
        Err(error) => json!(format!("not read: {error:?}")),
    };
    json!({"shown": shown, "catalog": catalog})
}

async fn child() {
    // The fixture's seed host, run and closed, and its durable state
    // reopened cold: the member's recorded surface is written by the seed.
    let (saved, mut reopened) = async {
        let seed = DedicatedFixture::persistent_effect_waiter_for_gateway().await;
        let saved = selected_fixture_then_close(seed, true).await;
        let reopened = saved.durable.reopen_stdio_host().await;
        (saved, reopened)
    }
    .await;
    let directory = reopened.directory.clone();
    let source = reopened.originals.clone();
    let (config, roster) = saved.durable.gateway_configuration();
    let (model, requests) = DurableDedicated::gateway_model();
    let (mut host, _private_open) = recovery_host(&mut reopened, &saved.durable);
    host.model = Some(model);
    host.tool_probe = Some(Arc::new(
        crate::installed_host::acquisition::ContextProbe::default(),
    ));
    host.definition = Some(meerkat_mob::MobDefinition::from_toml(config).unwrap());
    let host = Arc::new(Observed {
        inner: host,
        service: std::sync::Mutex::new(None),
    });
    // The roster's first entry: an installed member, with the recorded
    // surface the fixture wrote for it.
    let member = roster[0].identity.clone();
    let signal = tempfile::tempdir().unwrap();
    let asked_for_the_next_build = signal.path().join(NEXT_BUILD);
    println!(
        "{}",
        json!({"fixture":"prepared", "state":directory.path(), "mob_config":config,
            "roster":roster, "member":member, "signal":signal.path()})
    );
    let run_over = Arc::new(AtomicBool::new(false));
    let observed_host = host.clone();
    let observed_run_over = run_over.clone();
    let observer = tokio::spawn(async move {
        AssertUnwindSafe(async {
            let host = observed_host;
            let ready = || host.inner.ready.load(Ordering::SeqCst);
            let closing = || host.inner.closing.load(Ordering::SeqCst);
            let over = || observed_run_over.load(Ordering::SeqCst);
            if !reached(|| ready() || over()).await || !ready() {
                return;
            }
            let runtime = source.bound_identity_runtime().unwrap();
            let handle = runtime.owner().handle();
            let status = runtime.status(&member).await.unwrap();
            let session = status
                .session_id
                .clone()
                .expect("the roster pass gives the installed member a session");
            let agent = meerkat_mob::AgentIdentity::from(
                status
                    .member_id
                    .as_deref()
                    .expect("a roster member the mob holds"),
            );
            let service = host
                .service
                .lock()
                .unwrap()
                .clone()
                .expect("the runtime was bound with its session service");
            // The member as the launch leaves it, woken with no input and no
            // turn: its first build of this run.
            let woke = format!("{:?}", handle.ensure_member_live(&agent).await);
            println!(
                "{}",
                json!({"fixture":"built", "when":"before", "session":session.to_string(),
                    "wake":woke, "surface":surface_of(&service, &session).await})
            );
            if reached(|| asked_for_the_next_build.exists() || closing() || over()).await
                && asked_for_the_next_build.exists()
            {
                // The next build: the member is made Dormant on its session
                // and woken again. A release is refused while a wake or work
                // is in flight, so it is asked again for a bounded time.
                let mut released = String::new();
                for _ in 0..200 {
                    match handle.release_member(&agent).await {
                        Ok(()) => {
                            released = "Ok(())".to_string();
                            break;
                        }
                        Err(error) => {
                            released = format!("{error:?}");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                }
                let while_released = surface_of(&service, &session).await;
                let woke = format!("{:?}", handle.ensure_member_live(&agent).await);
                println!(
                    "{}",
                    json!({"fixture":"built", "when":"after", "session":session.to_string(),
                        "release":released, "while_released":while_released, "wake":woke,
                        "surface":surface_of(&service, &session).await})
                );
            }
            if reached(|| closing() || over()).await && closing() {
                tokio::time::timeout(WAIT, host.join_close())
                    .await
                    .unwrap()
                    .unwrap();
            }
        })
        .catch_unwind()
        .await
    });
    let outcome = meerkat_mobkit::rpc_gateway::run_persistent_with_host(None, host.clone()).await;
    run_over.store(true, Ordering::SeqCst);
    let observed = observer.await.expect("the observer joins");
    let closed = host.join_close().await;
    assert_eq!(
        requests(),
        0,
        "rebuilding and inspecting the member starts no model request"
    );
    println!(
        "{}",
        json!({"fixture":"joined", "run":format!("{outcome:?}"), "close":format!("{closed:?}")})
    );
    if let Err(panic) = observed {
        std::panic::resume_unwind(panic);
    }
}

/// One request of the row, queued to be written on the child's input.
fn ask(asks: &mut Vec<Value>, id: &str, method: &str, params: Value) {
    asks.push(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}));
}

/// A response as its caller reads it: the result, or the refusal.
fn answer_of(message: &Value) -> Value {
    match message.get("error") {
        Some(error) => json!({"refused": error}),
        None => json!({"answered": message["result"]}),
    }
}

/// Every string of `value` that holds `needle`, in the order it is met.
fn strings_holding(value: &Value, needle: &str, found: &mut Vec<String>) {
    match value {
        Value::String(text) if text.contains(needle) => found.push(text.clone()),
        Value::Array(items) => items
            .iter()
            .for_each(|item| strings_holding(item, needle, found)),
        Value::Object(members) => members.iter().for_each(|(name, member)| {
            if name.contains(needle) {
                found.push(name.clone());
            }
            strings_holding(member, needle, found);
        }),
        _ => {}
    }
}

/// What a tools read answers for the built-in unit and for the added tool's
/// entry; the units' ids where the read has no such unit; the refusal where
/// it has no page.
fn builtin_unit_of(answer: &Value) -> Value {
    let page = &answer["answered"];
    let Some(units) = page["units"].as_array() else {
        return answer.clone();
    };
    match units.iter().find(|unit| unit["id"] == "builtins") {
        Some(unit) => json!({
            "can_change": page["can_change"],
            "change_refusal": page["change_refusal"],
            "override": unit["override"],
            "resolved": unit["resolved"],
            "active": unit["active"],
            "usable": unit["usable"],
            "tools": unit["tools"],
            "entry_of_the_tool": unit["entries"]
                .as_array()
                .and_then(|entries| entries.iter().find(|entry| entry["name"] == TOOL)),
        }),
        None => json!({"units": units.iter().map(|unit| unit["id"].clone()).collect::<Vec<_>>()}),
    }
}

/// `text` without terminal escape sequences.
fn without_escape_sequences(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            for inner in chars.by_ref() {
                if inner.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            plain.push(ch);
        }
    }
    plain
}

/// Drive the child over its real stdio protocol and gather what each step
/// answered.
fn the_rows_prints() -> Value {
    use std::{
        process::{Command, Stdio},
        sync::mpsc,
    };
    let dir = tempfile::tempdir().unwrap();
    // libtest selectors omit the crate prefix from module_path!().
    let exact = TEST.split_once("::").unwrap().1;
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", exact, "--nocapture"])
        .env_clear()
        .env(CHILD, "1")
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .env("XDG_STATE_HOME", dir.path().join("state"))
        .env("PATH", "/usr/bin:/bin")
        .envs(std::env::var_os("RUST_MIN_STACK").map(|stack| ("RUST_MIN_STACK", stack)))
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (sender, lines) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if sender.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        BufReader::new(stderr).read_to_string(&mut text).unwrap();
        text
    });
    let mut stdin = child.stdin.take().unwrap();
    let mut send = |value: Value| {
        writeln!(stdin, "{value}").unwrap();
        stdin.flush().unwrap();
    };
    // The stdio host adopts a `worker` at once (a rule of the approval
    // rules), and changes a `worker`'s tools at once (a rule of the rules
    // for a change of tools, which stand under a key of their own).
    let the_stdio_host = json!({"kind": "host", "surface": "rpc"});
    let policy = json!({
        "enabled": true,
        "approval": {
            "rules": [{
                "change": ["adopt"],
                "requester": the_stdio_host,
                "target": {"profile": ["worker"]},
                "outcome": {"kind": "allow"},
            }],
            "tools": {"rules": [{
                "requester": the_stdio_host,
                "target": {"profile": ["worker"]},
                "outcome": {"kind": "allow"},
            }]},
        },
    });
    let mut prints = serde_json::Map::new();
    let mut roster = json!([]);
    let mut member = Value::Null;
    let mut signal = None::<std::path::PathBuf>;
    let mut settled = None::<bool>;
    let mut built_before = false;
    let mut started = false;
    let mut ending = false;
    let mut digest = Value::Null;
    let mut joined = false;
    let deadline = Instant::now() + Duration::from_secs(420);
    while !joined {
        let Ok(line) = lines.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        else {
            prints.insert(
                "ended".into(),
                json!("the child's output ended, or the row's bound passed, before it joined"),
            );
            break;
        };
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let mut asks = Vec::new();
        let mut end = false;
        if message["fixture"] == "prepared" {
            roster = message["roster"].clone();
            member = message["member"].clone();
            signal = message["signal"].as_str().map(std::path::PathBuf::from);
            prints.insert(
                "launch".into(),
                json!({"persistent_state_sent": !message["state"].is_null(), "policy": policy}),
            );
            ask(
                &mut asks,
                "init",
                "meta/init",
                json!({
                    "init_protocol":"accepted_then_settled",
                    "init_id":"toolkit-installed-member-tool-choice",
                    "mob_config":message["mob_config"],
                    "persistent_state":message["state"], "has_roster_provider":true,
                    "runtime_options":{"demo_llm":true, "identity_creation":policy}
                }),
            );
        }
        if message["fixture"] == "built" {
            let when = message["when"].as_str().unwrap_or("unknown").to_string();
            built_before |= when == "before";
            if when == "after" {
                ask(
                    &mut asks,
                    "tools-2",
                    "meta/identity/tools",
                    json!({"name": member}),
                );
            }
            prints.insert(format!("built_{when}"), message.clone());
        }
        if message["fixture"] == "joined" {
            joined = true;
            prints.insert("joined".into(), message.clone());
        }
        if message["method"] == "callback/roster_provider/roster" {
            send(json!({"jsonrpc":"2.0", "id":message["id"], "result":roster}));
        } else if message["method"] == "meta/init_settled" {
            settled = Some(message["params"]["outcome"] == "ready");
            prints.insert("init_settled".into(), message["params"].clone());
        } else if message.get("method").is_some() && message.get("id").is_some() {
            send(
                json!({"jsonrpc":"2.0", "id":message["id"], "error":{"code":-32601,"message":"no extra fixture callback"}}),
            );
        } else if message.get("method").is_none()
            && let Some(id) = message["id"].as_str()
        {
            let answer = answer_of(&message);
            let refused = message.get("error").is_some();
            match id {
                "init" => {
                    if refused {
                        settled = Some(false);
                    }
                    prints.insert("init".into(), answer);
                }
                "capabilities" => {
                    let mut named = Vec::new();
                    strings_holding(&answer, "identity", &mut named);
                    prints.insert("capabilities_naming_identity".into(), json!(named));
                    if settled == Some(true) {
                        ask(
                            &mut asks,
                            "get-1",
                            "meta/identity/get",
                            json!({"name": member}),
                        );
                    } else {
                        end = true;
                    }
                }
                "get-1" => {
                    digest = message["result"]["spec_digest"].clone();
                    prints.insert("get_before_the_adoption".into(), answer);
                    if refused {
                        end = true;
                    } else {
                        ask(
                            &mut asks,
                            "adopt",
                            "meta/identity/adopt",
                            json!({"name": member, "request_id": "installed-member-adopt",
                                "expected_spec_digest": digest}),
                        );
                    }
                }
                "adopt" => {
                    prints.insert("adopt".into(), answer);
                    if refused {
                        end = true;
                    } else {
                        ask(
                            &mut asks,
                            "get-2",
                            "meta/identity/get",
                            json!({"name": member}),
                        );
                    }
                }
                "get-2" => {
                    if !message["result"]["spec_digest"].is_null() {
                        digest = message["result"]["spec_digest"].clone();
                    }
                    prints.insert("get_after_the_adoption".into(), answer);
                    ask(
                        &mut asks,
                        "update",
                        "meta/identity/update",
                        json!({"name": member, "request_id": "installed-member-add-the-tool",
                            "expected_spec_digest": digest,
                            "set": {"tool_overrides": {"tools": [TOOL]}}}),
                    );
                }
                "update" => {
                    prints.insert("update_adding_the_tool".into(), answer);
                    if refused {
                        end = true;
                    } else {
                        ask(
                            &mut asks,
                            "tools-1",
                            "meta/identity/tools",
                            json!({"name": member}),
                        );
                    }
                }
                "tools-1" => {
                    prints.insert(
                        "tools_before_the_next_build".into(),
                        builtin_unit_of(&answer),
                    );
                    match &signal {
                        Some(signal) => std::fs::write(signal.join(NEXT_BUILD), b"1").unwrap(),
                        None => end = true,
                    }
                }
                "tools-2" => {
                    prints.insert(
                        "tools_after_the_next_build".into(),
                        builtin_unit_of(&answer),
                    );
                    ask(
                        &mut asks,
                        "get-3",
                        "meta/identity/get",
                        json!({"name": member}),
                    );
                }
                "get-3" => {
                    prints.insert("get_after_the_next_build".into(), answer);
                    end = true;
                }
                "shutdown" => {
                    prints.insert("shutdown".into(), answer);
                }
                _ => {}
            }
        }
        // The family is asked once the launch has settled and the member's
        // first build is printed; a launch that does not settle ready is
        // asked only what it lists.
        if !started && (settled == Some(false) || (settled == Some(true) && built_before)) {
            started = true;
            ask(&mut asks, "capabilities", "meta/capabilities", json!({}));
        }
        if end && !ending {
            ending = true;
            ask(&mut asks, "shutdown", "meta/shutdown", json!({}));
        }
        asks.into_iter().for_each(&mut send);
    }
    drop(stdin);
    let deadline = Instant::now() + WAIT;
    while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let exited = child.try_wait().unwrap().is_some();
    if !exited {
        let _ = child.kill();
    }
    let status = child.wait().unwrap();
    reader.join().expect("stdout reader joined");
    let errors = without_escape_sequences(&errors.join().expect("stderr reader joined"));
    prints.insert(
        "child".into(),
        json!({"exited_in_time": exited, "status": status.to_string()}),
    );
    // The warning of a build that leaves native tools out, as the gateway's
    // subscriber wrote it to the child's standard error.
    let warnings = errors
        .lines()
        .filter(|line| line.contains("left_out"))
        .map(|line| line.trim().to_string())
        .collect::<Vec<_>>();
    prints.insert(
        "left_out_warnings_in_the_childs_stderr".into(),
        json!(warnings),
    );
    if !joined || !status.success() {
        let tail = errors.chars().rev().take(6000).collect::<Vec<_>>();
        prints.insert(
            "childs_stderr_tail".into(),
            json!(tail.into_iter().rev().collect::<String>()),
        );
    }
    Value::Object(prints)
}

#[test]
fn an_installed_members_stored_tool_choice_meets_the_hosts_recorded_surface() {
    if std::env::var_os(CHILD).is_some() {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .unwrap()
            .block_on(Box::pin(child()));
        return;
    }
    let prints = the_rows_prints();
    println!(
        "THE ROW'S PRINTS\n{}",
        serde_json::to_string_pretty(&prints).unwrap()
    );
    let sorted = |names: &Value| {
        let mut names = names
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect::<Vec<_>>();
        names.sort_unstable();
        names
    };
    let session = prints["built_after"]["session"]
        .as_str()
        .unwrap_or_default();
    let warnings = prints["left_out_warnings_in_the_childs_stderr"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // The warnings of the member's session that name the added tool, each by
    // the names it says were left out.
    let naming_the_tool = warnings
        .iter()
        .filter_map(Value::as_str)
        .filter(|line| !session.is_empty() && line.contains(session))
        .filter_map(|line| line.split_once("left_out="))
        .map(|(_, names)| names.split(", ").map(str::to_string).collect::<Vec<_>>())
        .filter(|names| names.iter().any(|name| name == TOOL))
        .collect::<Vec<_>>();
    let shown_after = sorted(&prints["built_after"]["surface"]["shown"]);
    let before_the_build = &prints["tools_before_the_next_build"];
    let after_the_build = &prints["tools_after_the_next_build"];
    let shutdown = &prints["shutdown"]["answered"];
    // Everything the row judges, in one piece, so a failure prints every
    // judgment beside what it should be.
    let seen = json!({
        "launch": {
            "persistent_state_sent": prints["launch"]["persistent_state_sent"],
            "init": prints["init"]["answered"]["init_state"],
            "settled": prints["init_settled"]["outcome"],
            "family_listed": prints["capabilities_naming_identity"]
                .as_array()
                .is_some_and(|named| named.iter().any(|name| name == "meta/identity/adopt")),
        },
        "adoption": {
            "outcome": prints["adopt"]["answered"]["outcome"],
            "state": prints["adopt"]["answered"]["agents"][0]["state"],
            "spec_revision": prints["adopt"]["answered"]["agents"][0]["spec_revision"],
            "entered": prints["get_after_the_adoption"]["answered"]["provenance"]["entered"],
            "requester_kind":
                prints["get_after_the_adoption"]["answered"]["provenance"]["requester_kind"],
            "roster_listing_superseded":
                prints["get_after_the_adoption"]["answered"]["roster_listing_superseded"],
        },
        "save": {
            "outcome": prints["update_adding_the_tool"]["answered"]["outcome"],
            "state": prints["update_adding_the_tool"]["answered"]["agents"][0]["state"],
            "spec_revision":
                prints["update_adding_the_tool"]["answered"]["agents"][0]["spec_revision"],
            "stored_tools":
                prints["get_after_the_next_build"]["answered"]["tool_overrides"]["tools"],
        },
        "first_build": {
            "wake": prints["built_before"]["wake"],
            "shown": sorted(&prints["built_before"]["surface"]["shown"]),
        },
        "next_build": {
            "release": prints["built_after"]["release"],
            "live_while_released": prints["built_after"]["while_released"]["shown"].is_array(),
            "wake": prints["built_after"]["wake"],
            "shown": shown_after,
            "catalog": sorted(&prints["built_after"]["surface"]["catalog"]),
        },
        "warning": {
            "a_line_of_the_members_session_names_the_tool": !naming_the_tool.is_empty(),
            "such_a_line_names_a_shown_tool": naming_the_tool
                .iter()
                .flatten()
                .any(|name| shown_after.contains(name)),
        },
        "read_before_the_next_build": {
            "override": before_the_build["override"],
            "resolved_state": before_the_build["resolved"]["state"],
            "active_state": before_the_build["active"]["state"],
            "active_source": before_the_build["active"]["source"],
            "stored": before_the_build["entry_of_the_tool"]["stored"],
        },
        "read_after_the_next_build": {
            "override": after_the_build["override"],
            "resolved_state": after_the_build["resolved"]["state"],
            "active_state": after_the_build["active"]["state"],
            "active_source": after_the_build["active"]["source"],
            "usable_state": after_the_build["usable"]["state"],
            "tools": after_the_build["tools"],
            "stored": after_the_build["entry_of_the_tool"]["stored"],
        },
        "close": {
            "shutdown": shutdown["shutdown"],
            "runtime_cleanup_completed": shutdown["runtime_cleanup_completed"],
            "host_cleanup_completed": shutdown["host_cleanup_completed"],
            "run": prints["joined"]["run"],
            "close": prints["joined"]["close"],
            "child": prints["child"],
        },
    });
    // The fixture's record for the member: the five comms tools and the
    // context probe.
    let recorded = [
        "continuation_context_probe",
        "peers",
        "reply_to_peer",
        "send_message",
        "send_request",
        "send_response",
    ];
    let expected = json!({
        // The policy is taken on a launch that gives persistent state: the
        // launch settles ready and lists the family.
        "launch": {
            "persistent_state_sent": true,
            "init": "accepted",
            "settled": "ready",
            "family_listed": true,
        },
        // The installed member is adopted at once, by the stdio host, and
        // its roster listing is superseded.
        "adoption": {
            "outcome": "done",
            "state": "committed",
            "spec_revision": 1,
            "entered": "adopted",
            "requester_kind": "host",
            "roster_listing_superseded": true,
        },
        // The tool choice is saved on the adopted agent.
        "save": {
            "outcome": "done",
            "state": "committed",
            "spec_revision": 2,
            "stored_tools": [TOOL],
        },
        "first_build": {"wake": "Ok(())", "shown": recorded},
        // The next build shows the member's model what the host recorded and
        // no more, and its session's whole catalog holds no other entry: the
        // added tool is not in the build.
        "next_build": {
            "release": "Ok(())",
            "live_while_released": false,
            "wake": "Ok(())",
            "shown": recorded,
            "catalog": recorded.map(|name| format!("{name} Visible")),
        },
        // At least one warning of the member's session names the added tool
        // among the native tools a build left out, and no such warning names
        // a tool the model is shown. What else such a warning names, and how
        // many such warnings there are, is not held here.
        "warning": {
            "a_line_of_the_members_session_names_the_tool": true,
            "such_a_line_names_a_shown_tool": false,
        },
        // The read says what the stored choice gives (resolved on) and what
        // the member holds: off, from the last record before the next build
        // and from the live member after it.
        "read_before_the_next_build": {
            "override": "inherit",
            "resolved_state": "on",
            "active_state": "off",
            "active_source": "recorded",
            "stored": "add",
        },
        "read_after_the_next_build": {
            "override": "inherit",
            "resolved_state": "on",
            "active_state": "off",
            "active_source": "live",
            "usable_state": "no",
            "tools": null,
            "stored": "add",
        },
        "close": {
            "shutdown": true,
            "runtime_cleanup_completed": true,
            "host_cleanup_completed": true,
            "run": "Ok(())",
            "close": "Ok(())",
            "child": {"exited_in_time": true, "status": "exit status: 0"},
        },
    });
    assert_eq!(seen, expected, "the row's prints: {prints:#}");
}
