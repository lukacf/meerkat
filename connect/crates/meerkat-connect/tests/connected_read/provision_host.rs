//! Test host. The two packages are built from reviewed, in-tree fixtures.
//! Production hosts retain the three raw pins independently at software review.
use super::*;
use meerkat_connect::provisioning::{
    Catalog, Connector, ConnectorTools, live,
    mcpb::{McpbInputs, StagedMcpb, stage},
};
use meerkat_core::AgentToolDispatcher;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};
use toolkit_package::{ActivationManifest, ContentDigest, DeclaredEffect, IntegrationPackage};

fn offer(root: &Path, service: &str) -> Connector {
    let source = root.join(service);
    let package: IntegrationPackage =
        serde_json::from_slice(&fs::read(source.join("package.json")).unwrap()).unwrap();
    let activation: ActivationManifest =
        serde_json::from_slice(&fs::read(source.join("activation.json")).unwrap()).unwrap();
    let selected = activation.validate(&package).unwrap();
    let (operation, effect) = match service {
        "slack" => ("channel_history", DeclaredEffect::Read),
        "excel" => ("create_workbook", DeclaredEffect::Write),
        _ => panic!("unknown fixture"),
    };
    Connector {
        manifest: selected.digest().clone(),
        server: Id::new(service).unwrap(),
        operation: Id::new(operation).unwrap(),
        tool: format!("{service}_{operation}"),
        description: package.description,
        effect,
        duration_ms: 600_000,
    }
}

pub(super) fn tools(fixture: &Fixture<'_>) -> Arc<dyn AgentToolDispatcher> {
    let catalog = Catalog::new(vec![
        offer(fixture.root, "slack"),
        offer(fixture.root, "excel"),
    ])
    .unwrap();
    Arc::new(ConnectorTools::new(&fixture.bindings, move || Ok(catalog.clone())).unwrap())
}

pub(super) fn node() -> (PathBuf, String) {
    let executable = std::env::var_os("CONNECT_FIXTURE_NODE").unwrap_or_else(|| "node".into());
    let output = Command::new(executable)
        .args(["-p", "JSON.stringify([process.execPath, process.version])"])
        .output()
        .expect("Node 22.2 or newer for the MCPB test");
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

pub(super) fn python() -> Command {
    let executable =
        std::env::var("CONNECT_FIXTURE_PYTHON").unwrap_or_else(|_| "/usr/bin/python3".into());
    assert!(Path::new(&executable).is_absolute());
    let mut command = Command::new(executable);
    command.arg("-I");
    command
}

pub(super) fn generate(root: &Path) {
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    let generator =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/provisioning/fixtures/generate.py");
    assert!(
        python()
            .arg(generator)
            .arg(root)
            .status()
            .unwrap()
            .success()
    );
}

pub(super) struct Prepared {
    offer: Connector,
    staged: StagedMcpb,
    version: String,
}

impl Prepared {
    pub(super) fn new(fixture: &Fixture<'_>, service: &str) -> Self {
        let offer = offer(fixture.root, service);
        let (node, version) = node();
        let source = fixture.root.join(service);
        let load = |file: &str| fs::read(source.join(file)).unwrap();
        let package = load("package.json");
        let activation = load("activation.json");
        let configuration = load("configuration.json");
        let root = tempfile::Builder::new()
            .prefix("prepared-")
            .tempdir_in(fixture.root)
            .unwrap()
            .keep()
            .join("slot");
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let staged = stage(McpbInputs {
            package: (&package, &ContentDigest::of_bytes(&package)),
            activation: (&activation, &ContentDigest::of_bytes(&activation)),
            configuration: (&configuration, &ContentDigest::of_bytes(&configuration)),
            component: &offer.server,
            archive: fs::File::open(source.join("artifact.mcpb")).unwrap(),
            root: &root,
            node: &node,
        })
        .unwrap();
        Self {
            offer,
            staged,
            version,
        }
    }
    pub(super) async fn attach(
        &self,
        fixture: &Fixture<'_>,
        agent: &DynAgent,
        router: &McpRouterAdapter,
        held: &StoredDecision,
    ) -> Result<(), live::AttachError> {
        self.attach_with_view(fixture, router, held, || agent.tool_catalog_view())
            .await
    }

    pub(super) async fn attach_with_view(
        &self,
        fixture: &Fixture<'_>,
        router: &McpRouterAdapter,
        held: &StoredDecision,
        catalog: impl Fn() -> Option<meerkat_core::ToolCatalogView>,
    ) -> Result<(), live::AttachError> {
        live::attach(
            live::LiveSession {
                machine: &fixture.machine,
                bindings: &fixture.bindings,
                router,
                catalog,
            },
            held,
            &self.offer,
            &self.staged,
            &self.version,
        )
        .await
    }
}
