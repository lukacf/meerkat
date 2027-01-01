use super::*;
use meerkat_connect::provisioning::slack::{ENDPOINT, OPERATION};

fn binding() -> Value {
    let secret = if cfg!(windows) {
        r"C:\private\owner-only\unused-client"
    } else {
        "/private/owner-only/unused-client"
    };
    json!({"kind":"slack","slack":{
        "app_id":"AEXAMPLE","client_id":"123.456","callback_port":3118,
        "secret_file":secret
    },"account":"TWORK:UREADER","channel":"CCOUNTS","limit":20,"confirm":"read"})
}

fn prompt_binding() -> Value {
    let mut choice = binding();
    choice["slack"]
        .as_object_mut()
        .unwrap()
        .remove("secret_file");
    choice["slack"]["browser_prompt"] = json!(true);
    choice
}

fn choose(slack: Value, startup: bool) -> Result<Action> {
    let bindings = if startup {
        json!([slack,{"kind":"skip"}])
    } else {
        json!([{"kind":"text","text":"operator notes"},slack])
    };
    Ok(serde_json::from_value(
        json!({"action":"prepare","bindings":bindings}),
    )?)
}

#[tokio::test]
async fn channel_review_preserves_timing_and_never_prompts_or_exposes_private_settings_on_restore()
-> Result<()> {
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    let config = Config::default();
    for (startup, prompt) in [(true, false), (false, false), (true, true), (false, true)] {
        let choice = if prompt { prompt_binding() } else { binding() };
        let dir = crate::installed::private_tempdir(None)?;
        let root = dir.path().join("state");
        let mut review = Review::open(&team, TEAM, &config, &root).await?;
        let preview = review
            .act(
                &team,
                TEAM,
                &config,
                &root,
                choose(choice.clone(), startup)?,
            )
            .await?;
        let key = if startup {
            "startup_http_reads"
        } else {
            "http_reads"
        };
        let route = &preview["review"][key][0];
        assert_eq!(
            route["server"],
            if startup { "connect-1" } else { "connect-2" }
        );
        assert_eq!(route["url"], ENDPOINT);
        assert_eq!(route["account"], "TWORK:UREADER");
        assert_eq!(route["slack"], choice["slack"]);
        assert_eq!(route["raw_operation"], OPERATION);
        assert_eq!(
            route["public_arguments"],
            json!({"channel_id":"CCOUNTS","limit":20})
        );
        assert!(!root.exists());
        review
            .act(&team, TEAM, &config, &root, authorize(&preview))
            .await?;
        let sources = crate::catalog(&team, Some(&fs::read(root.join("startup.json"))?))?;
        let (_, owner) = http::Accounts::open(PROJECT, None, &config)?;
        assert_eq!(
            owner.for_reads(&sources).slack_page(),
            Some(("researcher:main", 20))
        );
        let restored = Review::open(&team, TEAM, &config, &root).await?;
        let view = restored.view(&team, &config)?;
        assert_eq!(restored.ready(), !startup);
        if startup {
            assert_eq!(view["accounts"]["connect-1"], "authorization_required");
            let target = &view["account_targets"]["connect-1"];
            assert_eq!(target["can_reload_slack"], false);
            for field in ["slack_prompt", "can_set_slack"] {
                assert_eq!(target.get(field), prompt.then_some(&Value::Bool(true)));
            }
            let State::Authorized { accounts, .. } = &restored.state else {
                panic!("missing reviewed startup account")
            };
            let server = Id::new("connect-1")?;
            let account = &accounts[&server];
            assert_eq!(
                account.confirms(&server, &Command::SetSlack, "set connect-1"),
                prompt
            );
            assert_eq!(
                account.confirms(&server, &Command::Login, "connect-1"),
                !prompt
            );
            assert!(!account.confirms(&server, &Command::ReloadSlack, "reload connect-1"));
            for confirm in [
                "connect-1",
                "set connect-2",
                "set connect-1 ",
                "reload connect-1",
            ] {
                assert!(!account.confirms(&server, &Command::SetSlack, confirm));
            }
        } else {
            assert_eq!(view["servers"], json!([]));
        }
        assert!(
            view["saved_sources"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["origin"] == "https://mcp.slack.com"
                    && item["operator_reviewed"] == !startup)
        );
        for private in [
            "TWORK:UREADER",
            "unused-client",
            "123.456",
            "AEXAMPLE",
            "CCOUNTS",
        ] {
            assert!(!view.to_string().contains(private));
        }
    }
    Ok(())
}

