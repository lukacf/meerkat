use super::*;
#[cfg(unix)]
use crate::installed::{test_archive, unseal_test_dir};
#[cfg(unix)]
use std::{fs, os::unix::fs::PermissionsExt};

#[cfg(unix)]
const CONFIRM: &str = "install and allow launch";
const SCHEMA: &str = r##"{ "type":"object", "properties":{"channel":{"enum":["#launch"],"type":"string"}}, "required":["channel"], "additionalProperties":false }"##;

fn listing(pin: &ContentDigest) -> Value {
    json!({
        "tool": "read_launch", "publisher": "fixture", "license": "fixture",
        "source": "https://example.org/releases", "operation": "channel_history",
        "archive_url": "https://example.org/fixture.mcpb", "archive_sha256": pin,
        "pin": pin, "input_schema_json": SCHEMA, "confirm": "example.org",
    })
}

#[test]
fn require_complete_public_evidence_and_exact_download_confirmation() {
    let valid = listing(&ContentDigest::of_bytes(b"archive"));
    let check = |input| -> Result<()> {
        let request = serde_json::from_value::<Inspect>(input)?.request()?;
        request.release()?;
        Ok(())
    };
    check(valid.clone()).unwrap();
    for field in valid.as_object().unwrap().keys() {
        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(check(missing).is_err(), "{field}");
    }
    for (field, value) in [
        ("pin", json!(ContentDigest::of_bytes(b"other"))),
        ("confirm", json!("example.org ")),
        ("archive_url", json!("http://example.org/fixture.mcpb")),
        (
            "archive_url",
            json!("https://example.org/fixture.mcpb?ref=1"),
        ),
        ("source", json!("https://127.0.0.1/")),
        (
            "input_schema_json",
            json!(r#"{"type":"object","type":"object"}"#),
        ),
        ("license", json!("a".repeat(513))),
        ("effect", json!("write")),
        ("node", json!("/bin/sh")),
        ("arguments", json!(["extra"])),
    ] {
        let mut changed = valid.clone();
        changed[field] = value;
        assert!(check(changed).is_err(), "{field}");
    }
}

#[test]
fn an_invalid_local_upload_never_selects_a_download() {
    let bytes = vec![42; MAX_MIRROR];
    let valid = listing(&ContentDigest::of_bytes(&bytes));
    let upload = |value| -> Result<Request> {
        let mut input = valid.clone();
        input["mirror_base64"] = value;
        serde_json::from_value::<Inspect>(input)?.request()
    };
    assert_eq!(
        upload(json!(STANDARD.encode(&bytes))).unwrap().mirror,
        Some(bytes)
    );
    for invalid in [
        Value::Null,
        json!(""),
        json!("AA"),
        json!("AA==\n"),
        json!("AB=="),
    ] {
        let mut input = valid.clone();
        input["mirror_base64"] = invalid;
        assert!(serde_json::from_value::<Inspect>(input).is_err());
    }
    assert!(upload(json!(STANDARD.encode(b"different"))).is_err());
    // A one-byte overflow can fit the same encoded length as the largest valid file.
    let large = vec![0; MAX_MIRROR + 1];
    let mut oversized = listing(&ContentDigest::of_bytes(&large));
    oversized["mirror_base64"] = json!(STANDARD.encode(large));
    assert!(serde_json::from_value::<Inspect>(oversized).is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn offline_review_binds_the_unchanged_file_and_runtime_to_one_approval() -> Result<()> {
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let dir = root.path();
    let archive = test_archive(dir);
    let pin = ContentDigest::of_bytes(&fs::read(&archive)?);
    let node = dir.join("node");
    fs::write(&node, b"inert runtime fixture")?;
    fs::set_permissions(&node, fs::Permissions::from_mode(0o700))?;
    let runtime = Runtime::checked(&node, "v22.2.0")?;
    // The other fixture takes a user-configured output directory. Reject it
    // at inspection even when its archive pin matches.
    let configured = dir.join("excel/artifact.mcpb");
    let configured_pin = ContentDigest::of_bytes(&fs::read(&configured)?);
    assert!(
        serde_json::from_value::<Inspect>(listing(&configured_pin))?
            .request()?
            .inspect(File::open(configured)?, runtime.clone(), false)
            .is_err()
    );
    let inspect = |runtime: &Runtime| {
        serde_json::from_value::<Inspect>(listing(&pin))?
            .request()?
            .inspect(File::open(&archive)?, runtime.clone(), false)
    };
    assert!(inspect(&Runtime::checked(&node, "v22.1.9")?).is_err());
    let (_, remote_review) = inspect(&runtime)?;
    assert_eq!(remote_review["local_mirror"], false);
    let mut local = listing(&pin);
    local["mirror_base64"] = json!(STANDARD.encode(fs::read(&archive)?));
    let request = serde_json::from_value::<Inspect>(local)?.request()?;
    assert!(request.mirror.is_some());
    let (approved, review) = request.preview(runtime.clone()).await?;
    assert_eq!(review["local_mirror"], true);
    assert_eq!(review["review_sha256"], remote_review["review_sha256"]);
    assert_eq!(review["files"], json!(["manifest.json", "server.mjs"]));
    assert_eq!(review["input_schema_json"], SCHEMA);
    assert_eq!(
        review["fields"],
        json!([{"name":"channel", "type":"string", "required":true}])
    );
    assert_eq!(review["fields"], remote_review["fields"]);
    assert_eq!(review["software"]["archive_sha256"], json!(pin));
    assert_eq!(review["software"]["node_sha256"], json!(runtime.digest()));
    assert_eq!(review["software"]["raw_operation"], "channel_history");
    assert!(!review.to_string().contains(dir.to_str().unwrap()));
    let id = approved.review_id;
    let digest = ContentDigest::of_bytes(&approved.draft);
    assert_eq!(review["review_sha256"], json!(digest));
    assert_eq!(review["review_id"], json!(id));
    let bundle = ReviewedBundle::from_review(&approved.draft, &digest, &approved.proposal)?;
    assert_eq!(bundle.recipe().effect, DeclaredEffect::Read);
    assert!(bundle.recipe().arguments.is_empty());
    assert!(bundle.recipe().configuration.is_empty());

    // Even an identical second inspection cannot accept a previous review ID.
    let retry = || -> Result<Pending> { Ok(inspect(&runtime)?.0) };
    assert!(
        retry()?
            .install(dir, id, digest.clone(), CONFIRM)
            .await
            .is_err()
    );
    for (pin, phrase) in [(pin.clone(), CONFIRM), (digest.clone(), "install")] {
        let pending = retry()?;
        let id = pending.review_id;
        assert!(pending.install(dir, id, pin, phrase).await.is_err());
    }
    let mut expired = retry()?;
    expired.created -= LIFETIME;
    let expired_id = expired.review_id;
    assert!(
        expired
            .install(dir, expired_id, digest.clone(), CONFIRM)
            .await
            .is_err()
    );
    let changed = retry()?;
    let changed_id = changed.review_id;
    fs::write(&node, b"changed")?;
    assert!(
        changed
            .install(dir, changed_id, digest.clone(), CONFIRM)
            .await
            .is_err()
    );
    assert!(!dir.join("installed").exists());
    fs::write(&node, b"inert runtime fixture")?;

    let installed = approved.install(dir, id, digest, CONFIRM).await?;
    assert_eq!(
        installed.input_schema_json.as_deref(),
        review["input_schema_json"].as_str()
    );
    let installed = installed.view;
    assert!(installed.get("fields").is_none());
    assert_eq!(installed["tool"], "read_launch");
    assert_eq!(installed["software"], review["software"]);
    let receipt = serde_json::from_value(installed["receipt_sha256"].clone())?;
    assert_eq!(Store::new(dir).review(&receipt)?, review["software"]);
    unseal_test_dir(dir)?;
    Ok(())
}
