import { consumeSseResponse } from "../../../packages/console-core/src/sse-reader";
import { createTimelineSubscription, type ConsoleTimelineSubscription, type ConsoleTimelineSubscriptionOptions, type ConsoleStreamFailure } from "../../../packages/console-core/src/timeline-subscription";
import { consolePageOrigin, consoleRequestCredentials, consoleRequestUrl, isRemoteReachRefusal } from "../../../packages/console-core/src/listed-gateways";
import {
  displayableImageMediaType,
  normalizeConsoleInteractionRejectedError,
  normalizeReplayUnavailableError,
} from "@console-core";
import {
  CONSOLE_BLOB_PATH_PREFIX,
  CONSOLE_MOB_ID_PARAM,
  CONSOLE_MOBS_SELECTOR_EVERY,
  CONSOLE_MOBS_SELECTOR_PARAM,
  CONSOLE_REST_PATHS,
  CONSOLE_RPC_METHODS,
  CONSOLE_RPC_PATHS,
  CONSOLE_TIMELINE_REPLAY_UNAVAILABLE_CODE,
} from "./contract";
import type {
  ConsoleFrame,
  ConsoleTimelineAccepted,
  ConsoleTimelinePage,
  ConsoleReplayUnavailablePayload,
  ConsoleGatewayInteractionRejectedError,
} from "../types";

function unwrapConsoleEnvelope(
  eventName: string,
  data: unknown,
): {
  id?: string;
  event?: string;
  identity?: string;
  mobId?: string;
  interactionId?: string;
  timestampMs?: number;
  cursor?: string;
  runtimeKey?: string;
  sessionId?: string;
  status?: string;
  sourceKind?: string;
  sourceCursor?: string;
  frameVersion?: number;
  updatedAtMs?: number;
  turnId?: string;
  runId?: string;
  data: unknown;
} {
  if (!data || typeof data !== "object") {
    return { data };
  }
  const record = data as Record<string, unknown>;
  if (typeof record.type === "string" && "frame" in record) {
    const frame = timelineFrameToConsoleFrame(record.frame);
    const isUpdateEnvelope = eventName === "frame_updated";
    return {
      id: frame.id,
      event: isUpdateEnvelope ? "frame_updated" : frame.event,
      identity: frame.identity,
      mobId: frame.mobId,
      interactionId: frame.interactionId,
      timestampMs: frame.timestampMs,
      cursor: frame.cursor,
      runtimeKey: frame.runtimeKey,
      sessionId: frame.sessionId,
      status: frame.status,
      sourceKind: frame.sourceKind,
      sourceCursor: frame.sourceCursor,
      frameVersion: frame.frameVersion,
      updatedAtMs: frame.updatedAtMs,
      turnId: frame.turnId,
      runId: frame.runId,
      data: isUpdateEnvelope
        ? frame.event === "frame_updated"
          ? frame.data
          : { frame }
        : frame.data,
    };
  }
  return { data };
}

/** The mob a frame names beside its member (`mob_id`); absent for the launch mob's. */
function frameMob(record: Record<string, unknown>, inner?: ConsoleFrame): { mobId?: string } {
  const mobId = typeof record.mob_id === "string" && record.mob_id ? record.mob_id : inner?.mobId;
  return mobId ? { mobId } : {};
}

function timelineFrameToConsoleFrame(raw: unknown): ConsoleFrame {
  if (!raw || typeof raw !== "object") {
    return { id: "", event: "event", data: raw };
  }
  const record = raw as Record<string, unknown>;
  const cursor = typeof record.cursor === "string" ? record.cursor : undefined;
  const payload = "payload" in record ? record.payload : record;
  const source = record.source && typeof record.source === "object"
    ? record.source as Record<string, unknown>
    : null;
  if (
    record.kind === "frame_updated" &&
    payload &&
    typeof payload === "object" &&
    "frame" in payload
  ) {
    const updated = timelineFrameToConsoleFrame((payload as Record<string, unknown>).frame);
    return {
      id: String(record.id || cursor || ""),
      event: "frame_updated",
      identity: typeof record.identity === "string" ? record.identity : updated.identity,
      ...frameMob(record, updated),
      interactionId:
        typeof record.interaction_id === "string" ? record.interaction_id : updated.interactionId,
      timestampMs: typeof record.timestamp_ms === "number" ? record.timestamp_ms : undefined,
      cursor,
      runtimeKey: typeof record.runtime_key === "string" ? record.runtime_key : updated.runtimeKey,
      sessionId: typeof record.session_id === "string" ? record.session_id : updated.sessionId,
      status: typeof record.status === "string" ? record.status : updated.status,
      sourceKind: source && typeof source.kind === "string" ? source.kind : updated.sourceKind,
      sourceCursor: source && typeof source.source_cursor === "string" ? source.source_cursor : updated.sourceCursor,
      frameVersion:
        typeof record.frame_version === "number" ? record.frame_version : updated.frameVersion,
      updatedAtMs:
        typeof record.updated_at_ms === "number" ? record.updated_at_ms : updated.updatedAtMs,
      turnId: typeof record.turn_id === "string" ? record.turn_id : updated.turnId,
      runId: typeof record.run_id === "string" ? record.run_id : updated.runId,
      data: { frame: updated },
    };
  }
  return {
    id: String(record.id || cursor || ""),
    event: String(record.kind || "event"),
    identity: typeof record.identity === "string" ? record.identity : undefined,
    ...frameMob(record),
    interactionId: typeof record.interaction_id === "string" ? record.interaction_id : undefined,
    timestampMs: typeof record.timestamp_ms === "number" ? record.timestamp_ms : undefined,
    cursor,
    runtimeKey: typeof record.runtime_key === "string" ? record.runtime_key : undefined,
    sessionId: typeof record.session_id === "string" ? record.session_id : undefined,
    status: typeof record.status === "string" ? record.status : undefined,
    sourceKind: source && typeof source.kind === "string" ? source.kind : undefined,
    sourceCursor: source && typeof source.source_cursor === "string" ? source.source_cursor : undefined,
    frameVersion: typeof record.frame_version === "number" ? record.frame_version : undefined,
    updatedAtMs: typeof record.updated_at_ms === "number" ? record.updated_at_ms : undefined,
    turnId: typeof record.turn_id === "string" ? record.turn_id : undefined,
    runId: typeof record.run_id === "string" ? record.run_id : undefined,
    data: payload,
  };
}