#[test]
fn secret_setup_commands_accept_only_operator_selections() -> Result<()> {
    use crate::browser_commands::Request;
    for name in ["set_slack", "reload_slack"] {
        let mut startup = json!({"action":"account","server":"connect-1","command":name,
            "confirm":if name == "set_slack" {"set connect-1"} else {"reload connect-1"}});
        let mut optional = json!({"action":"review","identity":"research:main",
            "tool":"minutes","operation":name});
        serde_json::from_value::<Action>(startup.clone())?;
        serde_json::from_value::<Request>(optional.clone())?;
        for field in [
            "client_secret",
            "secret_file",
            "browser_prompt",
            "can_set_slack",
        ] {
            startup[field] = json!("reject");
            optional[field] = json!("reject");
            assert!(serde_json::from_value::<Action>(startup.clone()).is_err());
            assert!(serde_json::from_value::<Request>(optional.clone()).is_err());
            startup.as_object_mut().unwrap().remove(field);
            optional.as_object_mut().unwrap().remove(field);
        }
    }
    Ok(())
}

#[tokio::test]
async fn malformed_or_duplicate_channel_settings_cannot_reach_approval() -> Result<()> {
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    let config = Config::default();
    let dir = crate::installed::private_tempdir(None)?;
    let root = dir.path().join("state");
    let mut review = Review::open(&team, TEAM, &config, &root).await?;
    for key in ["client_secret", "token", "url"] {
        let mut invalid = binding();
        invalid["slack"][key] = json!("reject");
        assert!(choose(invalid, true).is_err());
    }
    let mut mixed = binding();
    mixed["slack"]["browser_prompt"] = json!(true);
    assert!(choose(mixed, true).is_err());
    for invalid in [Value::Null, json!(false), json!("true")] {
        let mut choice = prompt_binding();
        choice["slack"]["browser_prompt"] = invalid;
        assert!(choose(choice, true).is_err());
    }
    let mut positional = binding();
    positional["slack"] = json!(["AEXAMPLE", "123.456", 3118, "/private/file"]);
    assert!(choose(positional, true).is_err());
    for (pointer, value) in [
        ("/channel", json!("D123")),
        ("/account", json!("only-user")),
        ("/limit", json!(0)),
        ("/limit", json!(101)),
        ("/confirm", json!("")),
        ("/slack/callback_port", json!(80)),
        ("/slack/client_id", json!("")),
        ("/slack/secret_file", json!("inline")),
        ("/slack/secret_file", json!("/private/../file")),
        ("/slack/secret_file", json!("/private//file")),
        ("/slack/secret_file", json!("/private/file/")),
    ] {
        let mut invalid = binding();
        *invalid.pointer_mut(pointer).unwrap() = value;
        assert!(
            review
                .act(&team, TEAM, &config, &root, choose(invalid, true)?)
                .await
                .is_err(),
            "{pointer}"
        );
    }
    let generic = json!({"kind":"oauth","url":ENDPOINT,"account":"TWORK:UREADER",
        "operation":OPERATION,"public_arguments":{"channel_id":"CCOUNTS","limit":20},"confirm":"read"});
    assert!(
        review
            .act(&team, TEAM, &config, &root, choose(generic, true)?)
            .await
            .is_err()
    );
    let duplicate =
        serde_json::from_value(json!({"action":"prepare","bindings":[binding(),binding()]}))?;
    assert!(
        review
            .act(&team, TEAM, &config, &root, duplicate)
            .await
            .is_err()
    );
    assert!(!root.exists());
    Ok(())
}
