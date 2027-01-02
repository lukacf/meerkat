#!/usr/bin/env node
// Fail-closed release-projection classifier: does <head> differ from <base>
// only by the version projection scripts/release-hook.sh writes for a
// forward patch release (x.y.z to x.y.(z+1))?
//
// Exit status: 0 projection only, 1 not a projection (or not provably one),
// 2 classification error. One implementation serves the pre-push hooks
// (scripts/pre-push-unit.sh and pre-push-machines.sh) and
// CI (scripts/ci-cargo-lanes.mjs and scripts/ci-release-evidence.mjs, which
// the CI gate and the release workflow's require_ci_green run from the
// parent commit's tree), so the hook and CI accept exactly the same diffs.
//
// Every changed path must be a modification of a regular, non-executable
// file (mode 100644 on both sides) on a projection surface, every blob must
// be valid UTF-8, and every changed byte must be the projection:
//   - Cargo.toml: [workspace.package] version and the versions of
//     [workspace.dependencies] path entries;
//   - Cargo.lock and standalone example locks (examples/<name>/Cargo.lock,
//     refreshed by scripts/example-locks.py): versions of source-less (path)
//     packages only;
//   - the documents the docs stamper owns (Markdown and MDX under docs/
//     outside docs/meta and docs/internal, README.md, the platform skill):
//     exactly the output of the base's scripts/stamp-docs-contract-version.sh
//     for the new version, so only its marker lines change;
//   - CHANGELOG.md: exactly the output of the base's
//     scripts/stamp-changelog-release.py for the new version and the date in
//     the stamped heading;
//   - the paired Connect and Forge version set, only from an aligned base:
//     replay the base's sync and pin writers against the exact SDK moves;
//   - the npm manifests and locks of the other products (ci/products.json at
//     the base): exactly the base file with each dependency range on Core's
//     npm packages (the names of Core's SDK manifests at the base) moved from
//     the old to the new version, the pins the hook moves with
//     scripts/check_inrepo_version_pins.py --write;
//   - every other projection surface (SDK manifests and generated types,
//     schemas, BUILD.bazel, other docs, ContractVersion::CURRENT): every
//     occurrence of the old version becomes the new one;
//   - MODULE.bazel.lock is proven by its own freshness gates.

import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

// CHANGELOG.md alone is over 1.6 MiB; spawnSync's 1 MiB default buffer made
// `git show` fail on it.
const GIT_MAX_BUFFER = 1024 * 1024 * 1024;
const REGULAR_FILE_MODE = "100644";
const DOCS_STAMPER = "scripts/stamp-docs-contract-version.sh";
const CHANGELOG_STAMPER = "scripts/stamp-changelog-release.py";

export class ReleaseProjectionError extends Error {}

class NotProjection extends Error {}

