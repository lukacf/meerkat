//! Rows of the directory a host keeps for a mob it created beside its
//! launch mob ([`crate::hosted_mob_state`]) and of its one release.
//!
//! The fixture is a launch over a state directory that records its storage
//! layout, as a gateway's does. No store of this module's mobs lies in the
//! directory: each row puts files there itself, under the names of the
//! listed pieces and under a name no piece lists, and reads which of them
//! the host's release took.

#![allow(clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use meerkat_mob::MobId;
use serde_json::json;

use super::UnifiedRuntime;
use super::mob_entries::lazy_start_tests::StoredHost;
use super::mob_entries_tests::{definition, second_mob, set_of, shut_down};
use crate::hosted_mob_state::{HostedMobPiece, HostedMobState, PIECES, PieceForm};
use crate::mob_handle_runtime::MobBootstrapSpec;
use crate::mob_memory_release::MobMemoryRelease;
use crate::storage_layout::MetaStorageLayout;

/// The layout of a launch over `stored`'s state directory.
fn layout_of(stored: &StoredHost) -> MetaStorageLayout {
    MetaStorageLayout::with_injected_roots(stored.state_dir().to_path_buf(), None)
}

/// A launch over `stored`'s state directory that records its layout, with
/// what `compose` adds to its spec.
async fn launch_with(
    stored: &StoredHost,
    compose: impl FnOnce(MobBootstrapSpec) -> MobBootstrapSpec,
) -> UnifiedRuntime {
    let layout = layout_of(stored);
    stored
        .launch_composed(|spec| compose(spec.with_meta_storage_layout(layout)))
        .await
}

/// A launch over `stored`'s state directory that records its layout.
async fn launch(stored: &StoredHost) -> UnifiedRuntime {
    launch_with(stored, |spec| spec).await
}

/// The directory of the mob `id` below `stored`'s state directory, by the
/// layout's own accessor.
fn dir_of(stored: &StoredHost, id: &MobId) -> PathBuf {
    layout_of(stored)
        .hosted_mob_dir(id.as_str())
        .expect("the directory of a mob with an id")
}

/// Fill the directory of the mob `id` with one file of each listed piece (a
/// file below the directory of a piece that is one) and one file no piece
/// lists.
fn fill(stored: &StoredHost, id: &MobId) -> PathBuf {
    let dir = dir_of(stored, id);
    std::fs::create_dir_all(&dir).expect("the mob's directory");
    for piece in PIECES {
        match piece.form {
            PieceForm::Directory => {
                let path = piece.path_in(&dir);
                std::fs::create_dir_all(&path).expect("the piece's directory");
                std::fs::write(path.join("one"), b"bytes").expect("a file of the piece");
            }
            // A database lies with its log, its journal and its lock files.
            PieceForm::SqliteDatabase | PieceForm::File => {
                for path in piece.paths_in(&dir) {
                    std::fs::write(path, b"rows").expect("a file of the piece");
                }
            }
        }
    }
    std::fs::write(dir.join("not-a-listed-piece"), b"other").expect("a file no piece lists");
    dir
}

/// The names directly in `dir`, sorted; none for a directory that is not
/// there.
fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The names `fill` puts directly into a mob's directory for the listed
/// pieces `keep` selects (a database with everything beside it), with the
/// name no piece lists, sorted.
fn names_of(keep: impl Fn(&HostedMobPiece) -> bool) -> Vec<String> {
    let mut names: Vec<String> = PIECES
        .iter()
        .filter(|piece| keep(piece))
        .flat_map(|piece| piece.paths_in(Path::new("")))
        .map(|path| path.to_string_lossy().into_owned())
        .chain(["not-a-listed-piece".to_string()])
        .collect();
    names.sort();
    names
}

/// The names `fill` puts directly into a mob's directory, sorted.
fn every_name() -> Vec<String> {
    names_of(|_| true)
}

