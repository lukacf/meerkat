//! Review an account-bound call without starting authentication, contacting
//! the provider, granting access or changing a member's current build.

use super::*;
use crate::{startup_review, unique_json::UniqueJson};
use meerkat_connect::portable::live::LiveReads;
use meerkat_core::tool_grant::RunningToolGrantGate;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Addition {
    member: String,
    read_operation: String,
    resource: String,
    purpose: String,
    binding_json: String,
}

fn available<'a>(host: &Host<'a>) -> Result<&'a LiveReads> {
    host.accounts.ok_or(STALE)?;
    host.review
        .live_reads
        .as_ref()
        .filter(|live| host.review.allow_public && live.supports_accounts())
        .ok_or(STALE)
}

pub(super) fn controls(host: &Host<'_>, controls: &mut Value) {
    if let Ok(live) = available(host) {
        controls["live_account_reads"] = json!(true);
        controls["live_slack_available"] = json!(live.slack_available());
        controls["hosted"] = json!(crate::http::candidates().unwrap_or_default());
    }
}

// Like startup, lookup is a separate, temporary sign-in for discovery.
// No lookup result can become a destination binding without review.
pub(super) async fn lookup(host: &Host<'_>, url: &str, confirm: &str) -> Result<Value> {
    available(host)?;
    startup_review::confirm_lookup(url, confirm)
        .map_err(|_| "Confirm the exact public service domain before signing in.")?;
    let result = Box::pin(crate::http::lookup_account(
        &host.inputs.options.project,
        host.inputs.config,
        url,
    ))
    .await;
    host.check()?;
    Ok(result)
}

// Observe the serving build after issuance. Core can open a reserved gate
// before the member has ever been built with this account's server.
pub(super) async fn serving_gate(host: &Host<'_>, row: &Read) -> Option<RunningToolGrantGate> {
    let member =
        meerkat_mobkit::member_comms_id::roster_member_id_for_identity(row.identity.as_str());
    let handle = host.runtime.mob_handle();
    let session = handle.resolve_bridge_session_id(&member).await?;
    let owner = host
        .runtime
        .mob_runtime()
        .session_service()?
        .acquire_runtime_adapter(None)
        .ok()??;
    let running = owner.tool_grant_gate(&session).await?;
    (handle.resolve_bridge_session_id(&member).await.as_ref() == Some(&session)).then_some(running)
}

pub(super) fn attachment_note(
    server: &str,
    running: Option<&RunningToolGrantGate>,
) -> Option<&'static str> {
    let build = running?;
    // Attached includes staged and pending servers. It cannot prove that
    // the operation is usable, only that no missing attachment was observed.
    (build.gate.gated_servers.contains(server) && !build.attached_servers.contains(server)).then_some(
        "The running member does not have this service attached. When the member is idle, choose Review member rebuild under Service access. The grant clock is already running.",
    )
}

// A separately approved rebuild of a live account must name the same
// generation through the lifecycle lock. Meta enforces the alias at entry.
pub(super) fn rebuild(
    member: &str,
    status: &Value,
    identity: Option<&Value>,
) -> Result<(String, String)> {
    let session = operator::idle_session(status).ok_or("Wait until the member is idle.")?;
    let Some(identity) = identity else {
        return Ok((session.to_owned(), member.to_owned()));
    };
    let alias = identity["agent_runtime_id"].as_str().ok_or(STALE)?;
    if identity["identity"] != member
        || identity["session_id"] != session
        || !alias.starts_with("rt:")
        || meerkat_mobkit::member_comms_id::durable_identity_for_roster_member(alias) != member
    {
        return Err(STALE);
    }
    Ok((session.to_owned(), alias.to_owned()))
}