// Strict UTF-8: an invalid sequence is an error, and a byte-order mark stays
// part of the text, so decoded texts compare exactly as their bytes do.
function strictUtf8(bytes) {
  try {
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch {
    return null;
  }
}

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function versionParts(version) {
  const match = version.match(/^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$/);
  if (!match) return null;
  return {
    major: match[1],
    minor: match[2],
    patch: match[3],
    prerelease: match[4] ?? "",
  };
}

// Only a forward patch release reuses evidence: same major and minor, the
// next patch number, no prerelease on either side.
export function isForwardPatchBump(oldVersion, newVersion) {
  const oldParts = versionParts(oldVersion ?? "");
  const newParts = versionParts(newVersion ?? "");
  if (!oldParts || !newParts || oldParts.prerelease || newParts.prerelease) return false;
  return (
    oldParts.major === newParts.major &&
    oldParts.minor === newParts.minor &&
    BigInt(newParts.patch) === BigInt(oldParts.patch) + 1n &&
    newVersion === `${newParts.major}.${newParts.minor}.${BigInt(newParts.patch)}` &&
    oldVersion === `${oldParts.major}.${oldParts.minor}.${BigInt(oldParts.patch)}`
  );
}

function normalizeStructuredContractVersion(text, parts) {
  const pattern = new RegExp(
    `(\\"contract_version\\"\\s*:\\s*\\{\\s*\\"major\\"\\s*:\\s*)${escapeRegExp(parts.major)}` +
      `(\\s*,\\s*\\"minor\\"\\s*:\\s*)${escapeRegExp(parts.minor)}` +
      `(\\s*,\\s*\\"patch\\"\\s*:\\s*)${escapeRegExp(parts.patch)}`,
    "g",
  );
  return text.replace(pattern, "$1@@MAJOR@@$2@@MINOR@@$3@@PATCH@@");
}

function normalizeContractSource(text, parts) {
  const current = /(pub const CURRENT:[\s\S]*?=\s*Self\s*\{)([\s\S]*?)(\n\s*\};)/;
  text = text.replace(current, (_all, prefix, body, suffix) => {
    const normalized = body
      .replace(new RegExp(`(major:\\s*)${escapeRegExp(parts.major)}\\b`), "$1@@MAJOR@@")
      .replace(new RegExp(`(minor:\\s*)${escapeRegExp(parts.minor)}\\b`), "$1@@MINOR@@")
      .replace(new RegExp(`(patch:\\s*)${escapeRegExp(parts.patch)}\\b`), "$1@@PATCH@@");
    return `${prefix}${normalized}${suffix}`;
  });
  const prerelease = parts.prerelease
    ? `Some("${parts.prerelease}")`
    : "None";
  return text.replace(
    new RegExp(`(pub const PRERELEASE: Option<&'static str> = )${escapeRegExp(prerelease)};`),
    "$1@@PRERELEASE@@;",
  );
}

function normalizeCargoManifest(text, version) {
  let section = "";
  return text
    .split("\n")
    .map((line) => {
      const header = line.match(/^\s*\[([^\]]+)\]\s*$/);
      if (header) section = header[1];
      if (section === "workspace.package") {
        return line.replace(
          new RegExp(`^(\\s*version\\s*=\\s*\")${escapeRegExp(version)}(\"\\s*)$`),
          "$1@@MEERKAT_RELEASE_VERSION@@$2",
        );
      }
      if (section === "workspace.dependencies" && line.includes("path =")) {
        // Internal requirements publish exact (`=X.Y.Z`). The operator stays
        // outside the placeholder, so a bump that drops or adds it is not a
        // projection.
        return line.replace(
          new RegExp(`(\\bversion\\s*=\\s*\"=?)${escapeRegExp(version)}(\")`),
          "$1@@MEERKAT_RELEASE_VERSION@@$2",
        );
      }
      return line;
    })
    .join("\n");
}

function normalizeCargoLock(text, version) {
  return text
    .split(/(?=\[\[package\]\]\n)/)
    .map((block) => {
      if (!block.startsWith("[[package]]\n") || /^source\s*=/m.test(block)) {
        return block;
      }
      return block.replace(
        new RegExp(`^(version\\s*=\\s*\")${escapeRegExp(version)}(\"\\s*)$`, "m"),
        "$1@@MEERKAT_RELEASE_VERSION@@$2",
      );
    })
    .join("");
}

function isCargoLockPath(path) {
  return path === "Cargo.lock" || /^examples\/[^/]+\/Cargo\.lock$/.test(path);
}

// The files scripts/stamp-docs-contract-version.sh rewrites (its own walk):
// Markdown and MDX under docs/ outside the independently released Meta
// mirror and the unpublished docs/internal notes, the README and the
// platform skill. Some are compiled into binaries (the skill through the
// facade's help corpus), so only the stamper's own output is accepted.
export function isStampedDocument(path) {
  if (path === "README.md" || path === ".claude/skills/meerkat-platform/SKILL.md") return true;
  return (
    path.startsWith("docs/") &&
    !path.startsWith("docs/meta/") &&
    !path.startsWith("docs/internal/") &&
    /\.mdx?$/.test(path)
  );
}

function normalizeProjection(path, text, version, parts) {
  let normalized;
  if (path === "Cargo.toml") {
    normalized = normalizeCargoManifest(text, version);
  } else if (isCargoLockPath(path)) {
    normalized = normalizeCargoLock(text, version);
  } else {
    normalized = text.split(version).join("@@MEERKAT_RELEASE_VERSION@@");
  }
  normalized = normalizeStructuredContractVersion(normalized, parts);
  if (path === "crates/meerkat-contracts/src/version.rs") {
    normalized = normalizeContractSource(normalized, parts);
  }
  return normalized;
}

