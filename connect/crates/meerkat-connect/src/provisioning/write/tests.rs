use super::*;
use axum::{Json, Router, extract::State, http::StatusCode, response::IntoResponse, routing::post};
use serde_json::json;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

fn id(value: &str) -> Id {
    Id::new(value).unwrap()
}

fn destination(url: &str) -> WriteDestination {
    WriteDestination {
        project: id("ops"),
        member: id("dispatch:west"),
        operation: id("deliver"),
        resource: id("orders"),
        purpose: id("daily"),
        server: id("supply"),
        tool: "connect_write_42".into(),
        url: url.to_owned(),
        account: None,
        raw_operation: id("submit.order"),
    }
}

fn definition() -> ToolDef {
    ToolDef::new(
        "submit.order",
        "Submit an order",
        json!({
            "type":"object", "required":["order"], "additionalProperties":false,
            "properties":{"order":{"type":"object"}}
        }),
    )
    .with_audience(ToolAudience::ModelAndApp)
}

const ARGS: &[u8] = br#"{"order":{"title":"private proposal","items":[1,"two",null,true]}}"#;
const URL: &str = "https://supplier.example/mcp";

#[test]
fn review_covers_unambiguous_exact_json_and_the_service_scope() {
    let route = WriteRoute::new(destination(URL), &definition()).unwrap();
    let propose = |bytes: &[u8]| route.propose(id("step1"), bytes);
    let proposal = propose(ARGS).unwrap();
    let review = json!(proposal.review());
    assert_eq!(review["request_id"], "step1");
    assert_eq!(review["destination"]["raw_operation"], "submit.order");
    assert_eq!(review["arguments"], strict_mcpb_json(ARGS).unwrap());
    assert_eq!(
        proposal.digest(),
        &ContentDigest::of_bytes(&canonical_json(&review).unwrap())
    );
    assert_eq!(
        proposal.digest(),
        propose(br#"{ "order": { "items":[1,"two",null,true], "title":"private proposal" } }"#)
            .unwrap()
            .digest()
    );
    assert_ne!(
        proposal.digest(),
        route.propose(id("step2"), ARGS).unwrap().digest()
    );
    let mut selected = destination(URL);
    selected.account = Some("west".into());
    let selected = WriteRoute::new(selected, &definition()).unwrap();
    assert_ne!(
        proposal.digest(),
        selected.propose(id("step1"), ARGS).unwrap().digest()
    );
    assert!(
        selected
            .destination()
            .matches_account(&OperationAccount::selected(
                "https://supplier.example",
                "west"
            ))
    );
    assert!(
        !selected
            .destination()
            .matches_account(&OperationAccount::selected(
                "https://supplier.example",
                "east"
            ))
    );
    assert!(
        !selected
            .destination()
            .matches_account(&OperationAccount::DeclaredNone)
    );
    assert!(matches!(
        transport::open(&selected.propose(id("step1"), ARGS).unwrap(), None),
        Err(WriteError::Inspection)
    ));
    for invalid in [
        r#"{}"#,
        r#"[]"#,
        r#"{"order":[]}"#,
        r#"{"order":{},"extra":true}"#,
        r#"{"order":{"key":1,"\u006bey":2}}"#,
        r#"{"order":{"nested":[{"_meta":{}}]}}"#,
        r#"{"order":{"value":9007199254740992}}"#,
        r#"{"order":{"value":-9007199254740992}}"#,
        r#"{"order":{"value":0.1}}"#,
    ] {
        assert!(propose(invalid.as_bytes()).is_err(), "{invalid}");
    }
    let nested = |depth| {
        let mut item = json!(true);
        for _ in 0..depth {
            item = json!([item]);
        }
        json!({"order":{"items":item}}).to_string()
    };
    assert!(propose(nested(14).as_bytes()).is_ok());
    assert!(propose(nested(15).as_bytes()).is_err());
    assert!(
        propose(
            json!({"order":{"title":"x".repeat(16384)}})
                .to_string()
                .as_bytes()
        )
        .is_err()
    );
}

#[test]
fn registration_pins_one_definition_and_explicit_account_mode() {
    let mut invalid = destination(URL);
    invalid.tool = "read_orders".to_owned();
    assert!(invalid.config().is_err());
    for url in [
        "http://supplier.example/mcp",
        "https://user@supplier.example/mcp",
        "https://supplier.example/mcp?query=x",
        "https://supplier.example/mcp#extra",
    ] {
        assert!(destination(url).config().is_err());
    }
    let mut wrong = definition();
    wrong.name = "remove".into();
    assert!(WriteRoute::new(destination(URL), &wrong).is_err());
    let hidden = definition().with_audience(ToolAudience::App);
    assert!(WriteRoute::new(destination(URL), &hidden).is_err());
    let route = WriteRoute::new(destination(URL), &definition()).unwrap();
    let mut projected = definition();
    projected.name = route.destination().tool.as_str().into();
    let tool = Arc::new(projected);
    assert!(route.matches(std::slice::from_ref(&tool)));
    assert!(!route.matches(&[tool.clone(), tool]));
    assert!(!route.matches(&[Arc::new(hidden)]));
    let config = route.destination().config().unwrap();
    assert_eq!(config.account, Some(McpAccountDeclaration::NoAccount));
    assert_eq!(
        config.access,
        Some(McpServerAccess::allowing(["submit.order"]))
    );
}

#[test]
fn only_registered_reviews_can_be_decided_and_steps_cannot_be_reused() {
    let root = tempfile::tempdir().unwrap();
    let ledger = WriteLedger::open(root.path()).unwrap();
    let route = WriteRoute::new(destination(URL), &definition()).unwrap();
    let proposal = route.propose(id("step1"), ARGS).unwrap();
    let changed = route.propose(id("step1"), br#"{"order":{}}"#).unwrap();
    assert!(ledger.reject(&proposal, proposal.digest()).is_err());
    ledger.register(route.clone()).unwrap();
    assert!(ledger.register(route).is_err());
    let reopened = WriteLedger::open(root.path()).unwrap();
    assert_eq!(reopened.routes().unwrap().len(), 1);
    assert!(reopened.reject(&changed, proposal.digest()).is_err());
    let receipt = reopened.reject(&proposal, proposal.digest()).unwrap();
    assert_eq!(receipt.status, WriteStatus::Rejected);
    assert_eq!(ledger.status(proposal.request_id()).unwrap(), Some(receipt));
    assert!(matches!(
        ledger.reject(&changed, changed.digest()),
        Err(WriteError::Decided)
    ));
    for file in std::fs::read_dir(root.path().join("connect-write-ledger")).unwrap() {
        assert!(
            !std::fs::read_to_string(file.unwrap().path())
                .unwrap()
                .contains("private proposal")
        );
    }
}

#[test]
fn damaged_receipt_cannot_restore_permission_to_act() {
    let root = tempfile::tempdir().unwrap();
    let ledger = WriteLedger::open(root.path()).unwrap();
    let route = WriteRoute::new(destination(URL), &definition()).unwrap();
    let proposal = route.propose(id("step1"), ARGS).unwrap();
    ledger.register(route).unwrap();
    ledger.reject(&proposal, proposal.digest()).unwrap();
    let receipt = std::fs::read_dir(root.path().join("connect-write-ledger"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("receipt-")
        })
        .unwrap();
    std::fs::write(receipt, "{}").unwrap();
    let reopened = WriteLedger::open(root.path()).unwrap();
    assert!(matches!(
        reopened.status(proposal.request_id()),
        Err(WriteError::Storage)
    ));
    assert!(matches!(
        reopened.reject(&proposal, proposal.digest()),
        Err(WriteError::Storage)
    ));
}

#[cfg(windows)]
#[test]
fn private_ledger_serializes_registration_and_refuses_linked_rows() {
    let root = tempfile::tempdir().unwrap();
    let ledger = WriteLedger::open(root.path()).unwrap();
    let directory = root
        .path()
        .canonicalize()
        .unwrap()
        .join("connect-write-ledger");
    assert!(std::fs::rename(&directory, root.path().join("moved")).is_err());
    let guard = forge_windows::storage::open_private_file(
        &directory.join("registration.lock"),
        std::fs::File::options()
            .read(true)
            .write(true)
            .create_new(true),
    )
    .unwrap();
    guard.try_lock().unwrap();
    let route = WriteRoute::new(destination(URL), &definition()).unwrap();
    assert!(matches!(
        ledger.register(route.clone()),
        Err(WriteError::Storage)
    ));
    assert!(ledger.routes().unwrap().is_empty());
    drop(guard);
    ledger.register(route).unwrap();
    let row = std::fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "json"))
        .unwrap();
    std::fs::hard_link(row, directory.join("alias")).unwrap();
    assert!(matches!(ledger.routes(), Err(WriteError::Storage)));
}

