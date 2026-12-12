// The console's one owner of the other gateways a page reads (contract
// v0.6.0, #/listed_gateways).
//
// A host can list other gateways in its console configuration. The page that
// gateway serves reads the list from its own experience document and asks
// each listed gateway directly, with the credentials the browser holds for
// that gateway: the page holds no credential and forwards none, and neither
// gateway sees the other's. A listed gateway answers a page of another
// origin only when its own host lists that origin, and what it answers is
// decided by its own sign-in and its own access rules.
//
// This module reads the list, says which requests carry the browser's
// credentials to another origin, and reads the answers that are particular
// to a listed gateway: its refusal while its access control is off, and
// whether the person is signed in there. No other console code reads the
// list or decides a request's credentials. Pure, with no runtime imports, so
// every test bundle can include it by a relative path.

import {
  CONSOLE_GATEWAYS_FIELD,
  CONSOLE_GATEWAYS_LIMIT,
  CONSOLE_REMOTE_REACH_REFUSAL,
} from "./contract";

/** A gateway the host lists beside its own. */
export interface ListedGateway {
  /** The page's key for the gateway. No request carries it. */
  readonly id: string;
  /** The name a person reads. */
  readonly name: string;
  /** The gateway's origin, in serialized form: every request to it starts with this. */
  readonly baseUrl: string;
}

const ID_FORM = /^[a-z0-9][a-z0-9-]{0,31}$/;
const NAME_LIMIT = 80;

const record = (value: unknown): Record<string, unknown> | null =>
  value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : null;

/**
 * The origin `value` names, when `value` is an http or https origin in its
 * serialized form and nothing else: no path, query, fragment or credentials,
 * no trailing slash, scheme and host in lower case, a default port left
 * out. Null for anything else.
 */
export function gatewayOrigin(value: unknown): string | null {
  if (typeof value !== "string" || !value) return null;
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    return null;
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") return null;
  return url.origin === value ? value : null;
}

/**
 * The gateways an experience document lists (`gateways[]`), in the host's
 * order. The serving gateway refuses a list outside the contract's form when
 * it starts, so a document carries a list in that form; an entry outside it
 * is left out here all the same, and so are a repeated id, a repeated
 * origin, the page's own origin (`pageOrigin`) and every entry past the
 * limit: the page never asks an address it cannot name exactly.
 */
export function listedGatewaysOf(experience: unknown, pageOrigin: string | null): ListedGateway[] {
  const listed = record(experience)?.[CONSOLE_GATEWAYS_FIELD];
  if (!Array.isArray(listed)) return [];
  const gateways: ListedGateway[] = [];
  const ids = new Set<string>();
  const origins = new Set<string>();
  for (const entry of listed) {
    if (gateways.length >= CONSOLE_GATEWAYS_LIMIT) break;
    const row = record(entry);
    const id = typeof row?.id === "string" ? row.id : "";
    const name = typeof row?.name === "string" ? row.name.trim() : "";
    const baseUrl = gatewayOrigin(row?.base_url);
    if (!ID_FORM.test(id) || !name || name.length > NAME_LIMIT || !baseUrl) continue;
    if (baseUrl === pageOrigin || ids.has(id) || origins.has(baseUrl)) continue;
    ids.add(id);
    origins.add(baseUrl);
    gateways.push({ id, name, baseUrl });
  }
  return gateways;
}

// The origins of the listed gateways, as each console on the page was last
// told them by its own gateway. Both transports' fetch layers ask all of
// them: a request takes the credentials mode when any console's list names
// its origin. A caller that names no console speaks for the page.
const PAGE_LIST = {};
const listedOrigins = new Map<object, ReadonlySet<string>>();

/**
 * A console was told its host's list. From here on a console request to one
 * of these origins carries the browser's credentials for that origin; a
 * request to any other origin is sent as before. `owner` names the console
 * whose list it is: a console's new list replaces its earlier one, and its
 * empty list ends it, and neither touches the list of another console on
 * the same page. Without `owner` the list is the page's.
 */