export function isProjectedPath(path) {
  return (
    path === "Cargo.toml" ||
    isCargoLockPath(path) ||
    path === "README.md" ||
    path === ".claude/skills/meerkat-platform/SKILL.md" ||
    path === "crates/meerkat-contracts/src/version.rs" ||
    path === "sdks/python/pyproject.toml" ||
    path === "sdks/typescript/package.json" ||
    path === "sdks/web/package.json" ||
    path === "sdks/web/src/runtime.ts" ||
    path.startsWith("sdks/web/src/generated/") ||
    path.startsWith("sdks/python/meerkat/generated/") ||
    path.startsWith("sdks/typescript/src/generated/") ||
    path.startsWith("artifacts/schemas/") ||
    (path.startsWith("docs/") && !path.startsWith("docs/meta/")) ||
    path.endsWith("/BUILD.bazel") ||
    path === "BUILD.bazel"
  );
}

// Core's SDK manifests; the names they carry are Core's npm packages.
const CORE_NPM_MANIFESTS = ["sdks/typescript/package.json", "sdks/web/package.json"];
const NPM_MANIFEST_NAMES = new Set(["package.json", "package-lock.json", "npm-shrinkwrap.json"]);

// An npm manifest or lock under the root of another product (ci/products.json).
export function isProductNpmManifest(path, productRoots) {
  const name = path.split("/").at(-1);
  return NPM_MANIFEST_NAMES.has(name) && productRoots.some((root) => path.startsWith(`${root}/`));
}

// The base text of another product's npm manifest with every dependency range
// on one of `corePackages` moved from `oldVersion` to `newVersion`: exactly the
// edit scripts/check_inrepo_version_pins.py --write makes in the release hook.
export function moveCoreNpmRanges(text, oldVersion, newVersion, corePackages) {
  const token = new RegExp(`(?<![0-9.])${escapeRegExp(oldVersion)}(?![0-9]|\\.[0-9])`);
  return text.replace(/"(@?[A-Za-z0-9._/-]+)"(\s*:\s*)"([^"\n]*)"/g, (whole, name, separator, spec) =>
    corePackages.has(name) ? `"${name}"${separator}"${spec.replace(token, newVersion)}"` : whole,
  );
}

// Only the complete paired set can take this path. In particular, the
// toolkit lock cannot fall through to the general npm range rule, and the
// Connect mirror metadata cannot fall through to broad docs substitution.
const COMPANION_SYNC = "scripts/sync_connect_forge_versions.py";
const PIN_WRITER = "scripts/check_inrepo_version_pins.py";
const CONNECT_SOURCE = "docs/connect/_source.json";
const TOOLKIT = "connect/sdk/typescript";
const CORE_TS = "sdks/typescript/package.json";
const META_TS = "meta/sdk/typescript/package.json";
const META_LOCK = "meta/sdk/typescript/package-lock.json";
const META_PY = "meta/sdk/python/pyproject.toml";
const COMPANION_FILES = [
  ...["forge-windows", "meerkat-connect", "meerkat-toolkit", "toolkit-catalog",
    "toolkit-mobkit", "toolkit-package", "toolkit-store"].map((name) => "connect/crates/" + name + "/Cargo.toml"),
  "connect/sdk/python/pyproject.toml",
  "meta/installer/pyproject.toml",
  TOOLKIT + "/package.json",
  TOOLKIT + "/package-lock.json",
];

function companionPaths(git, base, changes) {
  const changed = new Set(changes.map(({ path }) => path));
  if (!changed.has(CONNECT_SOURCE) && !COMPANION_FILES.some((path) => changed.has(path)) &&
      !git.bytes(["ls-tree", "-z", base, "--", ...COMPANION_FILES, COMPANION_SYNC]).length) {
    return new Set(); // Historical release before the companion products.
  }
  const paths = new Set([...COMPANION_FILES, CONNECT_SOURCE, CORE_TS, META_TS, META_LOCK, META_PY]);
  if (!changed.has("Cargo.lock") || [...paths].some((path) => !changed.has(path))) {
    throw new NotProjection("the paired Connect and Forge version set is incomplete");
  }
  const crates = git.bytes(["ls-tree", "-rz", "--name-only", base, "--", "connect/crates"])
    .toString("utf8").split("\0");
  if (crates.some((path) => /^connect\/crates\/[^/]+\/Cargo\.toml$/.test(path) && !paths.has(path))) {
    throw new NotProjection("unrecognized Connect crate in the paired version set");
  }
  return paths;
}

