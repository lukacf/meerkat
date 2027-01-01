//! Offline npm import. Only a single Node CLI and its locked registry
//! dependencies are supported. No extraction, npm subprocess or lifecycle
//! hooks. The resulting MCPB is still untrusted and needs software review.
use super::{PreparationLimits, portable_path};
use crate::{ContentDigest, canonical_json, strict_mcpb_json};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::bufread::GzDecoder;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Read, Write},
};

mod ranges;
pub use ranges::{matches, valid_range};

/// The minimum for this import profile. A package can require a newer Node.
pub const MINIMUM_NODE: [u32; 3] = [22, 0, 0];
const MAX_BLOBS: usize = 254;
const MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_LOCK: usize = 4 * 1024 * 1024;
const MAX_MANIFEST: usize = 1024 * 1024;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ImportError {
    #[error("expected a single exact npm package in a supported v3 lock")]
    Lock,
    #[error("npm package or dependency differs from the locked selection")]
    Integrity,
    #[error("unsupported or malformed npm tarball")]
    Archive,
    #[error("npm closure exceeds the import limits")]
    Limit,
    #[error("expected a complete, reachable npm registry dependency graph")]
    Graph,
    #[error("unsupported npm setup, platform or Node runtime requirement")]
    Requirements,
    #[error("expected a single JavaScript bin in the selected npm package")]
    Entrypoint,
}

type Result<T> = std::result::Result<T, ImportError>;

#[derive(Clone, Debug, Serialize)]
pub struct PackageReview {
    pub path: String,
    pub package: String,
    pub version: String,
    pub integrity: String,
    pub sha256: ContentDigest,
}

/// An inert projection for inspection. This does not approve the package.
pub struct Packed {
    pub bytes: Vec<u8>,
    pub packages: Vec<PackageReview>,
    pub entrypoint: String,
    pub description: String,
    pub server: String,
    pub license: String,
}

pub fn valid_name(package: &str) -> bool {
    let part = |s: &str| {
        s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-.".contains(&b))
            && !s.ends_with('.')
            && !matches!(s, "node_modules" | "favicon.ico")
    };
    package.len() <= 214
        && match package.strip_prefix('@') {
            Some(scoped) => scoped
                .split_once('/')
                .is_some_and(|(scope, name)| part(scope) && part(name)),
            None => part(package),
        }
}

pub fn valid_selection(package: &str, version: &str) -> bool {
    valid_name(package) && version.len() <= 128 && semver::Version::parse(version).is_ok()
}

/// Only for previously validated package names and exact versions.
pub fn tarball_url(package: &str, version: &str) -> String {
    let leaf = package.rsplit('/').next().unwrap_or_default();
    format!("https://registry.npmjs.org/{package}/-/{leaf}-{version}.tgz")
}

fn lock_name<'a>(path: &'a str, rows: &serde_json::Map<String, Value>) -> Result<&'a str> {
    let (parent, name) = path.rsplit_once("/node_modules/").unwrap_or((
        "",
        path.strip_prefix("node_modules/")
            .ok_or(ImportError::Lock)?,
    ));
    if !valid_name(name) || !rows.contains_key(parent) || path.len() > 240 {
        return Err(ImportError::Lock);
    }
    Ok(name)
}

fn graph(
    package: &str,
    version: &str,
    lock: &Value,
    blobs: &BTreeMap<String, (&[u8], ContentDigest)>,
) -> Result<BTreeMap<String, PackageReview>> {
    let rows = lock["packages"].as_object().ok_or(ImportError::Lock)?;
    let root = rows.get("").ok_or(ImportError::Lock)?;
    let primary = format!("node_modules/{package}");
    let local = root["dependencies"] == json!({(package):"file:./artifact.tgz"});
    if lock["lockfileVersion"] != 3
        || rows.len() > MAX_BLOBS + 1
        || !rows.contains_key(&primary)
        || (!local && root["dependencies"] != json!({(package):version}))
        || [
            "devDependencies",
            "peerDependencies",
            "optionalDependencies",
            "link",
            "workspaces",
        ]
        .iter()
        .any(|key| root.get(key).is_some())
    {
        return Err(ImportError::Lock);
    }
    let mut result = BTreeMap::new();
    for (path, row) in rows.iter().filter(|(p, _)| !p.is_empty()) {
        let name = lock_name(path, rows)?;
        let v = row["version"].as_str().ok_or(ImportError::Lock)?;
        let expected = if local && path == &primary {
            "file:artifact.tgz".into()
        } else {
            tarball_url(name, v)
        };
        if !valid_selection(name, v)
            || (path == &primary && v != version)
            || row["resolved"] != expected
            || row.get("name").is_some_and(|declared| declared != name)
            || ["link", "inBundle", "dev", "devOptional", "hasInstallScript"]
                .iter()
                .any(|key| row.get(key).is_some_and(|v| v != false))
        {
            return Err(ImportError::Lock);
        }
        let integrity = row["integrity"].as_str().ok_or(ImportError::Lock)?;
        if integrity.len() != 95 || !integrity.starts_with("sha512-") {
            return Err(ImportError::Integrity);
        }
        result.insert(
            path.clone(),
            PackageReview {
                path: path.clone(),
                package: name.to_owned(),
                version: v.into(),
                integrity: integrity.into(),
                sha256: blobs
                    .get(integrity)
                    .ok_or(ImportError::Integrity)?
                    .1
                    .clone(),
            },
        );
    }
    Ok(result)
}

