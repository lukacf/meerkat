use super::*;
use crate::{
    ImportedMcpbManifest,
    local_artifacts::{inspect_zip_selection, materialize_inspection_zip},
};
use flate2::{Compression, write::GzEncoder};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const NAME: &str = "@example/server";
const VERSION: &str = "1.2.3";

fn blob(manifest: &Value, extra: Option<(&str, tar::EntryType)>) -> Vec<u8> {
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let mut append = |path: &str, raw: &[u8], kind: tar::EntryType| {
        let mut h = tar::Header::new_gnu();
        h.set_size(raw.len() as u64);
        h.set_mode(0o644);
        h.set_entry_type(kind);
        h.set_cksum();
        builder.append_data(&mut h, path, raw).unwrap();
    };
    append(
        "package/package.json",
        &canonical_json(manifest).unwrap(),
        tar::EntryType::Regular,
    );
    append(
        "package/dist/main.mjs",
        b"// inert test
",
        tar::EntryType::Regular,
    );
    if let Some((path, kind)) = extra {
        append(path, b"", kind);
    }
    builder.into_inner().unwrap().finish().unwrap()
}

fn primary() -> Value {
    json!({"name":NAME,"version":VERSION,"license":"MIT",
        "bin":{"server":"./dist/main.mjs"},"engines":{"node":">=22.2"},
        "dependencies":{"library":"^2.0.0"}})
}

fn fixture(manifest: &Value, extra: Option<(&str, tar::EntryType)>) -> (Value, Vec<Vec<u8>>) {
    let mut lock = json!({
        "lockfileVersion":3,
        "packages":{"":{"dependencies":{(NAME):VERSION}}}
    });
    let mut blobs = Vec::new();
    for row in [
        manifest.clone(),
        json!({"name":"library","version":"2.0.1","dependencies":{"nested":"1.1.0"}}),
        json!({"name":"nested","version":"1.1.0"}),
    ] {
        let name = row["name"].as_str().unwrap();
        let version = row["version"].as_str().unwrap();
        let path = if name == "nested" {
            "node_modules/library/node_modules/nested".into()
        } else {
            format!("node_modules/{name}")
        };
        let raw = blob(&row, if name == NAME { extra } else { None });
        lock["packages"][&path] = json!({
            "version": version,"resolved":tarball_url(name,version),
            "integrity":format!("sha512-{}",STANDARD.encode(Sha512::digest(&raw)))
        });
        for kind in [
            "dependencies",
            "optionalDependencies",
            "peerDependencies",
            "peerDependenciesMeta",
        ] {
            if let Some(v) = row.get(kind) {
                lock["packages"][&path][kind] = v.clone();
            }
        }
        blobs.push(raw);
    }
    (lock, blobs)
}

fn pack_fixture(lock: &Value, blobs: &[Vec<u8>]) -> Result<Packed> {
    pack(NAME, VERSION, &canonical_json(lock).unwrap(), blobs)
}

#[test]
fn scoped_cli_and_nested_dependency_survive_offline_listing_materialization() {
    let (lock, mut blobs) = fixture(&primary(), None);
    let packed = pack_fixture(&lock, &blobs).unwrap();
    blobs.reverse();
    assert_eq!(packed.bytes, pack_fixture(&lock, &blobs).unwrap().bytes);
    assert_eq!(packed.packages.len(), 3);
    assert_eq!(packed.license, "MIT");
    assert_eq!(
        packed.entrypoint,
        "node_modules/@example/server/dist/main.mjs"
    );
    let limits = PreparationLimits::default();
    let zip = inspect_zip_selection(
        &packed.bytes,
        &BTreeSet::from(["manifest.json".into(), "package-lock.json".into()]),
        &limits,
        4096,
        8192,
    )
    .unwrap();
    assert_eq!(
        zip.files["package-lock.json"],
        canonical_json(&lock).unwrap()
    );
    let manifest = ImportedMcpbManifest::parse(&zip.files["manifest.json"]).unwrap();
    assert_eq!(manifest.node_profile().unwrap(), [22, 2, 0]);
    assert!(
        manifest
            .node_arguments(&BTreeMap::new())
            .unwrap()
            .is_empty()
    );
    let tmp = super::super::tests::TestRoot::new();
    #[cfg(unix)]
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let dir = cap_std::fs::Dir::open_ambient_dir(tmp.path(), cap_std::ambient_authority()).unwrap();
    let pin = ContentDigest::of_bytes(&packed.bytes);
    materialize_inspection_zip(dir, &packed.bytes, &pin, &limits).unwrap();
    assert_eq!(
        fs::read(tmp.path().join("tree").join(packed.entrypoint)).unwrap(),
        b"// inert test
"
    );
    assert!(
        tmp.path()
            .join("tree/node_modules/library/node_modules/nested/package.json")
            .is_file()
    );
}

