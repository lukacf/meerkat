import type { WireAuthErrorDetail, WireAuthErrorReason } from "./generated/types.js";

/** Every typed auth error reason, as the server's closed vocabulary. */
export const WIRE_AUTH_ERROR_REASONS: readonly WireAuthErrorReason[] = [
  "invalid_target",
  "realm_not_found",
  "binding_not_found",
  "binding_invalid",
  "binding_inherited",
  "flow_unsupported",
  "mcp_server_not_configured",
  "mcp_server_mismatch",
  "account_selection_required",
  "unknown_strategy",
  "attempt_missing",
  "attempt_mismatch",
  "device_poll_in_progress",
  "device_code_already_admitted",
  "device_expiry_invalid",
  "account_mismatch",
  "missing_scopes",
  "credential_mismatch",
  "verification_unavailable",
  "slot_occupied",
  "slot_account_mismatch",
  "slot_context_mismatch",
  "slot_mode_mismatch",
  "unverified_connector_publication",
  "reauth_required",
  "authorization_required",
  "callback_unavailable",
  "upstream_failure",
  "configuration_invalid",
  "credential_access_denied",
  "credential_interaction_required",
  "credential_access_pending",
  "credential_store_unavailable",
  "infrastructure",
  "commit_unsettled",
];

/**
 * The typed reason of an auth error (`auth/*` RPC methods carry it in
 * `error.data.reason`, which the SDK keeps as `details`). Branch on it, never
 * on the error text. `undefined` for errors without a known reason.
 */
export function authErrorReason(error: unknown): WireAuthErrorReason | undefined {
  if (typeof error !== "object" || error === null) return undefined;
  const details = (error as { details?: unknown }).details;
  if (typeof details !== "object" || details === null) return undefined;
  const reason = (details as { reason?: unknown }).reason;
  return typeof reason === "string" &&
    (WIRE_AUTH_ERROR_REASONS as readonly string[]).includes(reason)
    ? (reason as WireAuthErrorReason)
    : undefined;
}

/** Every stable auth refusal sub-kind (`error.data.detail`). */
export const WIRE_AUTH_ERROR_DETAILS: readonly WireAuthErrorDetail[] = [
  "remote_custody_required",
  "upstream_timeout",
  "upstream_timeout_after_code",
];

/**
 * The stable sub-kind of an auth error, beside its reason (`auth/*` RPC
 * methods carry it in `error.data.detail`). For example
 * `remote_custody_required` (reason `invalid_target`): an MCP login started
 * on the host's registered https callback was completed without its
 * `host_attempt_handle`, for example after a restart; cancel the attempt by
 * its reference and start again. `upstream_timeout` and
 * `upstream_timeout_after_code` (reason `upstream_failure`): a network stage
 * of an MCP login got no answer within its bound, before or after the
 * authorization code was sent; nothing was published, so start again.
 * `undefined` when absent.
 */
export function authErrorDetail(error: unknown): WireAuthErrorDetail | undefined {
  if (typeof error !== "object" || error === null) return undefined;
  const details = (error as { details?: unknown }).details;
  if (typeof details !== "object" || details === null) return undefined;
  const detail = (details as { detail?: unknown }).detail;
  return typeof detail === "string" &&
    (WIRE_AUTH_ERROR_DETAILS as readonly string[]).includes(detail)
    ? (detail as WireAuthErrorDetail)
    : undefined;
}

/**
 * `reason_type` of a failed turn whose sign-in must be made again (see
 * `signInRequired`).
 */
export const AUTH_REAUTH_REQUIRED_REASON = "auth_reauth_required";

/**
 * A turn failed because its binding's sign-in must be made again.
 * `bindingKey` names the binding the session runs on, as
 * `<realm>/<binding>`: sign in again for it (`rkat auth login`, or the
 * host's own login flow), then send the turn again. `message` states the
 * same facts in one line; it holds none of the provider's own words.
 */
export interface SignInRequired {
  readonly bindingKey: string;
  readonly message: string;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * The binding whose sign-in must be made again, for a failed turn.
 *
 * A turn that ends because the runtime holds that its credential requires a
 * new sign-in fails with the provider failure code (JSON-RPC `-32010`) and
 * `error.data` `{error: {kind: "llm_failure", reason: {reason_type:
 * "auth_reauth_required", binding_key, message}, ...}}`, which the SDK keeps
 * as `details`. Branch on it, never on the error text. `undefined` for any
 * other error: a credential the provider refuses while the runtime requires
 * no new sign-in keeps the reason `llm_auth_error`.
 */
export function signInRequired(error: unknown): SignInRequired | undefined {
  if (typeof error !== "object" || error === null) return undefined;
  const details = (error as { details?: unknown }).details;
  if (!isRecord(details) || !isRecord(details.error)) return undefined;
  const reason = details.error.reason;
  if (!isRecord(reason) || reason.reason_type !== AUTH_REAUTH_REQUIRED_REASON) return undefined;
  const bindingKey = reason.binding_key;
  const message = reason.message;
  if (typeof bindingKey !== "string" || typeof message !== "string") return undefined;
  return { bindingKey, message };
}
