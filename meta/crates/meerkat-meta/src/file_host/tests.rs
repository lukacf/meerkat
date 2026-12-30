//! Exercise the launch path, including the same scoped service a member's
//! native WorkGraph tools receive. All bytes and principals here are invented.

#![allow(clippy::expect_used, clippy::panic)]

use super::*;
use meerkat::{
    OfferWorkOrderRequest, ProposedWorkItem, WorkAdmissionKey, WorkOrderDesignation,
    WorkOrderFiles, WorkOrderInput, WorkOrderInputRequest, WorkOrderTerms, WorkOwnerKey,
};
use meerkat_files::{FileCommand, FileReply, FileResultRequest};
use meerkat_mob::{MobDefinition, ProfileName, SpawnMemberSpec};
use sha2::{Digest, Sha256};

// The local transport reserves a participant name process-wide. Reuse
// the name on restart only inside the same fixture.
fn fixture_mob() -> String {
    format!("files-{}", uuid::Uuid::new_v4().simple())
}

async fn launch(dir: &Path, mob: &str) -> MobRuntime {
    let definition = MobDefinition::from_toml(&format!(
        r#"[mob]
id = "{mob}"
[profiles.worker]
model = "gpt-5.5"
[profiles.worker.tools]
comms = true
workgraph = true
rust_bundles = ["shared_files"]
"#
    ))
    .expect("definition");
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(dir.join("mob.sqlite3"))
            .expect("persistent mob");
    let mut spec =
        MobBootstrapSpec::persistent(definition, storage, provenance, dir.to_path_buf(), 4)
            .await
            .expect("persistent spec")
            .with_child_mob_storage(crate::ChildMobStorage::ProcessBound);
    spec.options.default_llm_client = Some(Arc::new(meerkat_client::TestClient::default()));
    Box::pin(MobRuntime::bootstrap(spec))
        .await
        .expect("launch mob")
}

async fn seat(runtime: &MobRuntime, name: &str) -> PrincipalRef {
    let member = AgentIdentity::from(name);
    runtime
        .handle()
        .ensure_member(SpawnMemberSpec::new(
            ProfileName::from("worker"),
            member.clone(),
        ))
        .await
        .expect("seat member");
    let principal = runtime
        .file_member_principal(&member)
        .await
        .expect("member principal");
    let handle = runtime.handle();
    let session = handle
        .resolve_bridge_session_id(&member)
        .await
        .expect("member session");
    let host = runtime.file_host().expect("files");
    let (session_principal, _) = host.for_session(&handle, &session).await.expect("caller");
    assert_eq!(session_principal, principal);
    assert!(host.for_session(&handle, &SessionId::new()).await.is_err());
    assert_eq!(
        runtime
            .file_member_for_principal(&principal)
            .await
            .expect("resolve"),
        member
    );
    principal
}

async fn as_member(runtime: &MobRuntime, name: &str) -> WorkGraphService {
    let handle = runtime.handle();
    let host = runtime.file_host().expect("file host");
    let actor = host
        .member_actor(&handle, &AgentIdentity::from(name))
        .await
        .expect("member actor");
    let graph = runtime.workgraph_service().expect("graph");
    meerkat_mob::mob_scoped_workgraph_service(&graph, handle.mob_id())
        .expect("scoped")
        .expect("enabled")
        .bound_to(actor)
        .with_order_host_facts(Arc::new(handle.work_order_host_facts()))
}

fn upload(files: &FileService, actor: &PrincipalRef) -> FileRevision {
    upload_bytes(files, actor, b"opaque\0raw\xfe\xff")
}

