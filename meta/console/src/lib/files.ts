import { bytesToHex } from "@noble/hashes/utils.js";
import { sha256 } from "@noble/hashes/sha2.js";
import { z } from "zod";
import {
  FILE_RIGHTS, MAX_CHUNK_BYTES, type FileErrorCode, type FileOperation, type FileStatus,
} from "./file-contract.generated";
import { consoleCallerUnknownFailure, fetchWithConsoleTimeout } from "./network";

// Keep only data the browser can render. The gateway projects all rights,
// visibility (including related versions) and operations for this caller.
function createFileSchemas() {
  const count = z.int().nonnegative();
  const text = z.string().min(1);
  const revision = z.object({ realm: text, artifact_id: text, revision: z.int().positive() });
  const principal = z.object({
    kind: z.enum(["human", "personal_agent", "shared_agent", "runtime_host", "service_account"]),
    id: text,
    qualification: z.object({ kind: z.literal("qualified"), trust_domain_id: text }),
  });
  const rights = z.array(z.enum(FILE_RIGHTS));
  const version = z.object({
    file: revision,
    filename: text,
    media_type: text,
    detected_media_type: text.nullish(),
    size_bytes: count,
    sha256: z.string().regex(/^[0-9a-f]{64}$/),
    owner: principal,
    created_at_ms: count,
    expires_at_ms: count.nullish(),
    access_expires_at_ms: count.nullish(),
    origin: text,
    sources: z.array(revision),
    derived: z.array(revision).optional(),
    work_item_id: text.nullish(),
    work_order_id: text.nullish(),
    rights,
    can_delete: z.boolean(),
    can_manage_grants: z.boolean(),
    can_create_version: z.boolean(),
  });
  const page = z.object({ files: z.array(version), next_cursor: revision.nullish() });
  const grant = z.object({
    grant_id: text, grantee: principal, rights, expires_at_ms: count, scoped_order_id: text.nullish(),
  });
  const usage = z.object({
    logical_bytes: count.nullable(),
    physical_bytes: count.nullable(),
    pending_bytes: count.nullable(),
    reclaimable_bytes: count.nullable(),
  });
  const limits = z.object({ max_chunk_bytes: z.int().positive().max(MAX_CHUNK_BYTES), max_file_bytes: count });
  const upload = z.object({ upload_id: z.string().regex(/^[A-Za-z0-9_-]+$/), attempt: count, offset: count });
  const status = z.discriminatedUnion("status", [
    z.object({ status: z.literal("uploading" satisfies FileStatus), upload }),
    z.object({ status: z.literal("committed" satisfies FileStatus), version }),
    z.object({ status: z.enum(["cancelled", "expired", "verifying"] as const satisfies readonly FileStatus[]) }),
  ]);

  const handoff = z.object({
    interaction_id: text, identity: text, input_frame_id: text,
    status: z.enum(["accepted", "dispatching", "submitted", "delivered", "delivery_failed", "completed", "redacted"]),
  });
  return { revision, principal, version, page, grant, usage, limits, upload, status, handoff };
}

// Construct the validators once, when the panel first opens. Only schemas are shared across callers.
type FileSchemas = ReturnType<typeof createFileSchemas>;
let schemas: FileSchemas | undefined;

export type FileRevision = z.infer<FileSchemas["revision"]>;
export type FileVersion = z.infer<FileSchemas["version"]>;
export type FilePage = z.infer<FileSchemas["page"]>;
export type FileUsage = z.infer<FileSchemas["usage"]> | "unreadable";
export type FileGrant = z.infer<FileSchemas["grant"]>;
export type Share = Pick<FileGrant, "grantee" | "rights" | "expires_at_ms">;
export type FileScope = {
  baseUrl: string;
  callerScope: string;
  callerForRequest: () => Promise<string | undefined>;
  reportFailure: (error: unknown) => void;
};
export function sameRevision(a: FileRevision, b: FileRevision) {
  return a.realm === b.realm && a.artifact_id === b.artifact_id && a.revision === b.revision;
}

type Control = FileOperation | "member" | "send" | `chunks/${string}/${number}/${number}`;
type FailureKind = FileErrorCode | "caller_changed" | "unauthenticated" | "caller_not_current" |
  "read_only" | "cancelled" | "verifying" | "invalid_receipt" | "invalid_offset";

export class FileFailure extends Error {
  constructor(readonly kind: FailureKind, readonly httpStatus?: number) {
    super("File operation failed");
  }
}