function canonicalJson(path, text) {
  let data;
  try {
    data = JSON.parse(text);
  } catch {
    throw new NotProjection(path + " is not valid JSON");
  }
  if (JSON.stringify(data, null, 2) + "\n" !== text) throw new NotProjection(path + " is not canonical JSON");
  return data;
}

// These inputs determine the versions used by the companion writers. Only
// the SDKs' own versions may move. A changed dependency, even one containing
// the old version, must not become an input to the replay.
function sdkProjection(path, before, oldVersion, newVersion) {
  if (path === META_PY) {
    const line = '[project]\nname = "meerkat-meta"\nversion = "' + oldVersion + '"\n';
    if (!before.includes(line)) throw new NotProjection(path + " is not aligned");
    return before.replace(line, line.replace(oldVersion, newVersion));
  }
  const data = canonicalJson(path, before);
  const name = path === CORE_TS ? "@rkat/sdk" : "@rkat/meta-sdk";
  for (const entry of path === META_LOCK ? [data, data?.packages?.[""]] : [data]) {
    if (entry?.name !== name || entry.version !== oldVersion) throw new NotProjection(path + " is not aligned");
    entry.version = newVersion;
  }
  return JSON.stringify(data, null, 2) + "\n";
}

// The pin checker permits compatible ranges and same-tree references.
// Reuse is narrower: require the exact floors and local SDK links that a
// paired bump starts from. Other dependency shapes take the full checks.
function checkPairedPins(files, version) {
  const pin = '"meerkat-meta==' + version + '"';
  if (!files["connect/sdk/python/pyproject.toml"].includes("native-host = [" + pin + "]\n") ||
      !files["meta/installer/pyproject.toml"].includes("\n  " + pin + ",\n")) {
    throw new NotProjection("paired Python pins are missing or misaligned");
  }
  const json = (path) => canonicalJson(path, files[path]);
  const manifest = json(TOOLKIT + "/package.json");
  const lock = json(TOOLKIT + "/package-lock.json");
  const [major, minor] = version.split(".");
  const range = `>=${version} <${major}.${BigInt(minor) + 1n}.0`;
  for (const [name, link] of [["@rkat/sdk", "../../../sdks/typescript"], ["@rkat/meta-sdk", "../../../meta/sdk/typescript"]]) {
    for (const entry of [manifest, lock?.packages?.[""]]) {
      if (entry?.peerDependencies?.[name] !== range || entry.devDependencies?.[name] !== "file:" + link) {
        throw new NotProjection(name + " toolkit peer or local reference is not aligned");
      }
    }
    const installed = lock.packages["node_modules/" + name];
    if (installed?.link !== true || installed.resolved !== link ||
        lock.packages[link]?.name !== name || lock.packages[link].version !== version) {
      throw new NotProjection(name + " toolkit lock link is not aligned");
    }
  }
}

