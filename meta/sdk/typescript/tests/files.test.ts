import assert from "node:assert/strict";
import { createHash, randomUUID } from "node:crypto";
import { createServer, type ServerResponse } from "node:http";
import { test, type TestContext } from "node:test";
import { once } from "node:events";
import { inspect } from "node:util";
import { Readable, Writable } from "node:stream";
import { pipeline } from "node:stream/promises";
import {
  ContractMismatchError, FileRequestError, FileRestartRequiredError,
  Meta, MetaRuntime, NotConnectedError, TransportError,
} from "../src/index.js";

const frame = 256 * 1024;
const mib = 1024 * 1024;
const wire = { realm: "room", artifact_id: "a", revision: 7 };
const file = { realm: "room", artifactId: "a", revision: 7 };
const owner = {
  kind: "human", id: "p", qualification: { kind: "qualified", trust_domain_id: "t" },
};
const limits = {
  max_chunk_bytes: frame, max_file_bytes: 256 * mib, max_owner_bytes: 512 * mib, max_total_bytes: 1024 * mib,
};
const version = {
  file: wire, filename: "input.csv", media_type: "text/csv", detected_media_type: null,
  size_bytes: 0, sha256: createHash("sha256").digest("hex"), owner,
  created_at_ms: 100, expires_at_ms: null, access_expires_at_ms: null, sources: [], origin: "upload", rights: ["read"],
  can_delete: false, can_manage_grants: true, can_create_version: false,
};
const token = "local-fixture-token";
const options = {
  operationId: randomUUID(), filename: version.filename, mediaType: version.media_type, sizeBytes: 0,
};
const upload = { upload_id: randomUUID(), attempt: 1, offset: 0 };

type Serve = (path: string, body: Buffer, res: ServerResponse) => unknown;

async function host(t: TestContext, serve: Serve) {
  const runtime = new MetaRuntime(Meta.builder()._config);
  let failure: unknown;
  const server = createServer(async (req, res) => {
    try {
      assert.equal(req.method, "POST");
      assert.equal(req.headers.authorization, "Bearer " + token);
      assert.ok(req.url && req.url.startsWith("/console/files/v1/"));
      const path = req.url.slice("/console/files/v1/".length);
      const binary = path.startsWith("chunks/");
      assert.equal(req.headers["content-type"], binary ? "application/octet-stream" : "application/json");
      const chunks: Buffer[] = [];
      for await (const part of req) chunks.push(part);
      const body = Buffer.concat(chunks);
      assert.ok(body.length <= (binary ? frame : 65536));
      const response = serve(path, body, res);
      if (res.writableEnded || res.destroyed) return;
      if (response instanceof Uint8Array) {
        res.setHeader("Content-Type", "application/octet-stream");
        res.end(response);
      } else {
        res.setHeader("Content-Type", "application/json");
        res.end(JSON.stringify(response));
      }
    } catch (err) {
      failure ??= err;
      res.destroy();
    }
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.close();
    server.closeAllConnections();
    if (failure) throw failure;
  });
  const address = server.address();
  assert.ok(address && typeof address === "object");
  runtime.setRustHttpBase("http://127.0.0.1:" + address.port);
  const client = runtime.files(token);
  return { client, runtime };
}

test("file client binds a bearer to the launch HTTP origin, refuses redirects and never follows a reconnect", async t => {
  const disconnected = new MetaRuntime(Meta.builder()._config);
  assert.throws(() => disconnected.files(token), NotConnectedError);
  let requests = 0;
  const { runtime, client } = await host(t, (path, _, res) => {
    requests++;
    assert.equal(path, "limits");
    res.writeHead(307, { Location: "/never" }).end();
  });
  assert.throws(() => runtime.files(""), TypeError);
  assert.ok(!inspect(client).includes(token));
  assert.ok(!JSON.stringify(client).includes(token));
  await assert.rejects(client.limits(), TransportError);
  runtime.setRustHttpBase("http://127.0.0.1:1");
  await assert.rejects(client.limits(), NotConnectedError);
  assert.equal(requests, 1);
});

