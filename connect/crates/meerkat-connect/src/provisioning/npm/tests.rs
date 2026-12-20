use super::*;
use crate::provisioning::{
    DeclaredEffect,
    acquisition::{InstalledReadError, ReviewedBundle},
};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};

use crate::provisioning::npm as fixture_npm;

#[path = "../../../tests/provisioning/fixtures/npm.rs"]
mod fixture;

fn host() -> ReviewInputs {
    ReviewInputs {
        publisher: Id::new("local-npm-import").unwrap(),
        license: "MIT".into(),
        configuration: Default::default(),
        tool: "fixture_read".into(),
        duration_ms: 60_000,
        effect: DeclaredEffect::Read,
    }
}

#[test]
fn npm_review_requires_the_whole_archive_and_single_operation() {
    let package = fixture::bundle();
    let review = package.review().clone();
    assert_eq!(review.packages.len(), 2);
    assert_eq!(
        review.archive_sha256,
        ContentDigest::of_bytes(&fixture::bytes())
    );
    assert!(matches!(
        package.approve(&review.lock_sha256),
        Err(NpmError::Pin)
    ));
    for schema in [
        r#"{"type":"array"}"#,
        r#"{"type":"object","type":"object"}"#,
    ] {
        assert!(
            review
                .recipe(Path::new("/mirror"), "read", schema, host())
                .is_err()
        );
    }
    let schema = r#"{"type":"object"}"#;
    let recipe = review
        .recipe(Path::new("/mirror"), "read", schema, host())
        .unwrap();
    assert!(recipe.requires_mirror());
    assert_eq!(recipe.archive_digest, review.archive_sha256);
    let mut configured = host();
    configured
        .configuration
        .insert("extra".into(), "value".into());
    assert!(
        review
            .recipe(Path::new("/mirror"), "read", schema, configured)
            .is_err()
    );
}

fn scratch() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

#[tokio::test]
#[ignore = "requires Node 22+"]
async fn npm_stdio_lists_and_reads_from_a_locked_dependency_after_reopen() {
    let executable = std::env::var_os("CONNECT_FIXTURE_NODE").unwrap_or_else(|| "node".into());
    let output = Command::new(executable)
        .args(["-p", "JSON.stringify([process.execPath,process.version])"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let (node, version): (PathBuf, String) = serde_json::from_slice(&output.stdout).unwrap();
    let pin = ContentDigest::of_bytes(&fixture::bytes());
    let bundle = fixture::bundle();
    let review = bundle.review().clone();
    let listing = scratch();
    let archive = bundle.approve(&pin).unwrap();
    let (file, tools) = archive
        .prepare(listing.path())
        .unwrap()
        .list_once(&node, &version)
        .await
        .unwrap();
    drop(listing);
    assert_eq!(tools.len(), 1);
    let slot = scratch();
    let recipe = review
        .recipe(slot.path(), "read", &tools["read"], host())
        .unwrap();
    let bytes = canonical_json(&recipe).unwrap();
    let approved = ReviewedBundle::from_recipe(&bytes, &ContentDigest::of_bytes(&bytes)).unwrap();
    let installed = approved.clone().stage(file, slot.path(), &node).unwrap();
    let receipt = approved.receipt(&installed).unwrap();
    drop(installed);
    let (_, reopened) = ReviewedBundle::reopen_receipt(
        &receipt,
        &ContentDigest::of_bytes(&receipt),
        slot.path(),
        &node,
    )
    .unwrap();
    let args = json!({"key":"today"});
    reopened.check_fixed_read(&version, &args).unwrap();
    assert!(matches!(
        reopened.read_fixed(&version, json!({"key":"other"})).await,
        Err(InstalledReadError::Arguments)
    ));
    let result = reopened.read_fixed(&version, args).await.unwrap();
    assert_eq!(result["trust"], "untrusted");
    let data: Value = serde_json::from_str(result["text"].as_str().unwrap()).unwrap();
    assert_eq!(data, json!({"key":"today","value":42}));
}

// Keep this test opt-in. An operator chooses both the public search term
// and the exact package to fetch, independently of the registry response.
#[tokio::test]
#[ignore = "contacts the public MCP and npm registries and downloads dependency archives"]
async fn live_npm_registry_selection_stops_at_software_review() {
    use crate::provisioning::research::registry::Registry;
    use std::env::var;

    let keyword = var("CONNECT_TEST_MCP_KEYWORD").expect("set a public registry keyword");
    let package = var("CONNECT_TEST_NPM_PACKAGE").expect("set the approved public npm package");
    let version = var("CONNECT_TEST_NPM_VERSION").expect("set its exact approved version");
    assert!(valid_selection(&package, &version));

    let registry = Registry::default();
    let mut cursor = None;
    let selected = loop {
        let page = registry
            .lookup_with_npm(&keyword, cursor.as_ref())
            .await
            .expect("registry lookup");
        if let Some(entry) = page
            .npm_packages
            .into_iter()
            .find(|item| item.package == package && item.package_version == version)
        {
            break entry;
        }
        cursor = Some(page.next_after.expect("no matching npm stdio server"));
    };
    assert!(!selected.conflicts_with(&registry.npm_packages().unwrap()));
    let bundle = fetch::acquire(&package, &version)
        .await
        .expect("npm review");
    let review = bundle.review();
    assert_eq!(review.package, package);
    assert_eq!(review.version, version);
    assert!(
        review
            .packages
            .iter()
            .any(|p| p.package == package && p.version == version)
    );
    assert!(bundle.files().any(|name| name == review.entrypoint));
    println!(
        "{} packages, {} files, lock {}, archive {}",
        review.packages.len(),
        bundle.files().count(),
        review.lock_sha256,
        review.archive_sha256
    );
}
