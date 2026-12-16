import { CONSOLE_REST_PATHS } from "./contract";

export type McpAvailability = "scoped" | "legacy" | "disabled" | "restricted" | "unknown";

export interface McpTokenOwner {
  baseUrl: string;
  callerScope: string;
  availability?: McpAvailability;
}

export function mcpAvailability(features: readonly string[] | undefined): McpAvailability {
  if (!features?.includes("console_mcp")) return "disabled";
  if (!features.includes("console_mcp_personal")) return "restricted";
  return features.includes("console_mcp_scoped") ? "scoped" : "legacy";
}

/** The gateway can be mounted under a path prefix. A credential must never
 * be sent to a listed gateway, another origin, or an insecure remote host. */
export function mcpEndpoint(baseUrl: string): URL | null {
  try {
    const url = new URL(baseUrl.replace(/\/+$/, "") + CONSOLE_REST_PATHS.mcp, window.location.href);
    if (url.origin !== window.location.origin || url.username || url.password || url.search || url.hash) return null;
    if (url.protocol !== "https:" &&
        !(url.protocol === "http:" && ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname))) return null;
    return url;
  } catch {
    return null;
  }
}

export const permissionGroups = [
  { title: "Agents", read: "agents_read", see: "Agents and status", write: "agents_manage", act: "Manage agents" },
  { title: "Conversations", read: "conversations_read", see: "Timelines and inboxes", write: "messages_send", act: "Send and stop" },
  { title: "WorkGraph", read: "workgraph_read", see: "Work, goals and orders", write: "workgraph_write", act: "Edit and assign work" },
  { title: "Approvals", read: "approvals_read", see: "Requests and decisions", write: "approvals_decide", act: "Decide approvals" },
  { title: "Schedules", read: "schedules_read", see: "Schedules", write: "schedules_write", act: "Manage schedules" },
  { title: "Memory", read: "memory_read", see: "Memories and reviews", write: "memory_write", act: "Edit and erase memory" },
  { title: "Topology", read: "topology_read", see: "Routing and connections", write: "topology_write", act: "Change links" },
  { title: "Operations", read: "operations_read", see: "Health, events and audit" },
  { title: "Access", read: "access_read", see: "Rules and groups" },
] as const;

export type McpPermission = (typeof permissionGroups)[number]["read"] |
  Extract<(typeof permissionGroups)[number], { write: string }>["write"];
export const allPermissions: McpPermission[] = permissionGroups.flatMap((group): McpPermission[] =>
  "write" in group ? [group.read, group.write] : [group.read]);

export const presetLabels = { read: "Read only", operator: "Operator", full: "Full access", custom: "Custom" };
export type McpPreset = keyof typeof presetLabels;
const basic: McpPermission[] = ["agents_read", "conversations_read", "workgraph_read", "approvals_read",
  "schedules_read", "topology_read", "operations_read"];
export const presets: Record<Exclude<McpPreset, "custom">, readonly McpPermission[]> = {
  read: basic,
  operator: [...basic, "messages_send", "workgraph_write", "schedules_write"],
  full: allPermissions,
};

export function presetOf(permissions: readonly McpPermission[]): McpPreset {
  return (["read", "operator", "full"] as const).find((key) =>
    permissions.length === presets[key].length && presets[key].every(p => permissions.includes(p))) ?? "custom";
}

export const lifetimes = [
  ["3600", "1 hour"], ["86400", "1 day"], ["604800", "7 days"], ["2592000", "30 days"],
  ["7776000", "90 days"], ["custom", "Custom date"], ["never", "Never expires"],
] as const;
export type Lifetime = (typeof lifetimes)[number][0];
export type Expiration = { kind: "duration"; seconds: number } | { kind: "at"; epoch_seconds: number } | { kind: "never" };

export function expirationFor(lifetime: Lifetime, customDate: string, now = Date.now()): Expiration | undefined {
  if (lifetime === "never") return { kind: "never" };
  if (lifetime !== "custom") return { kind: "duration", seconds: Number(lifetime) };
  const time = new Date(customDate).getTime();
  return time > now && time <= now + 366 * 86400_000 ? { kind: "at", epoch_seconds: Math.floor(time / 1000) } : undefined;
}

