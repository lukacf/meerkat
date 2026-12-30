import { request } from "./state.mjs";
import { canReviewPortableTeam, verifiedPortableTeam } from "./capability-requirements.mjs";
import { colonyFetch } from "./colony-session.mjs";

const statuses = new Set(["idle", "review", "starting", "running", "stopping", "stopped", "unconfirmed", "unavailable", "failed"]);
const present = value => typeof value === "string" && value.trim().length > 0;

function requiredScopes(rows) {
  return Array.isArray(rows) && JSON.stringify(rows.map(({ member, operation, resource, purpose }) =>
    JSON.stringify([member, operation, resource, purpose])).sort());
}

// The portable file stays unchanged. Stopped additions have ordered file
// pins. New live scopes belong to the host's active tool inventory instead.
function matchesLocalReads(services, roster, declared) {
  const { extend_members = [], local_reads = [], live_reads = [], additions_sha256: pins, saved_sources } = services;
  if (![extend_members, local_reads, live_reads].every(Array.isArray)) return false;
  if (!extend_members.length && !local_reads.length && !live_reads.length) return true;
  const members = new Set(roster.map(row => row.identity));
  if (services.authorized !== true || new Set(extend_members).size !== extend_members.length ||
      !extend_members.every(member => members.has(member))) return false;
  if (!local_reads.length && !live_reads.length) return true;
  if (!Array.isArray(pins) || new Set(pins).size !== pins.length || !Array.isArray(saved_sources)) return false;
  const key = row => JSON.stringify([row.member, row.operation, row.resource]);
  const scopes = new Set(declared.map(key));
  for (const row of live_reads) {
    if (!row || Object.keys(row).length !== 5 || !members.has(row.member) ||
        ![row.operation, row.resource, row.purpose, row.tool].every(present) || scopes.has(key(row))) return false;
    scopes.add(key(row));
    if (!saved_sources.some(source => source?.operator_reviewed === true &&
        source.tool === row.tool && key(source) === key(row) && source.purpose === row.purpose)) return false;
  }
  let offset = 0;
  return local_reads.every(row => {
    if (!row || Object.keys(row).length !== 5 || !members.has(row.member) ||
        ![row.operation, row.resource, row.purpose, row.sha256].every(present) ||
        !/^[a-f0-9]{64}$/.test(row.sha256) || scopes.has(key(row))) return false;
    scopes.add(key(row));
    const index = pins.indexOf(row.sha256, offset);
    offset = index + 1;
    return index >= 0 && saved_sources.some(source => source?.operator_reviewed === true &&
      key(source) === key(row) && source.purpose === row.purpose);
  });
}

function matchesReview(value, file, command) {
  if (!present(value.review_id) || !file.portable_team || value.team !== file.portable_team) return false;
  const { roster = [], requirements: { needs, may_request } } = JSON.parse(file.portable_team);
  const { services } = value;
  if (!services || !matchesLocalReads(services, roster, [...needs, ...may_request])) return false;
  const optional = [...may_request.filter(row => row.effect === "read"), ...(services.local_reads ?? [])];
  if (command?.action === "extend_read" && (!services.addition?.extension ||
      requiredScopes([services.addition.extension]) !== requiredScopes([command]))) return false;
  return requiredScopes(services.required) === requiredScopes(needs) &&
    requiredScopes(services.optional ?? []) === requiredScopes(optional);
}

// Never combine a host's service review with a different compiler projection.
export function checkColonyStatus(value, version, file, command) {
  if (value?.version !== version || value.sha256 !== file.portable_team_sha256 || !statuses.has(value.status) ||
      (value.status === "running" && !present(value.instance)) ||
      (value.status === "review" && !matchesReview(value, file, command))) {
    throw new Error("The host response does not match this saved team. Check its status again.");
  }
  return value;
}

// A deployment record identifies a previous launch. Only the current saved
// plan, compiled again to exactly those bytes, can resume startup review.
export async function reviewRestart(guideId, version, digest, signal) {
  const stale = () => new Error("This deployment no longer matches the saved team. Open the latest setup to check what changed.");
  const state = await request(`/api/guide/${encodeURIComponent(guideId)}`, { signal });
  const plan = state?.blueprint;
  if (state?.id !== guideId || state.version !== version || state.status !== "ready" ||
      state.proposal != null || state.operation?.status === "running" || !canReviewPortableTeam(plan)) {
    throw stale();
  }
  const validation = await request("/api/blueprint/validate", {
    signal, method: "POST", body: plan, timeoutMs: 60000,
  });
  const file = await verifiedPortableTeam(plan, validation);
  if (!file || validation.local_team_browser !== true || file.portable_team_sha256 !== digest) throw stale();
  return { plan, file };
}

export function colonyRequest(guideId, version, file, body, signal, { providers, management } = {}) {
  const selection = { version, sha256: file.portable_team_sha256 };
  return colonyFetch(guideId, body
    ? { body: { ...body, ...selection }, signal, providers }
    : { query: "?" + new URLSearchParams(management ? { ...selection, view: "deployment" } : selection), signal, providers });
}

// A ticket is a short-lived form field. Keep it out of URLs, history entries,
// storage and React state. A form POST preserves the Forge origin for admission.
export function openColonyConsole(handoff) {
  const { action, ticket } = handoff ?? {};
  if (!present(ticket) || !present(action) || !/^http:\/\/127\.0\.0\.1:[1-9]\d{0,4}\/admit$/.test(action) ||
      new URL(action).origin === window.location.origin) {
    throw new Error("The host did not return a valid local Meta Console handoff.");
  }
  const form = document.createElement("form");
  form.method = "post";
  form.setAttribute("referrerpolicy", "origin");
  form.action = action;
  const input = document.createElement("input");
  input.type = "hidden";
  input.name = "ticket";
  input.value = ticket;
  form.append(input);
  document.body.append(form);
  try { form.submit(); }
  finally { form.remove(); }
}

export function checkColonyProviders(value, version, file) {
  const providers = new Set(["openai", "anthropic", "gemini"]);
  if (value?.version !== version || value.sha256 !== file.portable_team_sha256 ||
      typeof value.host_configured !== "boolean" || !Array.isArray(value.providers) ||
      (value.host_configured && value.providers.length)) throw new Error("Invalid provider response.");
  return { hostConfigured: value.host_configured,
    providers: value.providers.map(({ provider, configured, editable, source }) => {
      if (!providers.delete(provider) || typeof configured !== "boolean" || typeof editable !== "boolean" ||
          !["environment", "saved", null].includes(source)) throw new Error("Invalid provider settings.");
      return { provider, configured, editable, source };
    }) };
}
