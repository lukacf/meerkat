use super::*;
use meerkat_connect::{
    embedded::{Id, ServiceAccess},
    provisioning::recipe::Recipe,
};
use std::{os::unix::fs::symlink, process::Command};

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn private() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn inert_node(root: &Path) -> PathBuf {
    let node = root.join("node");
    fs::write(&node, b"fixture bytes, never run").unwrap();
    chmod(&node, 0o700);
    node
}

#[test]
fn checked_pins_the_canonical_executable_without_running_it() {
    let root = private();
    let node = inert_node(root.path());
    let alias = root.path().join("alias");
    symlink(&node, &alias).unwrap();
    let runtime = Runtime::checked(&alias, "v22.2.0").unwrap();
    assert_eq!(runtime.node, node.canonicalize().unwrap());
    assert_eq!(
        runtime.digest(),
        &ContentDigest::of_bytes(b"fixture bytes, never run")
    );
    for version in ["", "22.2.0", "v22.2", "v22.2.0\n", "v22.02.0", "v22.2.0.0"] {
        assert!(Runtime::checked(&node, version).is_err());
    }
    for path in [Path::new("node"), root.path()] {
        assert!(Runtime::checked(path, runtime.version()).is_err());
    }
    for mode in [0o600, 0o777, 0o4700] {
        chmod(&node, mode);
        assert!(runtime.recheck().is_err());
    }
    chmod(&node, 0o700);
    fs::write(&node, b"different").unwrap();
    assert!(runtime.recheck().is_err());
}

#[test]
fn lazy_store_refuses_public_and_linked_directories() {
    let root = private();
    let store = Store::new(root.path());
    assert!(store.review(&ContentDigest::of_bytes(b"absent")).is_err());
    let dir = root.path().join("installed");
    assert!(!dir.exists());
    chmod(root.path(), 0o755);
    assert!(store.root(true).is_err());
    chmod(root.path(), 0o700);
    let other = private();
    symlink(other.path(), &dir).unwrap();
    assert!(store.root(true).is_err());
    fs::remove_file(&dir).unwrap();
    store.root(true).unwrap();
    private_dir(&dir).unwrap();
    chmod(&dir, 0o750);
    assert!(store.root(false).is_err());
}

// Generate the test archives without launching an installed service.
pub(crate) fn test_archive(root: &Path) -> PathBuf {
    let python =
        std::env::var("CONNECT_FIXTURE_PYTHON").unwrap_or_else(|_| "/usr/bin/python3".into());
    assert!(Path::new(&python).is_absolute());
    assert!(
        Command::new(python)
            .arg("-I")
            .arg(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/provisioning/fixtures/generate.py")
            )
            .arg(root)
            .status()
            .unwrap()
            .success()
    );
    root.join("slack/artifact.mcpb")
}

pub(crate) fn unseal_test_dir(root: &Path) -> io::Result<()> {
    unseal_attempt(root)
}

struct Fixture {
    root: tempfile::TempDir,
    archive: PathBuf,
    recipe: Recipe,
    runtime: Runtime,
    schema: Value,
}

impl Fixture {
    fn new() -> Self {
        let root = private();
        let archive = super::test_archive(root.path());
        let digest = ContentDigest::of_bytes(&fs::read(&archive).unwrap());
        // This inert approval tests the host binding. The live transport
        // separately compares the server's schema at dispatch.
        let schema = json!({
            "type": "object",
            "properties": {"channel": {"type": "string", "enum": ["launch"]}},
            "required": ["channel"],
            "additionalProperties": false
        });
        let recipe = Recipe {
            publisher: Id::new("fixture").unwrap(),
            name: Id::new("slack").unwrap(),
            version: "1.0.0".into(),
            description: "Fixture messages".into(),
            license: "Fixture".into(),
            source: "https://example.org".into(),
            archive_url: format!("file:///private/mirror/{digest}.mcpb"),
            archive_digest: digest,
            entrypoint: "server.mjs".into(),
            arguments: vec![],
            configuration: Default::default(),
            operation: Id::new("channel_history").unwrap(),
            schema_digest: ContentDigest::of_bytes(
                &toolkit_package::canonical_json(&schema).unwrap(),
            ),
            effect: DeclaredEffect::Read,
            tool: "slack_channel_history".into(),
            duration_ms: 60000,
        };
        let runtime = Runtime::checked(&inert_node(root.path()), "v22.2.0").unwrap();
        Self {
            root,
            archive,
            recipe,
            runtime,
            schema,
        }
    }

