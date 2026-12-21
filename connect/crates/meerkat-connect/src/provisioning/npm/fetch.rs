//! Acquire a single operator-selected npm release for offline inspection.
//! Only ordinary registry dependencies are supported. The host constructs
//! every request, pins the actual tree and checks archives without running
//! npm, any package script or a server.
use super::{NpmBundle, inspect, matches, tarball_url, valid_name, valid_range, valid_selection};
use crate::public_https::{PublicUrl, identity_encoding};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{StreamExt, TryStreamExt, stream};
use reqwest::{Client, StatusCode, header};
use semver::Version;
use serde::{Deserialize, Serialize, de};
use serde_json::{json, value::RawValue};
use sha2::{Digest, Sha512};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

const REGISTRY: &str = "https://registry.npmjs.org";
const ABBREVIATED: &str = "application/vnd.npm.install-v1+json";
const MIB: usize = 1 << 20;
const MAX_ROWS: usize = 254;
const MAX_EDGES: usize = 4096;
const PARALLEL: usize = 6;
const DEADLINE: Duration = Duration::from_secs(120);

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FetchError {
    #[error("Choose a public npm package and an exact version.")]
    Selection,
    #[error("Could not retrieve this release and its dependencies from the public npm registry.")]
    Registry,
    #[error("The npm registry metadata or release address could not be verified.")]
    Metadata,
    #[error("This release requires an unsupported dependency or installation step.")]
    Unsupported,
    #[error("The npm dependency tree or download exceeds the host's limits.")]
    Limit,
    #[error("An npm archive failed its registry SHA-512 integrity check.")]
    Integrity,
    #[error("The npm package and dependency archives could not be verified for local use.")]
    Inspection,
    #[error("The npm registry review timed out. Try again.")]
    Timeout,
}

type Result<T> = std::result::Result<T, FetchError>;

/// Call only after the operator approves contacting registry.npmjs.org for
/// this exact selection and its dependencies. The returned bundle still
/// requires independent review before any launch or installation.
pub async fn acquire(package: &str, version: &str) -> Result<NpmBundle> {
    if !valid_selection(package, version) {
        return Err(FetchError::Selection);
    }
    tokio::time::timeout(DEADLINE, async {
        // One DNS-pinned client across the entire review. No redirects,
        // ambient proxy, user npm configuration, cookies or authorization.
        let client = PublicUrl::parse(REGISTRY)
            .map_err(|_| FetchError::Registry)?
            .client()
            .await
            .map_err(|_| FetchError::Registry)?;
        let tree = resolve(&client, package, version).await?;
        let lock = lockfile(package, version, &tree)?;
        let budget = AtomicUsize::new(128 * MIB);
        let archives: Vec<Vec<u8>> = stream::iter(artifacts(&tree)?)
            .map(|(url, pin)| {
                let client = &client;
                let budget = &budget;
                async move {
                    let bytes =
                        get(client, &url, "application/octet-stream", 64 * MIB, budget).await?;
                    verify(&bytes, &pin)?;
                    Ok::<_, FetchError>(bytes)
                }
            })
            .buffered(PARALLEL)
            .try_collect()
            .await?;
        let (package, version) = (package.to_owned(), version.to_owned());
        tokio::task::spawn_blocking(move || {
            inspect(&package, &version, &lock, &archives).map_err(|_| FetchError::Inspection)
        })
        .await
        .map_err(|_| FetchError::Inspection)?
    })
    .await
    .map_err(|_| FetchError::Timeout)?
}

async fn get(
    client: &Client,
    url: &str,
    accept: &str,
    limit: usize,
    budget: &AtomicUsize,
) -> Result<Vec<u8>> {
    let mut response = client
        .get(url)
        .header(header::ACCEPT, accept)
        .header(header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .map_err(|_| FetchError::Registry)?;
    if response.status() != StatusCode::OK || !identity_encoding(response.headers()) {
        return Err(FetchError::Registry);
    }
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(FetchError::Limit);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| FetchError::Registry)? {
        if chunk.len() > limit - bytes.len() {
            return Err(FetchError::Limit);
        }
        budget
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                n.checked_sub(chunk.len())
            })
            .map_err(|_| FetchError::Limit)?;
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn verify(bytes: &[u8], pin: &str) -> Result<()> {
    if pin != format!("sha512-{}", STANDARD.encode(Sha512::digest(bytes))) {
        return Err(FetchError::Integrity);
    }
    Ok(())
}