export function parseSseFrames(rawText: string): ConsoleFrame[] {
  const blocks = rawText
    .split(/\n\n+/)
    .map((part) => part.trim())
    .filter(Boolean);
  const frames: ConsoleFrame[] = [];

  for (const block of blocks) {
    const lines = block.split("\n");
    let id = "";
    let event = "message";
    const dataLines: string[] = [];

    for (const line of lines) {
      if (line.startsWith("id:")) {
        id = line.slice(3).trim();
        continue;
      }
      if (line.startsWith("event:")) {
        event = line.slice(6).trim();
        continue;
      }
      if (line.startsWith("data:")) {
        dataLines.push(line.slice(5).trim());
      }
    }

    if (!id && dataLines.length === 0) {
      continue;
    }

    const rawData = dataLines.join("\n");
    let data: unknown = rawData;
    if (rawData) {
      try {
        data = JSON.parse(rawData);
      } catch (_) {
        data = rawData;
      }
    }

    const normalized = unwrapConsoleEnvelope(event, data);
    frames.push({
      id: normalized.id || id,
      event: normalized.event || event,
      identity: normalized.identity,
      ...(normalized.mobId ? { mobId: normalized.mobId } : {}),
      interactionId: normalized.interactionId,
      timestampMs: normalized.timestampMs,
      cursor: normalized.cursor,
      runtimeKey: normalized.runtimeKey,
      sessionId: normalized.sessionId,
      status: normalized.status,
      sourceKind: normalized.sourceKind,
      sourceCursor: normalized.sourceCursor,
      frameVersion: normalized.frameVersion,
      updatedAtMs: normalized.updatedAtMs,
      turnId: normalized.turnId,
      runId: normalized.runId,
      data: normalized.data,
    });
  }

  return frames;
}

export const DEFAULT_CONSOLE_FETCH_TIMEOUT_MS = 60_000;
const ERROR_BODY_PREVIEW_LIMIT = 500;

function formatTimeoutReason(timeoutMs: number): string {
  if (timeoutMs % 1000 === 0) {
    return `${timeoutMs / 1000} s`;
  }
  return `${timeoutMs} ms`;
}

export async function fetchWithConsoleTimeout(
  input: RequestInfo | URL,
  init: RequestInit,
  label: string,
  timeoutMs?: number,
  signal?: AbortSignal,
): Promise<Response>;
/// With `consume`, the timeout also covers reading the response: the timer
/// stays armed until `consume` settles, so headers that arrive in time cannot
/// hold a stalled body open past it. `consume`'s own failures (an HTTP status,
/// an unusable body) keep their errors; only the timer becomes a timeout and a
/// caller cancellation keeps its abort error.
export async function fetchWithConsoleTimeout<T>(
  input: RequestInfo | URL,
  init: RequestInit,
  label: string,
  timeoutMs: number | undefined,
  signal: AbortSignal | undefined,
  consume: (response: Response) => Promise<T>,
): Promise<T>;
export async function fetchWithConsoleTimeout<T>(
  input: RequestInfo | URL,
  init: RequestInit,
  label: string,
  timeoutMs = DEFAULT_CONSOLE_FETCH_TIMEOUT_MS,
  signal?: AbortSignal,
  consume?: (response: Response) => Promise<T>,
): Promise<Response | T> {
  const controller = new AbortController();
  const timeoutReason = `${label} timeout after ${formatTimeoutReason(timeoutMs)}`;
  const timer = globalThis.setTimeout(() => controller.abort(timeoutReason), timeoutMs);
  const fetchSignal = signal ? AbortSignal.any([controller.signal, signal]) : controller.signal;
  const timedOut = () => {
    if (!controller.signal.aborted || typeof controller.signal.reason !== "string") return undefined;
    const failure = new Error(controller.signal.reason) as ConsoleTransportFailure;
    failure.transportFailure = "timeout";
    failure.timeoutMs = timeoutMs;
    return failure;
  };
  try {
    let response: Response;
    try {
      // A gateway the host lists, of another origin than the page's, is
      // asked with the credentials the browser holds for it. Every other
      // request keeps what its caller set.
      const credentials = consoleRequestCredentials(consoleRequestUrl(input), consolePageOrigin());
      response = await fetch(input, {
        // A front that wants the browser to sign in answers with a redirect
        // to its login page; following it would read that page as the
        // gateway's answer. Kept unfollowed, it is an opaque redirect.
        redirect: "manual",
        ...init,
        ...(credentials ? { credentials } : {}),
        signal: fetchSignal,
      });
    } catch (error) {
      const timeout = timedOut();
      if (timeout) throw timeout;
      // A caller cancellation keeps its own abort error. Anything else is the
      // fetch itself failing (DNS, refused, reset, offline, CORS): no HTTP
      // response exists, so the gateway could not be reached or did not answer.
      if (!signal?.aborted && error && typeof error === "object") {
        (error as ConsoleTransportFailure).transportFailure = "connection_failed";
      }
      throw error;
    }
    if (response.type === "opaqueredirect") throw signInRedirectFailure(label);
    if (!consume) return response;
    try {
      return await consume(response);
    } catch (error) {
      // Body decoders may wrap an abort as invalid JSON or an HTTP failure.
      signal?.throwIfAborted();
      throw timedOut() ?? error;
    }
  } finally {
    globalThis.clearTimeout(timer);
  }
}