export function noteListedGateways(gateways: readonly ListedGateway[], owner: object = PAGE_LIST): void {
  if (gateways.length === 0) listedOrigins.delete(owner);
  else listedOrigins.set(owner, new Set(gateways.map((gateway) => gateway.baseUrl)));
}

/**
 * The credentials mode of a console request to `requestUrl` made by a page
 * of `pageOrigin`: `include` for a listed gateway of another origin, so that
 * the browser adds what it holds for that gateway; undefined for every other
 * request, which is then sent exactly as before. The page's own origin never
 * takes the mode, listed or not.
 */
export function consoleRequestCredentials(requestUrl: string, pageOrigin: string | null): "include" | undefined {
  if (listedOrigins.size === 0) return undefined;
  let origin: string;
  try {
    origin = new URL(requestUrl, pageOrigin ?? undefined).origin;
  } catch {
    return undefined;
  }
  if (origin === pageOrigin) return undefined;
  for (const origins of listedOrigins.values()) {
    if (origins.has(origin)) return "include";
  }
  return undefined;
}

/** The URL of a fetch input, for {@link consoleRequestCredentials}. */
export function consoleRequestUrl(input: unknown): string {
  if (typeof input === "string") return input;
  if (typeof URL !== "undefined" && input instanceof URL) return input.href;
  const url = (input as { url?: unknown } | null)?.url;
  return typeof url === "string" ? url : "";
}

/** The origin of the page a console runs in; null outside a page. */
export function consolePageOrigin(): string | null {
  const location = (globalThis as { location?: { origin?: unknown } }).location;
  return typeof location?.origin === "string" && location.origin !== "null" ? location.origin : null;
}

/**
 * Whether an answer is a listed gateway's refusal of a page of another
 * origin while its access control is off: the status and the two words of
 * the contract, read from the answer's JSON body. Nothing is read out of a
 * message.
 */
export function isRemoteReachRefusal(status: number, bodyText: string): boolean {
  if (status !== CONSOLE_REMOTE_REACH_REFUSAL.status) return false;
  let body: unknown;
  try {
    body = JSON.parse(bodyText);
  } catch {
    return false;
  }
  const answer = record(body);
  return answer?.error === CONSOLE_REMOTE_REACH_REFUSAL.error && answer.reason === CONSOLE_REMOTE_REACH_REFUSAL.reason;
}

/**
 * What the page knows of a listed gateway:
 *
 * - `loading`: its first read has not answered;
 * - `signed_in`: it answered the person's read; `agents` is how many agents
 *   its document lists for them;
 * - `sign_in`: it, or the front before it, asks for a sign-in;
 * - `refused`: it refuses pages of other origins while its access control
 *   is off;
 * - `unreachable`: no answer the page can read. A browser gives a page the
 *   same failure for a gateway that is down, one it cannot reach and one
 *   that does not list the page's origin, so the page cannot tell them
 *   apart.
 */
export type ListedGatewayState =
  | { kind: "loading" }
  | { kind: "signed_in"; agents: number }
  | { kind: "sign_in" }
  | { kind: "refused" }
  | { kind: "unreachable" };

/** The kind of a module's row in an experience document. Every other row
 * that names a kind is an agent's; a row without a kind is read as a
 * module's, as the roster reads it. */
const MODULE_ROW_KIND = "module_agent";

function isAgentRow(row: unknown): boolean {
  const kind = record(row)?.kind;
  return typeof kind === "string" && kind !== "" && kind !== MODULE_ROW_KIND;
}

/**
 * The state an answered experience document says: `sign_in` when the gateway
 * tells people apart and names no one for this read, else `signed_in` with
 * the number of agents the document lists.
 */
export function listedGatewayStateOfExperience(experience: unknown): ListedGatewayState {
  const document = record(experience);
  const access = record(document?.access);
  if (access && access.enabled === true && !(typeof access.subject === "string" && access.subject.trim())) {
    return { kind: "sign_in" };
  }
  const rows = record(record(document?.agent_sidebar)?.live_snapshot)?.agents;
  const agents = Array.isArray(rows) ? rows.filter(isAgentRow).length : 0;
  return { kind: "signed_in", agents };
}