// Expand into memory with an actual output budget. tar::Archive is never
// asked to materialize a path. Validate the effective path (including
// PAX and GNU long names) and copy only regular-file bytes.
fn files(raw: &[u8], budget: &mut usize, max_files: usize) -> Result<BTreeMap<String, Vec<u8>>> {
    let invalid = |_| ImportError::Archive;
    let mut gz = GzDecoder::new(raw);
    let mut data = Vec::new();
    gz.by_ref()
        .take(*budget as u64 + 1)
        .read_to_end(&mut data)
        .map_err(invalid)?;
    *budget = budget.checked_sub(data.len()).ok_or(ImportError::Limit)?;
    if !gz.into_inner().is_empty() || data.len() % 512 != 0 || !data.ends_with(&[0; 1024]) {
        return Err(ImportError::Archive);
    }
    let mut archive = tar::Archive::new(data.as_slice());
    let mut result = BTreeMap::new();
    for item in archive.entries().map_err(invalid)? {
        let mut entry = item.map_err(invalid)?;
        if !entry.header().entry_type().is_file() || entry.link_name_bytes().is_some() {
            return Err(ImportError::Archive);
        }
        if let Some(extensions) = entry.pax_extensions().map_err(invalid)? {
            let mut keys = BTreeSet::new();
            for field in extensions {
                let key = field.map_err(invalid)?.key_bytes();
                if keys.len() == 64 || key.starts_with(b"GNU.sparse") || !keys.insert(key) {
                    return Err(ImportError::Archive);
                }
            }
        }
        let path = entry.path_bytes();
        let relative = std::str::from_utf8(&path)
            .ok()
            .and_then(|s| s.strip_prefix("package/"))
            .ok_or(ImportError::Archive)?;
        let parts = portable_path(relative, 240).map_err(|_| ImportError::Archive)?;
        if parts
            .iter()
            .any(|part| part.eq_ignore_ascii_case("node_modules"))
            || relative.ends_with(".node")
            || matches!(relative, "binding.gyp" | "npm-shrinkwrap.json")
        {
            return Err(ImportError::Requirements);
        }
        let relative = relative.to_owned();
        if result.len() >= max_files
            || entry.size() > PreparationLimits::default().maximum_file_bytes
            || (relative == "package.json" && entry.size() > MAX_MANIFEST as u64)
        {
            return Err(ImportError::Limit);
        }
        let mut contents = Vec::new();
        entry.read_to_end(&mut contents).map_err(invalid)?;
        if contents.len() as u64 != entry.size() || result.insert(relative, contents).is_some() {
            return Err(ImportError::Archive);
        }
    }
    if archive.into_inner().iter().any(|byte| *byte != 0) {
        return Err(ImportError::Archive);
    }
    Ok(result)
}

fn bin(manifest: &Value) -> Result<&str> {
    let bin = match &manifest["bin"] {
        Value::Object(map) if map.len() == 1 => map.values().next().and_then(Value::as_str),
        value => value.as_str(),
    }
    .ok_or(ImportError::Entrypoint)?;
    let path = bin.strip_prefix("./").unwrap_or(bin);
    if ![".js", ".mjs", ".cjs"]
        .iter()
        .any(|suffix| path.ends_with(suffix))
    {
        return Err(ImportError::Entrypoint);
    }
    Ok(path)
}