fn source(text: &str) -> Result<Value> {
    const INVALID: &str =
        "Check the service, account, read-only confirmation and fixed public arguments.";
    if text.len() > 16 * 1024 || serde_json::from_str::<UniqueJson>(text).is_err() {
        return Err(INVALID);
    }
    // Serde can otherwise accept positional arrays for a hosted pin.
    let binding: Value = serde_json::from_str(text).map_err(|_| INVALID)?;
    if !binding.is_object() || binding.get("hosted").is_some_and(|pin| !pin.is_object()) {
        return Err(INVALID);
    }
    serde_json::from_value::<startup_review::Binding>(binding)
        .map_err(|_| INVALID)?
        .live_account()
        .map_err(|_| INVALID)
}

fn details(row: &Value, session: Option<&meerkat_core::SessionId>) -> Result<Value> {
    let source = &row["source"];
    let mut details = json!({
        "operation":"add_account_read", "member":row["member"],
        "read_operation":row["operation"], "resource":row["resource"],
        "purpose":row["purpose"], "tool":row["tool"], "server":source["server"],
        "raw_operation":source["raw_operation"], "account":source["account"],
        "arguments_json":source["public_arguments"].to_string(),
        "session":session,
    });
    details["url"] = json!(startup_review::account_url(source).map_err(|_| STALE)?);
    if let Some(pin) = source.get("hosted") {
        details["hosted"] = pin.clone();
    }
    if let Some(slack) = source.get("slack") {
        details["slack"] = slack.clone();
    }
    Ok(details)
}

