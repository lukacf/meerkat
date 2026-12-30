/**
 * Versioned files on the Console HTTP transport. Caller identity and every
 * decision about access come from the gateway. Bytes travel only on the
 * binary chunk/range routes. Image blobs keep their existing SDK methods.
 */
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { stat } from "node:fs/promises";
import { basename } from "node:path";
import {
  ContractMismatchError, MetaError, NotConnectedError, TransportError,
} from "./errors.js";
import {
  FILE_RIGHTS, FILE_STATUSES, MAX_CHUNK_BYTES,
  type FileRight, type FileOperation, type FileStatus, type FileErrorCode,
} from "./file-contract.generated.js";

type ControlRoute = FileOperation | "member" | "send" | `chunks/${string}/${number}/${number}`;
export type FileRequestCode = FileErrorCode | "unauthenticated" | "caller_changed" |
  "caller_not_current" | "read_only" | "unsupported_media_type" | (string & {});

/** Identifies exactly one artifact version. It conveys no rights. */
export interface FileRevision {
  readonly realm: string;
  readonly artifactId: string;
  readonly revision: number;
}

export interface FilePrincipal {
  readonly kind: "human" | "personal_agent" | "shared_agent" | "runtime_host" | "service_account";
  readonly id: string;
  readonly qualification: { readonly kind: "qualified"; readonly trustDomainId: string };
}

export interface FileVersion {
  readonly file: FileRevision;
  readonly filename: string;
  readonly mediaType: string;
  readonly detectedMediaType: string | null;
  readonly sizeBytes: number;
  readonly sha256: string;
  readonly owner: FilePrincipal;
  readonly createdAtMs: number;
  readonly expiresAtMs: number | null;
  readonly sources: readonly FileRevision[];
  readonly origin: string;
  readonly canDelete: boolean;
  readonly canManageGrants: boolean;
  readonly canCreateVersion: boolean;
  readonly derived?: readonly FileRevision[];
  readonly accessExpiresAtMs: number | null;
  readonly workOrderId?: string;
  /** A projection at lookup time. Each subsequent operation checks current authority. */
  readonly rights: readonly FileRight[];
}

/** Existing Console interaction receipt. A pending dispatch can still fail. */
export interface FileMessageReceipt {
  readonly interactionId: string;
  readonly identity: string;
  readonly inputFrameId: string;
  readonly cursor: string;
  readonly status: "accepted" | "dispatching" | "submitted" | "delivered" |
    "delivery_failed" | "completed" | "redacted";
  readonly conversationId?: string;
  readonly sessionId?: string;
}

export interface FileMessage {
  readonly member: string;
  /** Refuse a changed recipient seat since member() resolved it. */
  readonly expectedMember?: FilePrincipal;
  readonly message: string;
  readonly files: readonly FileRevision[];
  readonly operationId: string;
}

export interface FileLimits {
  readonly maxChunkBytes: number;
  readonly maxFileBytes: number;
  readonly maxOwnerBytes: number;
  readonly maxTotalBytes: number;
}

export interface FileUsage {
  readonly logicalBytes: number | null;
  readonly physicalBytes: number | null;
  readonly pendingBytes: number | null;
  readonly reclaimableBytes: number | null;
}

export interface FileGrant {
  readonly grantId: string;
  /** The service rechecks the accepted order at use, even before expiry. */
  readonly scopedOrderId?: string;
  readonly grantee: FilePrincipal;
  readonly rights: readonly FileRight[];
  readonly expiresAtMs: number;
}

export interface FileShare extends Omit<FileGrant, "grantId" | "scopedOrderId"> {
  readonly operationId: string;
}

type FileUploadIntent = {
  /** Caller-chosen canonical UUID v4, reused for retries of this exact upload. */
  readonly operationId: string;
  readonly mediaType: string;
  readonly expiresAtMs?: number;
  readonly signal?: AbortSignal;
} & (
  /** Set expectedHead when publishing a new version of an existing file. */
  | { readonly expectedHead?: FileRevision; readonly sources?: never }
  /** Tool output names its exact inputs. It creates a separate derived file. */
  | { readonly sources: readonly FileRevision[]; readonly expectedHead?: never }
);