    fn store(&self) -> Store {
        Store::new(self.root.path())
    }

    fn software(&self) -> ReviewedBundle {
        let bytes = serde_json::to_vec(&self.recipe).unwrap();
        ReviewedBundle::from_recipe(&bytes, &ContentDigest::of_bytes(&bytes)).unwrap()
    }

    async fn stage(&self) -> Result<ContentDigest> {
        self.store()
            .stage(
                self.software(),
                File::open(&self.archive)?,
                self.runtime.clone(),
                self.schema.clone(),
            )
            .await
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = super::unseal_test_dir(self.root.path());
    }
}

fn binding(pin: &ContentDigest) -> (SnapshotScope, InstalledRead) {
    let read: InstalledRead = serde_json::from_value(json!({
        "member": "analyst", "operation": "messages.history", "resource": "launch",
        "purpose": "summary", "tool": "slack_channel_history", "receipt_sha256": pin,
        "raw_operation": "channel_history", "public_arguments": {"channel":"launch"}
    }))
    .unwrap();
    let scope = SnapshotScope {
        project: Id::new("brief").unwrap(),
        member: read.member.clone(),
        access: ServiceAccess {
            operation: read.operation.clone(),
            resource: read.resource.clone(),
        },
        purpose: read.purpose.clone(),
        operator_reviewed: true,
    };
    (scope, read)
}

#[tokio::test]
async fn publication_reopens_under_the_same_pin_without_exposing_host_paths() {
    let fixture = Fixture::new();
    let pin = fixture.stage().await.unwrap();
    let store = fixture.store();
    let root = store.root(false).unwrap();
    let file = root.join(pin.as_str()).join("receipt.json");
    let bytes = report::private_bytes(&file, MAX_ENVELOPE).unwrap();
    assert_eq!(ContentDigest::of_bytes(&bytes), pin);
    let inode = file.metadata().unwrap().ino();
    assert_eq!(fixture.stage().await.unwrap(), pin);
    assert_eq!(inode, file.metadata().unwrap().ino());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    let review = store.review(&pin).unwrap();
    assert_eq!(review, fixture.runtime.review(&fixture.software()));
    assert_eq!(review["node_version"], "v22.2.0");
    assert_eq!(review["node_sha256"], fixture.runtime.digest().as_str());
    assert_eq!(review["raw_operation"], "channel_history");
    assert!(review["archive_url"].is_null());
    assert!(!review.to_string().contains("/private/mirror"));
    assert!(
        !review
            .to_string()
            .contains(fixture.runtime.node.to_str().unwrap())
    );

    let (scope, read) = binding(&pin);
    assert!(store.accepts(&scope, &read));
    assert_eq!(
        store.checked_read(&scope, &read).unwrap().2,
        json!({"channel":"launch"})
    );
    let other = Id::new("other").unwrap();
    let mut wrong = read.clone();
    wrong.raw_operation = other.clone();
    assert!(!store.accepts(&scope, &wrong));
    let mut wrong = scope.clone();
    wrong.operator_reviewed = false;
    assert!(!store.accepts(&wrong, &read));
    wrong = scope.clone();
    wrong.access.resource = other;
    assert!(!store.accepts(&wrong, &read));

    chmod(&file, 0o644);
    assert!(!store.accepts(&scope, &read));
    chmod(&file, 0o600);
    let mut changed = bytes;
    changed.push(b' ');
    fs::write(&file, &changed).unwrap();
    assert!(store.read(&scope, &read).await.is_none());
    assert!(fixture.stage().await.is_err());
    assert_eq!(fs::read(&file).unwrap(), changed);
}

#[tokio::test]
async fn dispatch_rechecks_runtime_and_staged_tree_after_binding() {
    let fixture = Fixture::new();
    let pin = fixture.stage().await.unwrap();
    let store = fixture.store();
    let (scope, read) = binding(&pin);
    assert!(store.accepts(&scope, &read));
    assert!(store.verifies(&scope, &read).await);
    let node = &fixture.runtime.node;
    fs::write(node, b"different").unwrap();
    assert!(!store.verifies(&scope, &read).await);
    assert!(store.accepts(&scope, &read));
    assert!(store.read(&scope, &read).await.is_none());
    assert!(store.review(&pin).is_err());
    fs::write(node, b"fixture bytes, never run").unwrap();
    assert!(store.verifies(&scope, &read).await);
    let bundle = store.root(false).unwrap().join(pin.as_str()).join("bundle");
    let script = bundle.join("prepared/tree/server.mjs");
    chmod(&script, 0o600);
    fs::write(script, b"changed").unwrap();
    assert!(store.accepts(&scope, &read));
    assert!(!store.verifies(&scope, &read).await);
    assert!(store.review(&pin).is_err());
    assert!(store.read(&scope, &read).await.is_none());
    fs::rename(&bundle, fixture.root.path().join("removed")).unwrap();
    assert!(fixture.store().accepts(&scope, &read));
    assert!(store.review(&pin).is_err());
    assert!(store.read(&scope, &read).await.is_none());
}