#[test]
fn exact_selection_and_lock_are_required() {
    for name in [
        "@bad/a/b",
        "evil/../name",
        "..",
        "--help",
        "A",
        "http://a",
        "@scope/",
        "a%2fb",
    ] {
        assert!(!valid_name(name));
    }
    for version in ["^1.0.0", "1.2", "latest", "file:x", "1.0.0/..", "v1.2.3"] {
        assert!(!valid_selection(NAME, version));
    }
    let (lock, blobs) = fixture(&primary(), None);
    let bytes = canonical_json(&lock).unwrap();
    assert!(pack(NAME, "1.2.4", &bytes, &blobs).is_err());
    let mut changed = blobs.clone();
    changed[0][0] ^= 1;
    assert!(matches!(
        pack_fixture(&lock, &changed),
        Err(ImportError::Integrity)
    ));
    assert!(matches!(
        pack_fixture(&lock, &blobs[..2]),
        Err(ImportError::Integrity)
    ));
    let mut extra = blobs.clone();
    extra.push(blobs[0].clone());
    assert!(matches!(
        pack_fixture(&lock, &extra),
        Err(ImportError::Integrity)
    ));
    let mut changed = lock.clone();
    changed["packages"]["node_modules/library"]["resolved"] =
        "https://other.example/library.tgz".into();
    assert!(matches!(
        pack_fixture(&changed, &blobs),
        Err(ImportError::Lock)
    ));
    changed = lock.clone();
    changed["packages"]["node_modules/library"]["version"] = "2.0.2".into();
    changed["packages"]["node_modules/library"]["resolved"] =
        tarball_url("library", "2.0.2").into();
    assert!(matches!(
        pack_fixture(&changed, &blobs),
        Err(ImportError::Integrity)
    ));
    changed = lock.clone();
    changed["packages"][""]["dependencies"][NAME] = "file:./artifact.tgz".into();
    changed["packages"]["node_modules/@example/server"]["resolved"] = "file:artifact.tgz".into();
    assert_ne!(
        pack_fixture(&changed, &blobs).unwrap().bytes,
        pack_fixture(&lock, &blobs).unwrap().bytes
    );
}

#[test]
fn require_reachable_and_matching_dependencies_in_actual_archives() {
    for deps in [
        json!({}),
        json!({"library":"^3"}),
        json!({"missing":"1"}),
        json!({"library":"file:external"}),
    ] {
        let mut manifest = primary();
        manifest["dependencies"] = deps;
        let (lock, blobs) = fixture(&manifest, None);
        assert!(matches!(
            pack_fixture(&lock, &blobs),
            Err(ImportError::Graph)
        ));
    }
    let (mut inconsistent, blobs) = fixture(&primary(), None);
    inconsistent["packages"]["node_modules/@example/server"]["dependencies"]["library"] =
        "^3.0.0".into();
    assert!(matches!(
        pack_fixture(&inconsistent, &blobs),
        Err(ImportError::Graph)
    ));
    let mut manifest = primary();
    manifest["peerDependencies"] = json!({"missing":"*"});
    let (lock, blobs) = fixture(&manifest, None);
    assert!(matches!(
        pack_fixture(&lock, &blobs),
        Err(ImportError::Graph)
    ));
    manifest["peerDependenciesMeta"] = json!({"missing":{"optional":true}});
    let (lock, blobs) = fixture(&manifest, None);
    pack_fixture(&lock, &blobs).unwrap();
}

#[test]
fn refuse_unverified_setup_and_ambiguous_entrypoints() {
    for (key, value) in [
        ("scripts", json!({"install":"ignored"})),
        ("engines", json!({"node":"<20"})),
        ("os", json!(["linux"])),
        ("bin", json!({"a":"main.js","b":"server.js"})),
        ("bin", json!("../server.js")),
        ("bin", json!("missing.js")),
    ] {
        let mut manifest = primary();
        manifest[key] = value;
        let (lock, blobs) = fixture(&manifest, None);
        assert!(pack_fixture(&lock, &blobs).is_err());
    }
    for extra in [
        ("elsewhere/path", tar::EntryType::Regular),
        (
            "package/node_modules/vendor/file.js",
            tar::EntryType::Regular,
        ),
        ("package/addon.node", tar::EntryType::Regular),
        ("package/npm-shrinkwrap.json", tar::EntryType::Regular),
        ("package/dir", tar::EntryType::Symlink),
        ("package/dir", tar::EntryType::Link),
        ("package/dist/main.mjs", tar::EntryType::Regular),
    ] {
        let (lock, blobs) = fixture(&primary(), Some(extra));
        assert!(pack_fixture(&lock, &blobs).is_err(), "{extra:?}");
    }
}

#[test]
fn long_effective_paths_must_fit_the_materialized_tree() {
    let path = format!("package/{}/file.js", "a".repeat(112));
    let (lock, blobs) = fixture(&primary(), Some((&path, tar::EntryType::Regular)));
    pack_fixture(&lock, &blobs).unwrap();
    let path = format!("package/{}/file.js", "a".repeat(211));
    let (lock, blobs) = fixture(&primary(), Some((&path, tar::EntryType::Regular)));
    assert!(matches!(
        pack_fixture(&lock, &blobs),
        Err(ImportError::Archive)
    ));
    for path in [
        "@no/cli.js",
        "node_modules/@bad/../main.js",
        "node_modules/@scope/package/@bad.js",
    ] {
        assert!(crate::check_mcpb_script_path(path).is_err());
    }
}

#[test]
fn malformed_locks_and_extra_archive_data_fail_closed() {
    let (lock, blobs) = fixture(&primary(), None);
    let lock = String::from_utf8(canonical_json(&lock).unwrap()).unwrap();
    let duplicated = lock.replacen('{', r#"{"lockfileVersion":3,"#, 1);
    assert!(matches!(
        pack(NAME, VERSION, duplicated.as_bytes(), &blobs),
        Err(ImportError::Lock)
    ));
    let mut trailing = blobs[0].clone();
    trailing.extend(&blobs[1]);
    assert!(matches!(
        files(&trailing, &mut 16384, 4),
        Err(ImportError::Archive)
    ));
    assert!(matches!(
        files(&blobs[0], &mut 1, 4),
        Err(ImportError::Limit)
    ));
    assert!(matches!(
        files(&blobs[0], &mut 16384, 1),
        Err(ImportError::Limit)
    ));
}
