/** Test-only Console identity and persistent gateway. Demo LLM only, no external provider. */
import assert from "node:assert/strict";
import { createHash, createHmac, randomUUID } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { FileRequestError, Meta, type FilesClient, type FileRevision } from "../src/index.js";
import { enterOwnHomes } from "./own-homes.js";

const gateway = process.env.META_RPC_GATEWAY_BIN;
const skip = !gateway && "META_RPC_GATEWAY_BIN is not set";
const person = "files@example.test";
const key = randomUUID();

function signIn(): string {
  const part = (value: unknown) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const input = part({ alg: "HS256", typ: "JWT" }) + "." + part({
    iss: "http://127.0.0.1/meta-gateway", aud: "persistent-gateway",
    sub: person, email: person, exp: Math.floor(Date.now() / 1000) + 300,
  });
  return input + "." + createHmac("sha256", key).update(input).digest("base64url");
}

async function start(dir: string) {
  const mob = join(dir, "mob.toml");
  writeFileSync(mob, [
    "[mob]", 'id = "files-typescript"', "[profiles.analyst]",
    'model = "claude-haiku-5-5"', 'runtime_mode = "turn_driven"', "external_addressable = true",
    "[profiles.analyst.tools]", "comms = true", 'rust_bundles = ["shared_files"]',
  ].join("\n"));
  return Meta.builder()
    .gateway(gateway as string)
    .mob(mob)
    .persistentState(join(dir, "state"))
    .demoLlm()
    .rosterProvider({
      async roster() {
        return [{ identity: "finance", profile: "analyst", addressability: "addressable",
          displayName: "Finance", labels: {}, context: null, additionalInstructions: [] }];
      },
    })
    .auth({ provider: "jwt", accounts: "personal", shared_secret: key, email_allowlist: [person] })
    .build();
}

async function verifySmallDownload(client: FilesClient, file: FileRevision, bytes: Buffer) {
  let offset = 0;
  for await (const chunk of client.download(file)) {
    assert.deepEqual(Buffer.from(chunk), bytes.subarray(offset, offset + chunk.length));
    offset += chunk.length;
  }
  assert.equal(offset, bytes.length);
}