#[tokio::test]
async fn approved_tool_and_fixed_arguments_are_checked_before_launch() {
    let fixture = Fixture::new();
    let pin = fixture.stage().await.unwrap();
    let store = fixture.store();
    let (scope, read) = binding(&pin);
    let mut wrong = read.clone();
    wrong.tool = "other_tool".into();
    assert!(!store.accepts(&scope, &wrong));
    assert!(store.checked_read(&scope, &wrong).is_err());
    for invalid in [
        json!({}),
        json!({"channel":true}),
        json!({"channel":"other"}),
        json!({"channel":"launch","other":true}),
    ] {
        let mut wrong = read.clone();
        wrong.public_arguments = serde_json::from_value(invalid).unwrap();
        assert!(!store.accepts(&scope, &wrong));
        assert!(store.checked_read(&scope, &wrong).is_err());
    }
    assert!(store.checked_read(&scope, &read).is_ok());
}

#[tokio::test]
async fn reject_invalid_mismatched_or_oversize_schema_even_with_a_matching_archive() {
    let mut fixture = Fixture::new();
    fixture.schema = json!({"type":"object"});
    assert!(fixture.stage().await.is_err());
    for invalid in [
        json!({"type":"integer"}),
        json!({"type":"object","required":false}),
        json!({"type":"object","description":"a".repeat(BundleLead::MAX_SCHEMA_BYTES)}),
    ] {
        fixture.schema = invalid;
        fixture.recipe.schema_digest =
            ContentDigest::of_bytes(&toolkit_package::canonical_json(&fixture.schema).unwrap());
        assert!(fixture.stage().await.is_err());
    }
    assert!(!fixture.root.path().join("installed").exists());
}

#[tokio::test]
async fn a_repinned_envelope_cannot_replace_the_schema_from_the_software_review() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let pin = fixture.stage().await.unwrap();
    let root = store.root(false).unwrap();
    let bytes = fs::read(root.join(pin.as_str()).join("receipt.json")).unwrap();
    let mut envelope: Envelope<'_> = serde_json::from_slice(&bytes).unwrap();
    envelope.input_schema = json!({"type":"object"});
    let changed = serde_json::to_vec(&envelope).unwrap();
    let changed_pin = ContentDigest::of_bytes(&changed);
    let changed_dir = root.join(changed_pin.as_str());
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&changed_dir)
        .unwrap();
    draft::save_private(&changed_dir.join("receipt.json"), &changed).unwrap();
    let (scope, read) = binding(&changed_pin);
    assert!(!store.accepts(&scope, &read));
    assert!(store.checked_read(&scope, &read).is_err());
}

#[tokio::test]
async fn incompatible_or_unapproved_launch_inputs_leave_no_publication() {
    let mut fixture = Fixture::new();
    fixture.recipe.effect = DeclaredEffect::Write;
    assert!(fixture.stage().await.is_err());
    fixture.recipe.effect = DeclaredEffect::Read;
    fixture.recipe.arguments = vec!["--some-argument".into()];
    assert!(fixture.stage().await.is_err());
    fixture.recipe.arguments.clear();
    fixture
        .recipe
        .configuration
        .insert("field".into(), "value".into());
    assert!(fixture.stage().await.is_err());
    assert!(!fixture.root.path().join("installed").exists());
    fixture.recipe.configuration.clear();
    fixture.runtime.version = "v22.1.0".into();
    assert!(fixture.stage().await.is_err());
    fixture.runtime.version = "v22.2.0".into();
    fs::write(&fixture.archive, b"different").unwrap();
    assert!(fixture.stage().await.is_err());
    assert_eq!(
        fs::read_dir(fixture.store().root(false).unwrap())
            .unwrap()
            .count(),
        0
    );
}
