// The auto-download reads one archive shape, in pieces, on a host that can run it.
//
// sdks/test-fixtures/release-archives holds small archives and a manifest that
// states, for each, whether an installer takes it. The Python SDK's suite and
// the release digest stamp's test run over the same files, so the three
// readers are held to one verdict per archive. Nothing here touches the
// network: `fetch` is replaced and the cache lives in a temporary directory.

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import {
  closeSync,
  existsSync,
  fstatSync,
  mkdtempSync,
  openSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import { MeerkatClient } from "../dist/client.js";
import { BinaryIntegrityError, MeerkatError } from "../dist/index.js";
import { CONTRACT_VERSION } from "../dist/generated/types.js";
import { extractReleaseBinary, ReleaseArchiveError } from "../dist/release-archive.js";

const FIXTURES = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../test-fixtures/release-archives",
);
const MANIFEST = JSON.parse(readFileSync(path.join(FIXTURES, "manifest.json"), "utf8"));
const ARCHIVES = MANIFEST.archives;
const TARGETS = { "tar.gz": "x86_64-unknown-linux-gnu", zip: "x86_64-pc-windows-msvc" };
const LINUX = { target: "x86_64-unknown-linux-gnu", archiveExt: "tar.gz", binaryName: "rkat-rpc" };
const MACOS = { target: "aarch64-apple-darwin", archiveExt: "tar.gz", binaryName: "rkat-rpc" };
const RELEASE_URL = `https://github.com/lukacf/meerkat/releases/download/v${CONTRACT_VERSION}/rkat-rpc.tar.gz`;
// The binary every accepted fixture holds.
const BINARY_SHA256 = ARCHIVES.find((row) => row.verdict === "accepted").binary_sha256;

const sha256 = (data) => createHash("sha256").update(data).digest("hex");
const fixture = (row) => path.join(FIXTURES, row.file);

const saved = {};
const SEAMS = [
  "platformTarget",
  "binaryCacheRoot",
  "pinnedDigests",
  "extractReleaseBinary",
  "hostLibc",
  "commandPath",
  "releaseArchiveMaxBytes",
  "releaseBinaryMaxBytes",
];
let root;

beforeEach(() => {
  for (const seam of SEAMS) saved[seam] = MeerkatClient[seam];
  saved.fetch = globalThis.fetch;
  saved.binPath = process.env.MEERKAT_BIN_PATH;
  delete process.env.MEERKAT_BIN_PATH;
  root = mkdtempSync(path.join(os.tmpdir(), "meerkat-ts-archive-"));
  MeerkatClient.binaryCacheRoot = () => path.join(root, "cache");
  // The rows here set the host themselves where it matters.
  MeerkatClient.hostLibc = () => ({ family: "glibc", version: [2, 39] });
  globalThis.fetch = async () => assert.fail("this row must not make a request");
});

afterEach(() => {
  for (const seam of SEAMS) MeerkatClient[seam] = saved[seam];
  globalThis.fetch = saved.fetch;
  if (saved.binPath === undefined) delete process.env.MEERKAT_BIN_PATH;
  else process.env.MEERKAT_BIN_PATH = saved.binPath;
  rmSync(root, { recursive: true, force: true });
});

/** Serve one fixture as this SDK version's release archive, pinned to `pinnedArchive`. */
function serve(row, pinnedArchive = readFileSync(fixture(row))) {
  const target = TARGETS[row.kind];
  const asset = `rkat-rpc-${CONTRACT_VERSION}-${target}.${row.kind}`;
  const archive = readFileSync(fixture(row));
  const cacheDir = path.join(root, "cache", `v${CONTRACT_VERSION}`, target);
  MeerkatClient.platformTarget = () => ({ target, archiveExt: row.kind, binaryName: row.binary_name });
  MeerkatClient.releaseBinaryMaxBytes = () => row.member_cap;
  MeerkatClient.pinnedDigests = () => ({
    version: CONTRACT_VERSION,
    archives: {
      [target]: { asset, archive_sha256: sha256(pinnedArchive), binary_sha256: BINARY_SHA256 },
    },
  });
  globalThis.fetch = async () => new Response(archive, { status: 200 });
  return {
    asset,
    archive,
    cacheEntries: () => (existsSync(cacheDir) ? readdirSync(cacheDir).sort() : []),
  };
}

describe("the shared release-archive fixtures", () => {
  it("list both verdicts for both kinds of archive", () => {
    assert.equal(MANIFEST.schema, 1);
    const seen = new Set(ARCHIVES.map((row) => `${row.kind} ${row.verdict}`));
    assert.deepEqual([...seen].sort(), ["tar.gz accepted", "tar.gz refused", "zip accepted", "zip refused"]);
    assert.equal(new Set(ARCHIVES.map((row) => row.file)).size, ARCHIVES.length);
  });

  for (const row of ARCHIVES) {
    it(`${row.file} is the file the manifest names`, () => {
      assert.equal(sha256(readFileSync(fixture(row))), row.sha256);
    });
  }
});