test("bounded CSV streams scale from 1 to 100 MiB with exact first and last 64 KiB reads", async t => {
  for (const size of [mib, 100 * mib]) {
    // The fixture reuses a pair of frames, with a distinct first and last
    // record. The SDK never receives a whole file or a path to this input.
    const part = Buffer.alloc(2 * frame, "Finance,1234567\n");
    const first = Buffer.from(part);
    first.write("account,amount_\n");
    const last = Buffer.from(part);
    last.write("Finance,7654321\n", last.length - 16);
    function pair(start: number) {
      return start === 0 ? first : start + part.length === size ? last : part;
    }
    let written = 0, read = 0, peak = 0, peakRss = 0;
    const start = process.memoryUsage();
    function measure() {
      const now = process.memoryUsage();
      peak = Math.max(peak, now.arrayBuffers - start.arrayBuffers);
      peakRss = Math.max(peakRss, now.rss - start.rss);
    }
    const serverHash = createHash("sha256");
    const expected = createHash("sha256");
    for (let i = 0; i < size; i += part.length) expected.update(pair(i));
    const receipt = { ...version, size_bytes: size, sha256: expected.digest("hex") };
    const { client } = await host(t, (path, body, res) => {
      measure();
      if (path.startsWith("chunks/")) {
        assert.equal(path, ["chunks", upload.upload_id, upload.attempt, written].join("/"));
        assert.equal(body.length, frame);
        serverHash.update(body);
        written += body.length;
        return { ...upload, offset: written };
      }
      const args = JSON.parse(body.toString());
      switch (path) {
        case "limits": return limits;
        case "begin":
          assert.deepEqual(args, { operation_id: options.operationId, size_bytes: size,
            filename: options.filename, media_type: "text/csv", expected_head: { ...wire, revision: 6 } });
          return upload;
        case "status": return { status: "uploading", upload };
        case "finalize":
          assert.equal(args.sha256, serverHash.digest("hex"));
          assert.equal(args.sha256, receipt.sha256);
          assert.equal(args.size_bytes, written);
          return receipt;
        case "stat":
          assert.deepEqual(args, { file: wire });
          return receipt;
        case "range": {
          assert.deepEqual(args.file, wire);
          const { offset, length } = args;
          if (!length || offset + length > size) {
            res.statusCode = 416;
            return { code: "invalid_range", message: "Invalid range" };
          }
          assert.ok(length <= frame);
          read += length;
          const index = offset % part.length;
          return pair(offset - index).subarray(index, index + length);
        }
        default: assert.fail("unexpected endpoint " + path);
      }
    });
    async function* stream() {
      for (let i = 0; i < size; i += part.length) {
        assert.equal(written, i, "the client must wait for both chunk receipts before reading ahead");
        yield pair(i);
      }
    }
    const result = await client.uploadStream(stream(), {
      ...options, sizeBytes: size, expectedHead: { ...file, revision: 6 },
    });
    assert.deepEqual(result.file, file);
    assert.equal(written, size);
    const n = 64 * 1024;
    assert.deepEqual(Buffer.from(await client.readRange(file, 0, n)), first.subarray(0, n));
    assert.deepEqual(Buffer.from(await client.readRange(file, size - n, n)), last.subarray(-n));
    assert.equal(read, 2 * n);
    await assert.rejects(client.readRange(file, size, 1),
      (e: unknown) => e instanceof FileRequestError && e.status === 416 && e.code === "invalid_range");
    const downloaded = createHash("sha256");
    for await (const chunk of client.download(file)) {
      assert.equal(chunk.length, frame);
      downloaded.update(chunk);
    }
    assert.equal(downloaded.digest("hex"), receipt.sha256);
    assert.equal(read, size + 2 * n);
    t.diagnostic(JSON.stringify({ size, peakArrayBufferGrowthBytes: peak, peakRssGrowthBytes: peakRss }));
    // Includes the loopback server's buffers and V8's pending GC.
    assert.ok(peak < 64 * mib, "retained binary buffers exceed the fixed transfer test budget");
  }
});