export type FileUploadOptions = FileUploadIntent & {
  readonly filename: string;
  readonly sizeBytes: number;
};

export interface FileUpload {
  readonly uploadId: string;
  readonly attempt: number;
  readonly offset: number;
}

export type FileUploadStatus =
  | { readonly status: "uploading"; readonly upload: FileUpload }
  | { readonly status: "committed"; readonly version: FileVersion }
  | { readonly status: "cancelled" | "expired" | "verifying" };

/** A structured refusal returned by the file service. */
export class FileRequestError extends MetaError {
  constructor(readonly status: number, readonly code: FileRequestCode, message: string) {
    super(message);
    this.name = "FileRequestError";
  }
}

/** The server reports partial bytes. Restart explicitly before sending from byte zero. */
export class FileRestartRequiredError extends MetaError {
  constructor(readonly upload: FileUpload) {
    super("Call restart(upload) or cancel(upload) for this incomplete file upload");
    this.name = "FileRestartRequiredError";
  }
}

/** Received bytes did not match the expected length or raw-byte digest. */
export class FileIntegrityError extends MetaError {
  constructor(message: string) {
    super(message);
    this.name = "FileIntegrityError";
  }
}

function check(ok: unknown): asserts ok {
  if (!ok) throw new ContractMismatchError("Invalid file service response");
}

function record(value: unknown): Record<string, unknown> {
  check(value && typeof value === "object" && !Array.isArray(value));
  return value as Record<string, unknown>;
}

function text(value: unknown): string {
  check(typeof value === "string");
  return value;
}

function array<T>(value: unknown, parse: (v: unknown) => T): T[] {
  check(Array.isArray(value));
  return value.map(parse);
}

function uint(value: unknown): number {
  check(typeof value === "number" && Number.isSafeInteger(value) && value >= 0);
  return value;
}

function flag(value: unknown): boolean {
  check(typeof value === "boolean");
  return value;
}

function count(value: unknown): number | null {
  return value === null ? null : uint(value);
}

function integer(value: number, min = 0): number {
  if (!Number.isSafeInteger(value) || value < min) throw new RangeError("Invalid file integer");
  return value;
}

export function fileRevisionToWire(file: FileRevision) {
  return { realm: file.realm, artifact_id: file.artifactId, revision: integer(file.revision, 1) };
}

export function parseFileRevision(value: unknown): FileRevision {
  const r = record(value);
  const number = uint(r.revision);
  check(number > 0);
  return { realm: text(r.realm), artifactId: text(r.artifact_id), revision: number };
}

export function filePrincipalToWire({ kind, id, qualification }: FilePrincipal) {
  return { kind, id, qualification: {
    kind: qualification.kind, trust_domain_id: qualification.trustDomainId,
  } };
}

export function parseFilePrincipal(value: unknown): FilePrincipal {
  const { kind, id, qualification } = record(value);
  const q = record(qualification);
  check(q.kind === "qualified");
  check(kind === "human" || kind === "personal_agent" || kind === "shared_agent" ||
    kind === "runtime_host" || kind === "service_account");
  return { kind, id: text(id), qualification: {
    kind: q.kind, trustDomainId: text(q.trust_domain_id),
  } };
}

function memberOf<T extends string>(values: readonly T[], value: unknown): T {
  const found = values.find(item => item === value);
  check(found !== undefined);
  return found;
}

function right(value: unknown): FileRight {
  return memberOf(FILE_RIGHTS, value);
}

function grant(value: unknown): FileGrant {
  const r = record(value);
  return {
    grantId: text(r.grant_id), grantee: parseFilePrincipal(r.grantee),
    ...(r.scoped_order_id === undefined ? {} : { scopedOrderId: text(r.scoped_order_id) }),
    rights: array(r.rights, right), expiresAtMs: uint(r.expires_at_ms),
  };
}

