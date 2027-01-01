use super::*;
use toolkit_store::SqliteStore;

const TEAM: &[u8] = include_bytes!("../../../tests/fixtures/portable/team.json");
const PROJECT: &str = "launch-brief";

fn project_dir(root: &Path) -> std::path::PathBuf {
    root.join(ContentDigest::of_bytes(PROJECT.as_bytes()).as_str())
}

fn prepare() -> Action {
    Action::Prepare {
        bindings: vec![
            Binding::Text {
                text: "private brief".into(),
            },
            Binding::Skip {},
        ],
    }
}

fn authorize(preview: &Value) -> Result<Action> {
    Ok(serde_json::from_value(json!({
        "action":"authorize", "review_id":preview["review_id"],
        "destination_sha256":preview["destination_sha256"], "confirm":PROJECT,
    }))?)
}

#[tokio::test]
async fn interrupted_first_selection_requires_fresh_approval_after_each_creation_step() -> Result<()>
{
    let config = Config::default();
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    for step in 1..=3 {
        let dir = crate::installed::private_tempdir(None)?;
        let root = dir.path();
        let mut review = Review::open(&team, TEAM, &config, root).await?;
        let old = review.act(&team, TEAM, &config, root, prepare()).await?;
        let bytes = draft::document_bytes(&old["review"])?;
        draft::save_private(&root.join("startup.json"), &bytes)?;
        let project = project_dir(root);
        let dest = project.join(ContentDigest::of_bytes(&bytes).as_str());
        fs::create_dir(&project)?;
        if step >= 2 {
            fs::create_dir(&dest)?;
        }
        let db = dest.join("selection.sqlite");
        if step == 3 {
            drop(SqliteStore::open(&db)?);
        }

        let mut restored = Review::open(&team, TEAM, &config, root).await?;
        assert_eq!(db.exists(), step == 3);
        assert!(restored.interrupted && !restored.ready() && restored.observed.is_none());
        assert!(
            !restored
                .view(&team, &config)?
                .to_string()
                .contains("private brief")
        );
        assert!(
            restored
                .act(&team, TEAM, &config, root, authorize(&old)?)
                .await
                .is_err()
        );
        let fresh = restored.act(&team, TEAM, &config, root, prepare()).await?;
        restored
            .act(&team, TEAM, &config, root, authorize(&fresh)?)
            .await?;
        assert!(restored.ready() && restored.observed.is_some());
        let opened = Review::open(&team, TEAM, &config, root).await?;
        assert!(!opened.interrupted && opened.ready());
        assert_eq!(opened.observed, restored.observed);
    }
    Ok(())
}

#[tokio::test]
async fn unselected_base_free_destination_keeps_the_same_choice() -> Result<()> {
    let mut source: Value = serde_json::from_slice(TEAM)?;
    source["requirements"]["needs"] = json!([]);
    let config = Config::default();
    for optional in [true, false] {
        if !optional {
            source["requirements"]["may_request"] = json!([]);
        }
        let bytes = serde_json::to_vec(&source)?;
        let team = PortableTeam::parse(PROJECT, &bytes)?;
        let dir = crate::installed::private_tempdir(None)?;
        let root = dir.path();
        let dest = project_dir(root).join(ContentDigest::of_bytes(&[]).as_str());
        fs::create_dir_all(&dest)?;
        let db = dest.join("selection.sqlite");
        for created in [false, true] {
            if created {
                drop(SqliteStore::open(&db)?);
            }
            let review = Review::open(&team, &bytes, &config, root).await?;
            assert_eq!(db.exists(), created);
            assert!(review.ready() && review.destination_sha256().is_none());
            review.verify_selection(None, &[])?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn ambiguous_or_used_state_cannot_be_declared_fresh() -> Result<()> {
    let mut source: Value = serde_json::from_slice(TEAM)?;
    source["requirements"]["needs"] = json!([]);
    let bytes = serde_json::to_vec(&source)?;
    let team = PortableTeam::parse(PROJECT, &bytes)?;
    let config = Config::default();
    let dir = crate::installed::private_tempdir(None)?;
    let root = dir.path();
    let project = project_dir(root);
    let dest = project.join(ContentDigest::of_bytes(&[]).as_str());
    let other = project.join(ContentDigest::of_bytes(b"other").as_str());
    let db = dest.join("selection.sqlite");
    let open = || Review::open(&team, &bytes, &config, root);
    fs::create_dir_all(&other)?;
    assert!(open().await.is_err());
    fs::create_dir(&dest)?;
    assert!(open().await.is_err());
    fs::remove_dir(other)?;
    let generation = dest.join(Uuid::new_v4().to_string());
    fs::create_dir(&generation)?;
    assert!(open().await.is_err());
    assert!(!db.exists());
    drop(SqliteStore::open(&db)?);
    assert!(open().await.is_err());
    fs::remove_dir(generation)?;
    fs::write(&db, b"invalid selector")?;
    assert!(open().await.is_err());
    assert_eq!(fs::read(db)?, b"invalid selector");
    Ok(())
}

#[cfg(windows)]
#[tokio::test]
async fn nested_state_requires_private_startup_and_an_exact_fresh_approval() -> Result<()> {
    let base = crate::installed::private_tempdir(None)?;
    let root = base
        .path()
        .join(".local")
        .join("state")
        .join("meerkat")
        .join("portable-teams")
        .join("digest");
    let config = Config::default();
    let team = PortableTeam::parse(PROJECT, TEAM)?;
    let mut review = Review::open(&team, TEAM, &config, &root).await?;
    let old = review.act(&team, TEAM, &config, &root, prepare()).await?;
    assert!(!root.exists());
    ensure_state_root(&root)?;
    ensure_state_root(&root)?;
    let file = root.join("startup.json");
    let bytes = draft::document_bytes(&old["review"])?;
    draft::save_private(&file, &bytes)?;
    assert_eq!(reviewed_bytes(&file)?, bytes);
    let alias = base.path().join("alias");
    fs::hard_link(&file, &alias)?;
    assert!(reviewed_bytes(&file).is_err());
    assert!(Review::open(&team, TEAM, &config, &root).await.is_err());
    fs::remove_file(alias)?;
    let mut retry = Review::open(&team, TEAM, &config, &root).await?;
    assert!(retry.interrupted && !retry.ready());
    let fresh = retry.act(&team, TEAM, &config, &root, prepare()).await?;
    fs::write(&file, b"different")?;
    assert!(
        retry
            .act(&team, TEAM, &config, &root, authorize(&fresh)?)
            .await
            .is_err()
    );
    assert!(!retry.ready());
    Ok(())
}