#[cfg(unix)]
#[test]
fn private_ledger_refuses_a_symlink_or_shared_directory() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let path = root.path().join("connect-write-ledger");
    symlink(other.path(), &path).unwrap();
    assert!(WriteLedger::open(root.path()).is_err());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(WriteLedger::open(root.path()).is_err());
}

#[derive(Default)]
struct Service {
    calls: Mutex<Vec<Value>>,
    changed: AtomicBool,
    error: AtomicBool,
    redirect: AtomicBool,
    pause: AtomicBool,
    entered: tokio::sync::Notify,
}

async fn mcp(
    State(service): State<Arc<Service>>,
    Json(request): Json<Value>,
) -> axum::response::Response {
    let result = match request["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion":request["params"]["protocolVersion"], "capabilities":{"tools":{}},
            "serverInfo":{"name":"supplier","version":"1"}
        }),
        Some("tools/list") => {
            let mut tool = definition();
            if service.changed.load(Ordering::SeqCst) {
                tool.description.push('!');
            }
            json!({"tools":[{"name":tool.name,"description":tool.description,"inputSchema":tool.input_schema}]})
        }
        Some("tools/call") => {
            service
                .calls
                .lock()
                .unwrap()
                .push(request["params"].clone());
            service.entered.notify_one();
            if service.redirect.swap(false, Ordering::SeqCst) {
                return axum::response::Redirect::temporary("/mcp").into_response();
            }
            if service.pause.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            json!({"content":[{"type":"text","text":"private service result"}],
                "isError":service.error.load(Ordering::SeqCst)})
        }
        _ => return StatusCode::ACCEPTED.into_response(),
    };
    Json(json!({"jsonrpc":"2.0","id":request["id"],"result":result})).into_response()
}