// Keep unselected historical releases as bounded JSON text. Reject duplicate
// version keys instead of silently picking a different release by map order.
#[derive(Deserialize)]
struct Catalog {
    name: String,
    #[serde(deserialize_with = "versions")]
    versions: Vec<(Version, Box<RawValue>)>,
}

fn versions<'de, D: de::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Vec<(Version, Box<RawValue>)>, D::Error> {
    struct Versions;
    impl<'de> de::Visitor<'de> for Versions {
        type Value = Vec<(Version, Box<RawValue>)>;
        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("distinct npm releases")
        }
        fn visit_map<M: de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> std::result::Result<Self::Value, M::Error> {
            let mut rows = BTreeMap::new();
            while let Some((key, data)) = map.next_entry::<String, Box<RawValue>>()? {
                if rows.len() == 8192 || rows.insert(key, data).is_some() {
                    return Err(de::Error::custom("ambiguous or oversized release history"));
                }
            }
            let mut rows: Vec<_> = rows
                .into_iter()
                .filter(|(key, _)| key.len() <= 128)
                .filter_map(|(key, data)| Some((Version::parse(&key).ok()?, data)))
                .collect();
            rows.sort_unstable_by(|a, b| b.0.cmp(&a.0));
            Ok(rows)
        }
    }
    input.deserialize_map(Versions)
}

fn metadata_url(package: &str) -> Result<String> {
    if !valid_name(package) {
        return Err(FetchError::Selection);
    }
    Ok(format!("{REGISTRY}/{}", package.replace('/', "%2f")))
}

async fn metadata(
    client: &Client,
    name: String,
    budget: &AtomicUsize,
) -> Result<(String, Catalog)> {
    let bytes = get(client, &metadata_url(&name)?, ABBREVIATED, 8 * MIB, budget).await?;
    let catalog: Catalog = serde_json::from_slice(&bytes).map_err(|_| FetchError::Metadata)?;
    if catalog.name != name {
        return Err(FetchError::Metadata);
    }
    Ok((name, catalog))
}

#[derive(Deserialize, Serialize, Default)]
struct Peer {
    #[serde(default)]
    optional: bool,
}

type Specs = BTreeMap<String, String>;

#[derive(Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Dependencies {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    dependencies: Specs,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    optional_dependencies: Specs,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    peer_dependencies: Specs,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    peer_dependencies_meta: BTreeMap<String, Peer>,
}

#[derive(Serialize)]
struct Entry {
    version: String,
    integrity: String,
    resolved: String,
    #[serde(flatten)]
    deps: Dependencies,
}

impl Catalog {
    fn select(&self, spec: &str, exact: bool) -> Result<Entry> {
        let (version, raw) = self
            .versions
            .iter()
            .find(|(version, _)| {
                if exact {
                    version.to_string() == spec
                } else {
                    matches(spec, &version.to_string())
                }
            })
            .ok_or(FetchError::Unsupported)?;
        let version = version.to_string();
        if !valid_selection(&self.name, &version) {
            return Err(FetchError::Metadata);
        }
        if raw.get().len() > MIB {
            return Err(FetchError::Limit);
        }
        let doc = toolkit_package::strict_mcpb_json(raw.get().as_bytes())
            .map_err(|_| FetchError::Metadata)?;
        let resolved = tarball_url(&self.name, &version);
        if doc["name"] != self.name
            || doc["version"] != version
            || doc["dist"]["tarball"] != resolved
        {
            return Err(FetchError::Metadata);
        }
        if [
            "os",
            "cpu",
            "libc",
            "gypfile",
            "bundleDependencies",
            "bundledDependencies",
        ]
        .iter()
        .any(|field| doc.get(field).is_some())
            || ["hasInstallScript", "_hasShrinkwrap"]
                .iter()
                .any(|key| doc.get(key).is_some_and(|v| v != false))
            || ["preinstall", "install", "postinstall"]
                .iter()
                .any(|k| doc["scripts"].get(k).is_some())
        {
            return Err(FetchError::Unsupported);
        }
        let integrity = doc["dist"]["integrity"]
            .as_str()
            .ok_or(FetchError::Integrity)?;
        if !integrity.strip_prefix("sha512-").is_some_and(|s| {
            s.len() == 88 && STANDARD.decode(s).is_ok_and(|bytes| bytes.len() == 64)
        }) {
            return Err(FetchError::Integrity);
        }
        let integrity = integrity.to_owned();
        let deps = serde_json::from_value(doc).map_err(|_| FetchError::Metadata)?;
        Ok(Entry {
            version,
            integrity,
            resolved,
            deps,
        })
    }
}