function verifyCompanions(git, base, inputs, outputs, oldVersion, newVersion) {
  checkPairedPins(inputs, oldVersion);
  checkPairedPins(outputs, newVersion);
  const expected = {};
  for (const path of [CORE_TS, META_TS, META_LOCK, META_PY]) {
    expected[path] = sdkProjection(path, inputs[path], oldVersion, newVersion);
  }
  const marker = '"connect_source_version": "' + oldVersion + '"';
  if (inputs[CONNECT_SOURCE].split(marker).length !== 2 ||
      canonicalJson(CONNECT_SOURCE, inputs[CONNECT_SOURCE])?.connect_source_version !== oldVersion) {
    throw new NotProjection("Connect docs version is not aligned");
  }
  expected[CONNECT_SOURCE] = inputs[CONNECT_SOURCE].replace(marker, marker.replace(oldVersion, newVersion));

  // Both of these have already passed the normal Cargo diff checks.
  expected["Cargo.toml"] = outputs["Cargo.toml"];
  expected["Cargo.lock"] = outputs["Cargo.lock"];
  const writers = {};
  for (const path of [COMPANION_SYNC, PIN_WRITER]) {
    writers[path] = revisionText(git, base, path);
    if (!writers[path]) throw new NotProjection(path + " is missing at the base");
  }

  // The pin writer uses git ls-files. Track just the manifests in a new,
  // disposable repository, independent of any index supplied by a Git hook.
  const scratch = mkdtempSync(join(tmpdir(), "meerkat-paired-projection-"));
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")));
  function run(command, ...args) {
    const result = spawnSync(command, args, { cwd: scratch, env, encoding: "utf8", maxBuffer: GIT_MAX_BUFFER });
    if (result.status !== 0) {
      throw new NotProjection(command + " failed in paired version replay: " + (result.stderr || result.stdout || "").trim().split("\n").at(-1));
    }
  }
  try {
    for (const [path, contents] of Object.entries({ ...writers, ...inputs })) {
      mkdirSync(dirname(join(scratch, path)), { recursive: true });
      writeFileSync(join(scratch, path), contents);
    }
    run("git", "init", "-q");
    run("git", "add", "-f", "--", ...Object.keys(inputs).filter((path) => path !== CONNECT_SOURCE));
    const sync = (mode, version) => run("python3", "-I", COMPANION_SYNC, mode, version);
    run("python3", "-I", PIN_WRITER, "--root", ".");
    sync("--check", oldVersion);
    for (const [path, contents] of Object.entries(expected)) writeFileSync(join(scratch, path), contents);
    sync("--write", newVersion);
    run("python3", "-I", PIN_WRITER, "--root", ".", "--write");
    sync("--check", newVersion);
    for (const [path, after] of Object.entries(outputs)) {
      if (strictUtf8(readFileSync(join(scratch, path))) !== after) {
        throw new NotProjection(path + " differs from the paired version projection");
      }
    }
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

function makeGit(cwd) {
  const bytes = (gitArgs, { allowFailure = false } = {}) => {
    const result = spawnSync("git", gitArgs, { cwd, maxBuffer: GIT_MAX_BUFFER });
    if (result.status !== 0) {
      if (allowFailure) return null;
      const detail = (result.stderr?.toString("utf8") ?? "").trim() || result.error?.message || "";
      throw new ReleaseProjectionError(`git ${gitArgs.join(" ")} failed${detail ? `: ${detail}` : ""}`);
    }
    return result.stdout;
  };
  const succeeds = (gitArgs) => spawnSync("git", gitArgs, { cwd, stdio: "ignore" }).status === 0;
  return { bytes, succeeds };
}

// Raw diff records: modes, blobs, status and path, rename detection off.
function rawChanges(git, base, head) {
  const output = git.bytes(["diff", "--raw", "-z", "--no-renames", "--no-abbrev", base, head, "--"]);
  const fields = [];
  let start = 0;
  for (let index = 0; index < output.length; index += 1) {
    if (output[index] === 0) {
      fields.push(output.subarray(start, index));
      start = index + 1;
    }
  }
  const changes = [];
  for (let index = 0; index + 1 < fields.length; index += 2) {
    const meta = strictUtf8(fields[index]);
    const path = strictUtf8(fields[index + 1]);
    const match = meta?.match(/^:([0-7]{6}) ([0-7]{6}) ([0-9a-f]{40,64}) ([0-9a-f]{40,64}) ([A-Z])[0-9]*$/);
    if (!match || path === null) throw new NotProjection("a raw diff record is not valid UTF-8 or not understood");
    changes.push({ oldMode: match[1], newMode: match[2], oldBlob: match[3], newBlob: match[4], status: match[5], path });
  }
  return changes;
}

function blobText(git, blob, label) {
  const text = strictUtf8(git.bytes(["cat-file", "blob", blob]));
  if (text === null) throw new NotProjection(`${label} is not valid UTF-8`);
  return text;
}

function revisionText(git, revision, path) {
  const raw = git.bytes(["show", `${revision}:${path}`], { allowFailure: true });
  if (raw === null) return null;
  const text = strictUtf8(raw);
  if (text === null) throw new NotProjection(`${path} at ${revision} is not valid UTF-8`);
  return text;
}

function workspaceVersion(git, revision) {
  const manifest = revisionText(git, revision, "Cargo.toml");
  if (manifest === null) return null;
  const section = manifest.match(/(?:^|\n)\[workspace\.package\]\s*\n([\s\S]*?)(?=\n\[|$)/);
  if (!section) return null;
  const version = section[1].match(/^version\s*=\s*"([^"]+)"\s*$/m);
  return version?.[1] ?? null;
}

// Run one of the base's own stampers over the base's copies of `files` in a
// scratch tree laid out like the repository, and return the stamped bytes.
function stampWithBase(git, base, { stamper, command, files, env = {} }) {
  const stamperBytes = git.bytes(["show", `${base}:${stamper}`], { allowFailure: true });
  if (stamperBytes === null) throw new NotProjection(`${stamper} is missing at the base`);
  const scratch = mkdtempSync(join(tmpdir(), "meerkat-release-projection-"));
  try {
    const place = (path, contents) => {
      mkdirSync(dirname(join(scratch, path)), { recursive: true });
      writeFileSync(join(scratch, path), contents);
    };
    place(stamper, stamperBytes);
    for (const [path, contents] of Object.entries(files)) place(path, contents);
    const result = spawnSync(command[0], command.slice(1).map((arg) => arg.replaceAll("@@ROOT@@", scratch)), {
      cwd: scratch,
      env: { ...process.env, ...env },
      encoding: "utf8",
      maxBuffer: GIT_MAX_BUFFER,
    });
    if (result.status !== 0) {
      throw new NotProjection(`${stamper} failed on the base files: ${(result.stderr || result.stdout || "").trim().split("\n").at(-1) ?? ""}`);
    }
    return Object.fromEntries(Object.keys(files).map((path) => [path, readFileSync(join(scratch, path))]));
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

// Classify base..head. Returns { projection: true, oldVersion, newVersion,
// paths } for a release projection, { projection: false, reason } otherwise;
// throws ReleaseProjectionError when git cannot answer.
export function classifyReleaseProjection({ base, head, cwd = process.cwd() }) {
  if (!base || !head) throw new ReleaseProjectionError("base and head revisions are required");
  const git = makeGit(cwd);
  const notProjection = (reason) => {
    throw new NotProjection(reason);
  };
  try {
    if (!git.succeeds(["merge-base", "--is-ancestor", base, head])) {
      notProjection("base is not an ancestor of head");
    }

    const oldVersion = workspaceVersion(git, base);
    const newVersion = workspaceVersion(git, head);
    const oldParts = oldVersion ? versionParts(oldVersion) : null;
    const newParts = newVersion ? versionParts(newVersion) : null;
    if (!oldVersion || !newVersion || !oldParts || !newParts) {
      notProjection("workspace package version is missing or not semantic");
    }
    if (oldVersion === newVersion) {
      notProjection("workspace package version did not change");
    }
    if (!isForwardPatchBump(oldVersion, newVersion)) {
      notProjection(`${oldVersion} -> ${newVersion} is not a forward patch release`);
    }

    const changes = rawChanges(git, base, head);
    if (changes.length === 0) notProjection("no tracked files changed");
    if (!changes.some(({ path }) => path === "Cargo.toml")) {
      notProjection("Cargo.toml did not change");
    }
    if (!changes.some(({ path }) => path === "CHANGELOG.md")) {
      notProjection("CHANGELOG.md did not change");
    }

    const paired = companionPaths(git, base, changes);
    const inputs = {};
    const outputs = {};
    const stampedDocuments = [];
    let changelog = null;
    let productNpm = null;
    const productNpmContext = () => {
      if (productNpm === null) {
        const products = revisionText(git, base, "ci/products.json");
        let roots = [];
        try {
          roots = products === null ? [] : JSON.parse(products).products
            .map((product) => product.root)
            .filter((root) => typeof root === "string" && root !== "");
        } catch {
          notProjection("ci/products.json at the base is not valid JSON");
        }
        const names = new Set();
        for (const manifest of CORE_NPM_MANIFESTS) {
          const text = revisionText(git, base, manifest);
          if (text === null) continue;
          try {
            const name = JSON.parse(text).name;
            if (typeof name === "string" && name) names.add(name);
          } catch {
            notProjection(`${manifest} at the base is not valid JSON`);
          }
        }
        productNpm = { roots, names };
      }
      return productNpm;
    };
    for (const change of changes) {
      const { status, path, oldMode, newMode } = change;
      if (status !== "M") notProjection(`${path} has non-modification status ${status}`);
      if (oldMode !== REGULAR_FILE_MODE || newMode !== REGULAR_FILE_MODE) {
        notProjection(`${path} is mode ${oldMode} -> ${newMode}, not a regular file on both sides`);
      }
      const before = blobText(git, change.oldBlob, `${path} at the base`);
      const after = blobText(git, change.newBlob, `${path} at the head`);
      if (paired.size && (paired.has(path) || path === "Cargo.toml" || path === "Cargo.lock")) {
        inputs[path] = before;
        outputs[path] = after;
        if (paired.has(path)) continue;
      }
      // MODULE.bazel.lock embeds content hashes for Cargo.toml, Cargo.lock, and
      // generated repository data. Its dedicated freshness gates prove the
      // whole lock against the candidate tree, so it is not normalized here.
      if (path === "MODULE.bazel.lock") continue;
      if (path === "CHANGELOG.md") {
        changelog = { before, after };
        continue;
      }
      if (!isProjectedPath(path)) {
        const context = productNpmContext();
        if (!isProductNpmManifest(path, context.roots)) notProjection(`${path} is not a release projection surface`);
        if (moveCoreNpmRanges(before, oldVersion, newVersion, context.names) !== after) {
          notProjection(`${path} contains changes beyond the moved ranges on Core's npm packages`);
        }
        continue;
      }
      if (isStampedDocument(path)) {
        stampedDocuments.push({ path, before, after });
        continue;
      }
      if (
        normalizeProjection(path, before, oldVersion, oldParts) !==
        normalizeProjection(path, after, newVersion, newParts)
      ) {
        notProjection(`${path} contains changes beyond the version projection`);
      }
    }

    if (paired.size) verifyCompanions(git, base, inputs, outputs, oldVersion, newVersion);

    if (stampedDocuments.length > 0) {
      // The stamper walks README.md and the platform skill unconditionally,
      // so the scratch tree always carries the base's copies of both.
      const files = {};
      for (const always of ["README.md", ".claude/skills/meerkat-platform/SKILL.md"]) {
        const text = revisionText(git, base, always);
        if (text === null) notProjection(`${always} is missing at the base`);
        files[always] = text;
      }
      for (const { path, before } of stampedDocuments) files[path] = before;
      const stamped = stampWithBase(git, base, {
        stamper: DOCS_STAMPER,
        command: ["bash", `@@ROOT@@/${DOCS_STAMPER}`, newVersion],
        files,
      });
      for (const { path, after } of stampedDocuments) {
        if (strictUtf8(stamped[path]) !== after) {
          notProjection(`${path} is not the docs stamper's projection of the base file`);
        }
      }
    }

    const heading = changelog?.after.match(
      new RegExp(`^## \\[${escapeRegExp(newVersion)}\\] - (\\d{4}-\\d{2}-\\d{2})$`, "m"),
    );
    if (!heading) notProjection(`CHANGELOG.md does not contain a stamped ${newVersion} release heading`);
    const stampedChangelog = stampWithBase(git, base, {
      stamper: CHANGELOG_STAMPER,
      command: ["python3", `@@ROOT@@/${CHANGELOG_STAMPER}`, "@@ROOT@@/CHANGELOG.md", newVersion],
      files: { "CHANGELOG.md": changelog.before },
      env: { MEERKAT_RELEASE_DATE: heading[1] },
    });
    if (strictUtf8(stampedChangelog["CHANGELOG.md"]) !== changelog.after) {
      notProjection("CHANGELOG.md is not the changelog stamper's projection of the base file");
    }
    return { projection: true, oldVersion, newVersion, paths: changes.map(({ path }) => path) };
  } catch (error) {
    if (error instanceof NotProjection) return { projection: false, reason: error.message };
    throw error;
  }
}

function main(argv) {
  let base = "";
  let head = "";
  let verbose = false;
  for (let i = 0; i < argv.length; i += 1) {
    switch (argv[i]) {
      case "--base":
        base = argv[++i] ?? "";
        break;
      case "--head":
        head = argv[++i] ?? "";
        break;
      case "--verbose":
        verbose = true;
        break;
      case "-h":
      case "--help":
        console.log("usage: release-projection-only.mjs --base <rev> --head <rev> [--verbose]");
        return 0;
      default:
        console.error(`unknown argument: ${argv[i]}`);
        return 2;
    }
  }
  if (!base || !head) {
    console.error("error: --base and --head are required");
    return 2;
  }
  let result;
  try {
    result = classifyReleaseProjection({ base, head });
  } catch (error) {
    console.error(error?.message ?? String(error));
    return 2;
  }
  if (!result.projection) {
    if (verbose) console.error(`not a release projection: ${result.reason}`);
    return 1;
  }
  if (verbose) console.log(`release projection only: ${result.oldVersion} -> ${result.newVersion}`);
  return 0;
}

const invokedPath = process.argv[1] ? realpathSync(process.argv[1]) : "";
if (invokedPath === realpathSync(fileURLToPath(import.meta.url))) {
  process.exit(main(process.argv.slice(2)));
}