struct Grants {
    consumed: AtomicUsize,
    permit: bool,
}

#[async_trait]
impl WriteAuthority for Grants {
    async fn consume(&self, _: &WriteProposal) -> Result<()> {
        self.consumed.fetch_add(1, Ordering::SeqCst);
        if self.permit {
            Ok(())
        } else {
            Err(WriteError::Authority)
        }
    }
}

async fn start(service: Arc<Service>) -> (Arc<WriteRoute>, tokio::task::JoinHandle<()>) {
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", socket.local_addr().unwrap());
    let route = WriteRoute::new(destination(&url), &definition()).unwrap();
    let app = Router::new().route("/mcp", post(mcp)).with_state(service);
    (
        route,
        tokio::spawn(async move { axum::serve(socket, app).await.unwrap() }),
    )
}

#[tokio::test]
async fn live_revalidation_refusal_and_concurrent_approval_have_one_handoff() {
    let service = Arc::new(Service::default());
    let (route, task) = start(service.clone()).await;
    let root = tempfile::tempdir().unwrap();
    let ledger = WriteLedger::open(root.path()).unwrap();
    ledger.register(route.clone()).unwrap();
    let grant = Grants {
        consumed: AtomicUsize::new(0),
        permit: true,
    };
    let refused = Grants {
        consumed: AtomicUsize::new(0),
        permit: false,
    };
    let proposal = route.propose(id("step1"), ARGS).unwrap();
    let execute = || ledger.execute_checked(&proposal, proposal.digest(), None, &grant, || true);
    service.changed.store(true, Ordering::SeqCst);
    assert!(matches!(execute().await, Err(WriteError::Definition)));
    assert!(ledger.status(proposal.request_id()).unwrap().is_none());
    assert_eq!(grant.consumed.load(Ordering::SeqCst), 0);
    service.changed.store(false, Ordering::SeqCst);
    for (step, permitted_checks) in [("stale-before", 0), ("stale-after", 1)] {
        let proposal = route.propose(id(step), ARGS).unwrap();
        let checks = AtomicUsize::new(0);
        let gate = Grants {
            consumed: AtomicUsize::new(0),
            permit: true,
        };
        let result = ledger
            .execute_checked(&proposal, proposal.digest(), None, &gate, || {
                checks.fetch_add(1, Ordering::SeqCst) < permitted_checks
            })
            .await
            .unwrap();
        assert_eq!(result.status, WriteStatus::Refused);
        assert_eq!(gate.consumed.load(Ordering::SeqCst), permitted_checks);
    }
    let other = route.propose(id("step2"), ARGS).unwrap();
    let receipt = ledger
        .execute_checked(&other, other.digest(), None, &refused, || true)
        .await
        .unwrap();
    assert_eq!(receipt.status, WriteStatus::Refused);
    assert!(service.calls.lock().unwrap().is_empty());
    let (a, b) = tokio::join!(execute(), execute());
    let winner = match (a, b) {
        (Ok(r), Err(WriteError::Decided)) | (Err(WriteError::Decided), Ok(r)) => r,
        pair => panic!("unexpected decision {pair:?}"),
    };
    assert_eq!(winner.status, WriteStatus::Acknowledged);
    assert_eq!(grant.consumed.load(Ordering::SeqCst), 1);
    {
        let calls = service.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["name"], "submit.order");
        assert_eq!(calls[0]["arguments"], strict_mcpb_json(ARGS).unwrap());
    }
    service.redirect.store(true, Ordering::SeqCst);
    let redirect = route.propose(id("redirect"), ARGS).unwrap();
    let receipt = ledger
        .execute_checked(&redirect, redirect.digest(), None, &grant, || true)
        .await
        .unwrap();
    assert_eq!(receipt.status, WriteStatus::Uncertain);
    assert_eq!(service.calls.lock().unwrap().len(), 2);
    service.error.store(true, Ordering::SeqCst);
    let error = route.propose(id("step3"), ARGS).unwrap();
    let receipt = ledger
        .execute_checked(&error, error.digest(), None, &grant, || true)
        .await
        .unwrap();
    assert_eq!(receipt.status, WriteStatus::Uncertain);
    assert!(
        !json!(receipt)
            .to_string()
            .contains("private service result")
    );
    assert_eq!(service.calls.lock().unwrap().len(), 3);
    task.abort();
}

