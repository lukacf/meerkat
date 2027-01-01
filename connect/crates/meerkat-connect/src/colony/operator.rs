//! Local presentation only. The operator selects a reviewed scope, Meta
//! supplies the current gate and grant IDs, and Core adjudicates every use.

use super::{PortableTeam, http::AccountAction, playtest::replay, release, stdio::read_line};
use meerkat_connect::embedded::UnconfiguredRead;
pub(super) use meerkat_connect::portable::host::ReviewedRead as Read;
use meerkat_connect::portable::workflow::ReviewedWorkflow;
use meerkat_mob::{MobDefinition, MobRunStatus, RunId};
use meerkat_mobkit::identity_first::TurnTicket;
#[cfg(test)]
use meerkat_mobkit::member_comms_id::roster_member_id_for_identity;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};

mod handover;
pub(super) use handover::{Roster, warm};

fn target(row: &Read) -> Value {
    json!(row.target())
}

pub(super) fn report(row: &Read) -> Value {
    let mut row_report = json!({"identity": row.identity, "operation": row.operation, "resource": row.resource,
               "purpose": row.purpose, "target": target(row)});
    if !row.public_arguments.is_empty() {
        row_report["public_arguments"] = json!(row.public_arguments);
    }
    row_report
}

pub(super) fn report_with_destination(row: &Read, destination: &super::DestinationReads) -> Value {
    let mut value = report(row);
    if let Some(installed) = destination.installed_read(row.name.as_str()) {
        value["installed_read"] = installed;
    }
    if let Some(public) = destination.public_read(row.name.as_str()) {
        value["public_read"] = public;
    }
    value
}

fn show(row: &Read, number: usize) {
    println!(
        "{number}. {} may request {} on {} for {} (tool {})",
        row.identity, row.operation, row.resource, row.purpose, row.name
    );
    if let Some(server) = &row.mcp_server {
        println!("  MCP server   {server}");
        if !row.public_arguments.is_empty() {
            println!("  Exact public arguments   {}", json!(row.public_arguments));
        }
    }
}

impl Review {
    pub(super) fn studio_flow(&self, name: &str) -> bool {
        #[cfg(any(unix, windows))]
        {
            self.studio.is_some() && matches!(name, "prototype" | "improve")
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = name;
            false
        }
    }

    #[cfg(any(unix, windows))]
    pub(super) fn activation(&self, name: &str, input: &str) -> Option<Value> {
        self.flows.activation(name, input, self.studio_flow(name))
    }

    fn show_read(&self, row: &Read, number: usize) {
        show(row, number);
        if let Some(installed) = self.installed_reads.get(row.name.as_str()) {
            println!(
                "  Installed software runs as this OS user with the reviewed arguments   {installed}"
            );
        }
        if let Some(public) = self.public_reads.get(row.name.as_str()) {
            println!("  Public read without an account   {public}");
        }
    }
}

pub(super) fn gated(row: &Read, gate: &Value) -> bool {
    // Require the explicit gate we installed for this destination.
    let (field, expected) = match &row.mcp_server {
        Some(server) => ("mcp_servers", server.as_str()),
        None => ("tools", row.name.as_str()),
    };
    let includes = |view: &Value| {
        view["gated"][field]
            .as_array()
            .is_some_and(|names| names.iter().any(|name| name == expected))
    };
    includes(&gate["next_build"]) && (gate["running"].is_null() || includes(&gate["running"]))
}

pub(super) fn matches_grant(row: &Read, grant: &Value) -> bool {
    grant["subject"]["kind"] == "identity"
        && grant["subject"]["identity"] == row.identity.as_str()
        && grant["target"] == target(row)
}

pub(super) fn complete_listing(list: &Value) -> bool {
    list["grants"].is_array()
        && list
            .get("unreadable")
            .is_none_or(|rows| rows.as_array().is_some_and(Vec::is_empty))
}

pub(super) fn active_grant(row: &Read, grant: &Value) -> bool {
    matches_grant(row, grant) && grant["status"] == "active"
}

// The browser can select a bounded request. Meta and Core still decide
// whether to issue it and report its actual expiry. No schedule can renew it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(super) enum GrantWindow {
    #[default]
    #[serde(skip)]
    TenMinutes,
    #[serde(rename = "1h")]
    OneHour,
    #[serde(rename = "8h")]
    EightHours,
    #[serde(rename = "24h")]
    TwentyFourHours,
}

impl GrantWindow {
    pub(super) const EXTENDED: [Self; 3] = [Self::OneHour, Self::EightHours, Self::TwentyFourHours];

    pub(super) fn is_default(&self) -> bool {
        *self == Self::TenMinutes
    }

    pub(super) fn millis(self) -> u64 {
        let minutes = match self {
            Self::TenMinutes => 10,
            Self::OneHour => 60,
            Self::EightHours => 8 * 60,
            Self::TwentyFourHours => 24 * 60,
        };
        minutes * 60_000
    }
}

pub(super) fn grant_request(row: &Read) -> Value {
    grant_request_for(row, GrantWindow::TenMinutes)
}

pub(super) fn grant_request_for(row: &Read, window: GrantWindow) -> Value {
    json!({
        "identity":row.identity, "target":target(row), "duration_ms":window.millis(),
        "reason": format!("{} on {} for {}",row.operation,row.resource,row.purpose)
    })
}

pub(super) fn idle_session(status: &Value) -> Option<&str> {
    status["current_session_id"].as_str().filter(|id| {
        !id.is_empty()
            && status["status"] == "active"
            && status["progress"]["run_state"] == "idle"
            && status["progress"]["in_flight_work"] == 0
    })
}

// An unfinished line may be only a prefix sent by a disconnected writer.
pub(super) fn confirmed(input: &mut impl BufRead, expected: &str) -> io::Result<bool> {
    io::stdout().flush()?;
    let confirmation = read_line(input)?;
    let name = confirmation.as_deref().and_then(|line| {
        line.strip_suffix("\r\n")
            .or_else(|| line.strip_suffix('\n'))
    });
    Ok(name == Some(expected))
}

struct Client<F>(F);

// Only the approved definition supplies names. Compare Core's exact run
// configuration both when opening the operator and when reading a receipt.
#[derive(Clone, Default)]
pub(super) struct Workflows {
    pub(super) binding: String,
    // Only for recovering inputs as a draft. Never accept a prior binding for execution.
    pub(super) earlier_bindings: Vec<String>,
    pub(super) project: String,
    pub(super) reviewed: BTreeMap<String, ReviewedWorkflow>,
}

impl Workflows {
    pub(super) fn from_team(team: &PortableTeam) -> super::Result<Self> {
        Ok(Self {
            binding: String::new(),
            earlier_bindings: Vec::new(),
            project: team.definition.id.as_str().to_owned(),
            reviewed: team.workflows()?,
        })
    }

    pub(super) fn matches_definition(&self, definition: &MobDefinition) -> bool {
        self.project == definition.id.as_str()
            && self.reviewed.len() == definition.flows.len()
            && self
                .reviewed
                .values()
                .all(|flow| flow.matches_definition(definition))
    }

    pub(super) fn report(&self) -> Value {
        let mut report = json!({});
        for (name, flow) in &self.reviewed {
            report[name] = json!({
                "definition_digest": flow.definition_digest(),
                "all_steps_receive_parameters": true,
                "steps": flow.steps(),
            });
        }
        report
    }

    pub(super) fn request<'a>(&self, args: &'a str) -> Option<(&'a str, Value)> {
        let (name, input) = args.split_once(char::is_whitespace).unwrap_or((args, "{}"));
        // The terminal host has no automatic studio publisher.
        Some((name, self.activation(name, input, false)?))
    }

    fn activation(&self, name: &str, input: &str, studio_flow: bool) -> Option<Value> {
        let flow = self.reviewed.get(name)?;
        if input.len() > 16 * 1024 {
            return None;
        }
        let request = flow.request_from_json(input).ok()?;
        // Only a host-verified private build may supply a revision. This
        // also covers copied run inputs and schedule replacement drafts.
        (!Self::reserved_inputs(&request["params"], studio_flow)).then_some(request)
    }

    pub(super) fn reserved_inputs(params: &Value, studio_flow: bool) -> bool {
        params.get("private_revision").is_some() || (studio_flow && params.get("studio").is_some())
    }

    fn admitted(&self, name: &str, reply: &Value) -> Option<RunId> {
        self.reviewed.get(name)?.admitted(reply)
    }

    fn summary(&self, id: &RunId, run: &Value, step: Option<&str>) -> Option<String> {
        let name = run["flow_id"].as_str()?;
        let flow = self.reviewed.get(name)?;
        let status = flow.status(id, run)?;
        let summary = format!("Workflow {name} run {id}   {}", run["status"].as_str()?);
        let declared = |key: &str| flow.steps().iter().any(|row| row.step == key);
        if let Some(step) = step
            && !declared(step)
        {
            return Some(format!("{summary}\nChoose an exact step ID from /flows."));
        }
        if status != MobRunStatus::Completed {
            return Some(summary);
        }
        let outputs = &run["root_step_outputs"];
        let (label, output) = match step {
            Some(step) => match outputs.get(step) {
                Some(value) => (format!("Step {step} output"), value),
                None => return Some(format!("{summary}\nNo output recorded for step {step}.")),
            },
            None => {
                let Some(rows) = outputs.as_object() else {
                    return Some(summary);
                };
                if rows.keys().any(|key| !declared(key)) {
                    return None;
                }
                ("Step outputs".to_owned(), outputs)
            }
        };
        // Select first so a long earlier result cannot hide a later one.
        // Model output stays on a single quoted line. Never feed it to stdin.
        let output = output.to_string();
        let mut shown = String::from("\"");
        let truncated = output.chars().any(|ch| {
            let escaped = ch.escape_debug();
            if shown.len() + escaped.clone().map(char::len_utf8).sum::<usize>() + 1 > 4096 {
                return true;
            }
            shown.extend(escaped);
            false
        });
        shown.push('"');
        let suffix = match (truncated, step) {
            (true, None) => " (truncated) Use /status RUN_ID STEP_ID for one step.",
            (true, Some(_)) => " (truncated)",
            _ => "",
        };
        Some(format!("{summary}\n{label}   {shown}{suffix}"))
    }
}