export function fileMessage(error: unknown): string {
  if (error instanceof FileFailure) {
    switch (error.kind) {
      case "invalid_request": return "The gateway rejected these details. Check the file and expiry.";
      case "expired": return "This transfer expired. Start a new upload.";
      case "invalid_range": return "The requested byte range is unavailable.";
      case "too_large": return "This file exceeds the gateway’s size limit.";
      case "owner_quota":
      case "total_quota": return "There isn’t enough storage available for this file.";
      case "integrity": return "File verification failed. The transfer was discarded.";
      case "read_only": return "File changes are disabled.";
      case "cancelled": return "Transfer cancelled.";
      case "invalid_receipt": return "The upload receipt did not match the file. Check the current version.";
      case "verifying": return "Verification is still underway. Refresh Files before uploading again.";
    }
    if (error.httpStatus === 403 || error.httpStatus === 404) return "File unavailable. Check your access or refresh Files.";
    if (error.httpStatus === 409) return "The file changed. Refresh Files and check the current version.";
  }
  return "The gateway could not confirm the result. Refresh Files before trying again.";
}

// A malformed range response must never turn into an unbounded download.
async function readRange(response: Response, length: number): Promise<ArrayBuffer> {
  const reader = response.body?.getReader();
  if (!reader) throw new FileFailure("integrity");
  const chunk = new Uint8Array(length);
  let used = 0;
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      if (used + value.byteLength > length) {
        await reader.cancel();
        throw new FileFailure("integrity");
      }
      chunk.set(value, used);
      used += value.byteLength;
    }
    if (used !== length) throw new FileFailure("integrity");
    return chunk.buffer;
  } finally {
    reader.releaseLock();
  }
}

type Progress = (done: number, total: number, verifying?: boolean) => void;
type Writable = Pick<FileSystemWritableFileStream, "write" | "close" | "abort">;

