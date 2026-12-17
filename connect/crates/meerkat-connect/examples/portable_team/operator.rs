//! Local presentation only. The operator selects a reviewed scope, Meta
//! supplies the current gate and grant IDs, and Core adjudicates every use.

use super::stdio::read_line;
pub(super) use meerkat_connect::portable::host::ReviewedRead as Read;
use meerkat_mobkit::identity_first::TurnTicket;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn target(row: &Read) -> Value {
    json!(row.target())
}

pub(super) fn report(row: &Read) -> Value {
    json!({"identity": row.identity, "operation": row.operation, "resource": row.resource,
               "purpose": row.purpose, "target": target(row)})
}

fn show(row: &Read, number: usize) {
    println!(
        "{number}. {} may request {} on {} for {} (tool {})",
        row.identity, row.operation, row.resource, row.purpose, row.name
    );
    if let Some(server) = &row.mcp_server {
        println!("  MCP server   {server}");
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

struct Client<F>(F);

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

    fn chat(&self, member: &str, text: &str) -> io::Result<()> {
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
        self.wait(member, ticket)
    }

    fn wait(&self, member: &str, ticket: &str) -> io::Result<()> {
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

    fn review(&self, row: &Read, action: &str, input: &mut impl BufRead) -> io::Result<()> {
        let list = self.call("meta/tool_grants/list", json!({"identity":row.identity}))?;
        let grants = list["grants"]
            .as_array()
            .ok_or_else(|| io::Error::other("Missing grant list"))?;
        let current: Vec<_> = grants
            .iter()
            .filter(|g| matches_grant(row, g) && g["status"] == "active")
            .collect();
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
            io::stdout().flush()?;
            let confirmation = read_line(input)?;
            let name = confirmation.as_deref().and_then(|line| {
                line.strip_suffix("\r\n")
                    .or_else(|| line.strip_suffix('\n'))
            });
            if name != Some(row.name.as_str()) {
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
            if !matches_grant(row, &result["grant"]) || result["grant"]["status"] != "active" {
                return Err(io::Error::other(
                    "Unexpected grant receipt. Check Meta before retrying.",
                ));
            }
            if result["applies"] == "at_next_build" {
                println!("Granted for ten minutes. Takes effect on the next member build.");
            } else {
                println!("Granted for ten minutes. Ask again in a new turn.");
            }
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
Commands   /members   /wait MEMBER TICKET   /reads   /grant NUMBER   /revoke NUMBER   /help   /quit";

pub(super) fn run(
    entry: &str,
    reads: &[Read],
    input: &mut impl BufRead,
    send: impl Fn(String) -> io::Result<String>,
) -> io::Result<()> {
    let client = Client(send);
    println!("Team ready. Entrypoint {entry}.\n{HELP}");
    loop {
        print!("operator > ");
        io::stdout().flush()?;
        let Some(line) = read_line(input)? else {
            return Ok(());
        };
        // A disconnected writer may have sent only a prefix of a command.
        if !line.ends_with('\n') {
            return Ok(());
        }
        let line = line.trim();
        let (command, args) = line.split_once(' ').unwrap_or((line, ""));
        match command {
            "" => (),
            "/quit" => return Ok(()),
            "/members" => {
                for member in client.members()? {
                    println!("{member:?}");
                }
            }
            "/reads" => {
                if reads.is_empty() {
                    println!("This team has no optional reads.");
                }
                for (index, row) in reads.iter().enumerate() {
                    show(row, index + 1);
                    client.review(row, command, input)?;
                }
            }
            "/grant" | "/revoke" => {
                let number = args.trim().parse::<usize>().unwrap_or_default();
                if let Some(row) = number.checked_sub(1).and_then(|i| reads.get(i)) {
                    show(row, number);
                    client.review(row, command, input)?;
                } else {
                    println!("Choose a number from /reads.");
                }
            }
            "/ask" | "/wait" => match args.trim().split_once(' ') {
                Some((member, _)) if !client.members()?.iter().any(|m| m == member) => {
                    println!("Choose a current member from /members.");
                }
                Some((member, text)) if command == "/ask" => client.chat(member, text.trim())?,
                Some((member, ticket)) => client.wait(member, ticket.trim())?,
                None => println!("{HELP}"),
            },
            _ if line.starts_with('/') => println!("{HELP}"),
            _ => client.chat(entry, line)?,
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
        delivered.chat(MEMBER, "hello").unwrap();
        let mismatched = Client(|_| {
            Ok(json!({"id":1,"result":{
                "state":"completed","ticket":"other","identity":MEMBER,"output":"Unrelated"
            }})
            .to_string())
        });
        assert!(mismatched.wait(MEMBER, TICKET).is_err());
    }
}