/** Typed failure of the console fetch layer. Set only where the failure is
 * observed (timer, fetch rejection, non-JSON body, HTTP status), never parsed
 * back out of a message. */
/** `connection_failed`: the fetch rejected with no HTTP response. The
 * browser cannot tell a gateway it never reached from a response lost after
 * the gateway handled the request, so this never implies "not sent".
 * `sign_in_redirect`: a front answered with a redirect to its sign-in page,
 * so the request never reached the gateway and the browser must sign in.
 * `caller_unknown`: the console refused the request before sending it: it
 * does not know the caller it acts for (no `meta/console/whoami` read has
 * answered), and no change leaves without naming its caller. */
export type ConsoleTransportFailureKind = "timeout" | "connection_failed" | "invalid_response" | "sign_in_redirect" | "caller_unknown";
export interface ConsoleTransportFailure extends Error {
  httpStatus?: number;
  transportFailure?: ConsoleTransportFailureKind;
  timeoutMs?: number;
  /** JSON-RPC error carried by a non-2xx response body (e.g. the typed 401
   * `data.kind: "unauthenticated"`). Kept apart from `rpcError`, which marks
   * an answered 200 JSON-RPC error. */
  responseRpcError?: { code?: unknown; message?: unknown; data?: unknown };
  /** A gateway the host lists refused this page while its access control is
   * off (`remote_reach_refused`, read from the answer's status and body). */
  remoteReachRefused?: boolean;
}

/** A console request met a redirect (kept unfollowed, so opaque): the
 * front in front of the gateway sent the browser to sign in. */
function signInRedirectFailure(label: string): ConsoleTransportFailure {
  const failure = new Error(`${label}: a sign-in page answered instead of the gateway`) as ConsoleTransportFailure;
  failure.transportFailure = "sign_in_redirect";
  return failure;
}

/** A request the console refused before sending it: it does not know the
 * caller it acts for yet, and no change leaves without naming its caller. */
export function consoleCallerUnknownFailure(): ConsoleTransportFailure {
  const failure = new Error("The console does not know who it acts for yet, so it sent nothing") as ConsoleTransportFailure;
  failure.transportFailure = "caller_unknown";
  return failure;
}

function jsonRpcErrorFromText(text: string): ConsoleTransportFailure["responseRpcError"] | undefined {
  try {
    const parsed = JSON.parse(text) as unknown;
    const error = parsed && typeof parsed === "object" ? (parsed as Record<string, unknown>).error : undefined;
    return error && typeof error === "object" ? error as ConsoleTransportFailure["responseRpcError"] : undefined;
  } catch {
    return undefined;
  }
}

async function consoleResponseFailure(label: string, response: Response): Promise<ConsoleTransportFailure> {
  const text = await response.text().catch(() => "");
  const preview = responseTextErrorPreview(text);
  const failure = new Error(`${label} ${response.status}${preview ? `: ${preview}` : ""}`) as ConsoleTransportFailure;
  failure.httpStatus = response.status;
  const responseRpcError = jsonRpcErrorFromText(text);
  if (responseRpcError) failure.responseRpcError = responseRpcError;
  if (isRemoteReachRefusal(response.status, text)) failure.remoteReachRefused = true;
  return failure;
}

async function consoleResponseJson(label: string, response: Response): Promise<any> {
  try {
    return await response.json();
  } catch (error) {
    const failure = new Error(
      `${label} returned a non-JSON response (HTTP ${response.status}${response.headers.get("content-type") ? `, ${response.headers.get("content-type")}` : ""})`,
      { cause: error },
    ) as ConsoleTransportFailure;
    failure.httpStatus = response.status;
    failure.transportFailure = "invalid_response";
    throw failure;
  }
}

