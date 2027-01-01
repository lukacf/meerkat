use super::*;

fn policy() -> Policy {
    Policy {
        binding: "a".repeat(64),
        listen: "127.0.0.1:0".parse().unwrap(),
        expires_unix: now().unwrap() + 3600,
        max_releases: 2,
        sample_per_arm: 5,
        min_lift_bps: 2000,
    }
}

const GAME: &str = "<!doctype html><html><title>Rainbow</title><button>Tap</button></html>";
const REVISION: &str = "<!doctype html><html><title>Rainbow</title><button>Jump</button></html>";

#[cfg(windows)]
#[test]
fn studio_lease_is_exclusive_reusable_and_rejects_hard_links() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().canonicalize()?;
    let binding = policy().binding;
    let (first, _) = Store::open(&path, &binding)?;
    assert!(Store::open(&path, &binding).is_err());
    let dir = path.join(".studio");
    assert!(std::fs::rename(&dir, path.join("moved")).is_err());
    drop(first);
    drop(Store::open(&path, &binding)?);
    std::fs::hard_link(dir.join(".lease"), dir.join("alias"))?;
    assert!(Store::open(&path, &binding).is_err());
    Ok(())
}

#[test]
fn limits_exclude_public_or_unbounded_campaigns() {
    let mut p = policy();
    for denied in [
        "0.0.0.0:3000",
        "198.51.100.1:0",
        "127.0.0.1:80",
        "169.254.3.1:3000",
    ] {
        p.listen = denied.parse().unwrap();
        assert!(p.validate().is_err());
    }
    p.listen = "192.168.0.8:3000".parse().unwrap();
    assert!(p.validate().is_ok());
    p.sample_per_arm = 4;
    assert!(p.validate().is_err());
    p = policy();
    p.max_releases = 65;
    assert!(p.validate().is_err());
    p = policy();
    p.expires_unix = now().unwrap();
    assert!(p.validate().is_err());
    p = policy();
    p.min_lift_bps = 0;
    assert!(p.validate().is_err());
}

fn publish(c: &mut Catalog, html: &str, base: Option<ContentDigest>) -> ContentDigest {
    let pin = ContentDigest::of_bytes(html.as_bytes());
    c.publish(
        &policy(),
        RunId::new().to_string(),
        Receipt {
            content_sha256: pin.clone(),
            base,
        },
        html,
        1,
    )
    .unwrap();
    pin
}

#[test]
fn tie_expiry_and_a_changed_leader_do_not_select_a_game() {
    let mut c = Catalog::default();
    let original = publish(&mut c, GAME, None);
    let key = c.menu()[0]["game"].as_str().unwrap().to_owned();
    c.launch(&key, false, 1).unwrap();
    assert_eq!(c.selected(1), Some(&original));
    assert_eq!(c.selected(86_402), None);
    publish(&mut c, REVISION, None);
    let menu = c.menu();
    let second = menu
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["game"] != key)
        .unwrap()["game"]
        .as_str()
        .unwrap();
    c.launch(second, false, 2).unwrap();
    assert_eq!(c.selected(2), None);
    assert!(c.report(2)["data"]["selected"].is_null());
    c.launch(second, false, 3).unwrap();
    let stale = Receipt {
        content_sha256: ContentDigest::of_bytes(b"different"),
        base: Some(original),
    };
    assert!(
        c.publish(&policy(), "revision".into(), stale, GAME, 3)
            .is_err()
    );
}

#[test]
fn fixed_randomized_sample_then_wait_for_outcomes_and_allow_rollback() {
    for winning in [true, false] {
        let mut c = Catalog::default();
        let original = publish(&mut c, GAME, None);
        let key = c.menu()[0]["game"].as_str().unwrap().to_owned();
        let first = c.launch(&key, false, 1).unwrap();
        c.replay(&first, 1).unwrap();
        let candidate = publish(&mut c, REVISION, Some(original.clone()));
        assert!(c.selected(1).is_none());
        for i in 0..10 {
            let e = c.launch(&key, true, 2).unwrap();
            if i == 0 && winning {
                assert_eq!(e.pin, candidate);
                c.replay(&e, 2).unwrap();
            }
        }
        assert_eq!(c.launch(&key, true, 3).unwrap().pin, original);
        assert!(!c.mature(121));
        assert!(c.mature(122));
        let outcome = &c.view()["experiments"][0];
        assert_eq!(outcome["control"]["visits"], 5);
        assert_eq!(outcome["control"]["replays"], 0);
        assert_eq!(outcome["candidate"]["visits"], 5);
        assert_eq!(
            outcome["outcome"],
            if winning { "promoted" } else { "retained" }
        );
        if winning {
            assert_eq!(c.selected(122), Some(&candidate));
            assert!(c.rollback(&key, &candidate, &candidate).is_err());
            c.rollback(&key, &candidate, &original).unwrap();
            assert_eq!(c.view()["experiments"][0]["outcome"], "rolled_back");
        }
        assert_eq!(c.selected(122), Some(&original));
    }
}