test("host file versions, handoff, grants and replay survive gateway replacement", { skip, timeout: 120_000 }, async () => {
  const dir = mkdtempSync(join(tmpdir(), "meta-files-"));
  const leaveOwnHomes = enterOwnHomes(dir);
  try {
    const input = join(dir, "input.csv");
    const data = Buffer.from("account,amount\na,1\nb,2\na,3\n");
    writeFileSync(input, data);
    const options = { mediaType: "text/csv", operationId: randomUUID() };
    const token = signIn();
    const first = await start(dir);
    const before = await (async () => {
      try {
        const client = first.files(token);
        const original = await client.upload(input, options);
        assert.equal(original.filename, "input.csv");
        const { file } = original;
        assert.deepEqual(Buffer.from(await client.readRange(file, 1, 4)), data.subarray(1, 5));
        await assert.rejects(client.readRange(file, data.length, 1),
          (e: unknown) => e instanceof FileRequestError && e.code === "invalid_range");
        const grantee = await client.member("finance");
        const grant = await client.share(file, {
          grantee, rights: ["read"], expiresAtMs: Date.now() + 300_000, operationId: randomUUID(),
        });
        return { file, grant };
      } finally {
        await first.shutdown();
      }
    })();
    const second = await start(dir);
    try {
      const client = second.files(token);
      const { file, grant } = before;
      assert.deepEqual((await client.upload(input, options)).file, file);
      assert.deepEqual(await client.grants(file), [grant]);
      const handoff = {
        member: "finance", expectedMember: grant.grantee, message: "Review this input.", operationId: randomUUID(), files: [file],
      };
      // No text turn before this handoff. A restored member may still be idle.
      const sent = await client.send(handoff);
      assert.equal(sent.identity, "finance");
      assert.equal((await client.send(handoff)).interactionId, sent.interactionId);
      await client.revoke(file, grant.grantId);
      await assert.rejects(client.send({ ...handoff, operationId: randomUUID() }),
        (error: unknown) => error instanceof FileRequestError && error.code === "denied");
      assert.deepEqual(await client.grants(file), []);
      await verifySmallDownload(client, file, data);
      const summary = Buffer.from("test output");
      const derived = await client.uploadStream([summary], {
        operationId: randomUUID(), filename: "result.txt", mediaType: "text/plain",
        sizeBytes: summary.length, sources: [file],
      });
      assert.deepEqual(derived.sources, [file]);
      assert.deepEqual((await client.stat(file)).derived, [derived.file]);
      await verifySmallDownload(client, derived.file, summary);
      const next = await client.upload(input, { ...options, operationId: randomUUID(), expectedHead: file });
      assert.notEqual(next.file.revision, file.revision);
      assert.equal((await client.versions(file)).files.length, 2);
      const bytes = Buffer.alloc(300_000, 0xff);
      const binary = await client.uploadStream([bytes], {
        operationId: randomUUID(), filename: "test.blend", mediaType: "application/octet-stream",
        sizeBytes: bytes.length,
      });
      await verifySmallDownload(client, binary.file, bytes);
      const usage = await client.usage();
      assert.ok(usage.logicalBytes !== null && usage.logicalBytes >= bytes.length);
      await client.delete(binary.file);
      await assert.rejects(client.stat(binary.file),
        (error: unknown) => error instanceof FileRequestError && error.code === "not_found");
    } finally {
      await second.shutdown();
    }
  } finally {
    leaveOwnHomes();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("real file transfer, exact ranges and SDK memory across growing files", {
  skip: skip || (process.env.META_FILES_LARGE_GATEWAY !== "1" && "Set META_FILES_LARGE_GATEWAY=1 for the large transfer"),
  timeout: 300_000,
}, async t => {
  const dir = mkdtempSync(join(tmpdir(), "meta-files-large-"));
  const leaveOwnHomes = enterOwnHomes(dir);
  try {
    const runtime = await start(dir);
    try {
      const client = runtime.files(signIn());
      const mib = 1024 * 1024;
      const part = Buffer.alloc(256 * 1024, "Finance,1234567\n");
      const first = Buffer.from(part);
      first.write("account,amount_\n");
      const last = Buffer.from(part);
      last.write("Finance,7654321\n", last.length - 16);
      for (const size of [mib, 100 * mib]) {
        const baseline = process.memoryUsage();
        let peak = 0, rss = 0;
        const measure = () => {
          const now = process.memoryUsage();
          peak = Math.max(peak, now.arrayBuffers - baseline.arrayBuffers);
          rss = Math.max(rss, now.rss - baseline.rss);
        };
        const expected = createHash("sha256");
        function* source() {
          for (let offset = 0; offset < size; offset += part.length) {
            const chunk = offset === 0 ? first : offset + part.length === size ? last : part;
            expected.update(chunk);
            yield chunk;
            measure();
          }
        }
        const result = await client.uploadStream(source(), {
          operationId: randomUUID(), sizeBytes: size, filename: "source.csv", mediaType: "text/csv",
        });
        assert.equal(result.sha256, expected.digest("hex"));
        const { file } = result;
        const n = 65536;
        assert.deepEqual(Buffer.from(await client.readRange(file, 0, n)), first.subarray(0, n));
        assert.deepEqual(Buffer.from(await client.readRange(file, size - n, n)), last.subarray(-n));
        const actual = createHash("sha256");
        for await (const chunk of client.download(file)) {
          measure();
          actual.update(chunk);
        }
        assert.equal(actual.digest("hex"), result.sha256);
        t.diagnostic(JSON.stringify({ size, peakArrayBufferGrowthBytes: peak, peakRssGrowthBytes: rss }));
        assert.ok(peak < 64 * mib);
      }
    } finally {
      await runtime.shutdown();
    }
  } finally {
    leaveOwnHomes();
    rmSync(dir, { recursive: true, force: true });
  }
});