impl Addition {
    pub(super) async fn review<'a>(&self, host: &Host<'a>) -> Result<Plan<'a>> {
        let live = available(host)?;
        let row = live
            .preview_account(
                &self.member,
                &self.read_operation,
                &self.resource,
                &self.purpose,
                source(&self.binding_json)?,
            )
            .map_err(|_| "Check the member, unused read scope and account settings.")?;
        // Repeat on confirmation. A change of session invalidates the review
        // even if both sessions have empty grant lists.
        let session = live::unused_gate(host, &row).await?;
        Ok(Plan {
            summary: "Save this fixed account read for the next member build. Confirm that the operation is read-only and these arguments are safe to share with the member and its model. Sign-in and access require separate approvals.",
            details: details(&row, session.as_ref())?,
            account: None,
            effect: Effect::AddAccountRead(row),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_core::SessionId;
    use std::sync::Arc;

    const MEMBER: &str = "researcher:main";
    fn binding() -> Value {
        json!({"kind":"oauth","url":"https://docs.example.org/private/mcp",
            "account":"approved-reader","operation":"get_document",
            "public_arguments":{"document":"brief"},"confirm":"read"})
    }

    fn request() -> Value {
        json!({"action":"add_account_read","member":MEMBER,
            "read_operation":"documents.read","resource":"project-documents",
            "purpose":"decision-context","binding_json":binding().to_string()})
    }

    #[test]
    fn binding_never_selects_a_grant_login_or_server() {
        assert!(matches!(
            serde_json::from_value::<Request>(request()),
            Ok(Request::AddAccountRead(_))
        ));
        let mut endpoint = binding();
        for key in [
            "server",
            "tool",
            "target",
            "grant_id",
            "grant_window",
            "login",
            "headers",
            "secret",
        ] {
            let mut outer = request();
            outer[key] = json!("override");
            assert!(serde_json::from_value::<Request>(outer).is_err());
            let mut inner = binding();
            inner[key] = json!("override");
            assert!(source(&inner.to_string()).is_err());
        }
        for value in [
            "http://docs.example.org/mcp",
            "https://docs.example.org/mcp?query",
            "https://mcp.slack.com/mcp",
            "https://user@docs.example.org/mcp",
        ] {
            endpoint["url"] = json!(value);
            assert!(source(&endpoint.to_string()).is_err());
        }
        let mut unconfirmed = binding();
        unconfirmed["confirm"] = json!("login");
        assert!(source(&unconfirmed.to_string()).is_err());
        let duplicate = binding().to_string().replace(
            r#""document":"brief""#,
            r#""document":"other","document":"brief""#,
        );
        assert!(source(&duplicate).is_err());
        assert!(source(&json!({"kind":"skip"}).to_string()).is_err());
        let mut hosted = binding();
        hosted["kind"] = json!("hosted");
        hosted.as_object_mut().unwrap().remove("url");
        let candidate = crate::http::candidates().unwrap().remove(0);
        let pin = &candidate["hosted"];
        hosted["hosted"] = pin.clone();
        assert_eq!(source(&hosted.to_string()).unwrap()["hosted"], *pin);
        hosted["hosted"] = json!([pin["identity"], pin["strategy"], pin["library_digest"]]);
        assert!(source(&hosted.to_string()).is_err());
        assert!(
            startup_review::confirm_lookup(
                "https://docs.example.org/mcp",
                "sign in other.example.org"
            )
            .is_err()
        );
        assert!(
            startup_review::confirm_lookup(
                "https://docs.example.org/mcp",
                "sign in docs.example.org"
            )
            .is_ok()
        );
    }

    #[test]
    fn live_slack_requires_a_separate_protected_prompt() {
        let mut input = json!({"kind":"slack","account":"T1:U1","channel":"C1","limit":10,"confirm":"read",
            "slack":{"app_id":"ATEST","client_id":"123.456","callback_port":3118,"browser_prompt":true}});
        let route = source(&input.to_string()).unwrap();
        assert_eq!(route["url"], meerkat_connect::provisioning::slack::ENDPOINT);
        assert_eq!(
            route["raw_operation"],
            meerkat_connect::provisioning::slack::OPERATION
        );
        assert_eq!(
            route["public_arguments"],
            json!({"channel_id":"C1","limit":10})
        );
        input["slack"]
            .as_object_mut()
            .unwrap()
            .remove("browser_prompt");
        input["slack"]["secret_file"] = json!("/private/secret");
        assert!(source(&input.to_string()).is_err());
    }

    #[test]
    fn changing_the_serving_session_invalidates_the_binding_offer() {
        let mut row = json!({"member":MEMBER, "operation":"documents.read","resource":"project-documents",
            "purpose":"decision-context","tool":"alias","source":source(&binding().to_string()).unwrap()});
        row["source"]["server"] = json!("server");
        let plan = |session: Option<&SessionId>| Plan {
            summary: "Add account read",
            details: details(&row, session).unwrap(),
            account: None,
            effect: Effect::AddAccountRead(row.clone()),
        };
        let current = SessionId::new();
        let mut commands = Commands::default();
        for next in [None, Some(SessionId::new()), Some(current.clone())] {
            let offer = commands.offer(
                serde_json::from_value(request()).unwrap(),
                plan(Some(&current)),
            );
            assert!(!commands.review_available());
            let id = serde_json::from_value(offer["review_id"].clone()).unwrap();
            let effect = commands.take(id).unwrap().validate(plan(next.as_ref()));
            if next.as_ref() == Some(&current) {
                assert!(matches!(effect, Ok(Effect::AddAccountRead(saved)) if saved == row));
            } else {
                assert!(matches!(effect, Err(STALE)));
            }
            assert!(commands.take(id).is_err());
        }
    }

    #[test]
    fn grant_can_apply_now_while_the_account_server_still_needs_a_rebuild() {
        let server = "connect_account_example";
        let row = Read {
            identity: crate::Id::new(MEMBER).unwrap(),
            operation: crate::Id::new("documents.read").unwrap(),
            resource: crate::Id::new("minutes").unwrap(),
            purpose: crate::Id::new("research").unwrap(),
            name: "connect_remote_example".into(),
            mcp_server: Some(crate::Id::new(server).unwrap()),
            public_arguments: Default::default(),
        };
        let mut running = RunningToolGrantGate::default();
        running.gate.gated_servers.insert(server.into());
        running.attached_servers.insert("other".into());
        // The static profile reserves the gate but does not configure a
        // server. The member hook adds the route on the next build.
        let applies = meerkat::member_tool_grant_applies(
            Some(&running),
            &Default::default(),
            &BTreeSet::new(),
            &row.target(),
        );
        assert_eq!(json!(applies), "now");
        assert!(
            attachment_note(server, Some(&running))
                .unwrap()
                .contains("Review member rebuild")
        );
        assert!(attachment_note(server, None).is_none());
        assert!(attachment_note("unrelated", Some(&running)).is_none());
        running.attached_servers.insert(server.into());
        assert!(attachment_note(server, Some(&running)).is_none());
    }

    #[test]
    fn a_live_account_rebuild_refuses_a_busy_member_or_replacement() {
        let mut status = json!({"current_session_id":"session","status":"active",
            "progress":{"run_state":"idle","in_flight_work":0}});
        let identity = json!({"identity":MEMBER,"agent_runtime_id":"rt:researcher:main:4","session_id":"session"});
        let (session, alias) = rebuild(MEMBER, &status, Some(&identity)).unwrap();
        assert_eq!(session, "session");
        assert_eq!(alias, "rt:researcher:main:4");
        for (field, value) in [
            ("session_id", "replacement"),
            ("identity", "editor:main"),
            ("agent_runtime_id", "rt:editor:main:4"),
            ("agent_runtime_id", MEMBER),
        ] {
            let mut changed = identity.clone();
            changed[field] = json!(value);
            assert!(rebuild(MEMBER, &status, Some(&changed)).is_err());
        }
        status["progress"]["in_flight_work"] = json!(1);
        assert!(rebuild(MEMBER, &status, Some(&identity)).is_err());
    }

    #[tokio::test]
    async fn replay_preserves_the_account_gate_without_public_inventory_or_grants()
    -> crate::Result<()> {
        let root = tempfile::tempdir()?;
        let store = toolkit_store::SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = Uuid::new_v4();
        let team = crate::PortableTeam::parse(
            "launch-brief",
            include_bytes!("../../../tests/fixtures/portable/team.json"),
        )?;
        let existing = crate::catalog(
            &team,
            Some(include_bytes!(
                "../../../examples/portable_team/launch-brief.history.json"
            )),
        )?;
        let open = || LiveReads::open_with_accounts(store.clone(), generation, &team, &existing);
        let live = open().await?;
        let row = live.preview_account(
            MEMBER,
            "documents.read",
            "project-documents",
            "decision-context",
            source(&binding().to_string())?,
        )?;
        let preview = details(&row, None)?;
        assert_eq!(preview["raw_operation"], "get_document");
        assert_eq!(preview["account"], "approved-reader");
        assert_eq!(preview["arguments_json"], r#"{"document":"brief"}"#);
        assert_ne!(preview["server"], preview["tool"]);
        assert!(live.rows().is_empty());
        live.commit(row).await?;
        drop(live);
        let baseline = Arc::new(Review {
            allow_public: true,
            live_reads: Some(open().await?),
            ..Default::default()
        });
        let mut review = Arc::clone(&baseline);
        refresh_reads(&baseline, &mut review)?;
        refresh_reads(&baseline, &mut review)?;
        assert_eq!(review.live_revision, 1);
        assert_eq!(review.available.len(), 1);
        assert!(review.live_rows.is_empty());
        assert!(review.public_reads.is_empty());
        assert!(review.installed_reads.is_empty());
        let read = selection(&review, MEMBER, preview["tool"].as_str().unwrap())?;
        let gate = json!({"gated":{"mcp_servers":[preview["server"]]}});
        let listing = json!({"gate":{"next_build":gate, "running":gate},"grants":[]});
        let view = read_view(&review, read, &listing, None);
        assert_eq!(view["live_account"], true);
        assert!(view.get("can_retire").is_none());
        assert!(live::retirable(&review, read).is_none());
        assert_eq!(view["gated"], true);
        assert_eq!(view["active"], json!([]));
        assert_eq!(view["public_arguments"], binding()["public_arguments"]);
        assert_eq!(
            view["target"],
            json!({"kind":"mcp_server","server":preview["server"],"tools":[preview["tool"]]})
        );
        assert!(!view.to_string().contains("approved-reader"));
        assert!(!view.to_string().contains("/private/mcp"));
        Ok(())
    }
}
