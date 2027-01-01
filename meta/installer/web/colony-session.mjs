import { request } from "./state.mjs";

const key = "forge.colony.session";
const valid = value => typeof value === "string" && /^[A-Za-z0-9_-]{43}$/.test(value);
const local = () => window.location.protocol === "http:" && window.location.hostname === "127.0.0.1";
const reopen = "Reopen Forge from your local launcher to use colony controls.";
let session;
// Only the host's confirmed Quit ends this page. A lost session can still leave Forge running.
const shutdown = new AbortController();
export const hostShutdown = shutdown.signal;

function remember(value) {
  try {
    if (value) window.sessionStorage.setItem(key, value);
    else window.sessionStorage.removeItem(key);
  } catch { /* With tab storage disabled, keep this page's session in memory only. */ }
  return value;
}

const options = token => ({ mode: "same-origin", credentials: "omit", redirect: "error", cache: "no-store",
  headers: { "X-Forge-Colony": token } });

// Consume the single-use launcher fragment before rendering the workbench.
// No session or launcher credential is included in the guide or Console.
export function startColonySession() {
  const { hash, pathname, search } = window.location;
  if (!hash.startsWith("#forge-colony=")) return;
  window.history.replaceState(window.history.state, "", pathname + search);
  const ticket = hash.slice("#forge-colony=".length);
  session = remember(null);
  if (!local() || !valid(ticket)) return;
  session = request("/api/colony/session", { ...options(ticket), method: "POST", timeoutMs: 30000 })
    .then(value => remember(valid(value?.session) ? value.session : null), () => null);
}

async function protectedRequest(url, body, signal) {
  const unavailable = () => Object.assign(new Error(reopen), { status: 403 });
  if (!local()) throw unavailable();
  if (session === undefined) {
    try { session = window.sessionStorage.getItem(key); } catch { session = null; }
  }
  const token = await session;
  if (!valid(token)) throw unavailable();
  try {
    // A confirmation or account lookup may include interactive sign-in. Allow the launcher's
    // 15 s instance check and 315 s command window plus time for the reply.
    const timeoutMs = body?.action === "control" && ["confirm", "lookup_account"].includes(body.command?.action)
      ? 345000 : 240000;
    return await request(url, { ...options(token), signal, ...(body && { method: "POST", body, timeoutMs }) });
  } catch (failure) {
    if (failure.status === 403) {
      session = remember(null);
      throw unavailable();
    }
    throw failure;
  }
}

export function colonyFetch(guideId, { query = "", providers = false, body, signal } = {}) {
  const url = `/api/guide/${encodeURIComponent(guideId)}/colony${providers ? "/providers" : ""}${query}`;
  return protectedRequest(url, body, signal);
}

export async function quitForge() {
  const response = await protectedRequest("/api/colony/session/quit", {});
  if (response?.quitting !== true) throw new Error("Quit was not confirmed.");
  session = remember(null);
  shutdown.abort();
}

// Before the runtime starts, architect.status can contain a provider default
// that differs from the model selected by the local host.
export function guideModel(runtime, browserColony) {
  if (browserColony && !["ready", "working"].includes(runtime?.status)) return null;
  return runtime?.model;
}

export const providerNames = { openai: "OpenAI", gemini: "Gemini", anthropic: "Anthropic" };

// Never retain the full response or echo server errors in the key manager.
export async function savedProviders(remove) {
  const body = remove && { sha256: remove.sha256, provider: remove.provider, revision: remove.revision, remove: true };
  const response = await protectedRequest("/api/colony/saved-providers", body);
  const hex = value => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
  if (!Array.isArray(response?.saved)) throw new Error("Missing key list.");
  return response.saved.map(({ sha256, provider, revision }) => {
    if (!hex(sha256) || !hex(revision) || typeof provider !== "string" || !Object.hasOwn(providerNames, provider))
      throw new Error("Invalid key record.");
    return { sha256, provider, revision };
  });
}