#[tokio::test]
async fn private_player_rechecks_origin_and_link_and_keeps_only_aggregate_counts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().canonicalize()?;
    let studio = Studio::new(&path);
    let p = policy();
    let b = &p.binding;
    let preview = studio.preview(b)?;
    studio.start(p.clone(), &preview).await?;
    let approval = studio.approval(b).unwrap();
    let id = RunId::new();
    assert!(studio.deploy(b, &id, GAME, None, "old").is_err());
    studio.deploy(b, &id, GAME, None, &approval)?;
    studio.deploy(b, &id, GAME, None, &approval)?;
    assert!(studio.deploy(b, &id, REVISION, None, &approval).is_err());
    let view = studio.status()?;
    assert_eq!(view["releases"], 1);
    let game = view["games"][0]["game"].as_str().unwrap();
    let (origin, key) = view["url"].as_str().unwrap().split_once("/#").unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()?;
    let shell = client.get(origin).send().await?;
    assert!(
        shell.headers()["content-security-policy"]
            .to_str()?
            .contains("frame-ancestors 'none'")
    );
    let page = shell.text().await?;
    assert!(!page.contains(key));
    assert!(!page.contains(GAME));
    let request = |caller: &str, secret: &str, action: Value| {
        client
            .post(format!("{origin}/play"))
            .header("origin", caller)
            .header("x-arcade-key", secret)
            .header("content-type", "application/json")
            .body(action.to_string())
    };
    let launch = json!({"action":"launch","game":game});
    assert_eq!(
        request("null", key, launch.clone()).send().await?.status(),
        403
    );
    assert_eq!(
        request(origin, "other", launch.clone())
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        request(origin, key, launch.clone())
            .header("host", "other")
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        request(
            origin,
            key,
            json!({"action":"launch","game":game,"variant":"B"})
        )
        .send()
        .await?
        .status(),
        400
    );
    let response = request(origin, key, launch)
        .send()
        .await?
        .error_for_status()?;
    let data: Value = serde_json::from_slice(&response.bytes().await?)?;
    assert_eq!(data["html"], GAME);
    let replay = json!({"action":"replay","ticket":data["ticket"]});
    request(origin, key, replay.clone())
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(request(origin, key, replay).send().await?.status(), 409);
    let report: Value = serde_json::from_slice(&std::fs::read(report_path(&path))?)?;
    assert_eq!(report["data"]["games"][0]["visits"], 1);
    assert_eq!(report["data"]["games"][0]["replays"], 1);
    assert_eq!(report["data"]["selected"]["source_html"], GAME);
    assert!(
        !report
            .to_string()
            .contains(data["ticket"].as_str().unwrap())
    );
    let pin = studio.selected(b).unwrap();
    let candidate = ContentDigest::of_bytes(REVISION.as_bytes());
    let revision = RunId::new();
    studio.deploy(b, &revision, REVISION, Some(&pin), &approval)?;
    studio.deploy(b, &revision, REVISION, Some(&pin), &approval)?;
    assert!(studio.selected(b).is_none());
    assert!(
        studio
            .deploy(
                b,
                &RunId::new(),
                "<!doctype html><html></html>",
                None,
                &approval
            )
            .is_err()
    );
    assert!(studio.rollback(game, &candidate, &candidate).is_err());
    studio.rollback(game, &candidate, &pin)?;
    assert_ne!(studio.approval(b).unwrap(), approval);
    studio.stop();
    assert!(!report_path(&path).exists());
    assert!(studio.approval(b).is_none());
    assert!(studio.start(p.clone(), &preview).await.is_err());
    let saved = studio.preview(b)?;
    studio.start(p.clone(), &saved).await?;
    assert_ne!(studio.status()?["url"], view["url"]);
    assert_eq!(studio.selected(b), Some(pin));
    assert!(studio.deploy(b, &id, GAME, None, &approval).is_err());
    studio.stop();
    Ok(())
}

