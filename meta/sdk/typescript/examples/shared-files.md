# Shared files with the TypeScript SDK

Use a persistent launch mob with an authenticated Console. The host supplies
the signed-in person's bearer token to `runtime.files(token)`. Create a new
client when reconnecting to another gateway. The SDK uses the runtime's HTTP
origin, refuses redirects and leaves existing image blob calls unchanged.
To accept file handoffs, the local recipient must have the shared files tools.
Set `tools.comms = true` and include `"shared_files"` in the profile's
`tools.rust_bundles` list. The Console authentication configuration must
identify personal accounts. Shared-account tokens cannot own files.

Save a different `crypto.randomUUID()` for each logical operation before
calling the gateway. Reuse it with exactly the same request after an
interrupted response.

```ts
const files = runtime.files(token);
const limits = await files.limits();
const statement = await files.upload(localPath, {
  operationId: uploadId, mediaType: "text/csv", filename: "statement.csv",
});

const finance = await files.member("team:finance");
const grant = await files.share(statement.file, {
  operationId: shareId, grantee: finance, rights: ["read"], expiresAtMs,
});
const receipt = await files.send({
  member: "team:finance", expectedMember: finance, operationId: sendId,
  message: "Here is the source for review.", files: [statement.file],
});
```

Check `receipt.status` for the Console interaction state. Sending a reference
requires existing read access on both sides. Use a WorkGraph assignment for
an explicit commitment. A holder that must create a report needs permission
to derive, too. Request temporary access only when authorized, with
`workOrderAssign(member, title, { files: { inputs, rights, expiresAtMs,
returnTo, purpose, resultRequired, grantTemporary: true } })`. The gateway
checks the qualified return audience and live order. A withheld reference
can appear as `filesUnavailable` on the order.

## Transfer and recovery

- `files.uploadStream(source, { filename, mediaType, sizeBytes, operationId })`
  consumes an iterable of bounded byte blocks. Check `limits.maxFileBytes`
  before reading an expensive source. The gateway enforces current quotas.
  Pass `expectedHead: statement.file` to create a new version.
- To recover after a lost reply, repeat `files.begin(options)` with the
  original metadata, then call `files.status(upload.uploadId)`. For
  `committed`, use the returned version. A repeated high-level upload checks
  the local digest. For `verifying`, retry finalization with the same length
  and SHA-256. For a partial `uploading` attempt, explicitly call
  `files.restart(status.upload)` and retry from byte zero. An abort signal
  stops local I/O. Use `files.cancel(status.upload)` to abandon staging.
- `files.readRange(statement.file, offset, length)` reads one exact range
  up to `limits.maxChunkBytes`. Iterate `files.download(statement.file)` to
  completion so the digest is verified. Keep output private and discard it
  if the stream fails.
- Inspect `files.stat(statement.file)` for permitted operations and
  provenance. Stream a file into an ordinary authorized tool with
  `await pipeline(files.download(statement.file), writable)` from
  `node:stream/promises`. Use `files.uploadStream` with a readable stream
  for output of known size, specifying `sources: [statement.file]` to
  register an independent result with exact provenance. Keep provisional
  output private until both the transfer and tool complete successfully.
- Use `files.list()` and `files.versions(statement.file)` with the returned
  `nextCursor` as `after` until the cursor is null. Inspect
  `files.grants(statement.file)` and `files.usage()` for current access and
  storage. `files.revoke(statement.file, grant.grantId)` ends that grant for
  future operations. It cannot recall bytes already delivered.