export function filesClient(scope: FileScope) {
  const { principal, version, page, grant, usage, limits, upload, status, handoff } = schemas ??= createFileSchemas();
  async function request<T>(path: Control | "range", body: object, signal: AbortSignal, consume: (response: Response) => Promise<T>) {
    const caller = await scope.callerForRequest();
    signal.throwIfAborted();
    if (!caller || caller !== scope.callerScope) throw consoleCallerUnknownFailure();
    const binary = body instanceof ArrayBuffer;
    try {
      return await fetchWithConsoleTimeout(`${scope.baseUrl}/console/files/v1/${path}`, {
        method: "POST", credentials: "same-origin", mode: "same-origin", cache: "no-store",
        headers: {
          "X-Meerkat-Expected-Caller-Scope": caller,
          "Content-Type": binary ? "application/octet-stream" : "application/json",
        },
        body: binary ? body : JSON.stringify(body),
      }, "Files", undefined, signal, async response => {
        if (!response.ok) {
          const refusal = await response.json().catch(() => null);
          throw new FileFailure(refusal?.code, response.status);
        }
        return consume(response);
      });
    } catch (error) {
      if (!signal.aborted) scope.reportFailure(error);
      throw error;
    }
  }
  function post<S extends z.ZodType>(path: Control, body: object, schema: S, signal: AbortSignal) {
    return request(path, body, signal, async response => schema.parse(await response.json()) as z.output<S>);
  }

  // Accounting is advisory. Soften only failures of this measurement.
  // A refusal, a changed caller, or an aborted read invalidates the view.
  async function observeUsage(signal: AbortSignal): Promise<FileUsage> {
    try {
      return await post("usage", {}, usage, signal);
    } catch (error) {
      signal.throwIfAborted();
      if (error instanceof FileFailure && error.httpStatus === 503 &&
        (error.kind == null || error.kind === "unavailable")) return "unreadable";
      if (error instanceof SyntaxError || error instanceof z.ZodError) return "unreadable";
      const transport = (error as { transportFailure?: unknown })?.transportFailure;
      if (transport === "timeout" || transport === "connection_failed" || transport === "invalid_response") return "unreadable";
      throw error;
    }
  }

  async function send(
    input: File, expected_head: FileRevision | undefined, progress: Progress,
    signal: AbortSignal, expires_at_ms?: number,
  ) {
    const { max_chunk_bytes, max_file_bytes } = await post("limits", {}, limits, signal);
    if (input.size > max_file_bytes) throw new FileFailure("too_large");
    const hash = sha256.create();
    const { upload_id, attempt, offset } = await post("begin", {
      operation_id: crypto.randomUUID(), filename: input.name,
      media_type: input.type || "application/octet-stream", size_bytes: input.size, expected_head, expires_at_ms,
    }, upload, signal);
    const ticket = { upload_id, attempt };
    if (offset !== 0) throw new FileFailure("invalid_offset");
    try {
      for (let start = 0; start < input.size; start += max_chunk_bytes) {
        signal.throwIfAborted();
        const chunk = await input.slice(start, start + max_chunk_bytes).arrayBuffer();
        hash.update(new Uint8Array(chunk));
        const result = await post(`chunks/${upload_id}/${attempt}/${start}`, chunk, upload, signal);
        if (result.offset !== start + chunk.byteLength || result.upload_id !== upload_id || result.attempt !== attempt) {
          throw new FileFailure("invalid_offset");
        }
        progress(result.offset, input.size);
      }
      signal.throwIfAborted();
    } catch (error) {
      // Explicit restart semantics. Partial attempts stay private until the
      // host cleans them up if the cancellation itself cannot be confirmed.
      await post("cancel", ticket, z.object({ cancelled: z.literal(true) }), new AbortController().signal);
      if (signal.aborted) throw new FileFailure("cancelled");
      throw error;
    }
    progress(input.size, input.size, true);
    const receipt = { ...ticket, size_bytes: input.size, sha256: bytesToHex(hash.digest()) };
    let published: FileVersion;
    try {
      published = await post("finalize", receipt, version, signal);
    } catch (error) {
      if (signal.aborted || error instanceof FileFailure) throw error;
      // A lost receipt may already have published this revision. Never issue
      // another begin or blindly repeat finalization.
      const check = await post("status", { upload_id }, status, signal);
      if (check.status === "verifying") throw new FileFailure("verifying");
      if (check.status !== "committed") throw error;
      published = check.version;
    }
    if (published.sha256 !== receipt.sha256 || published.size_bytes !== input.size) {
      throw new FileFailure("invalid_receipt");
    }
    return published;
  }

  async function save(item: FileVersion, output: Writable, progress: Progress, signal: AbortSignal) {
    try {
      // This also checks authority for an empty file, which needs no ranges.
      const current = await post("stat", { file: item.file }, version, signal);
      if (!sameRevision(current.file, item.file) || !current.rights.includes("read") ||
        current.size_bytes !== item.size_bytes || current.sha256 !== item.sha256) {
        throw new FileFailure("integrity");
      }
      const { max_chunk_bytes } = await post("limits", {}, limits, signal);
      const hash = sha256.create();
      for (let offset = 0; offset < item.size_bytes; offset += max_chunk_bytes) {
        const length = Math.min(item.size_bytes - offset, max_chunk_bytes);
        const bytes = await request("range", { file: item.file, offset, length }, signal,
          response => readRange(response, length));
        signal.throwIfAborted();
        hash.update(new Uint8Array(bytes));
        await output.write(bytes);
        progress(offset + length, item.size_bytes);
      }
      signal.throwIfAborted();
      if (bytesToHex(hash.digest()) !== item.sha256) throw new FileFailure("integrity");
      await output.close();
    } catch (error) {
      await output.abort();
      if (signal.aborted) throw new FileFailure("cancelled");
      throw error;
    }
  }

  return {
    send, save,
    member: (member: string, signal: AbortSignal) => post("member", { member }, z.object({ principal }), signal),
    sendToAgent: (
      file: FileRevision, member: string, expected_member: FileGrant["grantee"],
      message: string, operation_id: string, signal: AbortSignal,
    ) => post("send", { files: [file], member, expected_member, message, operation_id }, handoff, signal),
    list: (after: FileRevision | undefined, signal: AbortSignal) => post("list", { after, limit: 40 }, page, signal),
    stat: (file: FileRevision, signal: AbortSignal) => post("stat", { file }, version, signal),
    versions: (file: FileRevision, after: FileRevision | undefined, signal: AbortSignal) =>
      post("versions", { file, after, limit: 20 }, page, signal),
    usage: observeUsage,
    grants: (file: FileRevision, signal: AbortSignal) =>
      post("grants", { file }, z.object({ grants: z.array(grant) }), signal),
    share: (file: FileRevision, terms: Share, signal: AbortSignal) =>
      post("share", { file, ...terms, operation_id: crypto.randomUUID() }, grant, signal),
    revoke: (file: FileRevision, grant_id: string, signal: AbortSignal) =>
      post("revoke", { file, grant_id }, z.object({ revoked: z.literal(true) }), signal),
    delete: (file: FileRevision, signal: AbortSignal) =>
      post("delete", { file }, z.object({ deleted: z.literal(true) }), signal),
  };
}