fn upload_bytes(files: &FileService, actor: &PrincipalRef, bytes: &[u8]) -> FileRevision {
    let size_bytes = bytes.len() as u64;
    let FileReply::Upload(mut upload) = files
        .command(
            actor,
            FileCommand::Begin {
                operation_id: uuid::Uuid::new_v4().to_string(),
                filename: "sample.bin".to_owned(),
                media_type: "application/octet-stream".to_owned(),
                size_bytes,
                expected_head: None,
                expires_at_ms: None,
            },
        )
        .expect("begin")
    else {
        panic!("upload expected")
    };
    for chunk in bytes.chunks(files.limits().max_chunk_bytes as usize) {
        upload = files
            .append(
                actor,
                &upload.upload_id,
                upload.attempt,
                upload.offset,
                chunk,
            )
            .expect("append bounded chunk");
    }
    let FileReply::Version(version) = files
        .command(
            actor,
            FileCommand::Finalize {
                upload_id: upload.upload_id,
                attempt: upload.attempt,
                size_bytes,
                sha256: format!("{:x}", Sha256::digest(bytes)),
            },
        )
        .expect("finalize")
    else {
        panic!("revision expected")
    };
    version.file
}

#[test]
fn no_ephemeral_fallback_and_no_authority_from_another_mob_or_seat() {
    const MOB: &str = "shared-files";
    let dir = tempfile::tempdir().expect("dir");
    let incarnation = MobIncarnationId::mint();
    let scratch = MetaStorageLayout::declared_ephemeral(dir.path().to_owned());
    assert!(Binding::new(&scratch, MOB, incarnation).is_none());
    let layout = MetaStorageLayout::with_injected_roots(dir.path().to_owned(), None);
    let binding = Binding::new(&layout, MOB, incarnation).expect("durable layout");
    let replacement = Binding::new(&layout, MOB, MobIncarnationId::mint()).expect("new launch");
    assert_ne!(binding.root, replacement.root);
    assert_ne!(binding.directory, replacement.directory);
    assert!(!binding.directory.exists(), "binding never creates a store");
    let party = |mob: &str, generation| {
        WorkOrderParty::mob_member(
            WorkOwnerKey::mob_agent(mob, "finance").expect("owner"),
            WorkMemberSeat::new(incarnation, generation),
        )
        .expect("pinned party")
    };
    let original = binding.principal(&party(MOB, 1)).expect("member");
    assert_ne!(
        original,
        binding.principal(&party(MOB, 2)).expect("replacement")
    );
    assert!(binding.principal(&party("other", 1)).is_err());
    assert!(replacement.principal(&party(MOB, 1)).is_err());
}

