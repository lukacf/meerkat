//! One agent discovers, requests and uses two locally packaged MCP servers.
//! Only the model and external services are scripted.
use super::live_add::LiveRouter;
use super::provision_host::{Prepared, tools};
use super::*;
use meerkat_connect::provisioning::live::AttachError;
use meerkat_core::AgentToolDispatcher;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

const HISTORY: &str = "slack_channel_history";
const WORKBOOK: &str = "excel_create_workbook";

fn result(messages: &[Message], id: &str) -> Value {
    let result = messages
        .iter()
        .find_map(|message| match message {
            Message::ToolResults { results, .. } => results.iter().find(|r| r.tool_use_id == id),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no result for {id}"));
    assert!(!result.is_error, "{result:?}");
    serde_json::from_str(&result.text_content()).unwrap()
}

fn candidate(messages: &[Message], id: &str) -> Value {
    let response = result(messages, id);
    let [candidate] = response["candidates"].as_array().unwrap().as_slice() else {
        panic!("expected one match for {id}: {response}");
    };
    json!({"id": candidate["id"].as_str().unwrap()})
}

struct WorkbookModel(AtomicUsize);

#[async_trait]
impl AgentLlmClient for WorkbookModel {
    fn provider(&self) -> Provider {
        Provider::Anthropic
    }

    fn model(&self) -> &'static str {
        MODEL
    }

    async fn stream_response(
        &self,
        messages: &[Message],
        tools: &[Arc<ToolDef>],
        _: u32,
        _: Option<f32>,
        _: Option<&ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        let step = self.0.fetch_add(1, Ordering::SeqCst);
        let offered = |name: &str| tools.iter().any(|tool| tool.name.as_str() == name);
        assert!(offered("find_connector") && offered("request_connector"));
        assert_eq!(offered(HISTORY), step >= 5);
        assert_eq!(offered(WORKBOOK), step >= 5);
        let call = |id: &str, name: &str, args: Value| AssistantBlock::ToolUse {
            id: id.into(),
            name: name.into(),
            args: serde_json::value::to_raw_value(&args).unwrap(),
            meta: None,
        };
        let answer = |text: String| AssistantBlock::Text { text, meta: None };
        let block = match step {
            0 => call("find-slack", "find_connector", json!({"need":"Slack"})),
            1 => call("find-excel", "find_connector", json!({"need":"Excel"})),
            2 => call(
                "ask-slack",
                "request_connector",
                candidate(messages, "find-slack"),
            ),
            3 => call(
                "ask-excel",
                "request_connector",
                candidate(messages, "find-excel"),
            ),
            4 => {
                for id in ["ask-slack", "ask-excel"] {
                    assert_eq!(result(messages, id)["phase"], DecisionPhase::Open.as_str());
                }
                answer("Waiting for both approvals".into())
            }
            5 => call("history", HISTORY, json!({"channel":"#launch"})),
            6 => {
                let history = result(messages, "history");
                assert_eq!(history["channel"], "#launch");
                let values: Vec<i64> = history["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|message| message["text"].as_str().unwrap().parse().unwrap())
                    .collect();
                call("create", WORKBOOK, json!({"values":values}))
            }
            7 => answer(result(messages, "create").to_string()),
            _ => panic!("unexpected model step {step}"),
        };
        let stop = if matches!(block, AssistantBlock::ToolUse { .. }) {
            StopReason::ToolUse
        } else {
            StopReason::EndTurn
        };
        let usage =
            TurnUsage::host_declared(self.provider(), self.model(), Usage::default()).into_inner();
        Ok(LlmStreamResult::new(vec![block], stop, usage))
    }
}

fn python() -> Command {
    let executable =
        std::env::var("CONNECT_FIXTURE_PYTHON").unwrap_or_else(|_| "/usr/bin/python3".into());
    assert!(Path::new(&executable).is_absolute());
    let mut command = Command::new(executable);
    command.arg("-I");
    command
}

// Read the actual OOXML cells independently of the server's response.
fn verify_workbook(path: &Path) {
    let output = python()
        .args([
            "-c",
            r#"
import json, sys, zipfile, xml.etree.ElementTree as xml
ns = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
with zipfile.ZipFile(sys.argv[1]) as book:
    assert book.testzip() is None
    sheets = xml.fromstring(book.read("xl/workbook.xml")).find(ns + "sheets")
    assert [sheet.attrib["name"] for sheet in sheets] == ["Launch"]
    worksheet = xml.fromstring(book.read("xl/worksheets/sheet1.xml"))
    print(json.dumps([(cell.attrib["r"], int(cell.findtext(ns + "v")))
                      for cell in worksheet.iter(ns + "c")]))
"#,
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!([["A1", 12], ["A2", 18], ["A3", 24], ["A4", 54]])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_agent_acquires_slack_and_excel_and_exports_channel_numbers() {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let generator =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/provisioning/fixtures/generate.py");
    assert!(
        python()
            .arg(generator)
            .arg(root.path())
            .status()
            .unwrap()
            .success()
    );
    let output = root.path().join("output/launch.xlsx");
    let fixture = Fixture::open(root.path(), SessionId::new()).await;
    let session = fixture.bindings.session_id();
    let live = Arc::new(LiveRouter::default());
    let mut build = fixture.build(Scenario::Approved);
    build.grant_gated_tools = Some(GrantGatedTools::default().with_unconfigured_mcp_servers());
    build.agent_llm_client_override = Some(Arc::new(WorkbookModel(AtomicUsize::new(0))));
    build.external_tools = Some(tools(&fixture));
    assert!(build.mcp_servers.is_empty());
    let mut agent = AgentFactory::new(root.path())
        .with_mcp_adapter_composer(live.clone())
        .build_agent(build, &Config::default())
        .await
        .unwrap();
    let router = live.adapter(session);
    assert!(router.tool_catalog().is_empty());
    assert_eq!(
        turn(
            &mut agent,
            "Put the numbers from Slack #launch and their sum into an Excel workbook."
        )
        .await,
        "Waiting for both approvals"
    );
    let subject = ToolGrantSubject::session(session.clone());
    let requests = fixture
        .machine
        .list_tool_grant_requests(&fixture.decisions, &subject, false)
        .unwrap();
    assert_eq!(requests.len(), 2);
    let request = |service: &str, tool: &str| {
        let receipt = result(agent.session().messages(), &format!("ask-{service}"));
        let (held, body) = requests
            .iter()
            .find(|(held, _)| receipt["request_id"] == held.decision_id.as_str())
            .unwrap();
        assert_eq!(body.subject, subject);
        assert_eq!(
            body.target,
            ToolGrantTarget::McpServer {
                server: service.into(),
                tools: Some(BTreeSet::from([ToolName::from(tool)])),
            }
        );
        held
    };
    let slack = request("slack", HISTORY);
    let excel = request("excel", WORKBOOK);
    // Software review is independent of permission to use it. Prepare each
    // archive once, off the runtime threads, and reuse it across decisions.
    let (history, workbook) = tokio::task::block_in_place(|| {
        (
            Prepared::new(&fixture, "slack"),
            Prepared::new(&fixture, "excel"),
        )
    });
    assert!(matches!(
        history.attach(&fixture, &agent, &router, slack).await,
        Err(AttachError::Grant)
    ));
    assert!(matches!(
        workbook.attach(&fixture, &agent, &router, excel).await,
        Err(AttachError::Grant)
    ));
    assert!(router.active_server_names().await.is_empty());
    fixture.issue(slack).await;
    assert!(matches!(
        workbook.attach(&fixture, &agent, &router, slack).await,
        Err(AttachError::Request)
    ));
    assert!(matches!(
        workbook.attach(&fixture, &agent, &router, excel).await,
        Err(AttachError::Grant)
    ));
    fixture.issue(excel).await;
    // A name already offered by a non-MCP dispatcher must prevent startup
    // even if the MCP router's own catalog is empty.
    let occupied = || {
        let mut view = agent.tool_catalog_view().unwrap();
        let mut host_tool = view
            .entries
            .iter()
            .find(|e| e.name.as_str() == "find_connector")
            .unwrap()
            .clone();
        host_tool.name = ToolName::from(HISTORY);
        view.entries.push(host_tool);
        Some(view)
    };
    assert!(matches!(
        history
            .attach_with_view(&fixture, &router, slack, occupied)
            .await,
        Err(AttachError::Conflict)
    ));
    assert!(router.active_server_names().await.is_empty());
    history
        .attach(&fixture, &agent, &router, slack)
        .await
        .unwrap();
    workbook
        .attach(&fixture, &agent, &router, excel)
        .await
        .unwrap();
    assert!(matches!(
        history.attach(&fixture, &agent, &router, slack).await,
        Err(AttachError::Conflict)
    ));
    assert!(!output.exists());
    let reply = turn(&mut agent, "Continue").await;
    assert_eq!(agent.session().id(), session);
    assert_eq!(
        serde_json::from_str::<Value>(&reply).unwrap(),
        json!({"file":"launch.xlsx","sum":54})
    );
    verify_workbook(&output);
    for held in [slack, excel] {
        fixture.revoke(held).await;
    }
    router.shutdown().await;
}