#[test]
fn a_dormant_leader_or_retired_game_does_not_block_the_next_daily_game() {
    let mut c = Catalog::default();
    let original = publish(&mut c, GAME, None);
    let key = c.menu()[0]["game"].as_str().unwrap().to_owned();
    for _ in 0..5 {
        c.launch(&key, false, 1).unwrap();
    }
    let newer = publish(&mut c, REVISION, None);
    let second = format!("game-{}", &newer.as_str()[..16]);
    c.launch(&second, false, 86_402).unwrap();
    assert_eq!(c.selected(86_402), Some(&newer));
    assert_eq!(
        c.report(86_402)["data"]["games"].as_array().unwrap().len(),
        1
    );
    assert!(c.retire(&second, &original).is_err());
    c.retire(&second, &newer).unwrap();
    assert_eq!(c.menu().as_array().unwrap().len(), 1);
    assert!(c.selected(86_402).is_none());
    assert_eq!(json!(c.history)[0]["outcome"], "retired");
    assert_eq!(c.runs.len(), 2);
}

#[tokio::test]
async fn idle_time_expires_the_leader_before_admission_and_delivery() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().canonicalize()?;
    let studio = Studio::new(&path);
    let mut p = policy();
    p.max_releases = 3;
    let b = &p.binding;
    studio.start(p.clone(), &studio.preview(b)?).await?;
    let approval = studio.approval(b).unwrap();
    studio.deploy(b, &RunId::new(), GAME, None, &approval)?;
    studio.deploy(b, &RunId::new(), REVISION, None, &approval)?;
    let old = ContentDigest::of_bytes(GAME.as_bytes());
    let fresh = ContentDigest::of_bytes(REVISION.as_bytes());
    let stamp = now()?;
    let observed = stamp - 2 * 3600;
    {
        let mut slot = current(&studio.slot)?;
        let live = slot.as_mut().unwrap();
        for _ in 0..5 {
            live.visit(&format!("game-{}", &old.as_str()[..16]), stamp - 25 * 3600)?;
        }
        live.visit(&format!("game-{}", &fresh.as_str()[..16]), observed)?;
        assert_eq!(live.catalog.selected(stamp - 3600), Some(&old));
        assert_eq!(live.catalog.selected(stamp), Some(&fresh));
    }
    let report =
        || -> Result<Value> { Ok(serde_json::from_slice(&std::fs::read(report_path(&path))?)?) };
    assert_eq!(report()?["data"]["selected"]["source_html"], GAME);
    assert_eq!(studio.selected(b), Some(fresh.clone()));
    let refreshed = report()?;
    assert_eq!(refreshed["as_of_unix"], observed);
    assert_eq!(refreshed["data"]["games"].as_array().unwrap().len(), 1);
    assert_eq!(refreshed["data"]["selected"]["source_html"], REVISION);
    let candidate = "<!doctype html><html>Third</html>";
    let id = RunId::new();
    assert!(
        studio
            .deploy(b, &id, candidate, Some(&old), &approval)
            .is_err()
    );
    studio.deploy(b, &id, candidate, Some(&fresh), &approval)?;
    studio.deploy(b, &id, candidate, Some(&fresh), &approval)?;
    assert_eq!(studio.status()?["releases"], 3);
    assert!(report()?["data"]["selected"].is_null());
    Ok(())
}

#[tokio::test]
async fn rollback_and_retirement_only_cancel_replays_for_the_changed_game() -> Result<()> {
    let root = tempfile::tempdir()?;
    let studio = Studio::new(&root.path().canonicalize()?);
    let mut p = policy();
    p.max_releases = 3;
    let b = &p.binding;
    studio.start(p.clone(), &studio.preview(b)?).await?;
    let approval = studio.approval(b).unwrap();
    let other = "<!doctype html><html>Other</html>";
    studio.deploy(b, &RunId::new(), GAME, None, &approval)?;
    studio.deploy(b, &RunId::new(), other, None, &approval)?;
    let base = ContentDigest::of_bytes(GAME.as_bytes());
    let game = format!("game-{}", &base.as_str()[..16]);
    let second = format!(
        "game-{}",
        &ContentDigest::of_bytes(other.as_bytes()).as_str()[..16]
    );
    let visit = |key| -> Result<Uuid> {
        let data = current(&studio.slot)?
            .as_mut()
            .unwrap()
            .visit(key, now()?)?;
        Ok(serde_json::from_value(data["ticket"].clone())?)
    };
    visit(&game)?;
    studio.deploy(b, &RunId::new(), REVISION, Some(&base), &approval)?;
    for rollback in [true, false] {
        let previous = studio.approval(b);
        let affected = visit(&game)?;
        let unaffected = visit(&second)?;
        if rollback {
            studio.rollback(&game, &ContentDigest::of_bytes(REVISION.as_bytes()), &base)?;
        } else {
            studio.retire(&game, &base)?;
        }
        assert_ne!(studio.approval(b), previous);
        let mut slot = current(&studio.slot)?;
        let live = slot.as_mut().unwrap();
        assert!(!live.tickets.contains_key(&affected));
        live.replay(unaffected, now()?)?;
        assert!(live.replay(unaffected, now()?).is_err());
    }
    assert_eq!(studio.status()?["games"][0]["replays"], 2);
    Ok(())
}