#[tokio::test]
async fn moving_a_members_session_keeps_its_principal_but_retires_the_old_caller() {
    let dir = tempfile::tempdir().expect("dir");
    let mob = fixture_mob();
    let runtime = launch(dir.path(), &mob).await;
    let principal = seat(&runtime, "finance").await;
    let handle = runtime.handle();
    let host = runtime.file_host().expect("host");
    let member = AgentIdentity::from("finance");
    let old = handle
        .resolve_bridge_session_id(&member)
        .await
        .expect("original");
    let replacement = SessionId::new();
    handle
        .rebind_member_session_for_test(&member, replacement.clone())
        .await
        .expect("rebind");
    assert!(host.for_session(&handle, &old).await.is_err());
    assert_eq!(
        host.for_session(&handle, &replacement)
            .await
            .expect("replacement")
            .0,
        principal
    );
    handle
        .rebind_member_session_for_test(&member, old)
        .await
        .expect("restore session");
    handle.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn a_restored_launch_reopens_one_store_and_a_recreated_seat_has_no_access() {
    let dir = tempfile::tempdir().expect("dir");
    let mob = fixture_mob();
    let (principal, revision) = {
        let runtime = launch(dir.path(), &mob).await;
        assert!(runtime.files_configured());
        // A bare wrapper of that exact handle has no claim on its state
        // directory. Only a clone of the real launch shares the binding.
        let adopted = MobRuntime::from_handle(runtime.handle().observer());
        assert!(!adopted.files_configured());
        assert!(adopted.file_service().is_err());
        drop(adopted);
        let principal = seat(&runtime, "finance").await;
        let files = runtime.file_service().expect("launch files");
        assert!(Arc::ptr_eq(
            &files,
            &runtime.observer().file_service().expect("observer")
        ));
        let revision = upload(&files, &principal);
        runtime.handle().shutdown().await.expect("shutdown");
        (principal, revision)
    };
    let runtime = launch(dir.path(), &mob).await;
    let files = runtime.file_service().expect("reopened");
    let finance = AgentIdentity::from("finance");
    assert_eq!(
        runtime
            .file_member_principal(&finance)
            .await
            .expect("restored"),
        principal
    );
    assert!(files.stat(&principal, &revision).is_ok());
    runtime.handle().retire(finance).await.expect("retire");
    let next = seat(&runtime, "finance").await;
    assert_ne!(principal, next);
    assert!(runtime.file_member_for_principal(&principal).await.is_err());
    assert!(files.stat(&next, &revision).is_err());
    runtime.handle().shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn revoking_the_scoped_grant_prevents_reactivation_after_a_restart() {
    grant_lifetime(true).await;
}

#[tokio::test]
async fn revoking_a_direct_share_never_silently_issues_a_temporary_replacement() {
    grant_lifetime(false).await;
}

async fn grant_lifetime(temporary: bool) {
    let dir = tempfile::tempdir().expect("dir");
    let mob = fixture_mob();
    let key = |s: &str| WorkAdmissionKey::new(s).expect("key");
    let (order_id, revision, initiator, holder) = {
        let runtime = launch(dir.path(), &mob).await;
        let initiator = seat(&runtime, "personal").await;
        let holder = seat(&runtime, "finance").await;
        let files = runtime.file_service().expect("service");
        let revision = upload(&files, &initiator);
        let personal = as_member(&runtime, "personal").await;
        let finance = as_member(&runtime, "finance").await;
        let offer = |return_to: PrincipalRef| {
            assignment(
                &mob,
                std::slice::from_ref(&revision),
                return_to,
                temporary,
                false,
            )
        };
        assert!(
            personal
                .offer_order(
                    assignment(
                        &mob,
                        std::slice::from_ref(&revision),
                        initiator.clone(),
                        false,
                        false
                    ),
                    key("offer")
                )
                .await
                .is_err()
        );
        if !temporary {
            files
                .command(
                    &initiator,
                    FileCommand::Share {
                        file: revision.clone(),
                        grantee: holder.clone(),
                        rights: vec![FileRight::Read],
                        expires_at_ms: 4_000_000_000_000,
                        operation_id: uuid::Uuid::new_v4().to_string(),
                    },
                )
                .expect("direct grant");
            crate::peer_files::tests::assert_local_peer_access(&runtime, &revision)
                .await
                .expect("the direct grant allows a local peer to read the revision");
        }
        assert!(
            personal
                .offer_order(offer(holder.clone()), key("offer"))
                .await
                .is_err()
        );
        let offered = personal
            .offer_order(offer(initiator.clone()), key("offer"))
            .await
            .expect("offer");
        let id = offered.receipt().expect("committed").order_id.clone();
        let before = finance.get_order(&id).await.expect("offer read");
        assert!(before.terms.files.is_none());
        assert_eq!(files.stat(&holder, &revision).is_err(), temporary);
        finance
            .order_input(
                WorkOrderInputRequest::new(id.clone(), before.version, WorkOrderInput::accept()),
                key("accept"),
            )
            .await
            .expect("accepted");
        assert!(
            finance
                .get_order(&id)
                .await
                .expect("accepted read")
                .terms
                .files
                .is_some()
        );
        assert_eq!(files.stat(&holder, &revision).is_err(), temporary);
        runtime.handle().shutdown().await.expect("shutdown");
        (id, revision, initiator, holder)
    };
    let runtime = launch(dir.path(), &mob).await;
    let host = runtime.file_host().expect("restored host");
    let finance = as_member(&runtime, "finance").await;
    let personal = as_member(&runtime, "personal").await;
    let files = runtime.file_service().expect("files");
    let read = |service: &FileService, work: &FileWork<'_>| {
        service.command_with_work(
            work.holder,
            FileCommand::Stat {
                file: work.inputs[0].clone(),
            },
            work,
        )
    };
    assert!(
        host.with_file_work(&personal, &order_id, read)
            .await
            .is_err()
    );
    assert!(
        host.with_file_work(&finance, &order_id, |service, work| {
            service.command_with_work(work.holder, FileCommand::Usage {}, work)
        })
        .await
        .is_err()
    );
    let inventory = files
        .command(
            &initiator,
            FileCommand::Grants {
                file: revision.clone(),
            },
        )
        .expect("query");
    assert!(
        matches!(inventory, FileReply::Grants{grants} if grants.len()==usize::from(!temporary))
    );
    let reply = host
        .with_file_work(&finance, &order_id, read)
        .await
        .expect("authorized holder");
    assert!(
        matches!(reply, FileReply::Version(version) if version.file==revision && version.rights==[FileRight::Read])
    );
    let chunk = host
        .with_file_work(&finance, &order_id, |service, work| {
            assert!(
                work.holder_lease_expires_at_ms
                    .is_some_and(|lease| lease < work.expires_at_ms)
            );
            service.read_range_for_work(work, &work.inputs[0], 6, 4)
        })
        .await
        .expect("bounded read");
    assert_eq!(chunk, b"\0raw");
    assert_eq!(
        files.stat(&holder, &revision).is_err(),
        temporary,
        "work grants never become general grants"
    );
    let FileReply::Grants { grants } = files
        .command(
            &initiator,
            FileCommand::Grants {
                file: revision.clone(),
            },
        )
        .expect("grants")
    else {
        panic!("grant list expected")
    };
    assert_eq!(grants.len(), 1);
    let grant = grants.into_iter().next().expect("one grant");
    assert_eq!(grant.grantee, holder);
    assert_eq!(
        grant.scoped_order_id.as_deref(),
        temporary.then_some(order_id.as_str())
    );
    files
        .command(
            &initiator,
            FileCommand::Revoke {
                file: revision,
                grant_id: grant.grant_id,
            },
        )
        .expect("revoke");
    assert!(
        host.with_file_work(&finance, &order_id, read)
            .await
            .is_err()
    );
    assert!(
        finance
            .get_order(&order_id)
            .await
            .expect("withheld")
            .terms
            .files
            .is_none()
    );
    runtime.handle().shutdown().await.expect("shutdown");
}

fn assignment(
    mob: &str,
    inputs: &[FileRevision],
    return_to: PrincipalRef,
    grant_temporary: bool,
    report: bool,
) -> OfferWorkOrderRequest {
    let mut binding = WorkOrderFiles::new(
        inputs.to_vec(),
        4_000_000_000_000,
        return_to,
        "Inspect a synthetic file",
        report,
    )
    .expect("terms");
    binding.grant_temporary = grant_temporary;
    OfferWorkOrderRequest::assign(
        WorkOrderDesignation::local(WorkOwnerKey::mob_agent(mob, "finance").expect("owner")),
        ProposedWorkItem::new("Inspect pinned file"),
    )
    .with_terms(
        WorkOrderTerms::default()
            .with_holder_lease_seconds(3600)
            .with_files(binding),
    )
}

#[tokio::test]
async fn a_closed_assignment_requires_a_committed_report_and_ends_holder_access() {
    use meerkat::{AddEvidenceRequest, WorkEvidenceRef, WorkOrderEvidenceRef, WorkOrderFileResult};
    use uuid::Uuid;
    let dir = tempfile::tempdir().expect("dir");
    let mob = fixture_mob();
    let key = |s: &str| WorkAdmissionKey::new(s).expect("key");
    // Bytes provided by a downstream worker. Meerkat records provenance
    // and validates the registration without interpreting the format.
    const OUTPUT: &[u8] = b"worker result\0\xf7";
    let operation = Uuid::new_v4();
    let (initiator, holder, inputs, id, report) = {
        let runtime = launch(dir.path(), &mob).await;
        let initiator = seat(&runtime, "personal").await;
        let holder = seat(&runtime, "finance").await;
        let files = runtime.file_service().expect("files");
        let inputs = [upload(&files, &initiator), upload(&files, &initiator)];
        assert_ne!(
            inputs[0], inputs[1],
            "identical bytes remain independent inputs"
        );
        let personal = as_member(&runtime, "personal").await;
        let finance = as_member(&runtime, "finance").await;
        let offered = personal
            .offer_order(
                assignment(&mob, &inputs, initiator.clone(), true, true),
                key("binary-offer"),
            )
            .await
            .expect("offer report work");
        let id = offered.receipt().expect("committed").order_id.clone();
        let before = finance.get_order(&id).await.expect("offered");
        finance
            .order_input(
                WorkOrderInputRequest::new(id.clone(), before.version, WorkOrderInput::accept()),
                key("binary-accept"),
            )
            .await
            .expect("accept");
        let host = runtime.file_host().expect("host");
        let result = FileResultRequest {
            file: inputs[0].clone(),
            operation_id: operation.to_string(),
            filename: "checked.bin".into(),
            media_type: "application/octet-stream".into(),
            size_bytes: OUTPUT.len() as u64,
            sha256: format!("{:x}", Sha256::digest(OUTPUT)),
        };
        let pending = host
            .with_file_work(&finance, &id, move |service, work| {
                service.begin_result(work.holder, Some(work), result)
            })
            .await
            .expect("start registration");
        let staged = host
            .with_file_work(&finance, &id, move |service, work| {
                service.append_result(work.holder, Some(work), pending, OUTPUT)
            })
            .await
            .expect("stage bounded output");
        let verified = files
            .verify_pending_result(staged)
            .expect("verify outside WorkGraph");
        let FileReply::WorkResult { file: report, .. } = host
            .with_file_work(&finance, &id, move |service, work| {
                service.publish_result(work.holder, Some(work), verified)
            })
            .await
            .expect("publish registered result")
        else {
            panic!("registered result expected")
        };
        runtime.handle().shutdown().await.expect("shutdown");
        (initiator, holder, inputs, id, report)
    };
    // Recover after registration and before the graph commits completion.
    let runtime = launch(dir.path(), &mob).await;
    let files = runtime.file_service().expect("files");
    let finance = as_member(&runtime, "finance").await;
    let personal = as_member(&runtime, "personal").await;
    assert!(
        files
            .verify_result(&initiator, &report, &inputs[..1], operation, id.as_str())
            .is_err(),
        "an output tied to both inputs is not evidence for one alone"
    );
    let held = finance.get_order(&id).await.expect("accepted");
    let item_id = held.subject.item_id().expect("assigned").clone();
    let item = finance
        .get(None, None, item_id.clone())
        .await
        .expect("subject");
    finance
        .add_evidence_idempotent(AddEvidenceRequest {
            id: item_id,
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            evidence: WorkEvidenceRef::new("report", "ev-1"),
        })
        .await
        .expect("registered evidence");
    let complete = |registration| {
        finance.order_input(
            WorkOrderInputRequest::new(
                id.clone(),
                held.version,
                WorkOrderInput::complete_with_file(
                    vec![WorkOrderEvidenceRef::item("ev-1")],
                    None,
                    WorkOrderFileResult::new(report.clone(), "ev-1", registration),
                ),
            ),
            key("binary-complete"),
        )
    };
    assert!(
        complete(Uuid::new_v4()).await.is_err(),
        "a different registration must not close this work"
    );
    let done = complete(operation).await.expect("close");
    assert_eq!(
        done.receipt(),
        complete(operation).await.expect("replay").receipt()
    );
    assert!(finance.current_file_order(&id).await.is_err());
    assert!(
        inputs
            .iter()
            .all(|revision| files.stat(&holder, revision).is_err())
    );
    let closed = personal.get_order(&id).await.expect("initiator");
    assert_eq!(
        closed
            .closure
            .expect("closed")
            .file_result
            .expect("result")
            .file,
        report
    );
    let view = files
        .stat(&initiator, &report)
        .expect("independent return access");
    assert_eq!(view.sources, inputs);
    let bytes = files
        .read_range(&initiator, &report, 0, view.size_bytes)
        .expect("report bytes");
    assert_eq!(bytes, OUTPUT);
    runtime.handle().shutdown().await.expect("shutdown");
}

/// A stalled workspace writer may not keep the graph or either seat
/// locked. Only the holder can cancel an already accepted assignment.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn cancelling_accepted_work_while_checkout_is_stalled_stops_the_next_chunk() {
    use meerkat::WorkOrderCloseOutcome;
    use std::time::Duration;

    let dir = tempfile::tempdir().expect("dir");
    let mob = fixture_mob();
    let destination = tempfile::tempdir().expect("workspace");
    let runtime = launch(dir.path(), &mob).await;
    let initiator = seat(&runtime, "personal").await;
    let holder = seat(&runtime, "finance").await;
    let host = runtime.file_host().expect("host");
    let workspace = destination.path().canonicalize().expect("private root");
    let policy = serde_json::json!([{"principal":holder,"host_root":workspace}]);
    std::fs::write(
        host.workspace_policy(),
        serde_json::to_vec(&policy).expect("policy"),
    )
    .expect("write host policy");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            host.workspace_policy(),
            std::fs::Permissions::from_mode(0o600),
        )
        .expect("private policy");
        std::fs::set_permissions(&workspace, std::fs::Permissions::from_mode(0o700))
            .expect("private workspace");
    }
    let files = runtime.file_service().expect("files");
    let bytes = vec![0xa5; files.limits().max_chunk_bytes as usize + 11];
    let revision = upload_bytes(&files, &initiator, &bytes);
    let personal = as_member(&runtime, "personal").await;
    let finance = as_member(&runtime, "finance").await;
    let key = |s: &str| WorkAdmissionKey::new(s).expect("key");
    let offered = personal
        .offer_order(
            assignment(
                &mob,
                std::slice::from_ref(&revision),
                initiator,
                true,
                false,
            ),
            key("slow-offer"),
        )
        .await
        .expect("offer");
    let id = offered.receipt().expect("order").order_id.clone();
    let before = finance.get_order(&id).await.expect("offer read");
    finance
        .order_input(
            WorkOrderInputRequest::new(id.clone(), before.version, WorkOrderInput::accept()),
            key("slow-accept"),
        )
        .await
        .expect("accept");

    let (reached, first_chunk) = tokio::sync::oneshot::channel();
    let (resume, stalled) = std::sync::mpsc::channel();
    let checkout = crate::file_workspace::Checkout {
        file: revision,
        operation_id: uuid::Uuid::new_v4().to_string(),
    };
    let copy = tokio::spawn(checkout.execute_for_work_test(
        files,
        holder,
        host.clone(),
        finance.clone(),
        id.clone(),
        move || {
            if reached.send(()).is_ok() {
                let _ = stalled.recv_timeout(Duration::from_mins(1));
            }
        },
    ));
    // A timeout is a failure. The channel hand-off, not a sleep, puts the
    // cancellation between the first and second authorized ranges.
    let cancellation = tokio::time::timeout(Duration::from_secs(20), async {
        first_chunk.await.expect("first chunk staged");
        let held = finance.get_order(&id).await.expect("read during transfer");
        finance
            .order_input(
                WorkOrderInputRequest::new(
                    id.clone(),
                    held.version,
                    WorkOrderInput::close(WorkOrderCloseOutcome::Cancelled, vec![]),
                ),
                key("call-off"),
            )
            .await
            .expect("cancel during transfer")
    })
    .await;
    let _ = resume.send(());
    let outcome = copy.await.expect("checkout task");
    assert!(
        cancellation
            .expect("stalled writer held the graph lock")
            .receipt()
            .is_some()
    );
    assert!(matches!(outcome, Err(FileHostError::Denied)), "{outcome:?}");
    assert!(
        std::fs::read_dir(&workspace)
            .expect("workspace")
            .next()
            .is_none(),
        "the interrupted workspace must contain neither output nor partial bytes"
    );
    assert!(
        host.with_file_work(&finance, &id, |service, work| {
            service.read_range_for_work(work, &work.inputs[0], 0, 1)
        })
        .await
        .is_err()
    );
    runtime.handle().shutdown().await.expect("shutdown");
}