function responseTextErrorPreview(text: string): string {
  const trimmed = text.trim();
  if (!trimmed) {
    return "";
  }
  try {
    const parsed = JSON.parse(trimmed) as unknown;
    if (parsed && typeof parsed === "object") {
      const record = parsed as Record<string, unknown>;
      const message = typeof record.message === "string" ? record.message : undefined;
      const error = record.error && typeof record.error === "object"
        ? record.error as Record<string, unknown>
        : null;
      const errorMessage = error && typeof error.message === "string" ? error.message : undefined;
      const errorCode = error && (typeof error.code === "string" || typeof error.code === "number")
        ? String(error.code)
        : undefined;
      const selected = [
        errorCode ? `code=${errorCode}` : "",
        errorMessage || message || "",
      ].filter(Boolean).join(" ");
      if (selected) {
        return selected;
      }
    }
  } catch {
    // Fall through to a bounded text preview.
  }
  return trimmed.length > ERROR_BODY_PREVIEW_LIMIT
    ? `${trimmed.slice(0, ERROR_BODY_PREVIEW_LIMIT)}...`
    : trimmed;
}

export async function fetchJson<T>(
  baseUrl: string,
  path: string,
  timeoutMs = DEFAULT_CONSOLE_FETCH_TIMEOUT_MS,
): Promise<T> {
  const response = await fetchWithConsoleTimeout(
    `${baseUrl}${path}`,
    {},
    "console fetch",
    timeoutMs,
  );
  if (!response.ok) {
    const text = await response.text();
    const preview = responseTextErrorPreview(text);
    const failure = new Error(`Request failed ${response.status} for ${path}${preview ? `: ${preview}` : ""}`) as ConsoleTransportFailure;
    failure.httpStatus = response.status;
    if (isRemoteReachRefusal(response.status, text)) failure.remoteReachRefused = true;
    throw failure;
  }
  return response.json() as Promise<T>;
}

/** The `expected_caller_scope` param a console request carries when the
 * console knows the caller it acts for (`meta/console/whoami`'s
 * `caller_scope`). The gateway refuses a change made for another caller
 * (`caller_changed`), and every read ignores it. */
export function callerScopeParam(callerScope: string | null | undefined): { expected_caller_scope?: string } {
  return callerScope ? { expected_caller_scope: callerScope } : {};
}

/** The `mob_id` param a request carries for a member served by a door other
 * than the launch mob's (see mob-door). Absent, the request names no mob. */
export function mobIdParam(mobId: string | null | undefined): { mob_id?: string } {
  return mobId ? { [CONSOLE_MOB_ID_PARAM]: mobId } : {};
}

/** The `mobs` selector of a read over the host's values: every mob the
 * caller may address. Absent, the read answers for the launch mob alone. */
export function everyMobParam(everyMob: boolean | undefined): { mobs?: string } {
  return everyMob ? { [CONSOLE_MOBS_SELECTOR_PARAM]: CONSOLE_MOBS_SELECTOR_EVERY } : {};
}

async function rpc<T>(
  baseUrl: string,
  method: string,
  params: Record<string, unknown>,
  timeoutMs = DEFAULT_CONSOLE_FETCH_TIMEOUT_MS,
  signal?: AbortSignal,
): Promise<T> {
  const result = await fetchWithConsoleTimeout(
    `${baseUrl}${CONSOLE_RPC_PATHS.jsonRpc}`,
    {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: `${method}:${Date.now()}`,
        method,
        params,
      }),
    },
    "console rpc",
    timeoutMs,
    signal,
    async (response) => {
      if (!response.ok) {
        throw await consoleResponseFailure(`${method} request failed`, response);
      }
      return consoleResponseJson(method, response);
    },
  );
  if (result.error) {
    const typedError = normalizeConsoleInteractionRejectedError(result.error) as ConsoleGatewayInteractionRejectedError | null;
    if (typedError) {
      const error = new Error(`${method} RPC error ${typedError.code}: ${typedError.message}`);
      (error as Error & { rpcError?: ConsoleGatewayInteractionRejectedError & { data?: unknown } }).rpcError =
        result.error.data === undefined ? typedError : { ...typedError, data: result.error.data };
      throw error;
    }
    const replayError = normalizeReplayUnavailableError(result.error.data) as ConsoleReplayUnavailablePayload | null;
    if (replayError || result.error.code === CONSOLE_TIMELINE_REPLAY_UNAVAILABLE_CODE) {
      const error = new Error(
        `${method} RPC replay unavailable: ${result.error.message || JSON.stringify(result.error)}`,
      );
      const annotated = error as Error & {
        replayError?: ConsoleReplayUnavailablePayload;
        timelineReplayUnavailable?: boolean;
      };
      if (replayError) {
        annotated.replayError = replayError;
      }
      annotated.timelineReplayUnavailable = true;
      throw error;
    }
    const error = new Error(`${method} RPC error: ${result.error.message || JSON.stringify(result.error)}`);
    (error as Error & { rpcError?: { code?: unknown; message?: unknown; data?: unknown } }).rpcError = result.error;
    if (result.error.code === -32030 || result.error.data?.kind === "access_denied") {
      (error as Error & { httpStatus?: number }).httpStatus = 403;
    }
    throw error;
  }

  return result.result as T;
}