function version(value: unknown): FileVersion {
  const r = record(value);
  const sha256 = text(r.sha256);
  check(/^[a-f0-9]{64}$/.test(sha256));
  return {
    file: parseFileRevision(r.file), filename: text(r.filename), mediaType: text(r.media_type),
    detectedMediaType: r.detected_media_type === null ? null : text(r.detected_media_type),
    sizeBytes: uint(r.size_bytes), sha256, owner: parseFilePrincipal(r.owner),
    createdAtMs: uint(r.created_at_ms), expiresAtMs: count(r.expires_at_ms),
    canDelete: flag(r.can_delete), canManageGrants: flag(r.can_manage_grants),
    canCreateVersion: flag(r.can_create_version),
    derived: r.derived === undefined ? undefined : array(r.derived, parseFileRevision),
    accessExpiresAtMs: count(r.access_expires_at_ms),
    workOrderId: r.work_order_id === undefined ? undefined : text(r.work_order_id),
    sources: array(r.sources, parseFileRevision), origin: text(r.origin), rights: array(r.rights, right),
  };
}

function upload(value: unknown): FileUpload {
  const r = record(value);
  return { uploadId: text(r.upload_id), attempt: uint(r.attempt), offset: uint(r.offset) };
}

function attempt(u: FileUpload) {
  return { upload_id: u.uploadId, attempt: integer(u.attempt) };
}

const CONTROL_BYTES = 64 * 1024;
// Bound malformed responses before parsing them. Match the Python client.
const MAX_METADATA_BYTES = 4 * 1024 * 1024;

async function metadata(response: Response) {
  const reader = response.body?.getReader();
  check(reader);
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let size = 0;
  let json = "";
  try {
    check(response.headers.get("content-type")?.split(";")[0] === "application/json");
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      size += value.length;
      check(size <= MAX_METADATA_BYTES);
      json += decoder.decode(value, { stream: true });
    }
    return record(JSON.parse(json + decoder.decode()));
  } catch (error) {
    if (error instanceof SyntaxError || error instanceof TypeError) {
      throw new ContractMismatchError("Invalid file metadata response");
    }
    throw error;
  } finally {
    await reader.cancel().catch(() => {});
  }
}

/** Use runtime.files(token) on the launch mob. Retain an operation ID across retries. */
export class FilesClient {
  readonly #token: string;
  readonly #current: () => string | null;
  readonly #base: string;

  /** @internal */
  constructor(current: () => string | null, bearerToken: string) {
    const base = current();
    if (!base) throw new NotConnectedError("File transfers require rustHttpBaseUrl");
    const url = new URL(base);
    if (!["http:", "https:"].includes(url.protocol) || url.username || url.password ||
        url.search || url.hash) throw new TypeError("Invalid file gateway URL");
    if (typeof bearerToken !== "string" || !/^[!-~]+$/.test(bearerToken)) {
      throw new TypeError("A Console bearer token is required");
    }
    this.#token = bearerToken;
    this.#current = current;
    this.#base = base;
  }

