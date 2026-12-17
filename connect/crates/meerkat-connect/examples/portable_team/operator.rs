//! Local presentation only. The operator selects a reviewed scope, Meta
//! supplies the current gate and grant IDs, and Core adjudicates every use.

use super::{http::AccountAction, stdio::read_line};
use meerkat_connect::embedded::UnconfiguredRead;
pub(super) use meerkat_connect::portable::host::ReviewedRead as Read;
use meerkat_mobkit::identity_first::TurnTicket;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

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

fn gated(row: &Read, gate: &Value) -> bool {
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

fn matches_grant(row: &Read, grant: &Value) -> bool {
    grant["subject"]["kind"] == "identity"
        && grant["subject"]["identity"] == row.identity.as_str()
        && grant["target"] == target(row)
}

fn active_grant(row: &Read, grant: &Value) -> bool {
    matches_grant(row, grant) && grant["status"] == "active"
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

// Presentation only. Match the complete line against the current host view,
// never decode destinations or commands from the model's text.
fn suggested_row(reads: &[Read], member: &str, turn: &Value) -> Option<usize> {
    if turn["output_truncated"] != false {
        return None;
    }
    let last = turn["output"].as_str()?.lines().next_back()?;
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

    fn chat(&self, member: &str, text: &str, reads: &[Read]) -> io::Result<()> {
        if text.is_empty() {
            println!("Enter a message.");
            return Ok(());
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
            return Ok(());
        };
        self.wait(member, ticket, reads)
    }

    fn wait(&self, member: &str, ticket: &str, reads: &[Read]) -> io::Result<()> {
        let Ok(ticket) = TurnTicket::parse(ticket) else {
            println!("Expected a Meta turn ticket.");
            return Ok(());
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
                    if turn["output_truncated"] == true {
                        println!("Meta truncated this reply.");
                    } else if let Some(index) = suggested_row(reads, member, &turn) {
                        println!("Matching configured read. Check /reads for current access.");
                        show(&reads[index], index + 1);
                    }
                } else {
                    println!("Turn {ticket} completed without a text reply.");
                }
            }
            _ => println!("Unknown turn {ticket}. Inspect the conversation before retrying."),
        }
        Ok(())
    }

    fn members(&self) -> io::Result<Vec<String>> {
        let list = self.call("meta/identity/list", json!({}))?;
        list["agents"]
            .as_array()
            .ok_or_else(|| io::Error::other("Missing roster"))?
            .iter()
            .map(|member| {
                member["name"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| io::Error::other("Missing member name"))
            })
            .collect()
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
        if status["status"] != "active"
            || status["progress"]["run_state"] != "idle"
            || status["progress"]["in_flight_work"] != 0
            || !status["current_session_id"].is_string()
        {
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
        println!("  Active direct grants   {}", current.len());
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
            let result = self.call(
                "meta/tool_grants/grant",
                json!({
                    "identity":row.identity, "target":target(row), "duration_ms":600000,
                    "reason": format!("{} on {} for {}",row.operation,row.resource,row.purpose)
                }),
            )?;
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
Commands   /members   /wait MEMBER TICKET   /reads   /grant NUMBER   /revoke NUMBER   /help   /quit
Missing reads   /prepare-read NEW_FILE   /add-read SHA256 FILE
HTTP reads   /account NUMBER   /login NUMBER   /logout NUMBER   /respawn NUMBER";

pub(super) struct Review {
    pub available: Vec<Read>,
    pub missing: Vec<UnconfiguredRead>,
    pub suggestions: meerkat_connect::hosted_read::HostedSuggestions,
}

// A bad early answer can leave pasted routing details or account IDs
// queued on stdin. Discard them before returning to the chat parser.
fn resume_after_draft(input: &mut impl BufRead) -> io::Result<bool> {
    loop {
        print!("Draft stopped. Input is discarded until /resume-chat or /quit > ");
        io::stdout().flush()?;
        match read_line(input)?.as_deref() {
            Some("/resume-chat\n" | "/resume-chat\r\n") => return Ok(true),
            Some("/quit\n" | "/quit\r\n") | None => return Ok(false),
            _ => (),
        }
    }
}

pub(super) fn run<B: BufRead>(
    entry: &str,
    reads: &[Read],
    missing: &[UnconfiguredRead],
    input: &mut B,
    send: impl Fn(String) -> io::Result<String>,
    account: impl Fn(&Read, AccountAction) -> io::Result<()>,
    update: impl Fn(&str, &str, &mut B) -> super::Result<Option<super::reload::Change>>,
) -> io::Result<Option<super::reload::Change>> {
    let client = Client(send);
    println!("Team ready. Entrypoint {entry}.\n{HELP}");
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
        let (command, args) = line.split_once(' ').unwrap_or((line, ""));
        match command {
            "" => (),
            "/quit" => return Ok(None),
            "/members" => {
                for member in client.members()? {
                    println!("{member:?}");
                }
            }
            "/add-read" | "/prepare-read" => match update(command, args.trim(), input) {
                Ok(Some(change)) => return Ok(Some(change)),
                Ok(None) => (),
                Err(error) => {
                    println!("Addition declined. {:?}", error.to_string());
                    if command == "/prepare-read" && !resume_after_draft(input)? {
                        return Ok(None);
                    }
                }
            },
            "/reads" => {
                for row in missing {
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
                    show(row, index + 1);
                    client.review(row, command, input)?;
                }
            }
            "/grant" | "/revoke" | "/respawn" | "/login" | "/account" | "/logout" => {
                let number = args.trim().parse::<usize>().unwrap_or_default();
                if let Some(row) = number.checked_sub(1).and_then(|i| reads.get(i)) {
                    show(row, number);
                    match command {
                        "/login" | "/logout" | "/account" | "/respawn"
                            if row.mcp_server.is_none() =>
                        {
                            println!("Choose an HTTP read from /reads.")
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
                Some((member, _)) if !client.members()?.iter().any(|m| m == member) => {
                    println!("Choose a current member from /members.");
                }
                Some((member, text)) if command == "/ask" => {
                    client.chat(member, text.trim(), reads)?
                }
                Some((member, ticket)) => client.wait(member, ticket.trim(), reads)?,
                None => println!("{HELP}"),
            },
            _ if line.starts_with('/') => println!("{HELP}"),
            _ => client.chat(entry, line, reads)?,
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
mod turn_tests {
    use super::*;
    use std::cell::RefCell;

    const MEMBER: &str = "research:main";
    const TICKET: &str = "3257b0e6-2f2e-4ff0-b728-4951fc89c3f1";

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
            &[read],
            &[],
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
        assert!(resume_after_draft(&mut input).unwrap());
        assert_eq!(input, b"next\n");
        for stop in ["/quit\n", "/resume-chat", "account\n", ""] {
            assert!(!resume_after_draft(&mut stop.as_bytes()).unwrap());
        }
    }

    #[test]
    fn pending_waits_for_the_original_delivery_and_partial_commands_do_nothing() {
        let input = format!("Check the date\n/wait {MEMBER} {TICKET}\n/revoke 1");
        let mut transcript = input.as_bytes();
        let expected = RefCell::new([
            ("meta/send", json!({"turn":{"ticket":TICKET}})),
            ("meta/wait_for_turn", json!({"identity":MEMBER,"ticket":TICKET,"state":"pending","wait":"timed_out"})),
            ("meta/identity/list", json!({"agents":[{"name":MEMBER}]})),
            ("meta/wait_for_turn", json!({"identity":MEMBER,"ticket":TICKET,"state":"completed","output":"Friday","output_truncated":true})),
        ].into_iter());
        run(
            MEMBER,
            &[super::tests::reviewed_read()],
            &[],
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
            &[http()],
            &[],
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
            &[reviewed_read(), http()],
            &[],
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