fn requirements(manifest: &Value, minimum: &mut semver::Version) -> Result<()> {
    if [
        "os",
        "cpu",
        "libc",
        "gypfile",
        "bundledDependencies",
        "bundleDependencies",
        "workspaces",
    ]
    .iter()
    .any(|key| manifest.get(key).is_some())
        || ["preinstall", "install", "postinstall"]
            .iter()
            .any(|key| manifest["scripts"].get(key).is_some())
    {
        return Err(ImportError::Requirements);
    }
    let Some(node) = manifest["engines"].get("node") else {
        return Ok(());
    };
    let range = node.as_str().ok_or(ImportError::Requirements)?;
    if range == "*" {
        return Ok(());
    }
    // MCPB can enforce one inclusive minimum. Accept a disjunction only
    // when a whole branch guarantees support above our selected floor.
    let floor = range
        .split("||")
        .filter_map(|branch| {
            let bound = branch.trim().strip_prefix(">=")?.trim();
            let cmp = semver::Comparator::parse(&format!(">={bound}")).ok()?;
            Some(semver::Version::new(
                cmp.major,
                cmp.minor.unwrap_or(0),
                cmp.patch.unwrap_or(0),
            ))
        })
        .min()
        .ok_or(ImportError::Requirements)?;
    *minimum = minimum.clone().max(floor);
    Ok(())
}

// Follow the same nearest-parent node_modules lookup as a Node import. Do
// not use lockfile dependency claims in lieu of a tarball's package.json.
fn check_edges(
    path: &str,
    manifest: &Value,
    locked: &Value,
    rows: &BTreeMap<String, PackageReview>,
    budget: &mut usize,
) -> Result<Vec<String>> {
    let mut edges = Vec::new();
    for kind in ["dependencies", "peerDependencies", "optionalDependencies"] {
        // npm may remove overridden entries from dependencies in the lock.
        // Compare all effective declarations in both directions, including
        // metadata for optional peers that the resolver can leave absent.
        let declarations = |value: &Value| -> Result<serde_json::Map<String, Value>> {
            let mut deps = match value.get(kind) {
                Some(deps) => deps.as_object().ok_or(ImportError::Graph)?.clone(),
                None => serde_json::Map::new(),
            };
            if kind == "dependencies" {
                deps.retain(|name, _| manifest["optionalDependencies"].get(name).is_none());
            }
            Ok(deps)
        };
        let dependencies = declarations(manifest)?;
        if dependencies != declarations(locked)? {
            return Err(ImportError::Graph);
        }
        for (name, range) in &dependencies {
            *budget = budget.checked_sub(1).ok_or(ImportError::Limit)?;
            if kind == "peerDependencies"
                && (manifest["peerDependenciesMeta"][name]["optional"] == true)
                    != (locked["peerDependenciesMeta"][name]["optional"] == true)
            {
                return Err(ImportError::Graph);
            }
            let optional = kind == "optionalDependencies"
                || (kind == "peerDependencies"
                    && manifest["peerDependenciesMeta"][name]["optional"] == true);
            if !valid_name(name) {
                return Err(ImportError::Graph);
            }
            let mut parent = path;
            loop {
                let candidate = if parent.is_empty() {
                    format!("node_modules/{name}")
                } else {
                    format!("{parent}/node_modules/{name}")
                };
                if let Some(package) = rows.get(&candidate) {
                    if !range
                        .as_str()
                        .is_some_and(|spec| matches(spec, &package.version))
                        || (kind == "peerDependencies" && parent == path)
                    {
                        return Err(ImportError::Graph);
                    }
                    edges.push(candidate);
                    break;
                }
                if parent.is_empty() {
                    if optional {
                        break;
                    }
                    return Err(ImportError::Graph);
                }
                parent = parent
                    .rsplit_once("/node_modules/")
                    .map_or("", |(prefix, _)| prefix);
            }
        }
    }
    Ok(edges)
}