  async #request(path: ControlRoute | "range", input: object, signal?: AbortSignal): Promise<Response> {
    if (this.#current() !== this.#base) {
      throw new NotConnectedError("The gateway changed. Create a new file client");
    }
    const binary = input instanceof Uint8Array;
    const url = this.#base.replace(/\/+$/, "") + "/console/files/v1/" + path;
    const body = binary ? input : JSON.stringify(input);
    if (typeof body === "string" && Buffer.byteLength(body) > CONTROL_BYTES) {
      throw new RangeError("File metadata exceeds the gateway control frame size");
    }
    let response: Response;
    try {
      response = await fetch(url, {
        method: "POST", redirect: "error", signal,
        headers: {
          Authorization: "Bearer " + this.#token,
          "Content-Type": binary ? "application/octet-stream" : "application/json",
        },
        body,
      });
    } catch (cause) {
      signal?.throwIfAborted();
      throw new TransportError("File service request failed, outcome unknown", { cause });
    }
    if (!response.ok) {
      const error = await metadata(response);
      throw new FileRequestError(response.status, text(error.code), text(error.message));
    }
    return response;
  }

  async #control(path: ControlRoute, input: object, signal?: AbortSignal) {
    return metadata(await this.#request(path, input, signal));
  }

  async limits(signal?: AbortSignal): Promise<FileLimits> {
    const r = await this.#control("limits", {}, signal);
    const maxChunkBytes = uint(r.max_chunk_bytes);
    check(maxChunkBytes > 0 && maxChunkBytes <= MAX_CHUNK_BYTES);
    return {
      maxChunkBytes, maxFileBytes: uint(r.max_file_bytes),
      maxOwnerBytes: uint(r.max_owner_bytes), maxTotalBytes: uint(r.max_total_bytes),
    };
  }

  async begin(o: FileUploadOptions): Promise<FileUpload> {
    const fields = {
      operation_id: o.operationId, filename: o.filename, media_type: o.mediaType,
      size_bytes: integer(o.sizeBytes),
      expires_at_ms: o.expiresAtMs === undefined ? undefined : integer(o.expiresAtMs),
    };
    if (o.sources !== undefined) {
      if (o.expectedHead !== undefined || !Array.isArray(o.sources) || !o.sources.length) {
        throw new TypeError("A derived upload requires sources and cannot replace an existing head");
      }
      return upload(await this.#control("begin_result", {
        ...fields, sources: o.sources.map(fileRevisionToWire),
      }, o.signal));
    }
    return upload(await this.#control("begin", {
      ...fields, expected_head: o.expectedHead && fileRevisionToWire(o.expectedHead),
    }, o.signal));
  }

  async status(uploadId: string, signal?: AbortSignal): Promise<FileUploadStatus> {
    const r = await this.#control("status", { upload_id: uploadId }, signal);
    const status: FileStatus = memberOf(FILE_STATUSES, r.status);
    check(("upload" in r) === (status === "uploading") && ("version" in r) === (status === "committed"));
    switch (status) {
      case "uploading": {
        const u = upload(r.upload);
        check(u.uploadId === uploadId);
        return { status, upload: u };
      }
      case "committed": return { status, version: version(r.version) };
      case "verifying": case "cancelled": case "expired": return { status };
      default: throw new ContractMismatchError("Unknown file upload status");
    }
  }

  async restart(u: FileUpload, signal?: AbortSignal): Promise<FileUpload> {
    const next = upload(await this.#control("restart", attempt(u), signal));
    check(next.uploadId === u.uploadId && next.attempt !== u.attempt && next.offset === 0);
    return next;
  }

  async cancel(u: FileUpload, signal?: AbortSignal): Promise<void> {
    check((await this.#control("cancel", attempt(u), signal)).cancelled === true);
  }

  async writeChunk(u: FileUpload, bytes: Uint8Array, signal?: AbortSignal): Promise<FileUpload> {
    if (!(bytes instanceof Uint8Array) || !bytes.length || bytes.length > MAX_CHUNK_BYTES) {
      throw new RangeError("Invalid file chunk");
    }
    if (!/^[a-zA-Z0-9_-]+$/.test(u.uploadId)) throw new TypeError("Invalid upload ID");
    const path: ControlRoute = `chunks/${u.uploadId}/${integer(u.attempt)}/${integer(u.offset)}`;
    const next = upload(await this.#control(path, bytes, signal));
    check(next.uploadId === u.uploadId && next.attempt === u.attempt &&
      next.offset === u.offset + bytes.length);
    return next;
  }

  async finalize(u: FileUpload, sizeBytes: number, sha256: string, signal?: AbortSignal): Promise<FileVersion> {
    const result = version(await this.#control("finalize", {
      ...attempt(u), size_bytes: integer(sizeBytes), sha256,
    }, signal));
    if (result.sha256 !== sha256 || result.sizeBytes !== sizeBytes) {
      throw new FileIntegrityError("Committed version differs from the upload");
    }
    return result;
  }

  /** Upload a local file without sending its path to the host. */
  async upload(
    path: string,
    options: FileUploadIntent & { readonly filename?: string },
  ): Promise<FileVersion> {
    const info = await stat(path);
    if (!info.isFile()) throw new TypeError("Upload requires a regular file");
    // Open only when begin and status have both succeeded.
    async function* bytes() {
      yield* createReadStream(path, { highWaterMark: MAX_CHUNK_BYTES, signal: options.signal });
    }
    return this.uploadStream(bytes(), {
      ...options, filename: options.filename ?? basename(path), sizeBytes: info.size,
    });
  }

  /**
   * Supply bounded blocks. The SDK holds one source block and one frame.
   * Short writes are combined, and each frame waits for its own receipt.
   * A retry starts with begin/status. A committed replay checks the local
   * source against the receipt. An interrupted transfer needs an explicit
   * restart. A lost finalize reply never causes an automatic second upload.
   * Aborting stops local I/O. To discard staging, call cancel separately.
   */
  async uploadStream(
    source: AsyncIterable<Uint8Array> | Iterable<Uint8Array>, options: FileUploadOptions,
  ): Promise<FileVersion> {
    const { signal, sizeBytes } = options;
    signal?.throwIfAborted();
    const { maxChunkBytes } = await this.limits(signal);
    const initial = await this.begin(options);
    const outcome = await this.status(initial.uploadId, signal);
    if (outcome.status === "cancelled" || outcome.status === "expired") {
      throw new MetaError("File upload is " + outcome.status);
    }
    const writing = outcome.status === "uploading";
    let current = writing ? outcome.upload : initial;
    if (writing && (current.offset !== 0 || current.attempt !== initial.attempt)) {
      throw new FileRestartRequiredError(current);
    }
    const hash = createHash("sha256");
    const frame = writing ? new Uint8Array(Math.min(sizeBytes, maxChunkBytes)) : null;
    let size = 0;
    let filled = 0;
    for await (const part of source) {
      signal?.throwIfAborted();
      if (!(part instanceof Uint8Array)) throw new TypeError("Expected a binary file chunk");
      if (part.length > sizeBytes - size) throw new FileIntegrityError("File exceeds declared size");
      hash.update(part);
      size += part.length;
      if (!frame) continue;
      for (let start = 0; start < part.length;) {
        const count = Math.min(frame.length - filled, part.length - start);
        frame.set(part.subarray(start, start + count), filled);
        start += count;
        filled += count;
        if (filled === frame.length) {
          current = await this.writeChunk(current, frame, signal);
          filled = 0;
        }
      }
    }
    signal?.throwIfAborted();
    if (size !== sizeBytes) throw new FileIntegrityError("File shorter than declared size");
    if (frame && filled) current = await this.writeChunk(current, frame.subarray(0, filled), signal);
    const digest = hash.digest("hex");
    if (outcome.status === "committed") {
      if (outcome.version.sizeBytes !== size || outcome.version.sha256 !== digest) {
        throw new FileIntegrityError("Upload replay differs from the committed file");
      }
      return outcome.version;
    }
    return this.finalize(current, size, digest, signal);
  }

  async stat(file: FileRevision, signal?: AbortSignal): Promise<FileVersion> {
    const result = version(await this.#control("stat", { file: fileRevisionToWire(file) }, signal));
    check(result.file.realm === file.realm && result.file.artifactId === file.artifactId &&
      result.file.revision === file.revision);
    return result;
  }

  /** Read a single exact range. The gateway checks access and bounds on each read. */
  async readRange(
    file: FileRevision, offset: number, length: number, signal?: AbortSignal,
  ): Promise<Uint8Array> {
    const response = await this.#request("range", {
      file: fileRevisionToWire(file), offset: integer(offset), length: integer(length),
    }, signal);
    const reader = response.body?.getReader();
    check(reader);
    try {
      check(length > 0 && length <= MAX_CHUNK_BYTES &&
        response.headers.get("content-type")?.split(";")[0] === "application/octet-stream");
      const result = new Uint8Array(length);
      let written = 0;
      while (true) {
        const { value, done } = await reader.read();
        if (done) break;
        check(written + value.length <= length);
        result.set(value, written);
        written += value.length;
      }
      check(written === length);
      return result;
    } finally {
      await reader.cancel().catch(() => {});
    }
  }

  /**
   * Consume to completion before publishing the output. Discard partial bytes
   * on any failure, including a digest mismatch or a revoked grant.
   */
  async *download(file: FileRevision, signal?: AbortSignal): AsyncGenerator<Uint8Array> {
    const { maxChunkBytes } = await this.limits(signal);
    const pinned = await this.stat(file, signal);
    const hash = createHash("sha256");
    for (let offset = 0; offset < pinned.sizeBytes; offset += maxChunkBytes) {
      const length = Math.min(maxChunkBytes, pinned.sizeBytes - offset);
      const bytes = await this.readRange(pinned.file, offset, length, signal);
      hash.update(bytes);
      yield bytes;
    }
    if (hash.digest("hex") !== pinned.sha256) {
      throw new FileIntegrityError("Downloaded file digest differs from its version");
    }
  }

  async list(page: FilePageOptions = {}): Promise<FilePage> {
    return this.#page("list", page);
  }

  async versions(file: FileRevision, page: FilePageOptions = {}): Promise<FilePage> {
    return this.#page("versions", page, file);
  }

  async #page(path: "list" | "versions", page: FilePageOptions, file?: FileRevision): Promise<FilePage> {
    const r = await this.#control(path, {
      file: file && fileRevisionToWire(file), after: page.after && fileRevisionToWire(page.after),
      limit: page.limit === undefined ? undefined : integer(page.limit, 1),
    }, page.signal);
    return {
      files: array(r.files, version),
      nextCursor: r.next_cursor === null ? null : parseFileRevision(r.next_cursor),
    };
  }

  /** Resolve a Console identity to the current qualified member for a share. */
  async member(identity: string, signal?: AbortSignal): Promise<FilePrincipal> {
    return parseFilePrincipal((await this.#control("member", { member: identity }, signal)).principal);
  }

  /**
   * Send references through the authenticated Console. Both parties need read
   * access already. A retry carries the same operation ID and message.
   */
  async send(input: FileMessage, signal?: AbortSignal): Promise<FileMessageReceipt> {
    const r = await this.#control("send", {
      member: input.member, message: input.message, files: input.files.map(fileRevisionToWire),
      expected_member: input.expectedMember && filePrincipalToWire(input.expectedMember),
      operation_id: input.operationId,
    }, signal);
    const status = r.status;
    check(status === "accepted" || status === "dispatching" || status === "submitted" ||
      status === "delivered" || status === "delivery_failed" || status === "completed" ||
      status === "redacted");
    return {
      interactionId: text(r.interaction_id), identity: text(r.identity),
      inputFrameId: text(r.input_frame_id), cursor: text(r.cursor), status,
      ...(r.conversation_id === undefined ? {} : { conversationId: text(r.conversation_id) }),
      ...(r.session_id === undefined ? {} : { sessionId: text(r.session_id) }),
    };
  }

  async share(file: FileRevision, share: FileShare, signal?: AbortSignal): Promise<FileGrant> {
    return grant(await this.#control("share", {
      file: fileRevisionToWire(file), operation_id: share.operationId,
      grantee: filePrincipalToWire(share.grantee),
      rights: share.rights, expires_at_ms: integer(share.expiresAtMs),
    }, signal));
  }

  async grants(file: FileRevision, signal?: AbortSignal): Promise<readonly FileGrant[]> {
    return array((await this.#control("grants", { file: fileRevisionToWire(file) }, signal)).grants, grant);
  }

  async revoke(file: FileRevision, grantId: string, signal?: AbortSignal): Promise<void> {
    check((await this.#control("revoke", { file: fileRevisionToWire(file), grant_id: grantId }, signal)).revoked === true);
  }

  async delete(file: FileRevision, signal?: AbortSignal): Promise<void> {
    check((await this.#control("delete", { file: fileRevisionToWire(file) }, signal)).deleted === true);
  }

  async usage(signal?: AbortSignal): Promise<FileUsage> {
    const r = await this.#control("usage", {}, signal);
    return {
      logicalBytes: count(r.logical_bytes), physicalBytes: count(r.physical_bytes),
      pendingBytes: count(r.pending_bytes), reclaimableBytes: count(r.reclaimable_bytes),
    };
  }
}

export interface FilePageOptions {
  readonly after?: FileRevision;
  readonly limit?: number;
  readonly signal?: AbortSignal;
}

export interface FilePage {
  readonly files: readonly FileVersion[];
  readonly nextCursor: FileRevision | null;
}