describe("the release-archive reader", () => {
  for (const row of ARCHIVES) {
    it(`${row.verdict === "accepted" ? "takes" : "refuses"} ${row.file}: ${row.why}`, async () => {
      const destination = path.join(root, row.binary_name);
      const reading = extractReleaseBinary(fixture(row), row.kind, row.binary_name, destination, row.member_cap);

      if (row.verdict === "accepted") {
        assert.equal(await reading, row.binary_sha256);
        assert.equal(sha256(readFileSync(destination)), row.binary_sha256);
        return;
      }
      await assert.rejects(reading, ReleaseArchiveError);
    });
  }

  it("refuses an extension header instead of reading past it", async () => {
    // Both archives hold a member named for the binary after their extension
    // header. A reader that skipped the header would install it; one that
    // applied the header would read another name. This reader does neither.
    for (const file of ["tar-pax-header.tar.gz", "tar-gnu-long-name.tar.gz"]) {
      const row = ARCHIVES.find((candidate) => candidate.file === file);
      await assert.rejects(
        extractReleaseBinary(fixture(row), row.kind, row.binary_name, path.join(root, "out"), row.member_cap),
        (error) => {
          assert.ok(error instanceof ReleaseArchiveError);
          assert.match(error.message, /an extension header/);
          return true;
        },
      );
    }
  });

  it("refuses an archive kind it does not read", async () => {
    await assert.rejects(
      extractReleaseBinary(fixture(ARCHIVES[0]), "tar.xz", "rkat-rpc", path.join(root, "out"), 1024),
      ReleaseArchiveError,
    );
  });
});

describe("the installer over the shared fixtures", () => {
  for (const row of ARCHIVES) {
    it(`${row.verdict === "accepted" ? "installs from" : "installs nothing from"} ${row.file}`, async () => {
      const served = serve(row);

      if (row.verdict === "accepted") {
        const installed = await MeerkatClient.ensureDownloadedBinary();
        assert.equal(path.basename(installed), row.binary_name);
        assert.equal(sha256(readFileSync(installed)), row.binary_sha256);
        assert.deepEqual(served.cacheEntries(), [row.binary_name], "no staging leftovers");
        return;
      }

      await assert.rejects(MeerkatClient.ensureDownloadedBinary(), (error) => {
        assert.ok(error instanceof MeerkatError);
        assert.ok(!(error instanceof BinaryIntegrityError), "its digest matched; its shape is refused");
        assert.equal(error.code, "BINARY_DOWNLOAD_EXTRACT_FAILED");
        assert.ok(error.message.includes(served.asset));
        assert.match(error.message, /Nothing was installed/);
        return true;
      });
      assert.deepEqual(served.cacheEntries(), [], "nothing is installed and nothing is left behind");
    });
  }

  for (const file of ["tar-two-members.tar.gz", "zip-two-members.zip"]) {
    it(`refuses a wrong digest before ${file} is opened`, async () => {
      const row = ARCHIVES.find((candidate) => candidate.file === file);
      const served = serve(row, Buffer.from("the archive this package was built for"));
      MeerkatClient.extractReleaseBinary = async () =>
        assert.fail("an archive whose digest is wrong must not be opened");

      await assert.rejects(MeerkatClient.ensureDownloadedBinary(), (error) => {
        assert.ok(error instanceof BinaryIntegrityError);
        assert.equal(error.actualSha256, sha256(served.archive));
        return true;
      });
      assert.deepEqual(served.cacheEntries(), []);
    });
  }
});

/**
 * What a writer has put into `file` so far, as a handle of its own sees it; a
 * size read by name is not asked to keep up with an open writer on every file
 * system.
 */
function sizeThroughAHandle(file) {
  const handle = openSync(file, "r");
  try {
    return fstatSync(handle).size;
  } finally {
    closeSync(handle);
  }
}