export type McpToken = {
  id: string;
  name: string;
  permissions: McpPermission[];
  created_at: number;
  expires_at: number | null;
  revoked_at: number | null;
  last_used_at: number | null;
  status: "active" | "expired" | "revoked" | "restricted";
};
export type Inventory = { tokens: McpToken[]; durable: boolean; legacy_expires_at: number | null };
export type Created = { id: string; token: string; expires_at: number | null; created_at: number };
export type CreateToken = { name: string; permissions: readonly McpPermission[]; expiration: Expiration };
type Request = { action: "list" } | { action: "revoke" } | { action: "revoke_named"; id: string } |
  ({ action: "create" } & CreateToken);

function timestamp(value: unknown): boolean {
  return value === null || (typeof value === "number" && Number.isSafeInteger(value) && value > 0 && value < 8640000000000);
}

function identifier(value: unknown): boolean {
  return typeof value === "string" && /^[a-zA-Z0-9-]{1,80}$/.test(value);
}

function isToken(value: Partial<McpToken> | null): boolean {
  return !!value && identifier(value.id) && typeof value.name === "string" && !value.name.includes("mcp_pat_") &&
    Array.isArray(value.permissions) && value.permissions.length > 0 && value.permissions.every(p => allPermissions.includes(p)) &&
    value.created_at != null && timestamp(value.created_at) && timestamp(value.last_used_at) &&
    timestamp(value.expires_at) && timestamp(value.revoked_at) &&
    ["active", "expired", "revoked", "restricted"].includes(value.status ?? "");
}

export function tokenError(error: unknown, changing: boolean): string {
  switch (error) {
    case 401: return "Your session ended. Sign in again to manage tokens.";
    case 403: return "Personal tokens need a signed-in person on a writable gateway. Check your access.";
    case 404: return "This token or endpoint is no longer available. Refresh the list.";
    case 409: return "Your account changed. Reload Console before managing tokens.";
    case 422: return "Check the name, permissions and expiration date.";
    case 429: return "The token limit was reached. Revoke an unused token or contact your administrator.";
    default: return changing
      ? "The gateway did not confirm the change. Check the token list before trying again."
      : "Could not load your tokens. Check your connection and try again.";
  }
}

/** Separate from general RPC tracing and retry. Never include a response
 * body or a network exception in errors, including on malformed success. */
export async function manageTokens<T extends Request>(
  endpoint: URL, callerScope: string, request: T, controller: AbortController,
): Promise<T extends { action: "list" } ? Inventory : T extends { action: "create" } ? Created : void> {
  const timeout = setTimeout(() => controller.abort(), 15000);
  try {
    const response = await fetch(endpoint.href + "/token", {
      method: "POST", mode: "same-origin", credentials: "same-origin", referrerPolicy: "no-referrer",
      redirect: "error", cache: "no-store", signal: controller.signal,
      headers: { "content-type": "application/json", "x-meerkat-console": "personal-mcp" },
      body: JSON.stringify({ ...request, expected_caller_scope: callerScope }),
    });
    if (!response.ok) throw response.status;
    const value = await response.json();
    if (controller.signal.aborted) throw new Error();
    if (request.action === "create") {
      if (!identifier(value?.id) || typeof value.token !== "string" || !/^mcp_pat_[a-zA-Z0-9_-]{43}$/.test(value.token) ||
          !timestamp(value.expires_at) || !timestamp(value.created_at) || !value.created_at ||
          (value.expires_at === null) !== (request.expiration.kind === "never")) throw new Error();
    } else if (request.action === "list") {
      if (!Array.isArray(value?.tokens) || !value.tokens.every(isToken) || typeof value.durable !== "boolean" ||
          !timestamp(value.legacy_expires_at)) throw new Error();
    } else if (request.action === "revoke_named") {
      if (value?.id !== request.id || !value.revoked_at || !timestamp(value.revoked_at)) throw new Error();
    } else if (value?.expires_at !== null) throw new Error();
    return value;
  } catch (error) {
    throw typeof error === "number" ? error : 0;
  } finally {
    clearTimeout(timeout);
  }
}
