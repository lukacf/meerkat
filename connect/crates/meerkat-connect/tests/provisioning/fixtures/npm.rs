// Build two trusted fixture tarballs locally. No npm CLI or registry.
use super::fixture_npm as npm;
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
use toolkit_package::canonical_json;

const NAME: &str = "@example/server";
const VERSION: &str = "1.2.3";

fn archive(manifest: &Value, script: &str) -> Vec<u8> {
    let manifest = canonical_json(manifest).unwrap();
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (name, content) in [
        ("package/package.json", manifest.as_slice()),
        ("package/main.mjs", script.as_bytes()),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(content.len() as u64);
        header.set_cksum();
        tar.append_data(&mut header, name, content).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

fn inputs() -> (Vec<u8>, Vec<Vec<u8>>) {
    let server = json!({
        "name":NAME, "version":VERSION, "bin":"main.mjs", "license":"MIT",
        "dependencies":{"fixture-data":"^2.0.0"}
    });
    let dependency = json!({"name":"fixture-data","version":"2.0.1","exports":"./main.mjs"});
    let main = concat!(
        "import { tool, invoke } from 'fixture-data';\n",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/workbook/stdio.mjs"
        )),
    );
    let data = r#"
        export const tool = { name: 'read', inputSchema: {
            type: 'object', properties: {key: {type: 'string', enum: ['today']}},
            required: ['key'], additionalProperties: false
        }};
        export function invoke({key}) { return {key, value: 42}; }
    "#;
    let mut packages = json!({"":{"dependencies":{(NAME):VERSION}}});
    let mut archives = Vec::new();
    for (manifest, script) in [(server, main), (dependency, data)] {
        let blob = archive(&manifest, script);
        let name = manifest["name"].as_str().unwrap();
        let version = manifest["version"].as_str().unwrap();
        let mut row = json!({
            "version":version, "resolved":npm::tarball_url(name,version),
            "integrity":format!("sha512-{}", STANDARD.encode(Sha512::digest(&blob)))
        });
        if let Some(deps) = manifest.get("dependencies") {
            row["dependencies"] = deps.clone();
        }
        packages[format!("node_modules/{name}")] = row;
        archives.push(blob);
    }
    let lock = canonical_json(&json!({"lockfileVersion":3, "packages":packages})).unwrap();
    (lock, archives)
}

pub fn bundle() -> npm::NpmBundle {
    let (lock, archives) = inputs();
    npm::inspect(NAME, VERSION, &lock, &archives).unwrap()
}

pub fn bytes() -> Vec<u8> {
    let (lock, archives) = inputs();
    toolkit_package::local_artifacts::npm::pack(NAME, VERSION, &lock, &archives)
        .unwrap()
        .bytes
}