export async function sendConsoleMultipart(
  baseUrl: string,
  identity: string,
  contentInput: string | Array<Record<string, unknown>>,
  attachments: File[],
  origin: string,
  idempotencyKey: string,
  handlingMode: "queue" | "steer" = "queue",
  timeoutMs = DEFAULT_CONSOLE_FETCH_TIMEOUT_MS,
  /** The caller the console sends for (`meta/console/whoami`'s
   * `caller_scope`); the gateway refuses the send for anyone else. */
  callerScope?: string,
  /** The mob whose door serves `identity` (`mob_id`); absent for the launch mob's door. */
  mobId?: string,
): Promise<ConsoleTimelineAccepted> {
  const content: Array<Record<string, unknown>> = typeof contentInput === "string"
    ? (contentInput.trim() ? [{ type: "text", text: contentInput }] : [])
    : [...contentInput];
  const form = new FormData();
  attachments.forEach((file, index) => {
    const uploadId = `upload-${Date.now().toString(36)}-${index}`;
    content.push({
      type: "image_upload",
      upload_id: uploadId,
      media_type: file.type || "application/octet-stream",
      alt: file.name,
    });
    form.append(`file:${uploadId}`, file, file.name);
  });
  form.append("payload", JSON.stringify({
    jsonrpc: "2.0",
    id: `${CONSOLE_RPC_METHODS.send}:${Date.now()}`,
    method: CONSOLE_RPC_METHODS.send,
    params: {
      identity,
      content,
      origin,
      // Typed caller kind: this console's composer is a human operator.
      origin_kind: "operator",
      idempotency_key: idempotencyKey,
      handling_mode: handlingMode,
      ...callerScopeParam(callerScope),
      ...mobIdParam(mobId),
    },
  }));

  const response = await fetchWithConsoleTimeout(
    `${baseUrl}${CONSOLE_RPC_PATHS.multipartJsonRpc}`,
    {
      method: "POST",
      body: form,
    },
    "console multipart",
    timeoutMs,
  );
  if (!response.ok) {
    throw await consoleResponseFailure(`${CONSOLE_RPC_METHODS.send} multipart failed`, response);
  }
  const result = await consoleResponseJson(`${CONSOLE_RPC_METHODS.send} multipart`, response);
  if (result.error) {
    // Same typed annotation as the JSON door, so a multipart send's refusal
    // is classified exactly like a text send's.
    const error = new Error(`${CONSOLE_RPC_METHODS.send} RPC error: ${result.error.message || JSON.stringify(result.error)}`);
    (error as Error & { rpcError?: { code?: unknown; message?: unknown; data?: unknown } }).rpcError = result.error;
    if (result.error.code === -32030 || result.error.data?.kind === "access_denied") {
      (error as Error & { httpStatus?: number }).httpStatus = 403;
    }
    throw error;
  }
  return normalizeConsoleTimelineAccepted(result.result);
}

export async function uploadConsoleBlobMultipart(
  baseUrl: string,
  input: { blobId?: string; file?: File; mediaType?: string },
  timeoutMs = DEFAULT_CONSOLE_FETCH_TIMEOUT_MS,
  /** The caller the console uploads for (`expected_caller_scope`). */
  callerScope?: string,
): Promise<{ blob_id: string; url?: string }> {
  const file = input.file;
  if (!file) {
    throw new Error(`${CONSOLE_RPC_METHODS.blobUpload} requires a file`);
  }
  const mediaType = input.mediaType || file.type || "application/octet-stream";
  const uploadId = input.blobId?.trim() || `upload-${Date.now().toString(36)}-0`;
  const uploadFile = file.type === mediaType
    ? file
    : new File([file], file.name || "upload", { type: mediaType });
  const form = new FormData();
  form.append(`file:${uploadId}`, uploadFile, uploadFile.name || file.name || "upload");
  form.append("payload", JSON.stringify({
    jsonrpc: "2.0",
    id: `${CONSOLE_RPC_METHODS.blobUpload}:${Date.now()}`,
    method: CONSOLE_RPC_METHODS.blobUpload,
    params: {
      upload: {
        type: "image_upload",
        upload_id: uploadId,
        media_type: mediaType,
        alt: file.name || "upload",
      },
      ...callerScopeParam(callerScope),
    },
  }));

  const response = await fetchWithConsoleTimeout(
    `${baseUrl}${CONSOLE_RPC_PATHS.multipartJsonRpc}`,
    {
      method: "POST",
      body: form,
    },
    "console multipart",
    timeoutMs,
  );
  // Typed like a send's refusal, so an upload refused for another caller
  // (`caller_changed`) or with an ended login (401) reaches the console's
  // switch and sign-in state.
  if (!response.ok) {
    throw await consoleResponseFailure(`${CONSOLE_RPC_METHODS.blobUpload} multipart failed`, response);
  }
  const result = await consoleResponseJson(`${CONSOLE_RPC_METHODS.blobUpload} multipart`, response);
  if (result.error) {
    const error = new Error(`${CONSOLE_RPC_METHODS.blobUpload} RPC error: ${result.error.message || JSON.stringify(result.error)}`);
    (error as Error & { rpcError?: { code?: unknown; message?: unknown; data?: unknown } }).rpcError = result.error;
    throw error;
  }
  const record = result.result && typeof result.result === "object"
    ? result.result as Record<string, unknown>
    : {};
  const blobId = typeof record.blob_id === "string" ? record.blob_id : "";
  if (!blobId) {
    throw new Error(`${CONSOLE_RPC_METHODS.blobUpload} returned an invalid blob payload`);
  }
  return {
    blob_id: blobId,
    url: typeof record.url === "string" ? record.url : undefined,
  };
}