fn suggested_row(reads: &[Read], member: &str, turn: &Value) -> Option<usize> {
    if turn["output_truncated"] != false {
        return None;
    }
    access_hint(reads, member, turn["output"].as_str()?)
}

// Presentation only. Match the complete line against the current host view,
// never decode destinations or commands from the model's text.
pub(super) fn access_hint(reads: &[Read], member: &str, text: &str) -> Option<usize> {
    let mut lines = text.lines();
    let last = lines.next_back()?;
    if !last.starts_with("Please review ")
        || lines.any(|line| {
            let line = line.trim_start();
            line.starts_with("Please review ")
                || line.starts_with("Please find ")
                || line.starts_with("Please add read ")
                || line.starts_with("Public search ")
        })
    {
        return None;
    }
    let mut matches = reads
        .iter()
        .enumerate()
        .filter(|(_, row)| row.identity.as_str() == member && row.review_line() == last);
    let (index, _) = matches.next()?;
    matches.next().is_none().then_some(index)
}

impl<F: Fn(String) -> io::Result<String>> Client<F> {
    fn call(&self, method: &str, params: Value) -> io::Result<Value> {
        let req = json!({"jsonrpc":"2.0", "id":1, "method":method, "params":params});
        let mut response: Value = serde_json::from_str(&(self.0)(req.to_string())?)?;
        if response["id"] != 1 || !response["error"].is_null() || response["result"].is_null() {
            return Err(io::Error::other(format!(
                "{method} failed. Check the outcome before retrying."
            )));
        }
        Ok(response["result"].take())
    }

    fn start_flow(&self, flows: &Workflows, name: &str, request: Value) {
        let response = self.call("meta/run_flow", request);
        match response.ok().and_then(|value| flows.admitted(name, &value)) {
            Some(id) => println!("Workflow {name} started. Check /status {id}"),
            None => println!(
                "Workflow start unconfirmed. Inspect Meta's run ledger before submitting again."
            ),
        }
    }

    fn flow_status(&self, review: &Review, args: &str) {
        let flows = &review.flows;
        let mut words = args.split_whitespace();
        let id = words.next().and_then(|word| word.parse::<RunId>().ok());
        let step = words.next();
        let (Some(id), None) = (id, words.next()) else {
            println!("Use /status RUN_ID [STEP_ID] with the run ID from Meta.");
            return;
        };
        if !flows.reviewed.is_empty()
            && let Ok(run) = self.call("meta/flow_status", json!({"run_id":id}))
            && let Some(summary) = flows.summary(&id, &run, step)
        {
            println!("{summary}");
            for command in super::release_run::review_commands(review, &id, &run, step) {
                println!("{command}");
            }
        } else {
            println!(
                "Could not verify this run against the reviewed team. Check Meta's run ledger."
            );
        }
    }

    fn chat(
        &self,
        member: &str,
        text: &str,
        reads: &[Read],
    ) -> io::Result<Option<(TurnTicket, String)>> {
        if text.is_empty() {
            println!("Enter a message.");
            return Ok(None);
        }
        let sent = self.call(
            "meta/send",
            json!({"identity":member, "content":text, "track_turn":true}),
        )?;
        let Some(ticket) = sent["turn"]["ticket"].as_str() else {
            match sent["turn_unavailable"]["delivered"].as_bool() {
                Some(true) => println!("Delivered without tracking. Do not resend."),
                Some(false) => println!("Meta did not deliver this message."),
                None => println!("Delivery unknown. Inspect the conversation before retrying."),
            }
            return Ok(None);
        };
        self.wait(member, ticket, reads)
    }

    fn wait(
        &self,
        member: &str,
        ticket: &str,
        reads: &[Read],
    ) -> io::Result<Option<(TurnTicket, String)>> {
        let Ok(ticket) = TurnTicket::parse(ticket) else {
            println!("Expected a Meta turn ticket.");
            return Ok(None);
        };
        let turn = self.call(
            "meta/wait_for_turn",
            json!({"identity":member,"ticket":ticket.to_string(),"timeout_ms":55000}),
        )?;
        if turn["identity"] != member || turn["ticket"] != ticket.to_string() {
            return Err(io::Error::other(
                "Unexpected turn receipt. Check delivery before retrying.",
            ));
        }
        match turn["state"].as_str() {
            Some("pending") => println!(
                "Turn still pending. To keep waiting in this process, use /wait {member} {ticket}"
            ),
            Some("failed") => println!("Turn {ticket} failed."),
            Some("completed") => {
                if let Some(reply) = turn["output"].as_str() {
                    // Untrusted text is one quoted line. Never route a reply back to stdin.
                    println!("Agent {member:?}  {reply:?}");
                    if turn["output_status"] == "text" && turn["output_truncated"] == false {
                        if let Some(index) = suggested_row(reads, member, &turn) {
                            println!("Matching configured read. Check /reads for current access.");
                            show(&reads[index], index + 1);
                        }
                        return Ok(Some((ticket, reply.to_owned())));
                    }
                    if turn["output_truncated"] == true {
                        println!("Meta truncated this reply.");
                    }
                } else {
                    println!("Turn {ticket} completed without a text reply.");
                }
            }
            _ => println!("Unknown turn {ticket}. Inspect the conversation before retrying."),
        }
        Ok(None)
    }

    fn members(&self) -> io::Result<BTreeMap<String, String>> {
        #[derive(serde::Deserialize)]
        struct Page {
            agents: Vec<Agent>,
            next: Option<String>,
        }
        #[derive(serde::Deserialize)]
        struct Agent {
            name: String,
            profile: String,
        }

        let mut members = BTreeMap::new();
        let mut cursors = std::collections::BTreeSet::new();
        let mut params = json!({});
        loop {
            let page: Page = serde_json::from_value(self.call("meta/identity/list", params)?)?;
            let empty = page.agents.is_empty();
            for agent in page.agents {
                // Bound a changing listing by the portable team's roster limit.
                if members.len() >= 4096
                    || agent.name.is_empty()
                    || agent.profile.is_empty()
                    || members.insert(agent.name, agent.profile).is_some()
                {
                    return Err(io::Error::other("Invalid or oversized roster"));
                }
            }
            let Some(next) = page.next else {
                return Ok(members);
            };
            if empty || next.is_empty() || !cursors.insert(next.clone()) {
                return Err(io::Error::other("Roster listing did not advance"));
            }
            params = json!({"after":next});
        }
    }

    fn respawn(&self, row: &Read, input: &mut impl BufRead) -> io::Result<()> {
        println!(
            "Wait until {} is idle. Rebuilding keeps the conversation but can interrupt new work.",
            row.identity
        );
        print!("Type the exact member name to rebuild, or press Enter to cancel > ");
        if !confirmed(input, row.identity.as_str())? {
            println!("Cancelled.");
            return Ok(());
        }

        // The operator may have waited beyond the grant window. Recheck the
        // live route, then take one idle observation immediately before acting.
        let identity = json!({"identity": row.identity});
        let list = self.call("meta/tool_grants/list", identity.clone())?;
        if !gated(row, &list["gate"])
            || !list["grants"]
                .as_array()
                .is_some_and(|grants| grants.iter().any(|g| active_grant(row, g)))
        {
            println!("Meta no longer confirms the reviewed gate and grant. Check /reads.");
            return Ok(());
        }
        let status = self.call("meta/member_status", json!({"member_id": row.identity}))?;
        if idle_session(&status).is_none() {
            println!("Meta did not confirm an idle member session. No rebuild requested.");
            return Ok(());
        }
        let receipt = self.call("meta/respawn", identity)?;
        if receipt["identity"] != row.identity.as_str()
            || receipt["session_id"] != status["current_session_id"]
            || !receipt["generation"].is_u64()
        {
            return Err(io::Error::other(
                "Rebuild unconfirmed. Check Meta before retrying.",
            ));
        }
        println!(
            "Meta rebuilt {} on the same session at generation {}. Check /reads before asking again.",
            row.identity, receipt["generation"]
        );
        Ok(())
    }