/// Destroy the mob `id` through `host`'s mob set and wait until the runtime
/// holds no entry of it. Nothing here releases what the host keeps under
/// the id.
async fn destroyed_by_the_set(host: &UnifiedRuntime, id: &MobId) {
    let destroyed = Box::pin(set_of(host).mob_destroy(id)).await;
    assert!(
        destroyed.is_ok(),
        "the mob set destroys the mob: {:?}",
        destroyed.as_ref().err()
    );
    for _ in 0..200 {
        if !host.mob_entries_in_tests().contains(id) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// The labels the host keeps in memory under the mob `id`.
async fn labels_of(host: &UnifiedRuntime, id: &MobId) -> Option<crate::runtime::LabelRpcResult> {
    crate::runtime::dispatch_label_method(
        host.metadata_table(),
        id.as_str(),
        "meta/mob_labels/get",
        &json!({}),
    )
    .await
}

/// A release of a hosted mob's agent memory that fails while a row says
/// so: a release that can refuse a create and comes before the release of
/// the mob's directory.
#[derive(Default)]
struct MemoryOfTheRows {
    fails: AtomicBool,
}

impl MobMemoryRelease for MemoryOfTheRows {
    fn release_mob(&self, _mob_id: &MobId) -> Result<(), String> {
        if self.fails.load(Ordering::SeqCst) {
            Err("the release was made to fail by a row".to_string())
        } else {
            Ok(())
        }
    }

    fn finish_earlier_releases(&self) {}
}

/// Where a launch keeps the directories of the mobs it creates beside its
/// launch mob is one rule: below the state directory of the layout it was
/// composed over; below the directory it declared for its WorkGraph store
/// where it has no such state directory, or a layout that is declared
/// ephemeral; and nowhere where it declared neither.
#[tokio::test]
async fn the_directories_of_a_launchs_other_mobs_lie_below_its_state_directory() {
    let stored = StoredHost::new();
    let workgraph = tempfile::tempdir().expect("a directory for the WorkGraph store");
    let below_the_state_directory = Some(HostedMobState::under(stored.state_dir()));
    let below_the_workgraphs = Some(HostedMobState::under(workgraph.path()));

    assert_eq!(
        stored.spec().hosted_mob_state(),
        None,
        "a launch that declared neither keeps no directory"
    );
    assert_eq!(
        stored
            .spec()
            .with_meta_storage_layout(layout_of(&stored))
            .hosted_mob_state(),
        below_the_state_directory
    );
    assert_eq!(
        stored
            .spec()
            .with_meta_storage_layout(layout_of(&stored))
            .with_workgraph_admission_sidecar(workgraph.path())
            .hosted_mob_state(),
        below_the_state_directory,
        "the state directory comes before the WorkGraph's"
    );
    assert_eq!(
        stored
            .spec()
            .with_workgraph_admission_sidecar(workgraph.path())
            .hosted_mob_state(),
        below_the_workgraphs
    );
    assert_eq!(
        stored
            .spec()
            .with_meta_storage_layout(MetaStorageLayout::declared_ephemeral(
                stored.state_dir().to_path_buf()
            ))
            .with_workgraph_admission_sidecar(workgraph.path())
            .hosted_mob_state(),
        below_the_workgraphs,
        "a layout that is declared ephemeral is no state directory"
    );
}

/// A create under an id takes away the whole directory an earlier mob of
/// that id left, listed pieces and anything else, and leaves the directory
/// of another mob as it was. A host that created no mob beside its launch
/// mob has no hosted directory.
#[tokio::test]
async fn a_create_under_an_id_releases_the_whole_directory_an_earlier_mob_left() {
    let stored = StoredHost::new();
    let host = launch(&stored).await;
    assert!(
        !stored.state_dir().join("hosted-mobs.d").exists(),
        "a host of one mob has no hosted directory"
    );
    let of_the_second = definition("second");
    let left = fill(&stored, &of_the_second.id);
    let other = fill(&stored, &MobId::from("another-mob"));

    let id = second_mob(&host, of_the_second).await;
    assert_eq!(
        names_in(&left),
        Vec::<String>::new(),
        "nothing an earlier mob left is in the new mob's directory"
    );
    assert_eq!(
        names_in(&stored.state_dir().join("hosted-mobs.d")),
        ["another-mob"],
        "and nothing of it is left under another name"
    );
    assert_eq!(
        names_in(&other),
        every_name(),
        "another mob's directory is as it was"
    );
    shut_down(&host, &[&id]).await;
}

/// A destroy through the host's method removes the stores that go with a
/// mob from the mob's directory and leaves the ones that stay until a mob
/// is created under the id, with anything there that no piece lists.
#[tokio::test]
async fn a_destroy_removes_the_stores_that_go_with_a_mob_and_keeps_the_others() {
    let stored = StoredHost::new();
    let host = launch(&stored).await;
    let id = second_mob(&host, definition("second")).await;
    let dir = fill(&stored, &id);
    let other = fill(&stored, &MobId::from("another-mob"));

    let destroyed = crate::rpc::mob_hosting_tests::result(
        &host,
        "meta/mobs/destroy",
        json!({"mob_id": id.to_string()}),
    )
    .await;
    assert!(destroyed.is_object(), "the destroy answers: {destroyed}");
    let kept = names_of(|piece| {
        piece.at_destroy == crate::hosted_mob_state::AtDestroy::KeptUntilACreateUnderTheId
    });
    assert_eq!(
        names_in(&dir),
        kept,
        "the stores that go with a mob are gone, a database with its log, its journal and \
         its lock files, and the others are kept"
    );
    assert!(
        kept.len() < every_name().len(),
        "at least one listed piece goes with a mob"
    );
    assert_eq!(
        names_in(&other),
        every_name(),
        "another mob's directory is as it was"
    );
    shut_down(&host, &[]).await;
}

/// A create that a release before the directory's refuses leaves the
/// directory untouched: the release of the directory is the last release
/// that can refuse a create. Once that earlier release succeeds, the same
/// create goes through and the directory is gone.
#[tokio::test]
async fn a_create_refused_by_an_earlier_release_leaves_the_mobs_directory_untouched() {
    let stored = StoredHost::new();
    let host = launch_with(&stored, MobBootstrapSpec::with_hosted_mob_memory_declared).await;
    let memory = Arc::new(MemoryOfTheRows::default());
    host.mob_runtime()
        .mob_memory_release()
        .bind(Arc::clone(&memory) as _);
    let of_the_second = definition("second");
    let again = of_the_second.clone();
    let left = fill(&stored, &of_the_second.id);

    memory.fails.store(true, Ordering::SeqCst);
    let created = Box::pin(set_of(&host).mob_create_definition(of_the_second)).await;
    assert!(
        matches!(
            &created,
            Err(error) if meerkat_mob_mcp::MobMcpState::is_create_refusal(error)
        ),
        "the create is refused: {:?}",
        created.as_ref().map(|_| "created")
    );
    assert_eq!(
        names_in(&left),
        every_name(),
        "the directory is as it was after a create an earlier release refused"
    );

    memory.fails.store(false, Ordering::SeqCst);
    let id = second_mob(&host, again).await;
    assert_eq!(
        names_in(&left),
        Vec::<String>::new(),
        "the create that goes through released the directory"
    );
    shut_down(&host, &[&id]).await;
}

/// A directory that cannot be released refuses the create, in the one form
/// every release owed before a create answers in, and leaves everything
/// whole: what stands under the mob's name is as it was, and what the host
/// keeps in memory under the id (a label of the destroyed mob) is not
/// forgotten. Once what stood in the way is gone the same create goes
/// through, and the earlier mob's label is gone with it.
#[tokio::test]
async fn a_directory_that_cannot_be_released_refuses_the_create_and_forgets_nothing() {
    let stored = StoredHost::new();
    let host = launch(&stored).await;
    let of_the_second = definition("second");
    let again = of_the_second.clone();
    let once_more = of_the_second.clone();
    let id = second_mob(&host, of_the_second).await;
    assert_eq!(
        crate::runtime::dispatch_label_method(
            host.metadata_table(),
            id.as_str(),
            "meta/mob_labels/set",
            &json!({"labels": {"owner": "of-the-destroyed"}}),
        )
        .await,
        Some(crate::runtime::LabelRpcResult::Accepted),
        "a label of the second mob"
    );
    let kept = Some(crate::runtime::LabelRpcResult::Labels(BTreeMap::from([(
        "owner".to_string(),
        "of-the-destroyed".to_string(),
    )])));
    destroyed_by_the_set(&host, &id).await;

    // What stands under the mob's name is no directory: the release
    // refuses it and removes nothing.
    let in_the_way = dir_of(&stored, &id);
    std::fs::create_dir_all(stored.state_dir().join("hosted-mobs.d"))
        .expect("the hosted directory");
    std::fs::write(&in_the_way, b"no directory of a mob's stores").expect("a file in the way");

    let created = Box::pin(set_of(&host).mob_create_definition(again)).await;
    let answer = created
        .as_ref()
        .err()
        .map(ToString::to_string)
        .unwrap_or_default();
    assert!(
        matches!(
            &created,
            Err(error) if meerkat_mob_mcp::MobMcpState::is_create_refusal(error)
        ) && answer.contains(crate::private_owners::CREATE_RELEASE_FAILED),
        "the create is refused in the one form: {:?}",
        created.as_ref().map(|_| "created").map_err(|_| &answer)
    );
    assert!(
        !answer.contains(&stored.state_dir().display().to_string())
            && !answer.contains("hosted-mobs.d"),
        "the refusal carries no path of the host: {answer}"
    );
    assert_eq!(
        std::fs::read(&in_the_way).ok().as_deref(),
        Some(b"no directory of a mob's stores".as_slice()),
        "what stood in the way is left as it was"
    );
    assert_eq!(
        labels_of(&host, &id).await,
        kept,
        "what the host keeps in memory under the id is not forgotten"
    );

    std::fs::remove_file(&in_the_way).expect("what stood in the way goes");
    assert_eq!(
        second_mob(&host, once_more).await,
        id,
        "the create goes through once the directory can be released"
    );
    assert_ne!(
        labels_of(&host, &id).await,
        kept,
        "the earlier mob's label went with the create that went through"
    );
    shut_down(&host, &[&id]).await;
}
