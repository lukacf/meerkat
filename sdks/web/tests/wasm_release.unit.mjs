// Exercise both wasm-pack paths without downloading tools or compiling Rust.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const build = fileURLToPath(new URL("../scripts/build-wasm.mjs", import.meta.url));

// One mutable stack pointer at 8 MiB, one named spawn subtracting 16 bytes.
function linkedWasm(stack = 4) {
  const name = Buffer.from("tokio_with_wasm::glue::task::spawn::closure");
  return Buffer.from([
    0, 97, 115, 109, 1, 0, 0, 0,
    1, 4, 1, 0x60, 0, 0,
    3, 2, 1, 0,
    6, 9, 1, 0x7f, 1, 0x41, 0x80, 0x80, 0x80, stack, 0x0b,
    10, 11, 1, 9, 0, 0x23, 0, 0x41, 16, 0x6b, 0x24, 0, 0x0b,
    0, name.length + 10, 4, ...Buffer.from("name"),
    1, name.length + 3, 1, 0, name.length, ...name,
  ]);
}

test("a prelinked runtime replaces only wasm-pack's release compile", {
  skip: process.platform === "win32",
}, async (t) => {
  const root = await mkdtemp(path.join(tmpdir(), "web release "));
  t.after(() => rm(root, { recursive: true, force: true }));
  const raw = path.join(root, "input.wasm");
  const out = path.join(root, "out");
  const manifest = path.join(out, ".meerkat-wasm-build.json");
  const tool = (name, script) => writeFile(path.join(root, name),
    "#!/usr/bin/env bash\nset -euo pipefail\n" + script, { mode: 0o700 });
  await tool("wasm-opt", 'echo "wasm-opt version 117 (version_117)"');
  await tool("cargo", `
    if [[ $1 == metadata ]]; then
      echo '{"packages":[{"id":"runtime","source":null,"manifest_path":"crates/meerkat-web-runtime/Cargo.toml"}],"resolve":{"nodes":[]},"target_directory":"'"$CARGO_TARGET_DIR"'"}'
    elif [[ $1 == build && -z \${MEERKAT_WEB_RELEASE_WASM+x} ]]; then
      mkdir -p "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release"
      cp "$TMPDIR/input.wasm" "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/meerkat_web_runtime.wasm"
    else
      echo "unexpected real Cargo build" >&2
      exit 1
    fi
  `);
  await tool("wasm-pack", `
    if [[ $1 == --version ]]; then echo "wasm-pack \${PACK_VERSION:-0.13.1}"; exit; fi
    [[ "$*" == *" --target web "*" --mode no-install -- --config "* ]]
    "$CARGO" metadata --format-version 1 --manifest-path "$2/Cargo.toml" >/dev/null
    cd "$2"
    if [[ -z \${SKIP_BUILD:-} ]]; then
      cargo build --lib --release --target "\${TRIPLE:-wasm32-unknown-unknown}" --config "\${!#}"
      input="$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/meerkat_web_runtime.wasm"
    else
      input="$TMPDIR/input.wasm"
    fi
    mkdir -p "$6"
    cp "$input" "$6/meerkat_web_runtime_bg.wasm"
    touch "$6/meerkat_web_runtime.js" "$6/meerkat_web_runtime.d.ts"
  `);
  const run = (extra = {}, failure) => {
    const result = spawnSync(process.execPath, [build], {
      cwd: path.resolve(path.dirname(build), "../../.."),
      encoding: "utf8",
      env: {
        PATH: `${root}:${process.env.PATH}`, TMPDIR: root,
        CARGO: path.join(root, "cargo"), CARGO_TARGET_DIR: path.join(root, "target"),
        MEERKAT_WEB_WASM_LOCK_DIR: path.join(root, "lock"),
        MEERKAT_WEB_WASM_OUT_DIR: out, MEERKAT_WEB_WASM_PACK_MODE: "no-install",
        MEERKAT_WEB_RELEASE_WASM: raw, ...extra,
      },
    });
    assert.equal(result.status, failure ? 1 : 0, result.stderr);
    if (failure) assert.match(result.stderr, failure);
  };
  run({}, /ENOENT/);
  run({ MEERKAT_WEB_RELEASE_WASM: "relative.wasm" }, /absolute regular file/);
  await writeFile(raw, linkedWasm(1));
  run({}, /below the required 8388608/);
  await writeFile(raw, linkedWasm());
  run({ MEERKAT_WEB_WASM_OPT: "0" }, /pinned release settings/);
  run({ PACK_VERSION: "0.15.0" }, /needs wasm-pack 0.13.1/);
  run({ TRIPLE: "wrong" }, /Unexpected Cargo invocation/);
  run();
  const release = JSON.parse(await readFile(manifest, "utf8"));
  assert.deepEqual(release.build, {
    profile: "release", opt_level: "s", codegen_units: "256", wasm_opt: true,
  });
  assert.deepEqual(await readFile(path.join(out, "meerkat_web_runtime_bg.wasm")), linkedWasm());
  // Even with a matching manifest, a release must consume the supplied file.
  run({ SKIP_BUILD: "1" }, /did not consume/);
  assert.equal((await readdir(root)).some((name) =>
    name === "target" || name === "lock" || name.startsWith("meerkat-web-release-")), false);
  run({ MEERKAT_WEB_RELEASE_WASM: undefined });
  const local = JSON.parse(await readFile(manifest, "utf8"));
  assert.notEqual(local.source_hash, release.source_hash);
});
