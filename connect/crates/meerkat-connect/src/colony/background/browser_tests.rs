use super::*;

const STATUS: &[u8] = br#"{"command":{"action":"status"}}"#;

fn request(instance: Uuid, action: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"instance": instance, "command":{"action":action}})).unwrap()
}

#[test]
fn only_status_allows_an_unscoped_request() {
    assert!(parse(STATUS).is_ok());
    for invalid in [
        r#"{"command":{"action":"stop"}}"#,
        r#"{"command":{"action":"console"}}"#,
        r#"{"command":{"action":"status","extra":true}}"#,
        r#"{"command":{"action":"status"},"extra":{}}"#,
        r#"{"command":{"action":"status","action":"status"}}"#,
        r#"{"command":{"action":"status","act\u0069on":"status"}}"#,
        r#"{"command":{"action":"status"}}{}"#,
        r#"{"command":{}}"#,
    ] {
        assert!(parse(invalid.as_bytes()).is_err(), "{invalid}");
    }
    let mut oversized = STATUS.to_vec();
    oversized.resize(INPUT as usize + 1, b' ');
    assert!(parse(&oversized).is_err());
}

#[tokio::test]
async fn reconnects_to_the_exact_owner_and_confirms_stop_only_after_release() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let digest = ContentDigest::of_bytes(b"team");
    let client = BrowserControl {
        state_dir: state.to_owned(),
        approved_sha256: digest.to_string(),
    };
    assert_eq!(client.exchange(STATUS).await.unwrap()["status"], "absent");
    let launch = Uuid::new_v4();
    let generation = Uuid::new_v4();
    let old = Control::bind(state, &digest, launch, generation).unwrap();
    let previous = old.instance;
    drop(old);
    let control = Control::bind(state, &digest, launch, generation).unwrap();
    assert!(Control::bind(state, &digest, launch, generation).is_err());
    let current = control.instance;
    assert_ne!(current, previous);
    let command = r#"{"action":"console","origin":"http://127.0.0.1:5000"}"#;
    let envelope = format!(r#"{{"instance":"{current}","command":{command}}}"#);
    let owner = async {
        let session = async {
            let incoming = control.next().await?.unwrap();
            assert_eq!(incoming.command.get(), command);
            incoming.reply(json!({"result":"accepted"})).await;
            assert!(control.next().await?.is_none());
            control.browser_shutdown.notify_one();
            for phase in [
                "Console",
                "Core scheduler",
                "Meta shutdown",
                "actor release",
            ] {
                let response = client.exchange(&request(current, "status")).await?;
                assert_eq!(response["status"], "stopping", "{phase}");
                assert_eq!(response["instance"], current.to_string());
                assert!(client.exchange(envelope.as_bytes()).await.is_err());
                assert!(client.exchange(&request(current, "stop")).await.is_err());
            }
            Ok(())
        };
        control.observe_browser_shutdown(session).await.unwrap();
        control.finish().await;
    };
    let forge = async {
        for action in ["stop", "console", "status"] {
            assert!(client.exchange(&request(previous, action)).await.is_err());
        }
        let live = client.exchange(STATUS).await.unwrap();
        assert_eq!(
            live,
            json!({"status":"running","launch":launch,"generation":generation,"instance":current})
        );
        #[cfg(unix)]
        {
            let team = Team {
                state,
                digest: &digest,
            };
            let legacy = team.status().await.unwrap().unwrap();
            assert_eq!(legacy.instance, current);
            assert!(!legacy.draining);
        }
        assert_eq!(
            client.exchange(envelope.as_bytes()).await.unwrap(),
            json!({"result":"accepted"})
        );
        assert_eq!(
            client.exchange(&request(current, "stop")).await.unwrap(),
            json!({"status":"stopped","instance":current})
        );
        assert_eq!(client.exchange(STATUS).await.unwrap()["status"], "absent");
    };
    timeout(Duration::from_secs(10), async {
        tokio::join!(owner, forge);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn unattended_services_do_not_accept_browser_actions() {
    let dir = tempfile::tempdir().unwrap();
    let digest = ContentDigest::of_bytes(b"team");
    let client = BrowserControl {
        state_dir: dir.path().to_owned(),
        approved_sha256: digest.to_string(),
    };
    let control = Control::bind(dir.path(), &digest, Uuid::new_v4(), Uuid::new_v4()).unwrap();
    let forge = async {
        assert_eq!(
            client.exchange(STATUS).await.unwrap(),
            json!({"status":"unavailable"})
        );
        for action in ["console", "stop"] {
            assert!(
                client
                    .exchange(&request(control.instance, action))
                    .await
                    .is_err()
            );
        }
    };
    timeout(Duration::from_secs(10), async {
        tokio::select! {
            result = control.wait(false) => panic!("unexpected service result {result:?}"),
            () = forge => {}
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_slow_command_does_not_block_status_or_stop_or_queue_another_approval() {
    let dir = tempfile::tempdir().unwrap();
    let digest = ContentDigest::of_bytes(b"team");
    let client = BrowserControl {
        state_dir: dir.path().to_owned(),
        approved_sha256: digest.to_string(),
    };
    let control = Control::bind(dir.path(), &digest, Uuid::new_v4(), Uuid::new_v4()).unwrap();
    let instance = control.instance;
    let accepted = tokio::sync::Notify::new();
    let settle = tokio::sync::Notify::new();
    let owner = async {
        let session = control.serve_browser(std::future::pending(), async |command| {
            assert_eq!(command, r#"{"action":"controls"}"#);
            accepted.notify_one();
            settle.notified().await;
            json!({"result":"settled"})
        });
        control.observe_browser_shutdown(session).await.unwrap();
        control.finish().await;
    };
    let pending = async {
        let result = client
            .exchange(&request(instance, "controls"))
            .await
            .unwrap();
        assert_eq!(result["result"], "settled");
    };
    let other = async {
        accepted.notified().await;
        assert_eq!(client.exchange(STATUS).await.unwrap()["status"], "running");
        let reply = client
            .exchange(&request(instance, "confirm"))
            .await
            .unwrap();
        assert!(reply["error"].is_string());
        let bytes = request(instance, "stop");
        let stop = client.exchange(&bytes);
        tokio::pin!(stop);
        loop {
            tokio::select! {
                early = &mut stop => panic!("stop before the decision settled: {early:?}"),
                status = client.exchange(STATUS) => {
                    if status.unwrap()["status"] == "stopping" {
                        break;
                    }
                }
            }
        }
        assert!(
            client
                .exchange(&request(instance, "confirm"))
                .await
                .is_err()
        );
        settle.notify_one();
        assert_eq!(stop.await.unwrap()["status"], "stopped");
    };
    timeout(Duration::from_secs(10), async {
        tokio::join!(owner, pending, other);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn failed_cleanup_never_confirms_a_stop_even_after_the_socket_disappears() {
    let dir = tempfile::tempdir().unwrap();
    let digest = ContentDigest::of_bytes(b"team");
    let client = BrowserControl {
        state_dir: dir.path().to_owned(),
        approved_sha256: digest.to_string(),
    };
    let control = Control::bind(dir.path(), &digest, Uuid::new_v4(), Uuid::new_v4()).unwrap();
    let instance = control.instance;
    let owner = async {
        let session = async {
            assert!(control.next().await?.is_none());
            control.browser_shutdown.notify_one();
            assert_eq!(client.exchange(STATUS).await?["status"], "stopping");
            Err::<(), _>("incomplete Meta shutdown".into())
        };
        let error = control.observe_browser_shutdown(session).await.unwrap_err();
        assert_eq!(error.to_string(), "incomplete Meta shutdown");
        drop(control);
    };
    let forge = async {
        assert!(client.exchange(&request(instance, "stop")).await.is_err());
        assert_eq!(client.exchange(STATUS).await.unwrap()["status"], "absent");
    };
    timeout(Duration::from_secs(10), async {
        tokio::join!(owner, forge);
    })
    .await
    .unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn browser_pipe_rejects_bare_status_and_stop_even_for_the_current_instance() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    forge_windows::storage::create_private_dir(&state).unwrap();
    let digest = ContentDigest::of_bytes(b"team");
    let team = Team {
        state: &state,
        digest: &digest,
    };
    let client = BrowserControl {
        state_dir: state.clone(),
        approved_sha256: digest.to_string(),
    };
    let launch = Uuid::new_v4();
    let generation = Uuid::new_v4();
    let control = Control::bind(&state, &digest, launch, generation).unwrap();
    let instance = control.instance;
    let probe = async {
        for frame in [Uuid::nil(), instance] {
            let mut stream = team.connect().await.unwrap().unwrap();
            stream.write_all(frame.as_bytes()).await.unwrap();
            let mut reply = [0; 1];
            assert_eq!(stream.read(&mut reply).await.unwrap(), 0);
            assert_eq!(
                client.exchange(STATUS).await.unwrap(),
                json!({"status":"running","launch":launch,"generation":generation,"instance":instance})
            );
        }
    };
    timeout(Duration::from_secs(10), async {
        tokio::select! {
            _ = control.next() => panic!("A legacy frame reached the browser host"),
            () = probe => {}
        }
    })
    .await
    .unwrap();
    assert!(control.confirmation.get().is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_client_keeps_the_original_stop_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let digest = ContentDigest::of_bytes(b"team");
    let team = Team {
        state: dir.path(),
        digest: &digest,
    };
    let control = Control::bind(dir.path(), &digest, Uuid::new_v4(), Uuid::new_v4()).unwrap();
    let instance = control.instance;
    let owner = async {
        control.wait(false).await.unwrap();
        control.finish().await;
    };
    let terminal = async {
        let mut stream = team.connect().await.unwrap().unwrap();
        stream.write_all(instance.as_bytes()).await.unwrap();
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).await.unwrap();
        assert_eq!(reply, b"stopped");
    };
    timeout(Duration::from_secs(10), async {
        tokio::join!(owner, terminal);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn host_shutdown_signal_settles_the_accepted_operation_and_closes_admission() {
    let dir = tempfile::tempdir().unwrap();
    let digest = ContentDigest::of_bytes(b"team");
    let client = BrowserControl {
        state_dir: dir.path().to_owned(),
        approved_sha256: digest.to_string(),
    };
    let control = Control::bind(dir.path(), &digest, Uuid::new_v4(), Uuid::new_v4()).unwrap();
    let instance = control.instance;
    let signal = tokio::sync::Notify::new();
    let owner = async {
        let session = control.serve_browser(
            async {
                signal.notified().await;
                Ok(())
            },
            async |_| {
                signal.notify_one();
                assert_eq!(client.exchange(STATUS).await.unwrap()["status"], "stopping");
                assert!(
                    client
                        .exchange(&request(instance, "confirm"))
                        .await
                        .is_err()
                );
                json!({"result":"settled"})
            },
        );
        control.observe_browser_shutdown(session).await.unwrap();
        assert!(control.confirmation.get().is_none());
        control.finish().await;
    };
    let forge = async {
        let result = client
            .exchange(&request(instance, "controls"))
            .await
            .unwrap();
        assert_eq!(result["result"], "settled");
    };
    timeout(Duration::from_secs(10), async {
        tokio::join!(owner, forge);
    })
    .await
    .unwrap();
}