    fn review(&self, row: &Read, action: &str, input: &mut impl BufRead) -> io::Result<()> {
        let list = self.call("meta/tool_grants/list", json!({"identity":row.identity}))?;
        let grants = list["grants"]
            .as_array()
            .ok_or_else(|| io::Error::other("Missing grant list"))?;
        let current: Vec<_> = grants.iter().filter(|g| active_grant(row, g)).collect();
        if complete_listing(&list) {
            println!("  Active direct grants   {}", current.len());
        } else {
            println!(
                "  Grant list incomplete. Readable active direct grants   {}",
                current.len()
            );
        }
        for grant in &current {
            // Countdown for display only. Meta reports the actual status.
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok();
            match (grant["expires_at_ms"].as_u64(), now) {
                (Some(end), Some(now)) => {
                    let secs = u128::from(end)
                        .saturating_sub(now.as_millis())
                        .div_ceil(1000);
                    println!(
                        "  {} about {}m {}s remaining",
                        grant["grant_id"],
                        secs / 60,
                        secs % 60
                    );
                }
                _ => println!("  {}", grant["grant_id"]),
            }
        }
        if action == "/grant" && current.is_empty() {
            if !gated(row, &list["gate"]) {
                println!("Meta did not confirm the reviewed gate. No grant issued.");
                return Ok(());
            }
            print!(
                "Type the tool name to grant ten minutes of access, or press Enter to cancel > "
            );
            if !confirmed(input, row.name.as_str())? {
                println!("Cancelled.");
                return Ok(());
            }
            let result = self.call("meta/tool_grants/grant", grant_request(row))?;
            if !active_grant(row, &result["grant"]) {
                return Err(io::Error::other(
                    "Unexpected grant receipt. Check Meta before retrying.",
                ));
            }
            if result["applies"] == "at_next_build" {
                println!("Granted for ten minutes. Takes effect on the next member build.");
                if row.mcp_server.is_some() && list["gate"]["running"].is_object() {
                    println!(
                        "When the member is idle, use /respawn NUMBER with its row from /reads."
                    );
                }
            } else {
                println!("Granted for ten minutes. Ask again in a new turn.");
            }
        } else if action == "/respawn" {
            if current.is_empty() || !gated(row, &list["gate"]) {
                println!(
                    "Rebuilding requires an active direct grant and the reviewed server gate. Check /reads."
                );
                return Ok(());
            }
            return self.respawn(row, input);
        } else if action == "/revoke" {
            match current.as_slice() {
                [] => println!("No direct grant to revoke."),
                [grant] => {
                    let id = grant["grant_id"]
                        .as_str()
                        .ok_or_else(|| io::Error::other("Missing grant ID"))?;
                    let result = self.call(
                        "meta/tool_grants/revoke",
                        json!({"grant_id":id,"reason":"Operator ended review"}),
                    )?;
                    if result["grant"]["grant_id"] == id && result["grant"]["status"] == "revoked" {
                        println!("Revoked grant {id:?}.");
                    } else {
                        println!("Revocation unconfirmed. Check /reads.");
                    }
                }
                _ => println!("Multiple grants match. Use Meta JSON-RPC to revoke by ID."),
            }
        }
        Ok(())
    }
}

const HELP: &str = "Write a message to the entrypoint or use /ask MEMBER MESSAGE.
Commands   /handover   /warm MEMBER   /members   /wait MEMBER TICKET   /reads   /grant NUMBER   /revoke NUMBER   /help   /quit
Workflows   /flows   /run FLOW_ID [JSON_OBJECT]   /status RUN_ID [STEP_ID]
Missing reads   /prepare-read NEW_FILE   /add-read SHA256 FILE
HTTP reads   /account NUMBER   /login NUMBER   /logout NUMBER   /respawn NUMBER";

#[derive(Clone, Default)]
pub(super) struct Review {
    #[cfg(any(unix, windows))]
    pub studio: Option<crate::studio::Studio>,
    pub live_reads: Option<meerkat_connect::portable::live::LiveReads>,
    // Only the serialized browser loop projects live bindings onto the
    // original read inventory. Never infer provenance from a tool prefix.
    #[cfg(any(unix, windows))]
    pub live_rows: BTreeMap<String, Value>,
    #[cfg(any(unix, windows))]
    pub live_revision: usize,
    // Finder resolves models against the team that this browser host booted.
    // Live reads change its tool inventory, never the reviewed profiles.
    #[cfg(any(unix, windows))]
    pub finder_team: Option<std::sync::Arc<PortableTeam>>,
    pub roster: Roster,
    #[cfg(any(unix, windows))]
    pub read_proposals: Option<meerkat_connect::portable::local::LocalReadProposals>,
    pub flows: Workflows,
    pub finder: Option<super::finder::Settings>,
    pub managed: bool,
    pub allow_public: bool,
    pub public_reads: BTreeMap<String, Value>,
    pub installed_reads: BTreeMap<String, Value>,
    pub names: super::draft::Names,
    pub daily_draft: super::daily::Draft,
    pub playtest_runner: Option<super::runner::Runner>,
    pub publications: Vec<meerkat_connect::portable::publication::PublicationRequest>,
    pub writes: Vec<meerkat_connect::portable::publication::ServiceWriteRequest>,
    pub available: Vec<Read>,
    pub missing: Vec<UnconfiguredRead>,
    pub suggestions: meerkat_connect::hosted_read::HostedSuggestions,
}

// Discard the tail of pasted parameters or routing details before chat resumes.
fn resume_after_rejection(input: &mut impl BufRead, reason: &str) -> io::Result<bool> {
    loop {
        print!("{reason} Input is discarded until /resume-chat or /quit > ");
        io::stdout().flush()?;
        match read_line(input)?.as_deref() {
            Some("/resume-chat\n" | "/resume-chat\r\n") => return Ok(true),
            Some("/quit\n" | "/quit\r\n") | None => return Ok(false),
            _ => (),
        }
    }
}

#[cfg(test)]
pub(super) fn run<B: BufRead>(
    entry: &str,
    review: &Review,
    input: &mut B,
    send: impl Fn(String) -> io::Result<String>,
    account: impl Fn(&Read, AccountAction) -> io::Result<()>,
    update: impl Fn(&str, &str, &mut B) -> super::Result<Option<super::reload::Change>>,
) -> io::Result<Option<super::reload::Change>> {
    run_local(
        entry,
        review,
        input,
        send,
        account,
        |cmd, args, input, _| update(cmd, args, input),
        |_, _| panic!("unexpected publication"),
    )
}

/// Send only explicit operator-selected observations through the normal
/// reviewed workflow path. A failed test never triggers an automatic retry.
pub(super) fn offer_iteration(
    flows: &Workflows,
    flow: String,
    params: Value,
    input: &mut impl BufRead,
    send: impl Fn(String) -> io::Result<String>,
) -> io::Result<()> {
    // Host-constructed feedback can contain an entire verified release (up
    // to 128 KiB). The smaller /run limit still applies to typed user JSON.
    let name = flow.as_str();
    let (Some(workflow), Some(object)) = (flows.reviewed.get(name), params.as_object()) else {
        println!("Observations cannot be shared with this workflow.");
        return Ok(());
    };
    let request = workflow.request(object.clone());
    let rendered = serde_json::to_string_pretty(&json!({
        "review_id":uuid::Uuid::new_v4(),
        "project":flows.project, "deployment":flows.binding,
        "workflow":name, "inputs":params,
    }))?;
    if params.get("private_replay").is_some() {
        println!(
            "Private replay observations and full source. Publication requires separate approval."
        );
    } else {
        println!("Playtest observations. Publication requires separate approval.");
    }
    println!("{rendered}");
    println!(
        "Starting another run shares the inputs above with every workflow step and can incur model and tool costs."
    );
    let expected = format!(
        "iterate {}",
        super::ContentDigest::of_bytes(rendered.as_bytes())
    );
    print!("Type {expected} to run {name} again, or press Enter to finish > ");
    if confirmed(input, &expected)? {
        Client(send).start_flow(flows, name, request);
    } else {
        println!("No new workflow started.");
    }
    Ok(())
}

pub(super) enum Local {
    Warm(String),
    Service(std::path::PathBuf),
    Compare(Option<replay::Selection>),
    Delivery(release::Candidate),
    Playtest(release::Candidate),
    Publish(release::Candidate),
    Daily(super::daily::Action),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct FindHint<'a> {
    pub index: usize,
    pub public_search: Option<&'a str>,
}

// Call only with verified member output. Resolve the scope against the host's
// current list. The optional phrase is for display, never a request to search.
pub(super) fn find_hint<'a>(
    missing: &[UnconfiguredRead],
    member: &str,
    text: &'a str,
) -> Option<FindHint<'a>> {
    let (last, public_search) = hint_lines(text)?;
    let mut rows = missing.iter().enumerate().filter(|(_, row)| {
        row.identity.as_str() == member && meerkat_connect::portable::host::find_line(row) == last
    });
    let (index, _) = rows.next()?;
    rows.next().is_none().then_some(FindHint {
        index,
        public_search,
    })
}

// Neither format can fall back to the other when the output contains
// multiple requests. Only the verified step supplies the member identity.
fn hint_lines(text: &str) -> Option<(&str, Option<&str>)> {
    // A blank Markdown paragraph between the two lines changes neither
    // the offered phrase nor the member's exact required scope.
    let mut lines = text
        .lines()
        .rev()
        .filter(|line| !line.is_empty())
        .peekable();
    let last = lines.next()?;
    if !last.starts_with("Please find ") && !last.starts_with("Please add read ") {
        return None;
    }
    let public_search = lines
        .next_if(|line| line.starts_with("Public search "))
        .and_then(|line| line.strip_prefix("Public search "));
    // A malformed, displaced or second suggestion must not fall back to a
    // plain request. As in the finder, exclude invisible and bidi controls.
    if lines.any(|line| {
        let line = line.trim_start();
        line.starts_with("Public search")
            || line.starts_with("Please find")
            || line.starts_with("Please add read")
            || line.starts_with("Please review ")
    }) || public_search.is_some_and(|phrase| {
        phrase.is_empty()
            || phrase.len() > 256
            || phrase.trim() != phrase
            || phrase
                .chars()
                .any(|c| !matches!(c, '\'' | '"' | '\\') && c.escape_debug().count() != 1)
    }) {
        return None;
    }
    Some((last, public_search))
}