type Tree = BTreeMap<String, Entry>;

struct Need {
    parent: String,
    name: String,
    spec: String,
}

fn parent(path: &str) -> &str {
    path.rsplit_once("/node_modules/")
        .map_or("", |(prefix, _)| prefix)
}

impl Need {
    // Reuse an existing reachable version. Hoist a new name to the root
    // and put a conflicting version directly below the requesting package.
    fn location(&self, tree: &Tree) -> Result<Option<String>> {
        let mut owner = self.parent.as_str();
        loop {
            let path = if owner.is_empty() {
                format!("node_modules/{}", self.name)
            } else {
                format!("{owner}/node_modules/{}", self.name)
            };
            if let Some(entry) = tree.get(&path) {
                if matches(&self.spec, &entry.version) {
                    return Ok(None);
                }
                if owner == self.parent {
                    return Err(FetchError::Unsupported);
                }
                return Ok(Some(format!("{}/node_modules/{}", self.parent, self.name)));
            }
            if owner.is_empty() {
                return Ok(Some(path));
            }
            owner = parent(owner);
        }
    }
}

fn expand(
    tree: &mut Tree,
    catalogs: &BTreeMap<String, Catalog>,
    needs: Vec<Need>,
    remaining: &mut usize,
) -> Result<Vec<Need>> {
    let mut next = Vec::new();
    for need in needs {
        let Some(path) = need.location(tree)? else {
            continue;
        };
        if tree.len() >= MAX_ROWS || path.len() > 240 {
            return Err(FetchError::Limit);
        }
        let catalog = catalogs.get(&need.name).ok_or(FetchError::Metadata)?;
        let row = catalog.select(&need.spec, tree.is_empty())?;
        let deps = &row.deps;
        // Count all recorded specs, including optional entries that won't
        // trigger a request. A repeated release still costs a lockfile row.
        let count = deps.dependencies.len()
            + deps.optional_dependencies.len()
            + deps.peer_dependencies.len()
            + deps.peer_dependencies_meta.len();
        *remaining = remaining.checked_sub(count).ok_or(FetchError::Limit)?;
        if !deps
            .peer_dependencies_meta
            .keys()
            .all(|name| valid_name(name))
            || !deps
                .optional_dependencies
                .iter()
                .all(|(name, spec)| valid_name(name) && valid_range(spec))
        {
            return Err(FetchError::Unsupported);
        }
        // Omit optional-only dependencies. Required peers must be visible
        // alongside the requester. Offline inspection repeats reachability
        // and version checks from the actual embedded package.json files.
        for (specs, peer) in [(&deps.dependencies, false), (&deps.peer_dependencies, true)] {
            for (name, spec) in specs {
                if !valid_name(name) || !valid_range(spec) {
                    return Err(FetchError::Unsupported);
                }
                if (!peer && deps.optional_dependencies.contains_key(name))
                    || (peer
                        && deps
                            .peer_dependencies_meta
                            .get(name)
                            .is_some_and(|meta| meta.optional))
                {
                    continue;
                }
                next.push(Need {
                    parent: if peer {
                        parent(&path).to_owned()
                    } else {
                        path.clone()
                    },
                    name: name.clone(),
                    spec: spec.clone(),
                });
            }
        }
        tree.insert(path, row);
    }
    Ok(next)
}

async fn resolve(client: &Client, name: &str, version: &str) -> Result<Tree> {
    let mut tree = Tree::new();
    let mut catalogs = BTreeMap::new();
    let budget = AtomicUsize::new(96 * MIB);
    let mut remaining = MAX_EDGES;
    let mut needs = vec![Need {
        parent: String::new(),
        name: name.to_owned(),
        spec: version.to_owned(),
    }];
    while !needs.is_empty() {
        let missing: BTreeSet<_> = needs
            .iter()
            .filter(|need| !catalogs.contains_key(&need.name))
            .map(|need| need.name.clone())
            .collect();
        if catalogs.len() + missing.len() > MAX_ROWS {
            return Err(FetchError::Limit);
        }
        let mut batch = stream::iter(missing)
            .map(|name| metadata(client, name, &budget))
            .buffered(PARALLEL);
        while let Some((name, catalog)) = batch.try_next().await? {
            catalogs.insert(name, catalog);
        }
        needs = expand(&mut tree, &catalogs, needs, &mut remaining)?;
    }
    Ok(tree)
}

