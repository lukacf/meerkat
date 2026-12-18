//! Exercise the optional library through its public entry points. No
//! command-line parsing, operator service, browser or provider is involved.
use super::{HostAuthService, PROJECT, TokenStoreBackend};
use meerkat_connect::portable::{
    local::{DeclarationError, LocalDeployment, ReviewedFile, Start, sole_destination_pin},
    selection::{ContentDigest, SelectionError, TeamSelection, TeamSelector},
};
use meerkat_mobkit::UnifiedRuntime;
use std::{num::NonZeroU64, path::Path, sync::Arc};

// The supervisor registry is shared within the process. Use a dedicated
// project per concurrent host, just as separate production teams would.
const HTTP_PROJECT: &str = "persistent-http";
const LOCAL_PROJECT: &str = "persistent-local";

fn fixture(source: &[u8], project: &str) -> Vec<u8> {
    std::str::from_utf8(source)
        .unwrap()
        .replace(PROJECT, project)
        .into_bytes()
}

const TEAM: &[u8] = include_bytes!("../fixtures/portable/team.json");
const BASE: &[u8] = include_bytes!("../../examples/portable_team/launch-brief.history.json");
const ADD: &[u8] = include_bytes!("../../examples/portable_team/launch-brief.github.json");

fn auth() -> meerkat_connect::portable::local::Result<Arc<dyn meerkat_mcp::McpAuthResolver>> {
    let owner = HostAuthService::new(
        TokenStoreBackend::Ephemeral.open_with_refresh_authority()?,
        meerkat_runtime::MeerkatMachine::ephemeral().provider_auth_runtime_authority(),
    )
    .with_mcp_realm(meerkat_core::mob_realm_id(HTTP_PROJECT)?);
    Ok(Arc::new(owner.mcp_oauth_authority()?))
}

