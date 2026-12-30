#![allow(clippy::expect_used)]

use super::*;
use crate::{ChildMobStorage, MobBootstrapSpec, mob_handle_runtime::resolved_tools_for_member};
use meerkat_core::SessionId;
use meerkat_mob::{AgentIdentity, MobDefinition, ProfileName, SpawnMemberSpec};
use sha2::{Digest, Sha256};

fn tools() -> FileTools {
    FileTools::new(MobId::from("files-tools")).expect("tools project the service schema")
}

fn file() -> Value {
    json!({"realm":"mob.files-tools","artifact_id":"a1","revision":1})
}

#[test]
fn projections_and_owner_commands_agree() {
    let defs = tools().tools();
    let fixture = file();
    let cases = [
        ("file_list", json!({"limit":3,"after":fixture})),
        ("file_versions", json!({"file":fixture})),
        ("file_stat", json!({"file":fixture})),
        (
            "file_work_stat",
            json!({"file":fixture,"work_order_id":"order_test"}),
        ),
        ("file_grants", json!({"file":fixture})),
        ("file_revoke", json!({"file":fixture,"grant_id":"g1"})),
        (
            "file_share",
            json!({"file":fixture,"peer_id":PeerId::new(),"rights":["read"],"expires_at_ms":5_000_000,"operation_id":uuid::Uuid::new_v4()}),
        ),
        (
            "file_return_to_source",
            json!({"file":fixture,"operation_id":uuid::Uuid::new_v4(),"expires_at_ms":5_000_000}),
        ),
        (
            "file_checkout",
            json!({"file":fixture,"operation_id":uuid::Uuid::new_v4(),"work_order_id":"order_test"}),
        ),
        (
            "file_register_result",
            json!({"file":fixture,"operation_id":uuid::Uuid::new_v4(),"checkout_id":uuid::Uuid::new_v4(),"filename":"summary.txt","media_type":"text/plain","work_order_id":"order_test"}),
        ),
        (
            "file_read",
            json!({"file":fixture,"offset":0,"length":8192,"encoding":"utf8","work_order_id":"order_test"}),
        ),
    ];
    assert_eq!(defs.len(), cases.len());
    for (name, args) in cases {
        let def = defs.iter().find(|def| def.name == name).expect("listed");
        let validator = jsonschema::validator_for(&def.input_schema).expect("valid schema");
        assert!(validator.is_valid(&args), "{name}: {}", def.input_schema);
        let surface = surface(name).expect("known");
        let request = surface
            .request(args.as_object().expect("map").clone())
            .expect("request");
        assert_eq!(request.order.is_some(), args.get("work_order_id").is_some());
        let grantee = request.peer.map(|_| {
            PrincipalRef::in_domain(
                meerkat_core::PrincipalKind::SharedAgent,
                "finance",
                meerkat_core::TrustDomainId::new("test-mob").expect("domain"),
            )
            .expect("principal")
        });
        let command = request.resolve(grantee).expect("shared command");
        assert_mutation_class(surface, &command);
        for key in ["actor", "grantee", "owner", "op", "bytes", "path"] {
            let mut forged = args.clone();
            forged[key] = json!("unauthorized");
            assert!(!validator.is_valid(&forged));
            assert!(
                surface
                    .request(forged.as_object().expect("map").clone())
                    .and_then(|r| r.resolve(None))
                    .is_err()
            );
        }
    }
    for name in [
        "file_delete",
        "file_begin",
        "file_range",
        "file_chunk",
        "file_download",
    ] {
        assert!(surface(name).is_none());
    }
}

fn assert_mutation_class(surface: &Surface, action: &Action) {
    let mutating = match action {
        Action::Command(command) => command.is_mutating() || surface.name == "file_work_stat",
        Action::Return(_) | Action::Read(_) | Action::Checkout(_) | Action::Register(_) => true,
    };
    assert_eq!(mutating, surface.class == ToolMutationClass::Mutating);
}