fn lockfile(package: &str, version: &str, tree: &Tree) -> Result<Vec<u8>> {
    let mut packages = serde_json::to_value(tree).map_err(|_| FetchError::Metadata)?;
    packages[""] = json!({"dependencies":{(package):version}});
    let lock =
        serde_json::to_vec(&json!({"lockfileVersion":3,"requires":true,"packages":packages}))
            .map_err(|_| FetchError::Metadata)?;
    if lock.len() > 4 * MIB {
        return Err(FetchError::Limit);
    }
    Ok(lock)
}

fn artifacts(tree: &Tree) -> Result<BTreeMap<String, String>> {
    let mut pins = BTreeMap::new();
    for entry in tree.values() {
        if let Some(other) = pins.insert(entry.resolved.clone(), entry.integrity.clone())
            && other != entry.integrity
        {
            return Err(FetchError::Integrity);
        }
    }
    Ok(pins)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::public_https::tests::{Server, response};
    use serde_json::Value;

    const ROOT: &str = "@example/server";

    fn catalog(name: &str, releases: &[(&str, Value)]) -> Catalog {
        let mut catalog = json!({"name":name,"versions":{}});
        for (version, extra) in releases {
            let url = tarball_url(name, version);
            let pin = format!("sha512-{}", STANDARD.encode(Sha512::digest(url.as_bytes())));
            let mut row =
                json!({"name":name,"version":version,"dist":{"tarball":url,"integrity": pin}});
            row.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            catalog["versions"][version] = row;
        }
        serde_json::from_slice(&serde_json::to_vec(&catalog).unwrap()).unwrap()
    }

    fn solve(available: Vec<Catalog>) -> Result<Tree> {
        let mut remaining = MAX_EDGES;
        let mut tree = Tree::new();
        let catalogs = available.into_iter().map(|c| (c.name.clone(), c)).collect();
        let mut needs = vec![Need {
            parent: String::new(),
            name: ROOT.into(),
            spec: "1.0.0".into(),
        }];
        while !needs.is_empty() {
            needs = expand(&mut tree, &catalogs, needs, &mut remaining)?;
        }
        Ok(tree)
    }

    #[test]
    fn lock_pins_exact_root_hoists_shared_dependencies_and_nests_conflicts() -> Result<()> {
        let root = catalog(
            ROOT,
            &[
                (
                    "1.0.0",
                    json!({"dependencies":{"common":"^1","other":"1.0.0","third":"*"}}),
                ),
                ("1.1.0", json!({})),
            ],
        );
        let common = catalog(
            "common",
            &[
                ("1.0.0", json!({})),
                ("1.3.1", json!({})),
                ("1.4.0-beta.1", json!({})),
                ("2.0.0", json!({})),
            ],
        );
        let other = catalog(
            "other",
            &[(
                "1.0.0",
                json!({"dependencies":{"common":"^2","third":"1.0.0"}}),
            )],
        );
        let third = catalog(
            "third",
            &[(
                "1.0.0",
                json!({"dependencies":{"common":"2.0.0","other":"1.0.0"}}),
            )],
        );
        let tree = solve(vec![root, common, other, third])?;
        assert_eq!(tree.len(), 6);
        assert_eq!(artifacts(&tree)?.len(), 5);
        let lock: Value = serde_json::from_slice(&lockfile(ROOT, "1.0.0", &tree)?).unwrap();
        assert_eq!(lock["lockfileVersion"], 3);
        let rows = &lock["packages"];
        assert_eq!(rows[""]["dependencies"], json!({(ROOT):"1.0.0"}));
        assert_eq!(rows["node_modules/@example/server"]["version"], "1.0.0");
        assert_eq!(rows["node_modules/common"]["version"], "1.3.1");
        assert_eq!(
            rows["node_modules/other/node_modules/common"]["version"],
            "2.0.0"
        );
        assert_eq!(
            rows["node_modules/third/node_modules/common"]["version"],
            "2.0.0"
        );
        Ok(())
    }

    #[test]
    fn required_peers_must_be_visible_alongside_the_requester() -> Result<()> {
        let build = |spec: &str| {
            let root = catalog(
                ROOT,
                &[("1.0.0", json!({"dependencies":{"api":"^2","plugin":"1"}}))],
            );
            let plugin = catalog(
                "plugin",
                &[(
                    "1.0.0",
                    json!({"peerDependencies":{"api":spec,"optional":"1"},
                "peerDependenciesMeta":{"optional":{"optional":true}},
                "optionalDependencies":{"other":"2"}}),
                )],
            );
            let api = catalog("api", &[("1.0.0", json!({})), ("2.0.0", json!({}))]);
            solve(vec![root, plugin, api])
        };
        assert_eq!(build("2").unwrap().len(), 3);
        assert_eq!(build("1").err(), Some(FetchError::Unsupported));
        Ok(())
    }

    #[test]
    fn registry_content_never_chooses_a_url_or_an_install_step() {
        assert_eq!(
            metadata_url(ROOT).unwrap(),
            "https://registry.npmjs.org/@example%2fserver"
        );
        for bad in [
            "@other/../name",
            "http://other",
            "name%2fother",
            "name?x",
            ".npmrc",
        ] {
            assert!(metadata_url(bad).is_err());
        }
        for field in [
            json!({"name":"other"}),
            json!({"version":"1.0.1"}),
            json!({"dist":{"tarball":"https://example.org/other.tgz"}}),
            json!({"dist":{"tarball":tarball_url(ROOT, "1.0.0"),"integrity":"sha1-abc"}}),
            json!({"hasInstallScript":true}),
            json!({"_hasShrinkwrap":true}),
            json!({"scripts":{"postinstall":"exit"}}),
            json!({"cpu":["x64"]}),
            json!({"gypfile":true}),
            json!({"bundleDependencies":["a"]}),
            json!({"dependencies":{"name":"file:../other"}}),
            json!({"dependencies":{"@host/other":"git+https://example.org/other"}}),
        ] {
            let result = solve(vec![catalog(ROOT, &[("1.0.0", field.clone())])]);
            assert!(result.is_err(), "{field}");
        }
        assert!(
            serde_json::from_str::<Catalog>(r#"{"name":"a","versions":{"1.0.0":{},"1.0.0":{}}}"#)
                .is_err()
        );
    }

    #[test]
    fn every_archive_is_checked_even_before_offline_inspection() {
        let bytes = b"archived bytes";
        let pin = format!("sha512-{}", STANDARD.encode(Sha512::digest(bytes)));
        assert_eq!(verify(bytes, &pin), Ok(()));
        assert_eq!(verify(b"different bytes", &pin), Err(FetchError::Integrity));
        assert_eq!(verify(bytes, "sha512-"), Err(FetchError::Integrity));
    }

    #[tokio::test]
    async fn invalid_selections_fail_before_contact() {
        for (package, version) in [
            (ROOT, "latest"),
            ("@other/server", "^2"),
            ("https://example.org", "1.0.0"),
        ] {
            assert_eq!(
                acquire(package, version).await.err(),
                Some(FetchError::Selection)
            );
        }
    }

    #[tokio::test]
    async fn fetch_requires_complete_unencoded_responses_within_both_budgets() {
        for (status, headers, limit, budget, expected) in [
            ("200 OK", "Content-Length: 3\r\n", 3, 3, Ok(b"abc".to_vec())),
            (
                "200 OK",
                "Content-Length: 3\r\n",
                2,
                3,
                Err(FetchError::Limit),
            ),
            (
                "200 OK",
                "Content-Length: 3\r\n",
                3,
                2,
                Err(FetchError::Limit),
            ),
            (
                "200 OK",
                "Content-Length: 4\r\n",
                4,
                4,
                Err(FetchError::Registry),
            ),
            (
                "206 Partial Content",
                "Content-Length: 3\r\n",
                3,
                3,
                Err(FetchError::Registry),
            ),
            (
                "302 Found",
                "Location: https://example.org/other\r\n",
                3,
                3,
                Err(FetchError::Registry),
            ),
            (
                "200 OK",
                "Content-Encoding: gzip\r\n",
                3,
                3,
                Err(FetchError::Registry),
            ),
        ] {
            let server = Server::start(response(status, headers, b"abc"), false).await;
            let target = server.target("document-reader.invalid", "/example");
            let client = server
                .client(&target, true, Default::default())
                .build()
                .unwrap();
            let result = get(
                &client,
                &target.requested,
                ABBREVIATED,
                limit,
                &AtomicUsize::new(budget),
            )
            .await;
            server.finish().await;
            assert_eq!(result, expected);
        }
    }
}