#[tokio::test]
async fn cancellation_after_service_entry_survives_restart_without_a_second_call() {
    let service = Arc::new(Service::default());
    service.pause.store(true, Ordering::SeqCst);
    let (route, task) = start(service.clone()).await;
    let root = tempfile::tempdir().unwrap();
    let ledger = WriteLedger::open(root.path()).unwrap();
    ledger.register(route.clone()).unwrap();
    let proposal = route.propose(id("step1"), ARGS).unwrap();
    let grant = Grants {
        consumed: AtomicUsize::new(0),
        permit: true,
    };
    tokio::select! {
        result = ledger.execute_checked(&proposal, proposal.digest(), None, &grant, || true) => panic!("{result:?}"),
        () = service.entered.notified() => (),
        () = tokio::time::sleep(Duration::from_secs(10)) => panic!("missing service entry"),
    }
    let reopened = WriteLedger::open(root.path()).unwrap();
    assert_eq!(
        reopened
            .status(proposal.request_id())
            .unwrap()
            .unwrap()
            .status,
        WriteStatus::Uncertain
    );
    assert!(matches!(
        reopened
            .execute_checked(&proposal, proposal.digest(), None, &grant, || true)
            .await,
        Err(WriteError::Decided)
    ));
    assert_eq!(service.calls.lock().unwrap().len(), 1);
    assert_eq!(grant.consumed.load(Ordering::SeqCst), 1);
    task.abort();
}
