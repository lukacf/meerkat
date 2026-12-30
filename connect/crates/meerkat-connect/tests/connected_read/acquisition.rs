//! The provisioning worker exits before the original agent receives access.
//! Search is scripted and the archive comes exclusively from a local mirror.
use super::*;
use crate::provision_host::{generate, node};
use meerkat_connect::provisioning::{
    acquisition::{
        AcquisitionError, Installation, PreparedArtifactEvidence, ReviewedBundle, Selection,
    },
    live::{AttachError, LiveSession},
    recipe::Recipe,
};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::Command,
};
use toolkit_package::canonical_json;

const WORKER: &str = "CONNECT_TEST_ACQUISITION_WORKER";
const MIRROR: &str = "slack/artifact.mcpb";

fn stage_in_worker(root: &Path) {
    let (bytes, pin, proposal, node): (Vec<u8>, ContentDigest, Proposal, PathBuf) =
        serde_json::from_slice(&fs::read(root.join("review")).unwrap()).unwrap();
    let bundle = ReviewedBundle::from_review(&bytes, &pin, &proposal).unwrap();
    let installed = bundle
        .stage(
            fs::File::open(root.join(MIRROR)).unwrap(),
            &root.join("slot"),
            &node,
        )
        .unwrap();
    let retained = (installed.offer().id(), installed.staged().evidence());
    fs::write(
        root.join("retained"),
        serde_json::to_vec(&retained).unwrap(),
    )
    .unwrap();
}

fn acquire(root: &Path, proposal: &Proposal) -> (Connector, (Installation, String)) {
    generate(root);
    let (node, version) = node();
    // The host supplies its own recipe from known fixture sources. No search
    // response or agent argument selects the executable, URL, schema or effect.
    let schema = json!({
        "type":"object", "properties":{"channel":{"type":"string","enum":["#launch"]}},
        "required":["channel"], "additionalProperties":false
    });
    let selection = Selection {
        proposal: proposal.clone(),
        recipe: Recipe {
            publisher: Id::new("fixture").unwrap(),
            name: Id::new("slack").unwrap(),
            version: "1.0.0".into(),
            description: "Read messages from the Slack fixture".into(),
            license: "fixture-only".into(),
            source: SOURCE.into(),
            archive_url: "https://example.org/slack/releases/slack.mcpb".into(),
            archive_digest: ContentDigest::of_bytes(&fs::read(root.join(MIRROR)).unwrap()),
            entrypoint: "server.mjs".into(),
            arguments: vec![],
            configuration: Default::default(),
            operation: Id::new("channel_history").unwrap(),
            schema_digest: ContentDigest::of_bytes(&canonical_json(&schema).unwrap()),
            effect: DeclaredEffect::Read,
            tool: HISTORY.into(),
            duration_ms: 600_000,
        },
    };
    let bytes = canonical_json(&selection).unwrap();
    let pin = ContentDigest::of_bytes(&bytes);
    assert!(matches!(
        ReviewedBundle::from_review(
            &bytes,
            &ContentDigest::of_bytes(b"another review"),
            proposal
        ),
        Err(AcquisitionError::Pin)
    ));
    let mut substituted = serde_json::to_value(&selection).unwrap();
    substituted["recipe"]["operation"] = json!("post_message");
    let replacement = canonical_json(&substituted).unwrap();
    assert!(matches!(
        ReviewedBundle::from_review(
            &replacement,
            &ContentDigest::of_bytes(&replacement),
            proposal
        ),
        Err(AcquisitionError::Proposal)
    ));
    let mut other = proposal.clone();
    other.rationale = "Another request for the same tool".into();
    assert!(matches!(
        ReviewedBundle::from_review(&bytes, &pin, &other),
        Err(AcquisitionError::Proposal)
    ));
    let slot = root.join("slot");
    fs::DirBuilder::new().mode(0o700).create(&slot).unwrap();
    fs::write(
        root.join("review"),
        serde_json::to_vec(&(&bytes, &pin, proposal, &node)).unwrap(),
    )
    .unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "research_offer::acquisition::original_agent_uses_recovered_connector",
            "--nocapture",
        ])
        .env_clear()
        .env(WORKER, root)
        .status()
        .unwrap();
    assert!(status.success());

    // No process-local installation, open file or mirror can survive recovery.
    fs::remove_file(root.join(MIRROR)).unwrap();
    let (id, evidence): (ContentDigest, PreparedArtifactEvidence) =
        serde_json::from_slice(&fs::read(root.join("retained")).unwrap()).unwrap();
    // Even an independently reviewed second selection cannot reuse the
    // first installation's evidence for different policy terms.
    let mut altered = selection;
    altered.recipe.duration_ms += 1;
    let replacement = canonical_json(&altered).unwrap();
    assert!(matches!(
        ReviewedBundle::from_review(
            &replacement,
            &ContentDigest::of_bytes(&replacement),
            proposal
        )
        .unwrap()
        .reopen(&slot, &node, &evidence),
        Err(AcquisitionError::Stage(_))
    ));
    let installation = ReviewedBundle::from_review(&bytes, &pin, proposal)
        .unwrap()
        .reopen(&slot, &node, &evidence)
        .unwrap();
    assert_eq!(installation.offer().id(), id);
    (installation.offer().clone(), (installation, version))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn original_agent_uses_recovered_connector() {
    if let Some(root) = std::env::var_os(WORKER) {
        stage_in_worker(Path::new(&root));
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::open(root.path(), SessionId::new()).await;
    let (mut agent, router, held, (installation, version)) =
        research_and_request(&fixture, |proposal| {
            tokio::task::block_in_place(|| acquire(root.path(), proposal))
        })
        .await;
    let session = || LiveSession {
        machine: &fixture.machine,
        bindings: &fixture.bindings,
        router: &router,
        catalog: || agent.tool_catalog_view(),
    };
    assert!(matches!(
        installation.attach(session(), &held, &version).await,
        Err(AttachError::Grant)
    ));
    assert!(router.active_server_names().await.is_empty());
    fixture.issue(&held).await;
    installation
        .attach(session(), &held, &version)
        .await
        .unwrap();
    let reply = turn(&mut agent, "Read the messages in #launch.").await;
    assert_eq!(agent.session().id(), fixture.bindings.session_id());
    assert_eq!(
        serde_json::from_str::<Value>(&reply).unwrap(),
        json!({"channel":"#launch","messages":[{"text":"12"},{"text":"18"},{"text":"24"}]})
    );
    fixture.revoke(&held).await;
    router.shutdown().await;
}