/// Reads a stored blob for display: a same-origin GET carrying the browser's
/// own credentials, like every request of this transport, so a session cookie
/// or an authenticating front for `/blobs/{id}` applies to it. A blob of a
/// gateway the host lists is read with the browser's credentials for that
/// gateway, as every request to it is. No token is put in the URL. Only
/// displayable image bytes are returned. The timeout covers reading the body
/// as well as the headers.
export async function readConsoleBlob(
  baseUrl: string,
  blobId: string,
  timeoutMs = DEFAULT_CONSOLE_FETCH_TIMEOUT_MS,
  signal?: AbortSignal,
): Promise<Blob> {
  return fetchWithConsoleTimeout(
    `${baseUrl}${CONSOLE_BLOB_PATH_PREFIX}${encodeURIComponent(blobId)}`,
    { method: "GET", credentials: "same-origin" },
    "console blob read",
    timeoutMs,
    signal,
    async (response) => {
      if (!response.ok) {
        throw new Error(`Blob read failed ${response.status} for ${blobId}`);
      }
      const mediaType = displayableImageMediaType(response.headers.get("content-type"));
      if (!mediaType) {
        throw new Error(`Blob ${blobId} is not a displayable image`);
      }
      return new Blob([await response.arrayBuffer()], { type: mediaType });
    },
  );
}

const TERMINAL_SSE_EVENTS = new Set([
  "interaction_complete",
  "run_completed",
  "interaction_failed",
  "run_failed",
  "turn_completed",
]);

interface TerminalCorrelation {
  sessionId?: string;
  interactionId?: string;
}

interface StreamFramesOptions {
  correlation?: TerminalCorrelation;
  onFrame?: (frame: ConsoleFrame) => void;
  stopOnTerminal?: boolean;
  signal?: AbortSignal;
}

function matchesCorrelation(
  candidate: unknown,
  correlation?: TerminalCorrelation,
  allowUnscoped = true,
): boolean {
  if (!correlation?.sessionId && !correlation?.interactionId) {
    return true;
  }
  if (candidate === null || typeof candidate !== "object") {
    return allowUnscoped;
  }
  const record = candidate as Record<string, unknown>;
  const sessionId = record.session_id ?? record.sessionId;
  const interactionId = record.interaction_id ?? record.interactionId;
  const hasScopedField = sessionId !== undefined || interactionId !== undefined;
  if (!hasScopedField) {
    return allowUnscoped;
  }
  if (correlation.sessionId && sessionId === correlation.sessionId) {
    return true;
  }
  if (correlation.interactionId && interactionId === correlation.interactionId) {
    return true;
  }
  return false;
}

function isTerminalTurnCompletedData(data: unknown): boolean {
  const record = data && typeof data === "object" ? data as Record<string, unknown> : {};
  const stopReason = record.stop_reason ?? record.stopReason;
  return typeof stopReason === "string" ? stopReason !== "tool_use" : true;
}

function isTerminalSseFrame(frame: ConsoleFrame): boolean {
  if (!TERMINAL_SSE_EVENTS.has(frame.event || "")) return false;
  if (frame.event !== "turn_completed") return true;
  return isTerminalTurnCompletedData(frame.data);
}

function replayStreamError(frame: ConsoleFrame): ConsoleStreamFailure {
  const error = new Error("Timeline replay is unavailable") as ConsoleStreamFailure;
  error.replayFrame = frame;
  return error;
}

async function streamFramesFromResponse(
  response: Response,
  options: StreamFramesOptions = {},
  mode: "consume" | "collect" = "collect",
): Promise<ConsoleFrame[] | void> {
  if (!response.ok) {
    const text = await response.text();
    let parsed: unknown;
    try { parsed = JSON.parse(text); } catch { parsed = undefined; }
    const replayError = normalizeReplayUnavailableError(parsed);
    const ownerFault = parsed && typeof parsed === "object" ? parsed as Record<string, unknown> : undefined;
    // The typed owner response permits an absent latest cursor (empty/reset
    // log). A repair still needs to run; no speculative frontier is invented.
    if (response.status === 409 && (replayError || ownerFault?.error === "replay_unavailable")) {
      throw replayStreamError({ id: "", event: "replay_unavailable", data: replayError || parsed });
    }
    const preview = responseTextErrorPreview(text);
    const error = new Error(`interaction stream request failed ${response.status}${preview ? `: ${preview}` : ""}`) as ConsoleStreamFailure;
    error.httpStatus = response.status;
    if (isRemoteReachRefusal(response.status, text)) error.remoteReachRefused = true;
    throw error;
  }
  const readerOptions = {
    parseBlock: parseSseFrames,
    signal: options.signal,
    accept(frame: ConsoleFrame) {
      // This is a server control frame, including cursorless source resets.
      if (frame.event === "replay_unavailable") throw replayStreamError(frame);
      return matchesCorrelation(frame, options.correlation, true);
    },
    onFrame: options.onFrame,
    terminal: (options.stopOnTerminal ?? Boolean(options.correlation)) ? isTerminalSseFrame : undefined,
  };
  return mode === "consume"
    ? consumeSseResponse(response, { ...readerOptions, mode: "consume" })
    : consumeSseResponse(response, { ...readerOptions, mode: "collect" });
}