test("interrupted attempt requires explicit restart, replay checks committed bytes after a lost finalize receipt", async t => {
  const bytes = Buffer.from([0, 255, 128, 1, 2]);
  const original = { ...options, sizeBytes: bytes.length, filename: "x.blend", mediaType: "application/octet-stream" };
  const receipt = {
    ...version, filename: original.filename, media_type: original.mediaType,
    size_bytes: bytes.length, sha256: createHash("sha256").update(bytes).digest("hex"),
  };
  let current = { ...upload, offset: 1 };
  let writes = 0, finalizes = 0, committed = false;
  const { client } = await host(t, (path, body, res) => {
    if (path.startsWith("chunks/")) {
      assert.equal(path, "chunks/" + upload.upload_id + "/2/0");
      assert.deepEqual(body, bytes);
      writes++;
      return current = { ...current, offset: bytes.length };
    }
    const args = JSON.parse(body.toString());
    switch (path) {
      case "limits": return limits;
      case "begin":
        assert.equal(args.operation_id, original.operationId);
        return current;
      case "status":
        return committed ? { status: "committed", version: receipt } : { status: "uploading", upload: current };
      case "restart":
        assert.deepEqual(args, { upload_id: upload.upload_id, attempt: 1 });
        return current = { ...current, attempt: 2, offset: 0 };
      case "finalize":
        finalizes++;
        assert.equal(args.sha256, receipt.sha256);
        assert.equal(args.attempt, 2);
        committed = true;
        res.destroy();
        return;
      default: assert.fail(path);
    }
  });
  const before = await client.begin(original);
  await assert.rejects(client.uploadStream([bytes], original), FileRestartRequiredError);
  assert.equal(writes, 0);
  const next = await client.restart(before);
  assert.equal(next.attempt, 2);
  await assert.rejects(client.uploadStream([bytes], original), TransportError);
  const replay = await client.uploadStream([bytes], original);
  assert.equal(replay.sha256, receipt.sha256);
  await assert.rejects(client.uploadStream([Buffer.alloc(bytes.length)], original), /replay differs/);
  assert.equal(writes, 1);
  assert.equal(finalizes, 1);
});

test("zero-byte and verifying retries, byte-count checks, intentional cancellation and abort", async t => {
  let state = "uploading";
  let finalizes = 0;
  const { client } = await host(t, (path, body) => {
    switch (path) {
      case "limits": return limits;
      case "begin": return upload;
      case "status": return state === "uploading" ? { status: state, upload } : { status: state };
      case "finalize":
        finalizes++;
        assert.equal(JSON.parse(body.toString()).sha256, version.sha256);
        return version;
      case "cancel":
        assert.deepEqual(JSON.parse(body.toString()), { upload_id: upload.upload_id, attempt: 1 });
        return { cancelled: true };
      default: assert.fail(path);
    }
  });
  await assert.rejects(client.uploadStream([Buffer.alloc(1)], options), /exceeds declared/);
  await assert.rejects(client.uploadStream([], { ...options, sizeBytes: 1 }), /shorter/);
  assert.equal(finalizes, 0);
  await client.cancel(await client.begin(options));
  const controller = new AbortController();
  controller.abort();
  await assert.rejects(client.uploadStream([], { ...options, signal: controller.signal }), { name: "AbortError" });
  state = "verifying";
  assert.equal((await client.uploadStream([], options)).sha256, version.sha256);
  assert.equal(finalizes, 1);
  state = "invalid";
  await assert.rejects(client.status(upload.upload_id), ContractMismatchError);
  await assert.rejects(client.stat({ ...file, revision: 0 }), RangeError);
});