#[tokio::test]
async fn guided_reopen_requires_one_previously_selected_destination_for_this_team() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("host");
    let project = "persistent-guided";
    let design = fixture(TEAM, project);
    let team = ContentDigest::of_bytes(&design);
    let history = fixture(BASE, project);
    let base = ContentDigest::of_bytes(&history);
    let select = async |bytes: &[u8]| {
        let pin = ContentDigest::of_bytes(bytes);
        let inputs = LocalDeployment::new(
            project,
            ReviewedFile::new(&design, &team).unwrap(),
            Some(ReviewedFile::new(bytes, &pin).unwrap()),
            [],
            |_, _| true,
        )
        .unwrap();
        Box::pin(inputs.prepare(&root, Start::Open, |_| panic!("unexpected account setup")))
            .await
            .unwrap();
    };
    assert!(sole_destination_pin(&root, project, &team).await.is_err());
    assert!(!root.exists());
    select(&history).await;
    assert_eq!(
        sole_destination_pin(&root, project, &team).await.unwrap(),
        base
    );
    assert!(sole_destination_pin(&root, project, &base).await.is_err());
    assert!(sole_destination_pin(&root, "another", &team).await.is_err());
    select(&[history.as_slice(), b" "].concat()).await;
    assert!(sole_destination_pin(&root, project, &team).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_library_claim_precedes_persistent_resolver_and_survives_build() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("host");
    let data = [TEAM, BASE, ADD].map(|s| fixture(s, HTTP_PROJECT));
    let [design, history, read] = data.each_ref().map(Vec::as_slice);
    let [team, base, add] = [design, history, read].map(ContentDigest::of_bytes);
    assert!(ReviewedFile::new(history, &add).is_err());
    let input = || {
        LocalDeployment::new(
            HTTP_PROJECT,
            ReviewedFile::new(design, &team).unwrap(),
            Some(ReviewedFile::new(history, &base).unwrap()),
            [ReviewedFile::new(read, &add).unwrap()],
            |_, _| true,
        )
        .unwrap()
    };
    let mut paths = Vec::new();
    assert!(input().open_selection_store(&root).is_err());
    assert!(!root.exists());
    let first = Box::pin(input().prepare(&root, Start::Open, |dir| {
        paths.push(dir.map(Path::to_path_buf));
        auth()
    }))
    .await
    .unwrap();
    assert_eq!(paths.len(), 2);
    assert!(paths[0].is_none());
    let path = paths[1].as_ref().unwrap();
    assert_eq!(
        path,
        &root
            .canonicalize()
            .unwrap()
            .join(ContentDigest::of_bytes(HTTP_PROJECT.as_bytes()).as_str())
            .join(base.as_str())
            .join(first.selection.generation.to_string())
    );
    assert_eq!(first.prepared.optional_reads.len(), 1);
    assert!(first.update.is_none());

    let denied = async || {
        let mut calls = 0;
        let result = Box::pin(input().prepare(&root, Start::Open, |state| {
            assert!(
                state.is_none(),
                "contending startup opened persistent accounts"
            );
            calls += 1;
            auth()
        }))
        .await;
        assert!(result.is_err());
        assert_eq!(calls, 1);
    };
    denied().await;
    let runtime = Box::pin(first.prepared.builder.build()).await.unwrap();
    denied().await;
    assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
    drop(runtime);

    let resumed = Box::pin(input().prepare(&root, Start::Open, |_| auth()))
        .await
        .unwrap();
    assert_eq!(resumed.selection, first.selection);
    assert!(resumed.update.is_none());
    // A standard Meta builder competes for the same directory.
    let other = UnifiedRuntime::builder()
        .persistent_state(path)
        .continuity_from_state_dir(path)
        .await;
    assert!(other.is_err());
    drop(resumed);
    assert!(
        UnifiedRuntime::builder()
            .persistent_state(path)
            .continuity_from_state_dir(path)
            .await
            .is_ok()
    );

    // Emulate a concurrent operator changing the selection while the
    // host is opening its persistent resolver. A generation claim alone
    // cannot protect the parent selector.
    let store = input().open_selection_store(&root).unwrap();
    let selector = TeamSelector::new(&store, "local", HTTP_PROJECT).unwrap();
    assert_eq!(selector.current().await.unwrap().unwrap(), first.selection);
    let other = [design, b"\n"].concat();
    let other_digest = ContentDigest::of_bytes(&other);
    let result = Box::pin(input().prepare(&root, Start::Open, |state| {
        if state.is_some() {
            tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(selector.activate(
                    Some(first.selection.revision),
                    &other_digest,
                    &other,
                    async |_| true,
                ))
            })?;
        }
        auth()
    }))
    .await;
    let error = result.err().expect("a superseded selection must not start");
    assert!(matches!(
        error.downcast_ref::<SelectionError>(),
        Some(SelectionError::Conflict)
    ));
    assert_eq!(
        selector.current().await.unwrap().unwrap().active,
        other_digest
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_an_explicit_declaration_changes_a_persistent_definition() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("host");
    let decision =
        include_bytes!("../../examples/portable_team/launch-brief.decision.json").as_slice();
    let data = [TEAM, BASE, decision].map(|s| fixture(s, LOCAL_PROJECT));
    let [design, history, read] = data.each_ref().map(Vec::as_slice);
    let [team, base, add] = [design, history, read].map(ContentDigest::of_bytes);
    let deployment = |extra: bool| {
        LocalDeployment::new(
            LOCAL_PROJECT,
            ReviewedFile::new(design, &team).unwrap(),
            Some(ReviewedFile::new(history, &base).unwrap()),
            extra.then(|| ReviewedFile::new(read, &add).unwrap()),
            |_, _| true,
        )
        .unwrap()
    };
    fn never(
        _: Option<&Path>,
    ) -> meerkat_connect::portable::local::Result<Arc<dyn meerkat_mcp::McpAuthResolver>> {
        panic!("snapshot-only teams need no MCP account service")
    }
    let first = Box::pin(deployment(false).prepare(&root, Start::Open, never))
        .await
        .unwrap();
    assert_eq!(first.prepared.unconfigured_reads.len(), 1);
    let runtime = Box::pin(first.prepared.builder.build()).await.unwrap();
    assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
    drop(runtime);
    let selection = first.selection;
    let proposed = Box::pin(deployment(true).prepare(&root, Start::Open, never))
        .await
        .err()
        .unwrap();
    assert!(matches!(
        proposed.downcast_ref::<DeclarationError>(),
        Some(DeclarationError::Review { epoch: 1, .. })
    ));
    let changed = TeamSelection {
        revision: selection.revision + 1,
        ..selection.clone()
    };
    let stale = Box::pin(deployment(true).prepare(
        &root,
        Start::Append {
            epoch: NonZeroU64::MIN,
            expected: Some(&changed),
        },
        never,
    ))
    .await
    .err()
    .unwrap();
    assert!(matches!(
        stale.downcast_ref::<SelectionError>(),
        Some(SelectionError::Conflict)
    ));
    let apply = Start::Append {
        epoch: NonZeroU64::MIN,
        expected: Some(&selection),
    };
    let next = Box::pin(deployment(true).prepare(&root, apply, never))
        .await
        .unwrap();
    assert_eq!(next.selection, selection);
    let receipt = next.update.unwrap();
    assert_eq!(
        (receipt.previous_revision, receipt.committed_revision),
        (1, 2)
    );
    let runtime = Box::pin(next.prepared.builder.build()).await.unwrap();
    assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
    drop(runtime);
    assert!(
        Box::pin(deployment(false).prepare(&root, Start::Open, never))
            .await
            .is_err()
    );
    let current = Box::pin(deployment(true).prepare(&root, Start::Open, never))
        .await
        .unwrap();
    assert!(current.update.is_none());
    assert_eq!(current.prepared.optional_reads.len(), 1);
}