#[tokio::test]
#[ignore = "Requires meta/console Playwright and local Chromium"]
async fn chromium_plays_both_variants() -> Result<()> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    async fn exercise(url: &str, phase: &str) -> Result<()> {
        let input = json!({"url":url,"phase":phase}).to_string();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut child = Command::new("node")
                .arg(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/examples/portable_team/studio_player.mjs"
                ))
                .stdin(Stdio::piped())
                .spawn()?;
            child
                .stdin
                .take()
                .ok_or("missing player input")?
                .write_all(input.as_bytes())?;
            if !child.wait()?.success() {
                return Err("browser exercise failed".into());
            }
            Ok(())
        })
        .await?
    }

    let root = tempfile::tempdir()?;
    let studio = Studio::new(&root.path().canonicalize()?);
    let p = policy();
    let b = &p.binding;
    studio.start(p.clone(), &studio.preview(b)?).await?;
    let id = studio.approval(b).unwrap();
    let play =
        |html: &str| html.replace("<button>", r#"<button onclick="this.textContent='Done'">"#);
    studio.deploy(b, &RunId::new(), &play(GAME), None, &id)?;
    let status = studio.status()?;
    let url = status["url"].as_str().unwrap();
    exercise(url, "control").await?;
    let base = studio.selected(b).unwrap();
    let candidate = play(REVISION);
    studio.deploy(b, &RunId::new(), &candidate, Some(&base), &id)?;
    exercise(url, "trial").await?;
    // Advance only the decision clock. All observations came from Chromium.
    current(&studio.slot)?
        .as_mut()
        .unwrap()
        .tick(now()? + REPLAY_SECONDS)?;
    assert_eq!(studio.status()?["experiments"][0]["outcome"], "promoted");
    assert_eq!(
        studio.selected(b),
        Some(ContentDigest::of_bytes(candidate.as_bytes()))
    );
    exercise(url, "promoted").await?;
    studio.stop();
    Ok(())
}

#[tokio::test]
async fn report_changes_and_corrupt_builds_fail_closed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().canonicalize()?;
    let studio = Studio::new(&path);
    let p = policy();
    let b = &p.binding;
    studio.start(p.clone(), &studio.preview(b)?).await?;
    let id = studio.approval(b).unwrap();
    let run = RunId::new();
    studio.delivery(b, &run, "prototype", Outcome::Running);
    studio.deploy(b, &run, GAME, None, &id)?;
    studio.delivery(b, &run, "prototype", Outcome::Failed);
    assert_eq!(studio.status()?["deliveries"][0]["outcome"], "delivered");
    let game = studio.status()?["games"][0]["game"]
        .as_str()
        .unwrap()
        .to_owned();
    current(&studio.slot)?
        .as_mut()
        .unwrap()
        .visit(&game, now()?)?;
    let pin = studio.selected(b).unwrap();
    std::fs::write(report_path(&path), b"{}")?;
    assert!(studio.selected(b).is_none());
    assert!(
        studio
            .deploy(b, &RunId::new(), REVISION, Some(&pin), &id)
            .is_err()
    );
    studio.stop();
    std::fs::write(path.join(".studio").join(pin.as_str()), REVISION)?;
    assert!(studio.start(p.clone(), &studio.preview(b)?).await.is_err());
    assert!(!report_path(&path).exists());
    Ok(())
}

#[tokio::test]
async fn expiration_and_retirement_invalidate_ongoing_campaign_access() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().canonicalize()?;
    let studio = Studio::new(&path);
    let p = policy();
    let b = &p.binding;
    studio.start(p.clone(), &studio.preview(b)?).await?;
    let id = studio.approval(b).unwrap();
    studio.deploy(b, &RunId::new(), GAME, None, &id)?;
    let pin = ContentDigest::of_bytes(GAME.as_bytes());
    let game = studio.status()?["games"][0]["game"]
        .as_str()
        .unwrap()
        .to_owned();
    studio.retire(&game, &pin)?;
    assert_ne!(studio.approval(b), Some(id));
    assert_eq!(studio.status()?["games"], json!([]));
    current(&studio.slot)?.as_mut().unwrap().deadline = Instant::now();
    assert_eq!(studio.status()?, json!({"active":false}));
    Ok(())
}