test("short, oversized, corrupted and revoked download responses never complete successfully", async t => {
  let mode = "short";
  const { client } = await host(t, (path, _, res) => {
    switch (path) {
      case "limits": return { ...limits, max_chunk_bytes: 2 };
      case "stat": return { ...version, size_bytes: 4 };
      case "range":
        if (mode === "denied") {
          res.statusCode = 403;
          return { code: "denied", message: "File operation denied" };
        }
        return Buffer.alloc(mode === "short" ? 1 : mode === "long" ? 3 : 2);
      default: assert.fail(path);
    }
  });
  await assert.rejects(client.readRange(file, 0, 2), ContractMismatchError);
  mode = "long";
  await assert.rejects(client.readRange(file, 0, 2), ContractMismatchError);
  mode = "bad-digest";
  await assert.rejects(async () => {
    for await (const _ of client.download(file)) { /* consume to verify */ }
  }, /digest/);
  const stream = client.download(file);
  assert.equal((await stream.next()).done, false);
  mode = "denied";
  await assert.rejects(stream.next(), (e: unknown) => e instanceof FileRequestError && e.code === "denied");
});

test("qualified member sharing, version history, provenance and lifecycle use only host receipts", async t => {
  const principal = { ...owner, kind: "personal_agent", id: "finance" };
  const grant = { grant_id: "g", grantee: principal, rights: ["read"], expires_at_ms: 1234 };
  const entry = { ...version, sources: [wire], derived: [{ ...wire, artifact_id: "b" }] };
  const { client } = await host(t, (path, body) => {
    const args = JSON.parse(body.toString());
    switch (path) {
      case "member":
        assert.deepEqual(args, { member: "team:finance" });
        return { principal };
      case "share":
        assert.deepEqual(args, {
          file: wire, operation_id: options.operationId, grantee: principal,
          rights: ["read"], expires_at_ms: 1234,
        });
        return grant;
      case "list":
        assert.deepEqual(args, { limit: 1 });
        return { files: [entry], next_cursor: wire };
      case "versions":
        assert.deepEqual(args, { file: wire, after: wire });
        return { files: [entry], next_cursor: null };
      case "grants": return { grants: [grant] };
      case "revoke":
        assert.deepEqual(args, { file: wire, grant_id: "g" });
        return { revoked: true };
      case "delete":
        assert.deepEqual(args, { file: wire });
        return { deleted: true };
      case "usage":
        return { logical_bytes: 23, physical_bytes: null, pending_bytes: 6, reclaimable_bytes: 1 };
      case "begin":
        assert.equal(args.expires_at_ms, 101);
        return upload;
      default: assert.fail(path);
    }
  });
  await client.begin({ ...options, expiresAtMs: 101 });
  const grantee = await client.member("team:finance");
  const issued = await client.share(file, {
    operationId: options.operationId, grantee, rights: ["read"], expiresAtMs: 1234,
  });
  assert.deepEqual(await client.grants(file), [issued]);
  const page = await client.list({ limit: 1 });
  assert.deepEqual(page.nextCursor, file);
  const result = await client.versions(file, { after: page.nextCursor });
  assert.equal(result.nextCursor, null);
  assert.equal(result.files[0].derived?.[0].artifactId, "b");
  assert.equal(result.files[0].canDelete, false);
  assert.equal(result.files[0].canManageGrants, true);
  await client.revoke(file, issued.grantId);
  await client.delete(file);
  assert.deepEqual(await client.usage(), { logicalBytes: 23, physicalBytes: null, pendingBytes: 6, reclaimableBytes: 1 });
});

test("an unsupported host or rejected quota stops before the source is opened", async t => {
  let available = false, opened = false;
  const { client } = await host(t, (path, _, res) => {
    if (!available) {
      assert.equal(path, "limits");
      res.statusCode = 503;
      return { code: "unavailable", message: "Service unavailable" };
    }
    if (path === "limits") return limits;
    assert.equal(path, "begin");
    res.statusCode = 507;
    return { code: "owner_quota", message: "Quota exceeded" };
  });
  async function* source() {
    opened = true;
    yield new Uint8Array();
  }
  await assert.rejects(client.uploadStream(source(), options),
    (e: unknown) => e instanceof FileRequestError && e.code === "unavailable");
  available = true;
  await assert.rejects(client.uploadStream(source(), options),
    (e: unknown) => e instanceof FileRequestError && e.code === "owner_quota");
  assert.equal(opened, false);
});