describe("the release download", () => {
  it("goes to disk piece by piece and is never held whole", async () => {
    const piece = Buffer.alloc(64 * 1024, 0x5a);
    const pieces = 512; // 32 MiB
    const total = pieces * piece.length;
    const destination = path.join(root, "download");
    const seen = { pulls: 0, onDiskAtLastPull: 0, arrayBuffersAtStart: 0, arrayBuffersAtLastPull: 0 };
    const body = new ReadableStream({
      start() {
        seen.arrayBuffersAtStart = process.memoryUsage().arrayBuffers;
      },
      pull(controller) {
        if (seen.pulls === pieces) {
          controller.close();
          return;
        }
        seen.pulls += 1;
        if (seen.pulls === pieces) {
          // Everything served so far would still be referenced by a reader
          // that collects the body before writing it.
          seen.onDiskAtLastPull = existsSync(destination) ? sizeThroughAHandle(destination) : 0;
          seen.arrayBuffersAtLastPull = process.memoryUsage().arrayBuffers;
        }
        // The same 64 KiB every time: this stream itself allocates nothing more.
        controller.enqueue(piece);
      },
    });
    globalThis.fetch = async () =>
      new Response(body, { status: 200, headers: { "content-length": String(total) } });

    const digest = await MeerkatClient.fetchReleaseArchive(RELEASE_URL, destination);

    const expected = createHash("sha256");
    for (let index = 0; index < pieces; index += 1) expected.update(piece);
    assert.equal(digest, expected.digest("hex"));
    assert.equal(statSync(destination).size, total);
    assert.ok(
      seen.onDiskAtLastPull >= total - 8 * piece.length,
      `only ${seen.onDiskAtLastPull} of ${total} bytes were on disk when the last piece was served`,
    );
    const grown = seen.arrayBuffersAtLastPull - seen.arrayBuffersAtStart;
    assert.ok(grown < 8 * 1024 * 1024, `buffers grew by ${grown} bytes while a ${total}-byte body arrived`);
  });
});

describe("a Linux host the release binary cannot run on", () => {
  beforeEach(() => {
    MeerkatClient.platformTarget = () => LINUX;
    MeerkatClient.pinnedDigests = () => ({ version: "", archives: {} });
  });

  for (const [name, libc, found] of [
    ["musl", { family: "musl" }, /this host has musl/],
    ["glibc 2.28", { family: "glibc", version: [2, 28] }, /this host has glibc 2\.28/],
    ["glibc 2.30", { family: "glibc", version: [2, 30] }, /this host has glibc 2\.30/],
  ]) {
    it(`is refused on ${name}, before any request, with what to do`, async () => {
      MeerkatClient.hostLibc = () => libc;

      await assert.rejects(MeerkatClient.ensureDownloadedBinary(), (error) => {
        assert.ok(error instanceof MeerkatError);
        assert.equal(error.code, "UNSUPPORTED_PLATFORM");
        assert.match(error.message, found);
        assert.match(error.message, /glibc 2\.31 or newer/);
        // What the developer can do about it.
        assert.match(error.message, /cargo install meerkat-rpc/);
        assert.match(error.message, /debian:bookworm-slim/);
        assert.match(error.message, /PATH/);
        assert.match(error.message, /MEERKAT_BIN_PATH/);
        return true;
      });
    });
  }

  for (const [name, libc] of [
    ["glibc 2.31", { family: "glibc", version: [2, 31] }],
    ["glibc 2.39", { family: "glibc", version: [2, 39] }],
    ["glibc 3.0", { family: "glibc", version: [3, 0] }],
    ["a glibc whose version cannot be told", { family: "glibc", version: null }],
    ["a host whose C library cannot be told", { family: "unknown" }],
  ]) {
    it(`is not refused on ${name}`, async () => {
      MeerkatClient.hostLibc = () => libc;

      // It gets as far as the pinned digests: this row pins none.
      await assert.rejects(MeerkatClient.ensureDownloadedBinary(), { code: "BINARY_DIGEST_UNAVAILABLE" });
    });
  }

  it("is not asked for its C library when the target is not Linux", async () => {
    MeerkatClient.platformTarget = () => MACOS;
    MeerkatClient.hostLibc = () => assert.fail("only a Linux target has a glibc floor");

    await assert.rejects(MeerkatClient.ensureDownloadedBinary(), { code: "BINARY_DIGEST_UNAVAILABLE" });
  });

  it("still runs its own rkat", async () => {
    MeerkatClient.hostLibc = () => ({ family: "musl" });
    MeerkatClient.commandPath = (command) => (command === "rkat" ? "/usr/local/bin/rkat" : null);

    assert.deepEqual(await MeerkatClient.resolveBinaryPath("rkat-rpc"), {
      command: "/usr/local/bin/rkat",
      useLegacySubcommand: true,
    });
  });

  it("reports a C library the check can judge on this host", { skip: process.platform !== "linux" }, () => {
    const libc = saved.hostLibc.call(MeerkatClient);

    assert.ok(["glibc", "musl", "unknown"].includes(libc.family), libc.family);
    if (libc.family === "glibc") {
      assert.ok(Array.isArray(libc.version) && libc.version.length === 2, String(libc.version));
      assert.ok(libc.version[0] >= 2, String(libc.version));
    }
  });
});