// An existing session can still have its original setup instructions after
// the operator binds a read. Match only the exact scope on this member and
// discard any search phrase. The browser still needs a separate grant review.
#[cfg(any(unix, windows))]
pub(super) fn bound_setup_hint(reads: &[Read], member: &str, text: &str) -> Option<usize> {
    let (last, _) = hint_lines(text)?;
    let mut matches = reads.iter().enumerate().filter(|(_, row)| {
        if row.identity.as_str() != member {
            return false;
        }
        if last.starts_with("Please find ") {
            return meerkat_connect::portable::host::find_line(&UnconfiguredRead {
                identity: row.identity.clone(),
                operation: row.operation.clone(),
                resource: row.resource.clone(),
                purpose: row.purpose.clone(),
            }) == last;
        }
        row.operation.as_str().ends_with(".read")
            && format!(
                "Please add read {} on {} for {}.",
                row.operation, row.resource, row.purpose
            ) == last
    });
    let (index, _) = matches.next()?;
    matches.next().is_none().then_some(index)
}

// This is an editable suggestion, never an input to the service plan. The
// destination validates the operator's selection again via local_read_preview.
#[cfg(any(unix, windows))]
pub(super) fn proposed_read(review: &Review, member: &str, text: &str) -> Option<Value> {
    let (last, public_search) = hint_lines(text)?;
    let (operation, rest) = last.strip_prefix("Please add read ")?.split_once(" on ")?;
    let (resource, purpose) = rest.strip_suffix('.')?.split_once(" for ")?;
    if review.available.iter().any(|r| {
        r.identity.as_str() == member
            && r.operation.as_str() == operation
            && r.resource.as_str() == resource
    }) {
        return None;
    }
    if !operation.ends_with(".read") || !review.read_proposals.as_ref()?.accepts(
        &json!({"member":member, "operation":operation, "resource":resource, "purpose":purpose})
    ) {
        return None;
    }
    let mut hint =
        json!({"identity":member,"operation":operation,"resource":resource,"purpose":purpose});
    if let Some(phrase) = public_search {
        hint["public_search"] = json!(phrase);
    }
    Some(hint)
}