/// Reconstruct the exact Node tree in memory. All retained blobs, the lock,
/// and every package placement are bound by the resulting bundle digest.
pub fn pack(package: &str, version: &str, lock: &[u8], archives: &[Vec<u8>]) -> Result<Packed> {
    if lock.len() > MAX_LOCK || !valid_selection(package, version) {
        return Err(ImportError::Lock);
    }
    let document = strict_mcpb_json(lock).map_err(|_| ImportError::Lock)?;
    if archives.len() > MAX_BLOBS || archives.iter().map(Vec::len).sum::<usize>() > MAX_BYTES {
        return Err(ImportError::Limit);
    }
    let mut blobs = BTreeMap::new();
    for raw in archives {
        let sri = format!("sha512-{}", STANDARD.encode(Sha512::digest(raw)));
        if blobs
            .insert(sri, (raw.as_slice(), ContentDigest::of_bytes(raw)))
            .is_some()
        {
            return Err(ImportError::Integrity);
        }
    }
    let rows = graph(package, version, &document, &blobs)?;
    let used = rows
        .values()
        .map(|row| &row.integrity)
        .collect::<BTreeSet<_>>();
    if used.len() != blobs.len() {
        return Err(ImportError::Integrity);
    }
    let primary = format!("node_modules/{package}");
    let limits = PreparationLimits::default();
    let mut budget = MAX_BYTES;
    let mut edge_budget = 4096;
    let mut edges = BTreeMap::new();
    let mut entrypoint = String::new();
    let mut license = String::new();
    let [major, minor, patch] = MINIMUM_NODE.map(u64::from);
    let mut minimum = semver::Version::new(major, minor, patch);
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .last_modified_time(zip::DateTime::default())
        .unix_permissions(0o644);
    let mut remaining = limits.maximum_entries - 2;
    let mut add = |path: &str, bytes: &[u8]| -> Result<()> {
        portable_path(path, limits.maximum_path_bytes).map_err(|_| ImportError::Archive)?;
        zip.start_file(path, options)
            .map_err(|_| ImportError::Archive)?;
        zip.write_all(bytes).map_err(|_| ImportError::Archive)
    };
    for (path, row) in &rows {
        let files = files(blobs[&row.integrity].0, &mut budget, remaining)?;
        remaining -= files.len();
        let manifest = strict_mcpb_json(files.get("package.json").ok_or(ImportError::Archive)?)
            .map_err(|_| ImportError::Archive)?;
        if manifest["name"] != row.package || manifest["version"] != row.version {
            return Err(ImportError::Integrity);
        }
        requirements(&manifest, &mut minimum)?;
        edges.insert(
            path.clone(),
            check_edges(
                path,
                &manifest,
                &document["packages"][path],
                &rows,
                &mut edge_budget,
            )?,
        );
        if path == &primary {
            let bin = bin(&manifest)?;
            if files.get(bin).is_none_or(Vec::is_empty) {
                return Err(ImportError::Entrypoint);
            }
            entrypoint = format!("{path}/{bin}");
            license = manifest["license"]
                .as_str()
                .filter(|s| {
                    !s.trim().is_empty()
                        && s.len() <= 256
                        && s.is_ascii()
                        && !s.chars().any(char::is_control)
                })
                .unwrap_or("NOASSERTION")
                .into();
        }
        for (relative, contents) in files {
            add(&format!("{path}/{relative}"), &contents)?;
        }
    }
    let mut pending = vec![primary];
    let mut seen = BTreeSet::new();
    while let Some(path) = pending.pop() {
        if seen.insert(path.clone()) {
            pending.extend(edges.remove(&path).ok_or(ImportError::Graph)?);
        }
    }
    if !edges.is_empty() {
        return Err(ImportError::Graph);
    }

    let digest = ContentDigest::of_bytes(lock);
    let server = format!("npm-{}", &digest.as_str()[..24]);
    let description = format!("npm package {package}@{version}");
    // Preserve existing Unix archive bytes and review pins. Windows imports
    // require their own review and an explicit Windows compatibility declaration.
    let platforms = if cfg!(windows) {
        &["win32"][..]
    } else {
        &["linux", "darwin"][..]
    };
    let manifest = json!({
        "manifest_version":"0.3", "name":server, "version":version,
        "description":description, "author":{"name":"local-npm-import"}, "license":license,
        "server":{"type":"node","entry_point":entrypoint,
                  "mcp_config":{"command":"node","args":[format!("${{__dirname}}/{entrypoint}")] }},
        "compatibility":{"platforms":platforms,"runtimes":{"node":format!(">={minimum}")}}
    });
    add(
        "manifest.json",
        &canonical_json(&manifest).map_err(|_| ImportError::Archive)?,
    )?;
    add("package-lock.json", lock)?;
    let bytes = zip.finish().map_err(|_| ImportError::Archive)?.into_inner();
    Ok(Packed {
        bytes,
        packages: rows.into_values().collect(),
        entrypoint,
        server,
        description,
        license,
    })
}

#[cfg(test)]
mod tests;