/** What a failed read of a listed gateway carries, as the fetch layer types it. */
export interface ListedGatewayReadFailure {
  httpStatus?: number;
  transportFailure?: string;
  remoteReachRefused?: boolean;
}

/**
 * The state a failed read says: the typed refusal is `refused`; a 401 or a
 * front's sign-in redirect is `sign_in`; everything else is `unreachable`.
 */
export function listedGatewayStateOfFailure(failure: unknown): ListedGatewayState {
  const typed = (failure && typeof failure === "object" ? failure : {}) as ListedGatewayReadFailure;
  if (typed.remoteReachRefused === true) return { kind: "refused" };
  if (typed.httpStatus === 401 || typed.transportFailure === "sign_in_redirect") return { kind: "sign_in" };
  return { kind: "unreachable" };
}

/** The address of a listed gateway's own Console, where its front signs a person in. */
export function listedGatewayConsoleUrl(gateway: ListedGateway): string {
  return `${gateway.baseUrl}/console`;
}

/**
 * The members of a listed gateway's `console_config` that name a script, a
 * module or a path of that gateway's own page: its panel modules, its MCP
 * Apps sandbox, its sign-out link and its attention sources. In this page
 * such a path would name this page's origin, and such a script would run in
 * it, so none of them is taken.
 */
const LISTED_CONSOLE_CONFIG_MEMBERS_LEFT_OUT = ["panel_modules", "mcp_apps_sandbox_url", "sign_out", "attention"] as const;

/**
 * Whether a sidebar button of a listed gateway is taken: one that names
 * nothing of that gateway's own page. A docked panel is a same-origin path
 * that runs with the page's own session, and a link without an address of
 * its own names the page's own origin: in this page both would be this
 * page's, chosen by another gateway's configuration. So a button with a
 * `panel` is left out, and so is one whose `href` is anything but an
 * absolute http or https address. A button that opens a stock control, and
 * a link to an absolute address, stay.
 */
function listedSidebarButtonTaken(button: unknown): boolean {
  const entry = record(button);
  if (!entry) return false;
  if (entry.panel !== undefined && entry.panel !== null) return false;
  if (entry.href === undefined || entry.href === null) return true;
  if (typeof entry.href !== "string") return false;
  try {
    const address = new URL(entry.href);
    return address.protocol === "http:" || address.protocol === "https:";
  } catch {
    return false;
  }
}

/**
 * The experience document of a listed gateway as this page takes it: the
 * document it answered, without the members that are particular to that
 * gateway's own page. Left out: the four members of `console_config` above,
 * the address of its brand's logo, the sidebar buttons that name a page of
 * that gateway, its voice door (the live route is not part of the
 * cross-origin answer), its own list of gateways (a list is followed from
 * the page's own gateway only) and the bundle it serves its own page (this
 * page runs its own gateway's bundle, and a reload would not change that).
 * Everything else is the gateway's answer, unchanged. The document given is
 * not changed.
 */
export function experienceOfListedGateway<T>(experience: T): T {
  const document = record(experience);
  if (!document) return experience;
  const taken: Record<string, unknown> = { ...document };
  delete taken[CONSOLE_GATEWAYS_FIELD];
  delete taken.voice;
  delete taken.console_bundle;
  const config = record(document.console_config);
  if (config) {
    const kept: Record<string, unknown> = { ...config };
    for (const member of LISTED_CONSOLE_CONFIG_MEMBERS_LEFT_OUT) delete kept[member];
    const brand = record(config.brand);
    if (brand && "logo_url" in brand) {
      const { logo_url: _address, ...words } = brand;
      kept.brand = words;
    }
    const sidebar = record(config.sidebar);
    if (sidebar && "buttons" in sidebar) {
      const { buttons, ...controls } = sidebar;
      kept.sidebar = Array.isArray(buttons) ? { ...controls, buttons: buttons.filter(listedSidebarButtonTaken) } : controls;
    }
    taken.console_config = kept;
  }
  return taken as T;
}