export async function queryTimeline(
  baseUrl: string,
  target: {
    identity?: string;
    conversationId?: string;
    after?: string;
    before?: string;
    mode?: "since" | "recent";
    /** The mob whose door serves `identity`. */
    mobId?: string;
    /** A read with no member: ask for every mob the caller may address. */
    everyMob?: boolean;
  },
  limit = 400,
  timeoutMs = DEFAULT_CONSOLE_FETCH_TIMEOUT_MS,
  signal?: AbortSignal,
): Promise<ConsoleTimelinePage> {
  const result = await rpc<unknown>(baseUrl, CONSOLE_RPC_METHODS.queryTimeline, {
    limit,
    ...(target.identity?.trim() ? { identity: target.identity.trim() } : {}),
    ...(target.conversationId?.trim() ? { conversation_id: target.conversationId.trim() } : {}),
    ...(target.after?.trim() ? { after: target.after.trim() } : {}),
    ...(target.before?.trim() ? { before: target.before.trim() } : {}),
    ...(target.mode ? { mode: target.mode } : {}),
    ...mobIdParam(target.mobId),
    ...everyMobParam(target.everyMob && !target.mobId),
  }, timeoutMs, signal);
  if (!result || typeof result !== "object") {
    return { frames: [], available: false };
  }
  const record = result as Record<string, unknown>;
  const rawFrames = Array.isArray(record.frames) ? record.frames : [];
  return {
    frames: rawFrames.map(timelineFrameToConsoleFrame),
    nextCursor: typeof record.next_cursor === "string" ? record.next_cursor : undefined,
    latestCursor: typeof record.latest_cursor === "string" ? record.latest_cursor : undefined,
    exhausted: record.exhausted === true,
    available: record.available !== false,
  };
}

export async function sendConsole(
  baseUrl: string,
  identity: string,
  content: string | Array<Record<string, unknown>>,
  origin: string,
  idempotencyKey: string,
  handlingMode: "queue" | "steer" = "queue",
  timeoutMs = DEFAULT_CONSOLE_FETCH_TIMEOUT_MS,
  /** The caller the console sends for (`expected_caller_scope`). */
  callerScope?: string,
  /** The mob whose door serves `identity` (`mob_id`); absent for the launch mob's door. */
  mobId?: string,
): Promise<ConsoleTimelineAccepted> {
  const accepted = await rpc<unknown>(baseUrl, CONSOLE_RPC_METHODS.send, {
    identity,
    content,
    origin,
    // Typed caller kind: this console's composer is a human operator.
    origin_kind: "operator",
    idempotency_key: idempotencyKey,
    handling_mode: handlingMode,
    ...callerScopeParam(callerScope),
    ...mobIdParam(mobId),
  }, timeoutMs);
  if (!accepted || typeof accepted !== "object") {
    throw new Error(`${CONSOLE_RPC_METHODS.send} returned an invalid acceptance payload`);
  }
  const record = accepted as Record<string, unknown>;
  return normalizeConsoleTimelineAccepted(record);
}

function normalizeConsoleTimelineAccepted(
  accepted: unknown,
): ConsoleTimelineAccepted {
  const record = accepted && typeof accepted === "object" ? accepted as Record<string, unknown> : {};
  // Only explicit owner receipts can settle a send. A malformed success is
  // still an unknown outcome; never synthesize destination or interaction IDs.
  // The owner resolves aliases and returns its canonical identity.
  if (typeof record.interaction_id !== "string" || !record.interaction_id.trim()
    || typeof record.identity !== "string" || !record.identity.trim()
    || ("input_frame_id" in record && record.input_frame_id != null
      && (typeof record.input_frame_id !== "string" || !record.input_frame_id.trim()))) {
    throw new Error(`${CONSOLE_RPC_METHODS.send} returned an invalid acceptance payload`);
  }
  return {
    interaction_id: record.interaction_id,
    identity: record.identity,
    conversation_id: typeof record.conversation_id === "string" ? record.conversation_id : undefined,
    session_id: typeof record.session_id === "string" ? record.session_id : undefined,
    input_frame_id: typeof record.input_frame_id === "string" ? record.input_frame_id : undefined,
    cursor: typeof record.cursor === "string" ? record.cursor : undefined,
    status: typeof record.status === "string" ? record.status : undefined,
  };
}

export async function callConsoleRpc<T>(
  baseUrl: string,
  method: string,
  params: Record<string, unknown> = {},
  timeoutMs = DEFAULT_CONSOLE_FETCH_TIMEOUT_MS,
  signal?: AbortSignal,
): Promise<T> {
  return rpc<T>(baseUrl, method, params, timeoutMs, signal);
}

/** What a timeline stream is opened for. */
export interface ConsoleTimelineStreamTarget {
  identity?: string;
  conversationId?: string;
  after?: string;
  /** The mob whose door serves `identity`. */
  mobId?: string;
  /** A stream with no member: whether to ask for every mob the caller may
   * address, read each time the stream connects. */
  everyMob?: boolean | (() => boolean);
}

