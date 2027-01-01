//! A local, account-free Excel writer from the sources shipped with Connect.
//! Building a package neither starts a server nor authorizes writing a report.

use super::{ContentDigest, DeclaredEffect, Id, proposal::LocalSetup, recipe::Recipe};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{collections::BTreeMap, path::Path};
use toolkit_package::{canonical_json, local_artifacts::pack_node_mcpb};
use url::Url;

const SOURCE: &str = include_str!("../../examples/workbook/source-url.txt");
const MANIFEST: &[u8] = include_bytes!("../../examples/workbook/manifest.json");
const TOOL: &[u8] = include_bytes!("../../examples/workbook/tool.json");

#[derive(Debug, thiserror::Error)]
pub enum WorkbookError {
    #[error("Expected absolute, canonical paths to the private output directory and local mirror")]
    Path,
    #[error(
        "Choose a private output directory owned by the mirror owner with no existing report.xlsx"
    )]
    Output,
    #[error("Invalid built-in workbook package")]
    Package,
}

/// Discover the built-in operation without a destination, mirror or package.
pub fn setup() -> Result<LocalSetup, WorkbookError> {
    let manifest = serde_json::from_slice(MANIFEST).map_err(|_| WorkbookError::Package)?;
    let tool = serde_json::from_slice(TOOL).map_err(|_| WorkbookError::Package)?;
    metadata(&manifest, &tool)
}

fn metadata(
    manifest: &serde_json::Value,
    tool: &serde_json::Value,
) -> Result<LocalSetup, WorkbookError> {
    let name = |data: &serde_json::Value| {
        Id::new(data["name"].as_str().ok_or(WorkbookError::Package)?)
            .map_err(|_| WorkbookError::Package)
    };
    let server = name(manifest)?;
    let operation = name(tool)?;
    Ok(LocalSetup {
        requires_registration: false,
        provider: Id::new("meerkat").map_err(|_| WorkbookError::Package)?,
        source: SOURCE.trim_end().into(),
        description: manifest["description"]
            .as_str()
            .ok_or(WorkbookError::Package)?
            .into(),
        tool: format!("{server}_{operation}"),
        server,
        operation,
    })
}

/// Build inert archive bytes and a host-specific recipe. The caller chooses
/// the private output directory and its own mirror that will hold SHA256.mcpb.
/// Do not take either path from the agent. Only the catalog offer is public.
pub fn package(output: &Path, mirror: &Path) -> Result<(Recipe, Vec<u8>), WorkbookError> {
    package_with_source(output, mirror, None)
}