pub(super) fn run_local<B: BufRead>(
    entry: &str,
    review: &Review,
    input: &mut B,
    send: impl Fn(String) -> io::Result<String>,
    account: impl Fn(&Read, AccountAction) -> io::Result<()>,
    update: impl Fn(&str, &str, &mut B, Option<&str>) -> super::Result<Option<super::reload::Change>>,
    act: impl Fn(Local, &mut B) -> io::Result<()>,
) -> io::Result<Option<super::reload::Change>> {
    let reads = &review.available;
    let missing = &review.missing;
    let client = Client(send);
    let mut candidate: Option<release::Candidate> = None;
    let mut seen = std::collections::BTreeSet::new();
    let mut hint: Option<(usize, String)> = None;
    let mut observe = |hint: &mut Option<(usize, String)>,
                       member: &str,
                       turn: Option<(TurnTicket, String)>| {
        *hint = None;
        let (ticket, text) = turn?;
        if review.finder.is_some()
            && let Some(FindHint {
                index,
                public_search: Some(phrase),
            }) = find_hint(missing, member, &text)
        {
            let number = index + 1;
            println!(
                "Member suggested a public lookup. Use /connect {number} to review it. Nothing has been sent."
            );
            *hint = Some((number, phrase.to_owned()));
        }
        let index = review
            .publications
            .iter()
            .position(|row| row.proposed_html(member, &text).is_some())?;
        if !seen.insert(ticket.to_string()) {
            return None;
        }
        println!(
            "Build proposed. Use /publish {} to review before delivery.",
            index + 1
        );
        Some(release::Candidate {
            index,
            selection: release::Selection::Turn(ticket),
        })
    };
    if !review.publications.is_empty() {
        println!("Local build proposals   /releases   Chat only   /publish NUMBER");
        if !review.flows.reviewed.is_empty() {
            println!("Original workflow build   /publish NUMBER RUN_ID STEP_ID");
            println!("Check local bytes only   /delivery NUMBER RUN_ID STEP_ID");
            println!("Compare two private games   /compare");
            if review.playtest_runner.is_some() {
                println!("Test a privately delivered build   /playtest NUMBER RUN_ID STEP_ID");
            }
        }
    }
    if !review.flows.reviewed.is_empty() {
        println!(
            "Daily workflows   /daily HH:MM TIMEZONE FLOW_ID [JSON_OBJECT]   /schedules   /unschedule ID\nUnattended host   /service NEW_FILE"
        );
    }
    #[cfg(unix)]
    if !review.flows.reviewed.is_empty() {
        println!("Run in the background on this computer   /background");
    }
    if review.finder.is_some() && !missing.is_empty() {
        println!("Find an optional hosted read   /reads   /connect NUMBER");
    }
    println!("Team ready. Entrypoint {entry}.\n{HELP}");
    if let Some(args) = review.daily_draft.take()? {
        println!("Local Forge suggested a daily workflow with empty inputs. Review it separately.");
        if let super::daily::Prompt::Apply(action) =
            super::daily::prompt(review, "/daily", &args, input)?
        {
            act(Local::Daily(action), input)?;
        }
    }
    loop {
        print!("operator > ");
        io::stdout().flush()?;
        let Some(line) = read_line(input)? else {
            return Ok(None);
        };
        // A disconnected writer may have sent only a prefix of a command.
        if !line.ends_with('\n') {
            return Ok(None);
        }
        let line = line.trim();
        let (command, args) = match line.split_once(char::is_whitespace) {
            Some(
                pair @ ("/run" | "/daily" | "/playtest" | "/delivery" | "/connect" | "/compare", _),
            ) => pair,
            _ => line.split_once(' ').unwrap_or((line, "")),
        };
        // A workflow selection must never fall back to an older chat proposal.
        if matches!(
            command,
            "/status" | "/flows" | "/run" | "/daily" | "/schedules" | "/unschedule"
        ) && candidate.take().is_some()
        {
            println!(
                "Cleared the chat proposal. Use the run ID and step to review a workflow build."
            );
        }
        // Operator replies sometimes arrive after selection failed or a
        // review was cancelled. A stale answer must never become a model turn.
        let plan_reply = !review.publications.is_empty()
            && line
                .strip_prefix("plan")
                .is_some_and(|rest| rest.trim_start().starts_with('['));
        let mut fields = line.split_whitespace();
        // A report pasted into another team's terminal must never become chat.
        let replay_reply = matches!(line, "revise A" | "revise B")
            || (line.starts_with('{') && line.contains("\"arms\"") && line.contains("\"metric\""));
        if plan_reply
            || replay_reply
            || (review.finder.is_some()
                && (matches!(
                    line,
                    "find"
                        | "list-only"
                        | "draft"
                        | "same"
                        | "share-schema"
                        | "use"
                        | "url"
                        | "read"
                        | "registry"
                        | "keywords"
                        | "back"
                        | "search"
                        | "inspect"
                ) || line
                    .strip_prefix("inspect ")
                    .is_some_and(|host| !host.contains(char::is_whitespace))))
            || ((!review.publications.is_empty() || review.finder.is_some()) && line == "suggested")
            || matches!((fields.next(),fields.next(),fields.next()),
                (Some("playtest" | "iterate" | "publish" | "daily" | "connect" | "service" | "background" | "stop"), Some(digest), None)
                if digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            println!("No matching operator prompt. Skipped this answer.");
            if plan_reply
                && !line.ends_with(']')
                && !resume_after_rejection(input, "Playtest input rejected.")?
            {
                return Ok(None);
            }
            continue;
        }
        match command {
            "" => (),
            "/quit" => return Ok(None),
            "/releases" => {
                for (i, row) in review.publications.iter().enumerate() {
                    println!("{}. {}", i + 1, row.review_line());
                }
                if review.publications.is_empty() {
                    println!("This team cannot propose builds.");
                } else if !review.flows.reviewed.is_empty() {
                    println!(
                        "For a completed proposal with a response from another member, use /publish NUMBER RUN_ID STEP_ID. Check the local file with /delivery NUMBER RUN_ID STEP_ID."
                    );
                }
            }
            #[cfg(unix)]
            "/background" => {
                candidate = None;
                if review.flows.reviewed.is_empty() || !args.is_empty() {
                    println!("Use /background after scheduling a workflow.");
                    continue;
                }
                match update(command, "", input, None) {
                    Ok(Some(change)) => return Ok(Some(change)),
                    Ok(None) => (),
                    Err(error) => println!("Background handoff declined. {:?}", error.to_string()),
                }
            }
            "/service" => {
                if review.flows.reviewed.is_empty()
                    || args.trim().is_empty()
                    || args.chars().any(char::is_control)
                {
                    println!("Use /service NEW_FILE after scheduling a workflow.");
                    continue;
                }
                act(Local::Service(args.trim().into()), input)?;
            }
            "/compare" => {
                candidate = None;
                let selection = if args.trim().is_empty() {
                    None
                } else if let Some(pick) = replay::Selection::parse(args, review.publications.len())
                {
                    Some(pick)
                } else {
                    println!(
                        "Use /compare to select two recent builds or /compare NUMBER RUN_A RUN_B STEP_ID."
                    );
                    continue;
                };
                if let Err(err) = act(Local::Compare(selection), input) {
                    if err.kind() != io::ErrorKind::InvalidData {
                        return Err(err);
                    }
                    if !resume_after_rejection(input, "Replay report rejected.")? {
                        return Ok(None);
                    }
                }
            }
            "/publish" | "/playtest" | "/delivery" => {
                let inspect = command == "/delivery";
                if inspect {
                    candidate = None;
                }
                let test = command == "/playtest";
                if test {
                    candidate = None;
                    if review.playtest_runner.is_none() {
                        println!(
                            "Local playtesting is off. Only the host can set --playtest-runner."
                        );
                        continue;
                    }
                }
                let mut parts = args.split_whitespace();
                let index = parts
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .and_then(|i| i.checked_sub(1))
                    .filter(|&i| i < review.publications.len());
                if let Some(run) = parts.next() {
                    candidate = None;
                    let (Some(index), Ok(id), Some(step), None) =
                        (index, run.parse::<RunId>(), parts.next(), parts.next())
                    else {
                        println!("Use {command} NUMBER RUN_ID STEP_ID with a completed build.");
                        continue;
                    };
                    let selected = release::Candidate {
                        index,
                        selection: release::Selection::Run {
                            id,
                            step: step.to_owned(),
                        },
                    };
                    if inspect {
                        act(Local::Delivery(selected), input)?;
                    } else if test {
                        if let Err(err) = act(Local::Playtest(selected), input) {
                            if err.kind() != io::ErrorKind::InvalidData {
                                return Err(err);
                            }
                            if !resume_after_rejection(input, "Playtest input rejected.")? {
                                return Ok(None);
                            }
                        }
                    } else {
                        act(Local::Publish(selected), input)?;
                    }
                    continue;
                }
                if inspect {
                    println!("Use /delivery NUMBER RUN_ID STEP_ID with a completed build.");
                    continue;
                }
                if test {
                    println!(
                        "Use /playtest NUMBER RUN_ID STEP_ID with a privately delivered workflow build."
                    );
                    continue;
                }
                match candidate.take() {
                    Some(proposal) if Some(proposal.index) == index => {
                        act(Local::Publish(proposal), input)?
                    }
                    other => {
                        candidate = other;
                        println!("No matching build in the latest reply. See /releases.");
                    }
                }
            }
            "/daily" | "/schedules" | "/unschedule" => {
                use super::daily::Prompt;
                match super::daily::prompt(review, command, args.trim(), input)? {
                    Prompt::Apply(action) => act(Local::Daily(action), input)?,
                    Prompt::Invalid
                        if command == "/daily"
                            && (args.contains(['{', '['])
                                || args.split_whitespace().nth(3).is_some())
                            && !resume_after_rejection(input, "Schedule input rejected.")? =>
                    {
                        return Ok(None);
                    }
                    Prompt::Invalid | Prompt::Cancelled => (),
                }
            }
            "/flows" => {
                if review.flows.reviewed.is_empty() {
                    println!("This team has no workflows.");
                } else {
                    for (id, flow) in &review.flows.reviewed {
                        println!("Workflow {id}");
                        for step in flow.steps() {
                            println!("  {}   {}", step.step, step.member);
                            if !step.receives_outputs_from.is_empty() {
                                println!(
                                    "    Receives full output from {}",
                                    step.receives_outputs_from.join(", ")
                                );
                            }
                        }
                    }
                    println!(
                        "Each /run starts a new run. All steps receive the parameters. Keep secrets out."
                    );
                }
            }
            "/run" => match review.flows.request(args.trim()) {
                Some((name, request)) => client.start_flow(&review.flows, name, request),
                None => {
                    println!(
                        "Choose an ID from /flows. Use /run FLOW_ID with an optional single-line JSON object up to 16 KiB."
                    );
                    if (args.contains(['{', '[']) || args.split_whitespace().nth(1).is_some())
                        && !resume_after_rejection(input, "Workflow input rejected.")?
                    {
                        return Ok(None);
                    }
                }
            },
            "/status" => client.flow_status(review, args.trim()),
            "/warm" => {
                if review.roster.contains(args) {
                    act(Local::Warm(args.to_owned()), input)?;
                } else {
                    println!("Use /warm MEMBER with one exact member from /handover.");
                }
            }
            "/handover" if args.is_empty() => {
                client.handover(review);
                if !review.flows.reviewed.is_empty() {
                    println!(
                        "Core calendar. Use /status RUN_ID to check a workflow and /unschedule ID to stop future starts."
                    );
                    act(Local::Daily(super::daily::Action::List), input)?;
                }
            }
            "/members" => {
                for member in client.members()?.keys() {
                    println!("{member:?}");
                }
            }
            "/add-read" | "/prepare-read" | "/connect" => match update(
                command,
                args.trim(),
                input,
                hint.as_ref()
                    .filter(|(index, _)| {
                        command == "/connect" && args.trim().parse::<usize>() == Ok(*index)
                    })
                    .map(|(_, phrase)| phrase.as_str()),
            ) {
                Ok(Some(change)) => return Ok(Some(change)),
                Ok(None) => (),
                Err(error) => {
                    println!("Addition declined. {:?}", error.to_string());
                    if matches!(command, "/prepare-read" | "/connect")
                        && !resume_after_rejection(input, "Draft stopped.")?
                    {
                        return Ok(None);
                    }
                }
            },
            "/reads" => {
                for (i, row) in missing.iter().enumerate() {
                    if review.finder.is_some() {
                        print!("/connect {}   ", i + 1);
                    }
                    println!(
                        "Needs setup   {} may request {} on {} for {}",
                        row.identity, row.operation, row.resource, row.purpose
                    );
                }
                if !missing.is_empty() {
                    println!(
                        "Use /prepare-read NEW_FILE or /add-read SHA256 FILE. Setup grants no access."
                    );
                } else if reads.is_empty() {
                    println!("This team has no optional reads.");
                }
                for (index, row) in reads.iter().enumerate() {
                    review.show_read(row, index + 1);
                    client.review(row, command, input)?;
                }
            }
            "/grant" | "/revoke" | "/respawn" | "/login" | "/account" | "/logout" => {
                let number = args.trim().parse::<usize>().unwrap_or_default();
                if let Some(row) = number.checked_sub(1).and_then(|i| reads.get(i)) {
                    review.show_read(row, number);
                    match command {
                        "/login" | "/logout" | "/account" | "/respawn"
                            if row.mcp_server.is_none() =>
                        {
                            println!("Choose an account-bound HTTP read from /reads.")
                        }
                        "/login" => account(row, AccountAction::Login)?,
                        "/account" => account(row, AccountAction::Status)?,
                        "/logout" => {
                            if let Some(server) = &row.mcp_server {
                                print!(
                                    "This removes the local sign-in. Revoke member access separately. Type the server name to sign out > "
                                );
                                if confirmed(input, server.as_str())? {
                                    account(row, AccountAction::Logout)?;
                                } else {
                                    println!("Cancelled.");
                                }
                            }
                        }
                        _ => client.review(row, command, input)?,
                    }
                } else {
                    println!("Choose a number from /reads.");
                }
            }
            "/ask" | "/wait" => match args.trim().split_once(' ') {
                Some((member, _)) if !client.members()?.contains_key(member) => {
                    println!("Choose a current member from /members.");
                }
                Some((member, text)) if command == "/ask" => {
                    candidate =
                        observe(&mut hint, member, client.chat(member, text.trim(), reads)?);
                }
                Some((member, ticket)) => {
                    candidate = observe(
                        &mut hint,
                        member,
                        client.wait(member, ticket.trim(), reads)?,
                    )
                }
                None => println!("{HELP}"),
            },
            _ if line.starts_with('/') => println!("{HELP}"),
            _ => candidate = observe(&mut hint, entry, client.chat(entry, line, reads)?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Id;
    use super::*;

    pub(super) fn reviewed_read() -> Read {
        Read {
            identity: Id::new("research:main").unwrap(),
            operation: Id::new("documents.read").unwrap(),
            resource: Id::new("minutes").unwrap(),
            purpose: Id::new("check-dates").unwrap(),
            name: "minutes".into(),
            mcp_server: None,
            public_arguments: Default::default(),
        }
    }

    fn list_only(result: Value) -> Client<impl Fn(String) -> io::Result<String>> {
        Client(move |line: String| {
            let request: Value = serde_json::from_str(&line)?;
            assert_eq!(request["method"], "meta/tool_grants/list");
            assert_eq!(request["params"]["identity"], "research:main");
            Ok(json!({"id":1, "result":result}).to_string())
        })
    }

    #[test]
    fn grant_needs_consistent_gate_and_exact_completed_confirmation() {
        let view = json!({"gated":{"tools":["minutes"]}});
        for gate in [
            json!({"next_build": view, "running": {}}),
            json!({"running":view}),
            Value::Null,
        ] {
            let client = list_only(json!({"gate":gate, "grants":[]}));
            let mut confirmation = "minutes\n".as_bytes();
            client
                .review(&reviewed_read(), "/grant", &mut confirmation)
                .unwrap();
            assert!(!confirmation.is_empty());
        }
        let client = list_only(json!({"gate":{"next_build":view,"running":null}, "grants":[]}));
        for text in ["", "minutes", "minutes \n", "Minutes\n", "/grant 1\n"] {
            let mut confirmation = text.as_bytes();
            client
                .review(&reviewed_read(), "/grant", &mut confirmation)
                .unwrap();
            assert!(confirmation.is_empty());
        }
    }

    #[test]
    fn server_gate_and_grant_must_match_the_reviewed_route() {
        let mut row = reviewed_read();
        row.mcp_server = Some(Id::new("documents").unwrap());
        let tool = json!({"gated":{"tools":["minutes"]}});
        let server = json!({"gated":{"mcp_servers":["documents"]}});
        assert!(!gated(&row, &json!({"next_build":tool})));
        assert!(!gated(&row, &json!({"next_build":server,"running":tool})));
        assert!(gated(&row, &json!({"next_build":server,"running":server})));
        let mut grant = json!({"subject":{"kind":"identity","identity":"research:main"},
            "target":{"kind":"mcp_server","server":"documents","tools":["minutes"]}});
        assert!(matches_grant(&row, &grant));
        grant["target"]["tools"] = json!(["minutes", "agenda"]);
        assert!(!matches_grant(&row, &grant));
        grant["target"] = json!({"kind":"mcp_server", "server":"documents"});
        assert!(!matches_grant(&row, &grant));
    }

    #[test]
    fn never_revoke_an_unrelated_or_ambiguous_grant() {
        let grant = json!({"subject":{"kind":"identity","identity":"research:main"},
            "status":"active", "grant_id":"a", "target":target(&reviewed_read())});
        let mut sibling = grant.clone();
        sibling["subject"]["identity"] = json!("editor:main");
        let mut other = grant.clone();
        other["target"]["name"] = json!("agenda");
        let mut second = grant.clone();
        second["grant_id"] = json!("b");
        for grants in [json!([sibling, other]), json!([grant, second])] {
            let client = list_only(json!({"grants":grants}));
            client
                .review(&reviewed_read(), "/revoke", &mut io::empty())
                .unwrap();
        }
    }
}

#[cfg(test)]
mod workflow_tests {
    use super::*;
    use std::cell::RefCell;

    fn team() -> PortableTeam {
        PortableTeam::parse(
            "launch-desk",
            include_bytes!("../../tests/fixtures/portable/briefing.json"),
        )
        .unwrap()
    }

    fn reviewed() -> Workflows {
        Workflows::from_team(&team()).unwrap()
    }

    fn public_targets() -> Value {
        json!({"research":["research:main"],"editor":["editor:main"]})
    }

    fn roster_targets() -> Value {
        json!({"research":[roster_member_id_for_identity("research:main")],
            "editor":[roster_member_id_for_identity("editor:main")]})
    }

    #[test]
    fn workflow_roles_require_exactly_one_reviewed_member_and_the_original_definition() {
        let mut team = team();
        let flows = Workflows::from_team(&team).unwrap();
        assert!(flows.matches_definition(&team.definition));
        team.definition
            .flows
            .values_mut()
            .next()
            .unwrap()
            .description = Some("changed".into());
        assert!(!flows.matches_definition(&team.definition));
        let member = team.roster.pop().unwrap();
        assert!(Workflows::from_team(&team).is_err());
        team.roster.push(member.clone());
        team.roster.push(member);
        assert!(Workflows::from_team(&team).is_err());
    }

    #[test]
    fn admission_requires_the_exact_public_binding_echo() {
        let flows = reviewed();
        let id = RunId::new();
        let mut reply = json!({"run_id":id});
        assert!(flows.admitted("briefing", &reply).is_none());
        reply["role_targets"] = public_targets();
        assert_eq!(flows.admitted("briefing", &reply).as_ref(), Some(&id));
        reply["role_targets"]["research"] = json!(["research:main", "guest:main"]);
        assert!(flows.admitted("briefing", &reply).is_none());
        reply["role_targets"]["research"] = json!(["guest:main"]);
        assert!(flows.admitted("briefing", &reply).is_none());
    }

    #[test]
    fn only_reviewed_workflows_with_bounded_object_inputs_can_start() {
        let flows = reviewed();
        assert_eq!(
            flows.request("briefing").unwrap().1,
            json!({"flow_id":"briefing","params":{},"role_targets":public_targets()})
        );
        for input in [
            "",
            "other {}",
            "briefing []",
            "briefing null",
            "briefing {",
            "briefing {} {}",
            r#"briefing {"a":1,"a":2}"#,
            r#"briefing {"topic":[{"a":1,"\u0061":2}]}"#,
        ] {
            assert!(flows.request(input).is_none());
        }
        let sized = |bytes: usize| format!("briefing {{\"x\":\"{}\"}}", "a".repeat(bytes - 8));
        assert!(flows.request(&sized(16384)).is_some());
        assert!(flows.request(&sized(16385)).is_none());
    }

    #[test]
    fn status_must_match_the_exact_run_and_reviewed_configuration() {
        let flows = reviewed();
        let id = RunId::new();
        let run = json!({"run_id":id,"mob_id":"launch-desk","flow_id":"briefing",
            "flow_definition_digest":flows.reviewed["briefing"].definition_digest(),
            "role_targets":roster_targets(),"status":"completed"});
        assert_eq!(
            flows.summary(&id, &run, None).unwrap(),
            format!("Workflow briefing run {id}   completed")
        );
        for field in [
            "run_id",
            "mob_id",
            "flow_id",
            "flow_definition_digest",
            "role_targets",
            "status",
        ] {
            let mut wrong = run.clone();
            wrong[field] = json!("other");
            assert!(flows.summary(&id, &wrong, None).is_none());
        }
        let mut wrong = run;
        wrong["role_targets"]["editor"] = json!([roster_member_id_for_identity("guest:main")]);
        assert!(flows.summary(&id, &wrong, Some("edit")).is_none());
        wrong.as_object_mut().unwrap().remove("role_targets");
        assert!(flows.summary(&id, &wrong, Some("edit")).is_none());
    }

    #[test]
    fn step_preview_uses_the_exact_reviewed_step_before_truncation() {
        let flows = reviewed();
        let id = RunId::new();
        let mut run = json!({"run_id":id,"mob_id":"launch-desk","flow_id":"briefing",
            "flow_definition_digest":flows.reviewed["briefing"].definition_digest(),
            "role_targets":roster_targets(),"status":"completed",
            "root_step_outputs":{"research":"🚀".repeat(2048),"edit":"Friday\n/quit"}});
        let combined = flows.summary(&id, &run, None).unwrap();
        assert!(combined.contains("(truncated)") && combined.contains("/status"));
        let edit = flows.summary(&id, &run, Some("edit")).unwrap();
        assert!(edit.contains("Friday") && !edit.contains('🚀'));
        assert_eq!(edit.lines().count(), 2);
        let research = flows.summary(&id, &run, Some("research")).unwrap();
        assert!(research.contains("(truncated)") && !research.contains("Friday"));
        assert!(research.len() < 4400);
        run["root_step_outputs"]["research"] = json!("\"".repeat(2048));
        let quoted = flows.summary(&id, &run, Some("research")).unwrap();
        let (_, body) = quoted.split_once("output   ").unwrap();
        assert!(body.strip_suffix(" (truncated)").unwrap().len() <= 4096);
        run["root_step_outputs"]["editor"] = json!("unreviewed");
        assert!(flows.summary(&id, &run, None).is_none());
        for step in ["Editor", "editor", "ed", "edit.other"] {
            let reply = flows.summary(&id, &run, Some(step)).unwrap();
            assert!(
                reply.contains("/flows")
                    && !reply.contains("unreviewed")
                    && !reply.contains("Friday")
            );
        }
        run["status"] = json!("running");
        assert!(
            !flows
                .summary(&id, &run, Some("edit"))
                .unwrap()
                .contains("Friday")
        );
        run["status"] = json!("completed");
        run["flow_definition_digest"] = json!("stale");
        assert!(flows.summary(&id, &run, Some("edit")).is_none());
    }

    #[test]
    fn queued_test_answers_never_start_a_turn() {
        use super::super::Id;
        let pin = "a".repeat(64);
        let script = format!(
            "/playtest\t1 bad build\nsuggested\nplan [{{\"tap\":\"private\"}}]\nplaytest {pin}\niterate {pin}\npublish {pin}\ndaily {pin}\nplan [\nprivate\n/resume-chat\n/quit\ntail\n"
        );
        let mut input = script.as_bytes();
        run(
            "producer:main",
            &Review {
                publications: vec![meerkat_connect::portable::publication::PublicationRequest {
                    member: Id::new("producer:main").unwrap(),
                    resource: Id::new("studio").unwrap(),
                    purpose: Id::new("release").unwrap(),
                }],
                ..Default::default()
            },
            &mut input,
            |_| panic!("unexpected RPC"),
            |_, _| panic!("unexpected account change"),
            |_, _, _| panic!("unexpected addition"),
        )
        .unwrap();
        assert_eq!(input, b"tail\n");
    }

    #[test]
    fn delivery_only_inspects_a_complete_workflow_selection() {
        use super::super::Id;
        let id = RunId::new();
        let script = format!(
            "/delivery 1\n/delivery 0 {id} build\n/delivery 1 bad build\n/delivery 1 {id} build extra\n/delivery\t1 {id} build\n/quit\n"
        );
        let checked = std::cell::Cell::new(false);
        run_local(
            "producer:main",
            &Review {
                publications: vec![meerkat_connect::portable::publication::PublicationRequest {
                    member: Id::new("producer:main").unwrap(),
                    resource: Id::new("studio").unwrap(),
                    purpose: Id::new("release").unwrap(),
                }],
                ..Default::default()
            },
            &mut script.as_bytes(),
            |_| panic!("unexpected RPC"),
            |_, _| panic!("unexpected account change"),
            |_, _, _, _| panic!("unexpected addition"),
            |action, _| {
                let Local::Delivery(release::Candidate {
                    index: 0,
                    selection: release::Selection::Run { id: selected, step },
                }) = action
                else {
                    panic!("expected only a delivery check")
                };
                assert_eq!(selected, id);
                assert_eq!(step, "build");
                assert!(!checked.replace(true));
                Ok(())
            },
        )
        .unwrap();
        assert!(checked.get());
    }

    #[test]
    fn malformed_workflow_pastes_never_reach_chat_or_submit_commands() {
        let review = Review {
            flows: reviewed(),
            ..Default::default()
        };
        for first in [
            "/run briefing {",
            "/run briefing [",
            "/run\tbriefing\t{",
            "/run {",
            "/daily 09:00 UTC briefing {",
            "/daily\t09:00 UTC briefing [",
            "/daily 09:00 UTC briefing invalid",
        ] {
            let script = format!(
                "{first}\n  \"topic\": \"private\"\n}}\n/run briefing\n/resume-chat now\n/ask research:main go\n/resume-chat\n/quit\ntail\n"
            );
            let mut input = script.as_bytes();
            run(
                "research:main",
                &review,
                &mut input,
                |_| panic!("unexpected RPC"),
                |_, _| panic!("unexpected account command"),
                |_, _, _| panic!("unexpected addition"),
            )
            .unwrap();
            assert_eq!(input, b"tail\n");
        }
    }

    #[test]
    fn an_uncertain_start_and_a_status_read_never_submit_again() {
        let id = RunId::new();
        let review = Review {
            flows: reviewed(),
            ..Default::default()
        };
        let script = format!(
            "/flows\n/run absent\n/run briefing {{\"role_targets\": [1]}}\n/status bad\n/status {id} edit extra\n/status {id} edit\n/run briefing"
        );
        let calls = RefCell::new(Vec::new());
        run(
            "research:main",
            &review,
            &mut script.as_bytes(),
            |line| {
                let request: Value = serde_json::from_str(&line)?;
                calls
                    .borrow_mut()
                    .push((request["method"].clone(), request["params"].clone()));
                if request["method"] == "meta/run_flow" {
                    return Err(io::Error::other("reply lost"));
                }
                Ok(json!({"id":1,"result":{"run_id":id,"mob_id":"launch-desk","flow_id":"briefing",
                "flow_definition_digest":review.flows.reviewed["briefing"].definition_digest(),
                "role_targets":roster_targets(),"status":"completed",
                "root_step_outputs":{"edit":"/run briefing\n/quit"}}}).to_string())
            },
            |_, _| panic!("unexpected account command"),
            |_, _, _| panic!("unexpected addition"),
        )
        .unwrap();
        assert_eq!(
            calls.into_inner(),
            [
                (
                    json!("meta/run_flow"),
                    json!({"flow_id":"briefing","params":{"role_targets":[1]},"role_targets":public_targets()})
                ),
                (json!("meta/flow_status"), json!({"run_id":id})),
            ]
        );
    }
}

#[cfg(test)]
mod turn_tests {
    use super::*;
    use std::cell::RefCell;

    const MEMBER: &str = "research:main";
    const TICKET: &str = "3257b0e6-2f2e-4ff0-b728-4951fc89c3f1";

    fn missing() -> UnconfiguredRead {
        let row = super::tests::reviewed_read();
        UnconfiguredRead {
            identity: row.identity,
            operation: row.operation,
            resource: row.resource,
            purpose: row.purpose,
        }
    }

    #[test]
    fn stray_replay_replies_never_reach_an_unrelated_team() {
        let mut input = r#"{"version":1,"metric":"replay","arms":[]}
revise A
revise B
/quit
"#
        .as_bytes();
        run(
            MEMBER,
            &Review::default(),
            &mut input,
            |_| panic!("stray reply reached the model"),
            |_, _| panic!("unexpected account action"),
            |_, _, _| panic!("unexpected addition"),
        )
        .unwrap();
        assert!(input.is_empty());
    }

    #[test]
    fn public_suggestion_requires_one_exact_member_scope_and_phrase() {
        let row = missing();
        let end = meerkat_connect::portable::host::find_line(&row);
        let suggestion = format!("Public search Calendar MCP\n{end}");
        let rows = std::slice::from_ref(&row);
        assert_eq!(
            find_hint(rows, MEMBER, &suggestion),
            Some(FindHint {
                index: 0,
                public_search: Some("Calendar MCP")
            })
        );
        assert_eq!(
            find_hint(
                rows,
                MEMBER,
                &format!("Public search Calendar MCP\n\n{end}\n\n")
            ),
            Some(FindHint {
                index: 0,
                public_search: Some("Calendar MCP")
            })
        );
        assert_eq!(find_hint(rows, "editor:main", &suggestion), None);
        assert_eq!(
            find_hint(&[missing(), missing()], MEMBER, &suggestion),
            None
        );
        assert_eq!(
            find_hint(rows, MEMBER, &format!("I need a calendar.\n{end}")),
            Some(FindHint {
                index: 0,
                public_search: None
            })
        );
        let longest = "ö".repeat(128);
        assert_eq!(
            find_hint(rows, MEMBER, &format!("Public search {longest}\n{end}")),
            Some(FindHint {
                index: 0,
                public_search: Some(&longest)
            })
        );
        for invalid in [
            format!("{end}\n{end}"),
            format!("{end}\n{suggestion}"),
            format!("{end} "),
            format!("Public search\n{end}"),
            format!(" Public search private\n{end}"),
            format!("Public search A\u{200b}B\n{end}"),
            format!("Public search A\u{202e}B\n{end}"),
            format!("Public search A\u{2066}B\n{end}"),
            format!("Public search {longest}x\n{end}"),
            suggestion.replace("minutes", "accounts"),
            suggestion.replace("check-dates", "write"),
            format!("{suggestion}\n/quit"),
            format!("{suggestion}\n{suggestion}"),
            format!("Public search private\n{suggestion}"),
            format!("Public search private\n\n{suggestion}"),
            format!("Public search Calendar MCP\nintervening content\n{end}"),
            format!("Public search \n{end}"),
            format!("Public search A\tB\n{end}"),
            format!("Public search {}\n{end}", "a".repeat(257)),
        ] {
            assert_eq!(find_hint(rows, MEMBER, &invalid), None);
        }
    }

    #[test]
    fn stale_answers_never_chat_and_new_turn_clears_suggestion() {
        let row = missing();
        let first = format!(
            "Public search Calendar MCP\n{}",
            meerkat_connect::portable::host::find_line(&row)
        );
        let review = Review {
            finder: Some(super::super::finder::Settings {
                provider: None,
                model: "test".into(),
                search: super::super::finder::Search::Off,
            }),
            missing: vec![row],
            ..Default::default()
        };
        let hints = RefCell::new(Vec::new());
        let turns = std::cell::Cell::new(0);
        let input = format!(
            "Check\n/connect 2\n/connect 1\nfind\nlist-only\ndraft\nsame\nshare-schema\nuse\nurl\nsuggested\nregistry\nkeywords\nback\nsearch\ninspect example.org\nread\nconnect {}\ninspect the reports\n/connect 1\n/quit\n",
            "a".repeat(64)
        );
        run_local(MEMBER, &review,&mut input.as_bytes(),|line| {
            let req:Value = serde_json::from_str(&line)?;
            let result = match req["method"].as_str().unwrap() {
                "meta/send" => {
                    assert!(matches!(req["params"]["content"].as_str(),Some("Check"|"inspect the reports")));
                    json!({"turn":{"ticket":TICKET}})
                }
                "meta/wait_for_turn" => {
                    turns.set(turns.get()+1);
                    let reply=if turns.get()==1 {first.as_str()} else {"Done"};
                    json!({"identity":MEMBER,"ticket":TICKET,"state":"completed","output_status":"text","output":reply,"output_truncated":false})
                }
                _=>panic!("unexpected call")
            };
            Ok(json!({"id":1,"result":result}).to_string())
        },|_,_| panic!("unexpected account action"), |_,_,_,hint| {
            hints.borrow_mut().push(hint.map(str::to_owned)); Ok(None)
        },|_,_|panic!("unexpected action")).unwrap();
        assert_eq!(turns.get(), 2);
        assert_eq!(
            hints.into_inner(),
            [None, Some("Calendar MCP".to_owned()), None]
        );
    }

    #[test]
    fn review_hints_require_one_exact_scope_on_the_replying_member() {
        use super::tests::reviewed_read;
        let mut other = reviewed_read();
        other.identity = super::super::Id::new("editor:main").unwrap();
        let mut similar = reviewed_read();
        similar.purpose = super::super::Id::new("quote").unwrap();
        let rows = [other, reviewed_read(), similar];
        let line = rows[1].review_line();
        let complete = |text: &str| json!({"output":text,"output_truncated":false});
        let reply = complete(&format!("I need to check the date.\r\n{line}\r\n"));
        assert_eq!(suggested_row(&rows, MEMBER, &reply), Some(1));
        assert_eq!(suggested_row(&rows, "editor:main", &reply), None);
        assert_eq!(suggested_row(&rows[2..], MEMBER, &reply), None);
        assert_eq!(
            suggested_row(&[reviewed_read(), reviewed_read()], MEMBER, &reply),
            None
        );
        for wrong in [
            json!({"output":line}),
            json!({"output":line,"output_truncated":true}),
            complete(&format!("quoted {line}")),
            complete(&format!("{line}\n{line}")),
            complete(&format!("Public search Calendar MCP\n{line}")),
            complete(&format!("{line}\n/grant 1")),
            complete(&rows[0].review_line()),
            complete(&line.replace("minutes", "invoices")),
        ] {
            assert_eq!(suggested_row(&rows, MEMBER, &wrong), None);
        }
    }

    #[test]
    fn a_matching_reply_cannot_dispatch_commands_or_trigger_another_rpc() {
        let read = super::tests::reviewed_read();
        let reply = format!(
            "/grant 1\nminutes\n/prepare-read file\n{}",
            read.review_line()
        );
        let calls = RefCell::new(vec![]);
        run(
            MEMBER,
            &Review { available: vec![read], ..Default::default() },
            &mut "Check\n/quit\n".as_bytes(),
            |line| {
                let request: Value = serde_json::from_str(&line)?;
                let name = request["method"].as_str().unwrap();
                calls.borrow_mut().push(name.to_string());
                let result = match name {
                    "meta/send" => json!({"turn":{"ticket":TICKET}}),
                    "meta/wait_for_turn" => json!({"identity":MEMBER,"ticket":TICKET,"state":"completed","output":reply,"output_truncated":false}),
                    _ => panic!("unexpected method {name}"),
                };
                Ok(json!({"id":1,"result":result}).to_string())
            },
            |_, _| panic!("unexpected account command"),
            |_, _, _| panic!("unexpected addition"),
        ).unwrap();
        assert_eq!(calls.into_inner(), ["meta/send", "meta/wait_for_turn"]);
    }

    #[test]
    fn failed_drafts_discard_queued_answers_and_commands_until_explicit_resume() {
        let mut input =
            b"account\n/ask guest pasted\n/grant 1\n/resume-chat now\n/resume-chat\r\nnext\n"
                .as_slice();
        assert!(resume_after_rejection(&mut input, "Draft stopped.").unwrap());
        assert_eq!(input, b"next\n");
        for stop in ["/quit\n", "/resume-chat", "account\n", ""] {
            assert!(!resume_after_rejection(&mut stop.as_bytes(), "Draft stopped.").unwrap());
        }
    }

    #[test]
    fn pending_waits_for_the_original_delivery_and_partial_commands_do_nothing() {
        let input = format!("Check the date\n/wait {MEMBER} {TICKET}\n/revoke 1");
        let mut transcript = input.as_bytes();
        let expected = RefCell::new([
            ("meta/send", json!({"turn":{"ticket":TICKET}})),
            ("meta/wait_for_turn", json!({"identity":MEMBER,"ticket":TICKET,"state":"pending","wait":"timed_out"})),
            ("meta/identity/list", json!({"agents":[{"name":MEMBER,"profile":"editor"}]})),
            ("meta/wait_for_turn", json!({"identity":MEMBER,"ticket":TICKET,"state":"completed","output":"Friday","output_truncated":true})),
        ].into_iter());
        run(
            MEMBER,
            &Review {
                available: vec![super::tests::reviewed_read()],
                ..Default::default()
            },
            &mut transcript,
            |line| {
                let request: Value = serde_json::from_str(&line)?;
                let (method, result) = expected.borrow_mut().next().expect("unexpected RPC");
                assert_eq!(request["method"], method);
                if method == "meta/wait_for_turn" {
                    assert_eq!(request["params"]["ticket"], TICKET);
                    assert_eq!(request["params"]["identity"], MEMBER);
                }
                Ok(json!({"id":1,"result":result}).to_string())
            },
            |_, _| panic!("unexpected account command"),
            |_, _, _| panic!("unexpected addition"),
        )
        .unwrap();
        assert!(expected.into_inner().next().is_none());
    }

    #[test]
    fn untracked_delivery_never_retries_and_other_tickets_cannot_supply_the_reply() {
        let delivered = Client(|line: String| {
            assert_eq!(serde_json::from_str::<Value>(&line)?["method"], "meta/send");
            Ok(
                json!({"id":1,"result":{"turn": null,"turn_unavailable":{"delivered":true}}})
                    .to_string(),
            )
        });
        delivered.chat(MEMBER, "hello", &[]).unwrap();
        let mismatched = Client(|_| {
            Ok(json!({"id":1,"result":{
                "state":"completed","ticket":"other","identity":MEMBER,"output":"Unrelated"
            }})
            .to_string())
        });
        assert!(
            mismatched
                .wait(MEMBER, TICKET, &[super::tests::reviewed_read()])
                .is_err()
        );
    }
}

#[cfg(test)]
mod http_tests {
    use super::tests::reviewed_read;
    use super::*;
    use std::cell::RefCell;

    const MEMBER: &str = "research:main";
    const LIST: &str = "meta/tool_grants/list";
    const STATUS: &str = "meta/member_status";
    const RESPAWN: &str = "meta/respawn";

    fn http() -> Read {
        let mut row = reviewed_read();
        row.mcp_server = Some(super::super::Id::new("documents").unwrap());
        row
    }

    fn granted() -> Value {
        let view = json!({"gated":{"mcp_servers":["documents"]}});
        json!({"gate":{"next_build":view,"running":view},"grants":[{
            "subject":{"kind":"identity","identity":MEMBER},
            "status":"active","grant_id":"direct","target":target(&http())
        }]})
    }

    fn idle() -> Value {
        json!({"status":"active","current_session_id":"same",
               "progress":{"run_state":"idle","in_flight_work":0}})
    }

    fn script(text: &str, replies: Vec<(&str, Value)>) -> io::Result<()> {
        let expected = RefCell::new(replies.into_iter());
        let result = run(
            MEMBER,
            &Review {
                available: vec![http()],
                ..Default::default()
            },
            &mut text.as_bytes(),
            |line| {
                let request: Value = serde_json::from_str(&line)?;
                let (method, answer) = expected.borrow_mut().next().expect("unexpected RPC");
                assert_eq!(request["method"], method);
                match method {
                    STATUS => assert_eq!(request["params"], json!({"member_id":MEMBER})),
                    "meta/tool_grants/grant" => {
                        assert_eq!(request["params"]["identity"], MEMBER);
                        assert_eq!(request["params"]["target"], target(&http()));
                    }
                    _ => assert_eq!(request["params"], json!({"identity":MEMBER})),
                }
                Ok(json!({"id":1,"result":answer}).to_string())
            },
            |_, _| panic!("unexpected account command"),
            |_, _, _| panic!("unexpected addition"),
        );
        assert!(expected.into_inner().next().is_none());
        result.map(|_| ())
    }

    #[test]
    fn only_explicit_http_commands_reach_the_account_callback() {
        let calls = RefCell::new(Vec::new());
        let mut input =
            "/account 1\n/login 1\n/respawn 1\n/login 0\n/account 3\n/account 2\n/login 2\n/logout 1\n/logout 2\nwrong\n/logout 2\ndocuments\n/logout 2\ndocuments"
                .as_bytes();
        run(
            MEMBER,
            &Review {
                available: vec![reviewed_read(), http()],
                ..Default::default()
            },
            &mut input,
            |_| panic!("unexpected RPC"),
            |row, login| {
                assert_eq!(row.mcp_server.as_ref().unwrap().as_str(), "documents");
                calls.borrow_mut().push(login);
                Ok(())
            },
            |_, _, _| panic!("unexpected addition"),
        )
        .unwrap();
        assert_eq!(
            calls.into_inner(),
            [
                AccountAction::Status,
                AccountAction::Login,
                AccountAction::Logout
            ]
        );
    }

    #[test]
    fn grant_never_rebuilds_and_respawn_needs_a_complete_exact_member_confirmation() {
        let mut before = granted();
        before["grants"] = json!([]);
        script(
            "/grant 1\nminutes\n",
            vec![
                (LIST, before),
                (
                    "meta/tool_grants/grant",
                    json!({"grant":granted()["grants"][0],"applies":"at_next_build"}),
                ),
            ],
        )
        .unwrap();
        for confirmation in [
            "",
            "research:main",
            "research:main \n",
            "minutes\n",
            "/login 1\n",
        ] {
            script(
                &format!("/respawn 1\n{confirmation}"),
                vec![(LIST, granted())],
            )
            .unwrap();
        }
    }

    #[test]
    fn respawn_rechecks_the_grant_gate_and_idle_session_before_acting() {
        let input = "/respawn 1\nresearch:main\n";
        let mut ended = granted();
        ended["grants"][0]["status"] = json!("revoked");
        let mut wrong = granted();
        wrong["grants"][0]["target"]["tools"] = json!(["other"]);
        let mut ungated = granted();
        ungated["gate"]["next_build"] = json!({});
        for changed in [ended, wrong, ungated] {
            script("/respawn 1\n", vec![(LIST, changed.clone())]).unwrap();
            script(input, vec![(LIST, granted()), (LIST, changed)]).unwrap();
        }
        for progress in [
            Value::Null,
            json!({"run_state":"run_open","in_flight_work":0}),
            json!({"run_state":"idle","in_flight_work":1}),
        ] {
            let mut busy = idle();
            busy["progress"] = progress;
            script(
                input,
                vec![(LIST, granted()), (LIST, granted()), (STATUS, busy)],
            )
            .unwrap();
        }
        for session in ["same", "unexpected"] {
            let result = script(
                input,
                vec![
                    (LIST, granted()),
                    (LIST, granted()),
                    (STATUS, idle()),
                    (
                        RESPAWN,
                        json!({"identity":MEMBER,"session_id":session,"generation":2}),
                    ),
                ],
            );
            assert_eq!(result.is_ok(), session == "same");
        }
    }
}
