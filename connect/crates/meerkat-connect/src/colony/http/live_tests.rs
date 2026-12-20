use super::*;
use crate::{ContentDigest, LocalDeployment, PortableTeam, ReviewedFile, catalog};
use serde_json::json;
use toolkit_store::SqliteStore;
use uuid::Uuid;

const PROJECT: &str = "launch-brief";
const MEMBER: &str = "researcher:main";
const TEAM: &[u8] = include_bytes!("../../../tests/fixtures/portable/team.json");
const HISTORY: &[u8] = include_bytes!("../../../examples/portable_team/launch-brief.history.json");

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_account_is_visible_only_after_commit_and_remains_optional() -> Result<()> {
    let root = tempfile::tempdir()?;
    let team = ContentDigest::of_bytes(TEAM);
    let base = ContentDigest::of_bytes(HISTORY);
    let deployment = LocalDeployment::with_public_reads(
        PROJECT,
        ReviewedFile::new(TEAM, &team)?,
        Some(ReviewedFile::new(HISTORY, &base)?),
        [],
        |_, _| true,
        None,
    )?
    .with_live_accounts();
    let mut owner = None;
    let local = Box::pin(deployment.open_reviewed(root.path(), None, |state| {
        let (resolver, opened) = Accounts::open(PROJECT, state, &Default::default())?;
        if state.is_some() {
            owner = Some(opened);
        }
        Ok(resolver)
    }))
    .await?;
    assert!(local.destination.http_reads().is_empty());
    let live = local.live_reads.as_ref().unwrap();
    assert!(live.supports_accounts());
    let accounts = owner
        .unwrap()
        .for_destination(&local.destination, Some(live));
    let endpoint = "https://documents.example.org/tenant/private/mcp";
    let row = live.preview_account(
        MEMBER,
        "documents.read",
        "project-documents",
        "decision-context",
        json!({"url":endpoint,"account":"approved-reader","raw_operation":"lookup",
               "public_arguments":{"document":"brief"}}),
    )?;
    let server: Id = serde_json::from_value(row["source"]["server"].clone())?;
    assert!(!accounts.optional_account(&server));
    assert!(accounts.origin(&server).is_err());
    assert!(
        accounts
            .account(&server, AccountAction::Login, |_| panic!("no browser"))
            .await
            .is_err()
    );
    live.commit(row).await?;
    assert!(accounts.optional_account(&server));
    assert_eq!(accounts.origin(&server)?, "https://documents.example.org");
    let target = accounts.target(&server)?;
    assert_eq!(target.server_url(), endpoint);
    assert_eq!(target.expected_account(), Some("approved-reader"));
    assert_eq!(
        accounts.phase(&server).await?,
        HostMcpAuthPhase::AuthorizationRequired
    );
    assert!(
        accounts
            .verify_optional_inputs(&server)
            .await
            .starts_with("Check the optional account")
    );
    accounts.verify_startup(false).await?;
    assert!(
        accounts
            .try_command(&server, AccountAction::Logout)
            .await
            .is_ok()
    );
    Ok(())
}

#[tokio::test]
async fn live_slack_uses_one_reviewed_app_and_restores_it_before_a_member_resumes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
    let generation = Uuid::new_v4();
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    let sources = catalog(&team, Some(HISTORY))?;
    let open = || LiveReads::open_with_accounts(store.clone(), generation, &team, &sources);
    let owner = || {
        Accounts::open(PROJECT, Some(root.path()), &Default::default())
            .unwrap()
            .1
    };
    let live = open().await?;
    let accounts = owner().for_destination(&sources, Some(&live));
    let source = json!({
        "url":slack::ENDPOINT, "account":"T1:U1", "raw_operation":slack::OPERATION,
        "public_arguments":{"channel_id":"C1","limit":10},
        "slack":{"app_id":"ATEST","client_id":"123.456","callback_port":3118,"browser_prompt":true}
    });
    let row = live.preview_account(
        MEMBER,
        "channels.read",
        "updates",
        "research",
        source.clone(),
    )?;
    let server: Id = serde_json::from_value(row["source"]["server"].clone())?;
    assert_eq!(accounts.slack_page(), None);
    assert!(!accounts.slack_prompt(&server));
    assert!(accounts.slack.get().is_none());
    live.commit(row).await?;
    assert_eq!(accounts.slack_page(), Some((MEMBER, 10)));
    assert!(accounts.can_set_slack(&server).await?);
    assert_eq!(
        accounts
            .account(&server, AccountAction::Login, |_| panic!("no browser"))
            .await,
        Err("Choose Set Slack secret before signing in.")
    );
    assert!(
        live.preview_account(MEMBER, "channels.read", "other", "research", source)
            .is_err()
    );
    accounts
        .prompt_slack(&server, false, async {
            Ok(McpOAuthClientSecret::new("test-input"))
        })
        .await?;
    drop(accounts);
    drop(live);

    let restored = open().await?;
    let accounts = owner().for_destination(&sources, Some(&restored));
    assert!(accounts.slack.get().is_some());
    assert_eq!(accounts.slack_page(), Some((MEMBER, 10)));
    assert!(!accounts.can_set_slack(&server).await?);
    assert!(accounts.can_reload_slack(&server).await?);
    assert_eq!(
        accounts.phase(&server).await?,
        HostMcpAuthPhase::AuthorizationRequired
    );
    Ok(())
}