/// Pin a single public text snapshot in operator configuration. The checked
/// archive contains the verifier, never the snapshot or its digest.
pub fn package_with_source(
    output: &Path,
    mirror: &Path,
    source: Option<&ContentDigest>,
) -> Result<(Recipe, Vec<u8>), WorkbookError> {
    for path in [output, mirror] {
        if !path.is_absolute()
            || path
                .to_str()
                .is_none_or(|s| s.chars().any(char::is_control))
            || path
                .canonicalize()
                .map_err(|_| WorkbookError::Path)?
                .as_os_str()
                != path.as_os_str()
            || !path.is_dir()
        {
            return Err(WorkbookError::Path);
        }
    }
    #[cfg(windows)]
    for path in [output, mirror] {
        forge_windows::storage::verify_private_dir(path).map_err(|_| WorkbookError::Output)?;
    }
    #[cfg(unix)]
    let meta = output.metadata().map_err(|_| WorkbookError::Path)?;
    #[cfg(unix)]
    if meta.uid() != mirror.metadata().map_err(|_| WorkbookError::Path)?.uid()
        || meta.mode() & 0o077 != 0
    {
        return Err(WorkbookError::Output);
    }
    if !matches!(output.join("report.xlsx").symlink_metadata(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound)
    {
        return Err(WorkbookError::Output);
    }
    let output = output.to_str().ok_or(WorkbookError::Path)?.to_owned();
    let invalid = |_| WorkbookError::Package;
    let mut manifest: serde_json::Value = serde_json::from_slice(MANIFEST).map_err(invalid)?;
    let mut tool: serde_json::Value = serde_json::from_slice(TOOL).map_err(invalid)?;
    let mut arguments = vec![output.clone()];
    let mut configuration = BTreeMap::from([("output".to_owned(), output)]);
    if let Some(pin) = source {
        manifest["user_config"]["source_sha256"] = serde_json::json!({
            "type": "string", "title": "Public text SHA-256", "required": true
        });
        manifest["user_config"]["source_file"] = serde_json::json!({
            "type": "string", "title": "Temporary public text file", "required": true
        });
        manifest["server"]["mcp_config"]["args"]
            .as_array_mut()
            .ok_or(WorkbookError::Package)?
            .extend([
                serde_json::json!("${user_config.source_sha256}"),
                serde_json::json!("${user_config.source_file}"),
            ]);
        let requirement = "Use null in every Source cell. The writer fills the reviewed public text in order, one row per line. For a repeated first line use null in Heading and omit the heading row. Literal copies must match exactly. Other columns are unchecked.";
        for data in [&mut manifest, &mut tool] {
            let description = data["description"].as_str().ok_or(WorkbookError::Package)?;
            data["description"] = format!("{description} {requirement}").into();
        }
        arguments.push(pin.to_string());
        configuration.insert("source_sha256".into(), pin.to_string());
        let file = mirror
            .join("source.txt")
            .to_str()
            .ok_or(WorkbookError::Path)?
            .to_owned();
        arguments.push(file.clone());
        configuration.insert("source_file".into(), file);
    }
    let mut script = b"const tool = ".to_vec();
    script.extend(canonical_json(&tool).map_err(invalid)?);
    script.extend_from_slice(
        concat!(
            ";\n",
            include_str!("../../examples/workbook/xlsx.mjs"),
            "\n",
            include_str!("../../examples/workbook/save.mjs"),
            "\n",
        )
        .as_bytes(),
    );
    if source.is_some() {
        script.extend_from_slice(include_bytes!("../../examples/workbook/verify-source.mjs"));
        script.extend_from_slice(
            b"\ninvoke.checkSource = args => prepareSource(args, process.argv[3], process.argv[4]);\n",
        );
    }
    script.extend_from_slice(include_bytes!("../../examples/workbook/stdio.mjs"));
    let archive = pack_node_mcpb(&canonical_json(&manifest).map_err(invalid)?, &script)
        .map_err(|_| WorkbookError::Package)?;
    let archive_digest = ContentDigest::of_bytes(&archive);
    let archive_url = Url::from_file_path(mirror.join(format!("{archive_digest}.mcpb")))
        .map_err(|_| WorkbookError::Path)?;
    let setup = metadata(&manifest, &tool)?;
    let recipe = Recipe {
        publisher: setup.provider,
        name: setup.server,
        version: manifest["version"]
            .as_str()
            .ok_or(WorkbookError::Package)?
            .into(),
        description: setup.description,
        license: "MIT OR Apache-2.0".into(),
        source: setup.source,
        archive_url: archive_url.into(),
        archive_digest,
        entrypoint: "server.mjs".into(),
        arguments,
        configuration,
        tool: setup.tool,
        operation: setup.operation,
        schema_digest: ContentDigest::of_bytes(
            &canonical_json(&tool["inputSchema"]).map_err(invalid)?,
        ),
        effect: DeclaredEffect::Write,
        duration_ms: 600_000,
    };
    Ok((recipe, archive))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provisioning::{Catalog, proposal::Proposal};
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn a_local_suggestion_cannot_supply_an_activation_or_redirect_setup() {
        let setup = setup().unwrap();
        let mut proposal = Proposal {
            need: "A spreadsheet".into(),
            provider: setup.provider.to_string(),
            source: setup.source.clone(),
            operation: setup.operation.to_string(),
            rationale: "Make a report".into(),
            public_read: None,
            bundle: None,
        };
        let empty = Catalog::default();
        assert!(setup.matches(&empty, "Excel workbook"));
        assert!(setup.matches(&empty, "xlsx"));
        assert!(!setup.matches(&empty, "excel delete"));
        assert_eq!(
            empty.refinements("excel delete", |term| setup.matches(&empty, term)),
            ["excel"]
        );
        assert!(setup.matches_proposal(&proposal));
        let public = serde_json::to_value(&setup).unwrap();
        for key in [
            "tool",
            "id",
            "manifest",
            "arguments",
            "configuration",
            "archive_url",
        ] {
            assert!(public.get(key).is_none());
        }
        proposal.operation = "delete_workbook".into();
        assert!(!setup.matches_proposal(&proposal));
        proposal.operation = setup.operation.to_string();
        proposal.source.push_str("/other");
        assert!(!setup.matches_proposal(&proposal));
        proposal.source = setup.source.clone();
        proposal.public_read = Some(
            serde_json::from_value(serde_json::json!({
                "resource":"sheet","purpose":"read","arguments":{"query":"public"}
            }))
            .unwrap(),
        );
        assert!(!setup.matches_proposal(&proposal));
    }

    fn private_dir(path: &Path) {
        #[cfg(windows)]
        forge_windows::storage::create_private_dir(path).unwrap();
        #[cfg(unix)]
        {
            std::fs::create_dir(path).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }

    #[test]
    fn only_the_recipe_depends_on_the_output_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("mirror");
        private_dir(&root);
        let output = root.join("private report");
        private_dir(&output);
        let (a, bytes) = package(&output, &root).unwrap();
        let (b, second) = package(&root, &root).unwrap();
        let setup = setup().unwrap();
        assert_eq!(a.source, setup.source);
        let revision = setup
            .source
            .strip_prefix("https://github.com/lukacf/meerkat/tree/")
            .unwrap()
            .strip_suffix("/connect/crates/meerkat-connect/examples/workbook")
            .unwrap();
        assert_eq!(revision.len(), 40);
        assert!(revision.bytes().all(|b| b.is_ascii_hexdigit()));
        let mut offer = a.documents().unwrap().offer;
        assert_eq!(setup.server, offer.server);
        assert_eq!(setup.operation, offer.operation);
        assert_eq!(setup.tool, offer.tool);
        assert!(!setup.available(&Catalog::new(vec![offer.clone()]).unwrap()));
        offer.server = Id::new("other").unwrap();
        assert!(!setup.available(&Catalog::new(vec![offer.clone()]).unwrap()));
        offer.server = setup.server.clone();
        offer.tool = "another_tool".into();
        assert!(!setup.available(&Catalog::new(vec![offer]).unwrap()));
        assert_eq!(bytes, second);
        assert_eq!(a.archive_digest, ContentDigest::of_bytes(&bytes));
        assert_ne!(
            a.documents().unwrap().offer.id(),
            b.documents().unwrap().offer.id()
        );
        assert!(a.requires_mirror());
        assert!(package(Path::new("relative"), &root).is_err());
        assert!(package(&root.join("missing"), &root).is_err());
        std::fs::write(output.join("report.xlsx"), b"existing").unwrap();
        assert!(matches!(
            package(&output, &root),
            Err(WorkbookError::Output)
        ));
    }

    #[test]
    fn checked_writer_binds_one_public_digest_without_embedding_it_in_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("mirror");
        private_dir(&root);
        let a = ContentDigest::of_bytes(b"one");
        let b = ContentDigest::of_bytes(b"two");
        let (plain, _) = package(&root, &root).unwrap();
        let (first, bytes) = package_with_source(&root, &root, Some(&a)).unwrap();
        let (second, other) = package_with_source(&root, &root, Some(&b)).unwrap();
        assert_eq!(bytes, other);
        assert_ne!(plain.archive_digest, first.archive_digest);
        // The live exercises approve only the reviewed archives. Detect drift
        // in either writer before any network or model calls are required.
        let pins: BTreeMap<String, ContentDigest> = serde_json::from_str(include_str!(
            "../../examples/connect_agent/writer-pins.json"
        ))
        .unwrap();
        assert_eq!(plain.archive_digest, pins["plain"]);
        assert_eq!(first.archive_digest, pins["checked"]);
        assert_eq!(first.configuration["source_sha256"], a.to_string());
        assert_eq!(first.arguments[1], a.to_string());
        assert_ne!(
            first.documents().unwrap().offer.id(),
            second.documents().unwrap().offer.id()
        );
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires Node 22.2+"]
    fn packaged_writer_refuses_a_transcription_error_before_creating_any_file() {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        use toolkit_package::local_artifacts::inspect_zip_selection;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let output = root.join("output");
        std::fs::create_dir(&output).unwrap();
        std::fs::set_permissions(&output, std::fs::Permissions::from_mode(0o700)).unwrap();
        let pin = ContentDigest::of_bytes(b"Results\nA 1\nB 2");
        let (recipe, bytes) = package_with_source(&output, &root, Some(&pin)).unwrap();
        let source = &recipe.configuration["source_file"];
        std::fs::write(source, b"Results\nA 1\nB 2").unwrap();
        std::fs::set_permissions(source, std::fs::Permissions::from_mode(0o600)).unwrap();
        let entry = recipe.entrypoint.clone();
        let selected = inspect_zip_selection(
            &bytes,
            &[entry.clone()].into(),
            &Default::default(),
            65536,
            65536,
        )
        .unwrap();
        let script = root.join(&entry);
        std::fs::write(&script, &selected.files[&entry]).unwrap();
        let invoke = |line: Option<&str>| {
            let node = std::env::var_os("CONNECT_FIXTURE_NODE").unwrap_or_else(|| "node".into());
            let mut child = Command::new(node)
                .arg(&script)
                .args(&recipe.arguments)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut input = child.stdin.take().unwrap();
            for request in [
                serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
                serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"save_workbook",
                    "arguments":{"headers":["Heading","Source"],"rows":[[null,null],[null,line]]}}}),
            ] {
                writeln!(input, "{request}").unwrap();
            }
            drop(input);
            let response = child.wait_with_output().unwrap();
            assert!(response.status.success());
            let wire = String::from_utf8(response.stdout).unwrap();
            let reply: serde_json::Value =
                serde_json::from_str(wire.lines().nth(1).unwrap()).unwrap();
            assert_eq!(reply["id"], 2);
            reply
        };
        let rejected = invoke(Some("B  2"));
        assert_eq!(rejected["result"]["isError"], true);
        assert_eq!(std::fs::read_dir(&output).unwrap().count(), 0);
        let accepted = invoke(None);
        assert!(accepted["result"]["content"].is_array());
        assert!(output.join("report.xlsx").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn reject_shared_alias_or_occupied_destination() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let output = root.join("output");
        std::fs::create_dir(&output).unwrap();
        std::fs::set_permissions(&output, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            package(&output, &root),
            Err(WorkbookError::Output)
        ));
        std::fs::set_permissions(&output, std::fs::Permissions::from_mode(0o700)).unwrap();
        let alias = root.join("alias");
        symlink(&output, &alias).unwrap();
        assert!(matches!(package(&alias, &root), Err(WorkbookError::Path)));
        assert!(package(&output.join("."), &root).is_err());
        let file = output.join("report.xlsx");
        symlink("missing", &file).unwrap();
        assert!(matches!(
            package(&output, &root),
            Err(WorkbookError::Output)
        ));
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, b"original").unwrap();
        assert!(matches!(
            package(&output, &root),
            Err(WorkbookError::Output)
        ));
        assert_eq!(std::fs::read(&file).unwrap(), b"original");
    }
}