test("a Console handoff carries one pinned reference, confers no grant and preserves the actual receipt", async t => {
  const request = { member: "finance", message: "Analyze", operationId: randomUUID(), files: [file] };
  const { client } = await host(t, (path, body) => {
    if (path === "grants") {
      return { grants: [{ grant_id: "g", grantee: owner, rights: ["read"], expires_at_ms: 100,
        scoped_order_id: "order-123" }] };
    }
    assert.equal(path, "send");
    assert.deepEqual(JSON.parse(body.toString()), {
      member: "finance", message: request.message, operation_id: request.operationId, files: [wire],
    });
    return { interaction_id: "i", identity: "finance", input_frame_id: "f",
      cursor: "console:3", status: "delivery_failed", conversation_id: "c" };
  });
  assert.deepEqual(await client.send(request), {
    interactionId: "i", identity: "finance", inputFrameId: "f",
    cursor: "console:3", status: "delivery_failed", conversationId: "c",
  });
  assert.equal((await client.grants(file))[0].scopedOrderId, "order-123");
});

test("ordinary Node streams use one gateway frame for many short writes and preserve a trailing partial frame", async t => {
  const bytes = Buffer.from("0123456789");
  const digest = createHash("sha256").update(bytes).digest("hex");
  const result = { ...version, size_bytes: bytes.length, sha256: digest };
  const frames: number[] = [];
  let offset = 0;
  const { client } = await host(t, (path, body) => {
    if (path.startsWith("chunks/")) {
      assert.deepEqual(body, bytes.subarray(offset, offset + body.length));
      frames.push(body.length);
      offset += body.length;
      return { ...upload, offset };
    }
    const args = JSON.parse(body.toString());
    switch (path) {
      case "limits": return { ...limits, max_chunk_bytes: 4 };
      case "begin": return upload;
      case "status": return { status: "uploading", upload };
      case "finalize": case "stat": return result;
      case "range": return bytes.subarray(args.offset, args.offset + args.length);
      default: assert.fail(path);
    }
  });
  const input = Readable.from([...bytes].map(n => Buffer.from([n])));
  await client.uploadStream(input, { ...options, sizeBytes: bytes.length });
  assert.deepEqual(frames, [4, 4, 2]);
  const downloaded = createHash("sha256");
  await pipeline(client.download(file), new Writable({
    write(chunk, _encoding, done) { downloaded.update(chunk); done(); },
  }));
  assert.equal(downloaded.digest("hex"), digest);
});

test("derived stream declares source revisions at begin, and a send can pin the resolved member", async t => {
  const derived = { ...version, file: { ...wire, artifact_id: "result" }, sources: [wire] };
  const principal = { ...owner, kind: "shared_agent", id: "finance" };
  const { client } = await host(t, (path, body) => {
    const args = JSON.parse(body.toString());
    switch (path) {
      case "limits": return limits;
      case "begin_result":
        assert.deepEqual(args.sources, [wire]);
        assert.equal("expected_head" in args, false);
        return upload;
      case "status": return { status: "uploading", upload };
      case "finalize": return derived;
      case "member": return { principal };
      case "send":
        assert.deepEqual(args.expected_member, principal);
        assert.deepEqual(args.files, [derived.file]);
        return { interaction_id: "x", identity: "finance", input_frame_id: "f", cursor: "console:1", status: "accepted" };
      default: assert.fail(path);
    }
  });
  await assert.rejects(client.begin({ ...options, sources: [] }), TypeError);
  const result = await client.uploadStream([], { ...options, sources: [file] });
  assert.deepEqual(result.sources, [file]);
  const expectedMember = await client.member("finance");
  const receipt = await client.send({
    member: "finance", expectedMember, files: [result.file], message: "Here", operationId: randomUUID(),
  });
  assert.equal(receipt.status, "accepted");
});