function timelineStreamPath(target: ConsoleTimelineStreamTarget): string {
  const params = new URLSearchParams();
  if (target.identity?.trim()) params.set("identity", target.identity.trim());
  if (target.conversationId?.trim()) params.set("conversation_id", target.conversationId.trim());
  if (target.mobId) {
    params.set(CONSOLE_MOB_ID_PARAM, target.mobId);
  } else if (typeof target.everyMob === "function" ? target.everyMob() : target.everyMob) {
    params.set(CONSOLE_MOBS_SELECTOR_PARAM, CONSOLE_MOBS_SELECTOR_EVERY);
  }
  return `${CONSOLE_REST_PATHS.timelineStream}${params.size > 0 ? `?${params.toString()}` : ""}`;
}

export function subscribeTimelineEvents(
  baseUrl: string,
  target: ConsoleTimelineStreamTarget,
  onFrame: (frame: ConsoleFrame) => void,
  options: ConsoleTimelineSubscriptionOptions = {},
): ConsoleTimelineSubscription {
  const fetchImpl = globalThis.fetch;
  return createTimelineSubscription({
    after: target.after,
    options,
    onFrame,
    async open(signal, after, connected, deliver) {
      const headers: Record<string, string> = { "content-type": "application/json" };
      if (after) headers["Last-Event-ID"] = after;
      const url = `${baseUrl}${timelineStreamPath(target)}`;
      // As every request: a listed gateway is asked with the browser's own
      // credentials for it.
      const credentials = consoleRequestCredentials(url, consolePageOrigin());
      const response = await fetchImpl(url, {
        method: "GET", headers, signal, redirect: "manual", ...(credentials ? { credentials } : {}),
      });
      if (response.type === "opaqueredirect") {
        // A front sent the browser to sign in: the stream needs a sign-in,
        // as after a 401, and is not retried.
        const failure = new Error("interaction stream: a sign-in page answered instead of the gateway") as ConsoleStreamFailure;
        failure.transportFailure = "sign_in_redirect";
        throw failure;
      }
      if (response.ok) connected();
      await streamFramesFromResponse(response, {
        signal, onFrame: deliver, stopOnTerminal: false,
      }, "consume");
    },
  });
}

// ---------------------------------------------------------------------------
// The reasons of an agent's tools
// ---------------------------------------------------------------------------

/**
 * The reason tokens of an agent's tools as the gateway writes them: why a
 * tool cannot be added or handed back in the read of an agent's tools
 * (`meta/identity/tools`, each entry's `add.reason` and
 * `hand_back.reason`), and the feature of a refused save of tool choices
 * (kind `unsupported`). A closed set: every token has exactly one arm in
 * {@link toolReasonSentence}, and nothing else in the console says a token
 * in words.
 */
export const TOOL_REASON_TOKENS = [
  "tool_choices_not_taken_by_this_build",
  "access_denied",
  "no_access_configuration",
  "tool_grant_required",
  "tool_family_has_no_table",
  "tool_given_by_profile",
  "tool_not_offered_by_host",
  "tool_held_by_a_member",
  "tool_overrides_of_a_placed_agent",
  "tool_overrides_by_an_agent",
] as const;

export type ToolReasonToken = (typeof TOOL_REASON_TOKENS)[number];

/** `value` as a reason token of the closed set; null for anything else. */
export function toolReasonTokenOf(value: unknown): ToolReasonToken | null {
  return typeof value === "string" && (TOOL_REASON_TOKENS as readonly string[]).includes(value) ? value as ToolReasonToken : null;
}

/**
 * One reason token in one sentence a person can act on. Each sentence says
 * what is, and promises nothing: in particular the sentence of a caller who
 * is refused does not say that someone else can, which the gateway alone
 * knows (where the host lists no admin, nobody can).
 */
export function toolReasonSentence(token: ToolReasonToken): string {
  switch (token) {
    case "tool_choices_not_taken_by_this_build":
      return "This host takes no tool choices for an agent in this build.";
    case "access_denied":
      return "The host's access settings do not allow you to do this.";
    case "no_access_configuration":
      return "No administrator is listed in this host's access settings, so tools cannot be added or handed back here.";
    case "tool_grant_required":
      return "The host's access settings give you no grant for this tool.";
    case "tool_family_has_no_table":
      return "The tools of this family cannot be added one by one in this version.";
    case "tool_given_by_profile":
      return "The agent's profile already gives this tool.";
    case "tool_not_offered_by_host":
      return "This host does not offer this tool.";
    case "tool_held_by_a_member":
      return "This tool cannot be handed back while a running helper of this agent still holds it. Try again when it has finished.";
    case "tool_overrides_of_a_placed_agent":
      return "This agent is placed by its host's configuration (on another host or an outside runtime). Tool choices are not kept for such an agent.";
    case "tool_overrides_by_an_agent":
      return "An agent's tool choices are made by people and by the host's operator, not by an agent.";
    default: {
      // Every token of the set has its arm above: a token added to the set
      // without one does not compile.
      const missing: never = token;
      return missing;
    }
  }
}