#[test]
fn custody_and_grantee_are_never_inferred() {
    for (name, args) in [
        (
            "file_stat",
            json!({"file":file(),"work_order_id":"order_other"}),
        ),
        ("file_work_stat", json!({"file":file()})),
        (
            "file_work_stat",
            json!({"file":file(),"work_order_id":null}),
        ),
        (
            "file_stat",
            json!({"file":{"artifact_id":"a1","realm":"mob.files-tools"}}),
        ),
        (
            "file_stat",
            json!({"file":{"artifact_id":"a1","realm":"mob.files-tools","revision":0}}),
        ),
        ("file_share", json!({"peer_id":"finance","file":file()})),
        ("file_share", json!({"file":file()})),
        (
            "file_read",
            json!({"file":file(),"offset":0,"length":8193,"encoding":"base64"}),
        ),
        (
            "file_read",
            json!({"file":file(),"offset":0,"length":0,"encoding":"utf8"}),
        ),
        ("file_read", json!({"file":file(),"offset":0,"length":5})),
        (
            "file_read",
            json!({"file":file(),"offset":0,"length":1,"encoding":"guess"}),
        ),
        (
            "file_read",
            json!({"file":file(),"offset":u64::MAX,"length":1,"encoding":"utf8"}),
        ),
    ] {
        assert!(
            surface(name)
                .expect("known")
                .request(args.as_object().expect("map").clone())
                .and_then(|r| r.resolve(None))
                .is_err()
        );
    }
}

async fn dispatch(
    tools: &FileTools,
    session: Option<&SessionId>,
    name: &str,
    args: &Value,
    expect_error: bool,
) -> Value {
    let raw = serde_json::value::to_raw_value(args).expect("args");
    let call = ToolCallView {
        id: "test",
        name,
        args: &raw,
    };
    let result = match session {
        Some(session) => {
            tools
                .dispatch_with_context(
                    call,
                    &ToolDispatchContext::default().with_runtime_identity(session.clone(), None),
                )
                .await
        }
        None => tools.dispatch(call).await,
    }
    .expect("dispatch")
    .result;
    assert_eq!(
        result.is_error,
        expect_error,
        "{name}: {}",
        result.text_content()
    );
    serde_json::from_str(&result.text_content()).expect("structured result")
}

#[tokio::test]
async fn a_missing_context_or_backend_never_establishes_a_caller() {
    let tools = tools();
    assert_eq!(
        dispatch(&tools, None, "file_list", &json!({}), true).await["code"],
        "denied"
    );
    assert_eq!(
        dispatch(
            &tools,
            Some(&SessionId::new()),
            "file_list",
            &json!({}),
            true
        )
        .await["code"],
        "unavailable"
    );
}

async fn persistent_runtime(dir: &std::path::Path) -> MobRuntime {
    // Local comms participants share the process namespace across tests.
    let definition = MobDefinition::from_toml(&format!(
        r#"
        [mob]
        id = "files-tools-{}"
        [profiles.worker]
        model = "gpt-5.5"
        [profiles.worker.tools]
        comms = true
        workgraph = true
        rust_bundles = ["shared_files"]
        [profiles.other]
        model = "gpt-5.5"
        [profiles.other.tools]
        comms = true
    "#,
        uuid::Uuid::new_v4()
    ))
    .expect("definition");
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(dir.join("mob.sqlite3"))
            .expect("storage");
    let mut spec =
        MobBootstrapSpec::persistent(definition, storage, provenance, dir.to_path_buf(), 4)
            .await
            .expect("spec")
            .with_child_mob_storage(ChildMobStorage::ProcessBound);
    spec.options.default_llm_client = Some(Arc::new(meerkat_client::TestClient::default()));
    Box::pin(MobRuntime::bootstrap(spec))
        .await
        .expect("runtime")
}

async fn seat(runtime: &MobRuntime, name: &str, profile: &str) -> SessionId {
    let handle = runtime.handle();
    let id = AgentIdentity::from(name);
    handle
        .ensure_member(SpawnMemberSpec::new(ProfileName::from(profile), id.clone()))
        .await
        .expect("seat");
    let snapshot = resolved_tools_for_member(&handle, runtime.session_service(), name)
        .await
        .expect("tools");
    for tool in SURFACES {
        assert_eq!(
            snapshot.tools.iter().any(|n| n == tool.name),
            profile == "worker",
            "{}",
            tool.name
        );
    }
    handle
        .resolve_bridge_session_id(&id)
        .await
        .expect("current session")
}

fn upload(service: &FileService, owner: &PrincipalRef, bytes: &[u8]) -> Value {
    let size_bytes = bytes.len() as u64;
    let upload = service
        .command(
            owner,
            FileCommand::Begin {
                operation_id: uuid::Uuid::new_v4().to_string(),
                filename: "source.bin".into(),
                media_type: "application/octet-stream".into(),
                size_bytes,
                expected_head: None,
                expires_at_ms: None,
            },
        )
        .expect("begin");
    let upload: Value = serde_json::to_value(upload).expect("receipt");
    let id = upload["upload_id"].as_str().expect("upload id");
    let attempt = upload["attempt"].as_u64().expect("attempt");
    let mut offset = 0;
    for chunk in bytes.chunks(meerkat_files::MAX_CHUNK_BYTES) {
        service
            .append(owner, id, attempt, offset, chunk)
            .expect("append");
        offset += chunk.len() as u64;
    }
    let committed = service
        .command(
            owner,
            FileCommand::Finalize {
                upload_id: id.to_string(),
                attempt,
                size_bytes,
                sha256: format!("{:x}", Sha256::digest(bytes)),
            },
        )
        .expect("finalize");
    serde_json::to_value(committed).expect("version")["file"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn current_session_and_wiring_govern_share_read_and_revoke() {
    let dir = tempfile::tempdir().expect("dir");
    let runtime = persistent_runtime(dir.path()).await;
    let handle = runtime.handle();
    let owner = seat(&runtime, "owner", "worker").await;
    let finance = seat(&runtime, "finance", "worker").await;
    seat(&runtime, "other", "other").await;
    assert!(
        runtime
            .file_host()
            .expect("files")
            .file_tools
            .get()
            .is_some()
    );
    let tools = FileTools::new(handle.mob_id().clone()).expect("member bundle");
    tools.bind(&runtime);
    let list = dispatch(&tools, Some(&owner), "file_list", &json!({}), false).await;
    assert_eq!(list["files"], json!([]));
    let principal: PrincipalRef =
        serde_json::from_value(list["caller"].clone()).expect("own principal");
    assert_eq!(
        principal,
        runtime
            .file_member_principal(&handle.member_of_session(&owner).await.expect("caller").0)
            .await
            .expect("live")
    );
    let file = upload(
        &runtime.file_service().expect("store"),
        &principal,
        b"hello\xffworld",
    );
    let stat = json!({"file":file});
    assert_eq!(
        dispatch(&tools, Some(&owner), "file_stat", &stat, false).await["file"],
        file
    );
    assert_eq!(
        dispatch(&tools, Some(&SessionId::new()), "file_stat", &stat, true).await["code"],
        "denied"
    );
    assert_eq!(
        dispatch(&tools, Some(&finance), "file_list", &json!({}), false).await["files"],
        json!([])
    );
    dispatch(&tools, Some(&finance), "file_stat", &stat, true).await;
    dispatch(
        &tools,
        Some(&owner),
        "file_work_stat",
        &json!({"file":file,"work_order_id":"order_unknown"}),
        true,
    )
    .await;
    let target = AgentIdentity::from("finance");
    let peer = handle
        .member_peer_endpoint(&target)
        .await
        .expect("lookup")
        .expect("endpoint")
        .descriptor
        .peer_id;
    let share = json!({"file":file,"peer_id":peer,"rights":["read"],"expires_at_ms":chrono::Utc::now().timestamp_millis()+600_000,"operation_id":uuid::Uuid::new_v4()});
    assert_eq!(
        dispatch(&tools, Some(&owner), "file_share", &share, true).await["code"],
        "denied"
    );
    handle
        .wire(AgentIdentity::from("owner"), target)
        .await
        .expect("wire");
    let grant = dispatch(&tools, Some(&owner), "file_share", &share, false).await;
    assert_eq!(
        grant,
        dispatch(&tools, Some(&owner), "file_share", &share, false).await
    );
    assert_eq!(
        dispatch(&tools, Some(&finance), "file_stat", &stat, false).await["rights"],
        json!(["read"])
    );
    let versions = dispatch(&tools, Some(&finance), "file_versions", &stat, false).await;
    assert_eq!(versions["files"][0]["file"], file);
    let grants = dispatch(&tools, Some(&owner), "file_grants", &stat, false).await;
    assert_eq!(grants["grants"], json!([grant]));
    dispatch(&tools, Some(&finance), "file_grants", &stat, true).await;
    let read = json!({"file":file,"offset":0,"length":5,"encoding":"utf8"});
    let prefix = dispatch(&tools, Some(&finance), "file_read", &read, false).await;
    assert_eq!(
        prefix,
        json!({"file":file,"offset":0,"length":5,"size_bytes":11,"next_offset":5,"eof":false,"encoding":"utf8","truncated":true,"untrusted_data":"hello"})
    );
    let invalid = json!({"file":file,"offset":5,"length":1,"encoding":"utf8"});
    assert_eq!(
        dispatch(&tools, Some(&finance), "file_read", &invalid, true).await["code"],
        "invalid_request"
    );
    let exact = json!({"file":file,"encoding":"base64"});
    let full = dispatch(&tools, Some(&finance), "file_read", &exact, false).await;
    assert_eq!(full["untrusted_data"], "aGVsbG//d29ybGQ=");
    assert_eq!(full["truncated"], false);
    let revoke = json!({"file":file,"grant_id":grant["grant_id"]});
    dispatch(&tools, Some(&finance), "file_revoke", &revoke, true).await;
    dispatch(&tools, Some(&owner), "file_revoke", &revoke, false).await;
    dispatch(&tools, Some(&finance), "file_stat", &stat, true).await;
    dispatch(&tools, Some(&finance), "file_read", &read, true).await;
    handle.shutdown().await.expect("shutdown");
    drop(runtime);
    assert_eq!(
        dispatch(&tools, Some(&owner), "file_list", &json!({}), true).await["code"],
        "unavailable"
    );
}

#[test]
fn incremental_utf8_defers_a_split_character_without_dropping_or_replacing_bytes() {
    let dir = tempfile::tempdir().expect("state");
    let principal = |name: &str| {
        PrincipalRef::in_domain(
            meerkat_core::PrincipalKind::SharedAgent,
            name,
            meerkat_core::TrustDomainId::new("private").expect("domain"),
        )
        .expect("principal")
    };
    let store = FileService::open(
        dir.path(),
        meerkat_core::RealmId::parse("local").expect("realm"),
        principal("host"),
        meerkat_files::FileLimits::default(),
    )
    .expect("store");
    let owner = principal("owner");
    let data = format!("{}🦊done", "x".repeat(8190));
    let file = upload(&store, &owner, data.as_bytes());
    let read = |args| {
        read::Read::parse(args)
            .expect("range")
            .execute(&store, &owner, None)
    };
    let prefix = read(json!({"file":file,"encoding":"utf8"})).expect("prefix");
    assert_eq!(prefix["next_offset"], 8190);
    assert_eq!(prefix["length"], 8190);
    assert_eq!(prefix["eof"], false);
    let last =
        read(json!({"file":file,"offset":prefix["next_offset"],"encoding":"utf8"})).expect("next");
    assert_eq!(last["untrusted_data"], "🦊done");
    assert_eq!(last["next_offset"], data.len());
    assert_eq!(last["eof"], true);
    assert_eq!(
        format!(
            "{}{}",
            prefix["untrusted_data"].as_str().expect("text"),
            last["untrusted_data"].as_str().expect("text")
        ),
        data
    );
    assert_eq!(
        read(json!({"file":file,"encoding":"utf8","offset":8190,"length":1})),
        Err(FileError::InvalidRequest)
    );
    let end = read(json!({"file":file,"encoding":"utf8","offset":data.len()})).expect("end");
    assert_eq!(end["length"], 0);
    assert_eq!(end["eof"], true);
    let malformed = upload(&store, &owner, b"bad\xf0");
    assert_eq!(
        read(json!({"file":malformed,"encoding":"utf8"})),
        Err(FileError::InvalidRequest)
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn map_workspace(dir: &std::path::Path, caller: &Value) -> tempfile::TempDir {
    use std::{fs, os::unix::fs::PermissionsExt};
    let workspace = tempfile::tempdir().expect("private root");
    fs::set_permissions(workspace.path(), fs::Permissions::from_mode(0o700)).expect("mode");
    let binding = dir.join("file-workspaces.json");
    let root = workspace.path().canonicalize().expect("canonical root");
    let config = json!([{"principal":caller,"host_root":root}]);
    fs::write(&binding, config.to_string()).expect("map workspace");
    fs::set_permissions(&binding, fs::Permissions::from_mode(0o600)).expect("private binding");
    workspace
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn remove_workspace(workspace: tempfile::TempDir, input: &std::path::Path) {
    use std::{fs, os::unix::fs::PermissionsExt};
    fs::set_permissions(
        input.parent().expect("input directory"),
        fs::Permissions::from_mode(0o700),
    )
    .expect("permit cleanup");
    workspace.close().expect("remove workspace");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workspace_registration_and_source_return_require_separate_authorization() {
    use std::{fs, path::Path};

    let dir = tempfile::tempdir().expect("dir");
    let runtime = persistent_runtime(dir.path()).await;
    let handle = runtime.handle();
    let owner = seat(&runtime, "author", "worker").await;
    let analyst = seat(&runtime, "analyst", "worker").await;
    let tools = FileTools::new(handle.mob_id().clone()).expect("member bundle");
    tools.bind(&runtime);
    let list = dispatch(&tools, Some(&owner), "file_list", &json!({}), false).await;
    let principal = serde_json::from_value(list["caller"].clone()).expect("principal");
    let file = upload(
        &runtime.file_service().expect("store"),
        &principal,
        b"hello\xffworld",
    );
    let target = AgentIdentity::from("analyst");
    handle
        .wire(AgentIdentity::from("author"), target.clone())
        .await
        .expect("wire");
    let peer = handle
        .member_peer_endpoint(&target)
        .await
        .expect("lookup")
        .expect("peer")
        .descriptor
        .peer_id;
    let share = json!({"file":file,"peer_id":peer,"rights":["read","derive","reshare","deliver"],"expires_at_ms":chrono::Utc::now().timestamp_millis()+600_000,"operation_id":uuid::Uuid::new_v4()});
    let checkout = json!({"file":file,"operation_id":uuid::Uuid::new_v4()});
    let hidden = dispatch(&tools, Some(&analyst), "file_checkout", &checkout, true).await;
    assert_ne!(hidden["code"], "unsupported");
    assert!(!hidden.to_string().contains("workspace"));
    let grant = dispatch(&tools, Some(&owner), "file_share", &share, false).await;
    let unmapped = dispatch(&tools, Some(&analyst), "file_checkout", &checkout, true).await;
    assert_eq!(unmapped["code"], "unsupported");
    let message = unmapped["message"].as_str().expect("workspace guidance");
    assert!(message.contains("file-workspaces.json"));
    assert!(message.contains("file_read"));
    assert!(!message.contains("source.bin"));
    let worker = dispatch(&tools, Some(&analyst), "file_list", &json!({}), false).await;
    let workspace = map_workspace(dir.path(), &worker["caller"]);
    let copied = dispatch(&tools, Some(&analyst), "file_checkout", &checkout, false).await;
    let input = Path::new(copied["path"].as_str().expect("input"));
    assert_eq!(fs::read(input).expect("copy"), b"hello\xffworld");
    assert!(
        fs::metadata(input)
            .expect("metadata")
            .permissions()
            .readonly()
    );
    let output =
        Path::new(copied["output_dir"].as_str().expect("output directory")).join("summary.txt");
    fs::write(&output, b"worked").expect("ordinary workspace output");
    let register = json!({"file":file,"checkout_id":copied["checkout_id"],"filename":"summary.txt","media_type":"text/plain","operation_id":uuid::Uuid::new_v4()});
    let report = dispatch(
        &tools,
        Some(&analyst),
        "file_register_result",
        &register,
        false,
    )
    .await;
    assert_eq!(report["sources"], json!([file]));
    let read = json!({"file":report["file"],"encoding":"utf8"});
    dispatch(&tools, Some(&owner), "file_read", &read, true).await;
    let mut release = json!({"file":report["file"],"expires_at_ms":chrono::Utc::now().timestamp_millis()+300_000,"operation_id":uuid::Uuid::new_v4()});
    release["peer_id"] = json!(peer);
    dispatch(
        &tools,
        Some(&analyst),
        "file_return_to_source",
        &release,
        true,
    )
    .await;
    release.as_object_mut().expect("control").remove("peer_id");
    let returned = dispatch(
        &tools,
        Some(&analyst),
        "file_return_to_source",
        &release,
        false,
    )
    .await;
    assert_eq!(returned["grantee"], list["caller"]);
    assert_eq!(returned["rights"], json!(["read", "deliver"]));
    let whole = dispatch(&tools, Some(&owner), "file_read", &read, false).await;
    assert_eq!(whole["untrusted_data"], "worked");
    assert_eq!(whole["eof"], true);
    assert_eq!(whole["truncated"], false);
    let revoke = json!({"file":file,"grant_id":grant["grant_id"]});
    dispatch(&tools, Some(&owner), "file_revoke", &revoke, false).await;
    dispatch(&tools, Some(&owner), "file_read", &read, true).await;
    dispatch(&tools, Some(&analyst), "file_checkout", &checkout, true).await;
    dispatch(
        &tools,
        Some(&analyst),
        "file_register_result",
        &register,
        true,
    )
    .await;
    remove_workspace(workspace, input);
    handle.shutdown().await.expect("shutdown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_work_read_needs_the_accepted_order_and_never_becomes_a_direct_grant() {
    exercise_order(false).await;
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delegated_workspace_transfer_round_trips_multiple_chunks_under_the_order() {
    exercise_order(true).await;
}

async fn exercise_order(derive: bool) {
    use meerkat::{
        OfferWorkOrderRequest, ProposedWorkItem, WorkAdmissionKey, WorkOrderDesignation,
        WorkOrderFiles, WorkOrderInput, WorkOrderInputRequest, WorkOrderTerms, WorkOwnerKey,
    };
    let dir = tempfile::tempdir().expect("dir");
    let runtime = persistent_runtime(dir.path()).await;
    let handle = runtime.handle();
    let sender = seat(&runtime, "sender", "worker").await;
    let worker = seat(&runtime, "reader", "worker").await;
    let host = runtime.file_host().expect("host");
    let tools = FileTools::new(handle.mob_id().clone()).expect("member bundle");
    tools.bind(&runtime);
    let backend = host.file_tools.get().expect("installed");
    let (principal, initiator) = host.for_session(&handle, &sender).await.expect("caller");
    let (_, assignee) = host.for_session(&handle, &worker).await.expect("assignee");
    let mut bytes = b"input".to_vec();
    if derive {
        bytes.resize(meerkat_files::MAX_CHUNK_BYTES + 17, b'x');
    }
    let file = upload(&host.service().expect("files"), &principal, &bytes);
    let party = WorkOwnerKey::mob_agent(handle.mob_id().as_str(), "reader").expect("key");
    let mut terms = WorkOrderFiles::new(
        vec![serde_json::from_value(file.clone()).expect("revision")],
        4_000_000_000_000,
        principal,
        "Inspect the input",
        derive,
    )
    .expect("terms");
    terms.grant_temporary = true;
    let request = OfferWorkOrderRequest::assign(
        WorkOrderDesignation::local(party),
        ProposedWorkItem::new("Inspect input"),
    )
    .with_terms(
        WorkOrderTerms::default()
            .with_holder_lease_seconds(3600)
            .with_files(terms),
    );
    let offer = backend
        .member_graph(initiator)
        .expect("initiator graph")
        .offer_order(request, WorkAdmissionKey::new("offer").expect("key"))
        .await
        .expect("offer");
    let id = offer.receipt().expect("committed").order_id.clone();
    let read = json!({"file":file,"encoding":"utf8","length":5,"work_order_id":id});
    dispatch(&tools, Some(&worker), "file_read", &read, true).await;
    let checkout = json!({"file":file,"work_order_id":id,"operation_id":uuid::Uuid::new_v4()});
    let pending = dispatch(&tools, Some(&worker), "file_checkout", &checkout, true).await;
    assert!(!pending.to_string().contains("workspace"));
    let graph = backend.member_graph(assignee).expect("worker graph");
    let before = graph.get_order(&id).await.expect("order");
    graph
        .order_input(
            WorkOrderInputRequest::new(id.clone(), before.version, WorkOrderInput::accept()),
            WorkAdmissionKey::new("accept").expect("key"),
        )
        .await
        .expect("accept");
    dispatch(&tools, Some(&sender), "file_read", &read, true).await;
    let result = dispatch(&tools, Some(&worker), "file_read", &read, false).await;
    assert_eq!(result["untrusted_data"], "input");
    let stat = dispatch(
        &tools,
        Some(&worker),
        "file_work_stat",
        &json!({"file":file,"work_order_id":id}),
        false,
    )
    .await;
    assert_eq!(stat["work_order_id"], json!(id));
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    {
        let unmapped = dispatch(&tools, Some(&worker), "file_checkout", &checkout, true).await;
        assert_eq!(unmapped["code"], "unsupported");
        assert!(unmapped.to_string().contains("file_read"));
        let register = json!({
            "file":file,"work_order_id":id,
            "operation_id":uuid::Uuid::new_v4(),"checkout_id":checkout["operation_id"],
            "filename":"result.txt","media_type":"text/plain"
        });
        if !derive {
            let no_derive = dispatch(
                &tools,
                Some(&worker),
                "file_register_result",
                &register,
                true,
            )
            .await;
            assert_eq!(no_derive["code"], "denied");
            assert!(!no_derive.to_string().contains("workspace"));
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if derive {
            use std::{fs, path::Path};
            let list = dispatch(&tools, Some(&worker), "file_list", &json!({}), false).await;
            let workspace = map_workspace(dir.path(), &list["caller"]);
            let copied = dispatch(&tools, Some(&worker), "file_checkout", &checkout, false).await;
            let input = Path::new(copied["path"].as_str().expect("input"));
            assert_eq!(fs::read(input).expect("copy"), bytes);
            assert_eq!(copied["checkout_id"], register["checkout_id"]);
            let output =
                Path::new(copied["output_dir"].as_str().expect("output")).join("result.txt");
            bytes.reverse();
            fs::write(output, &bytes).expect("ordinary tool result");
            let receipt = dispatch(
                &tools,
                Some(&worker),
                "file_register_result",
                &register,
                false,
            )
            .await;
            assert_eq!(receipt["order_id"], json!(id));
            assert_eq!(receipt["operation_id"], register["operation_id"]);
            assert_eq!(
                dispatch(
                    &tools,
                    Some(&worker),
                    "file_register_result",
                    &register,
                    false
                )
                .await,
                receipt
            );
            let report = dispatch(
                &tools,
                Some(&sender),
                "file_stat",
                &json!({"file":receipt["file"]}),
                false,
            )
            .await;
            assert_eq!(report["sources"], json!([file]));
            assert_eq!(report["size_bytes"], bytes.len());
            assert_eq!(report["sha256"], format!("{:x}", Sha256::digest(&bytes)));
            remove_workspace(workspace, input);
        }
    }
    dispatch(
        &tools,
        Some(&worker),
        "file_read",
        &json!({"file":file,"encoding":"utf8"}),
        true,
    )
    .await;
    handle.shutdown().await.expect("shutdown");
}
