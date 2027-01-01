import { canonicalJson } from "./state.mjs";

// Only the destination can validate a binding. Keep in-progress form fields,
// registry results and provider descriptions out of requests and storage.
export function endpointHost(value) {
  let url;
  try { url = new URL(value); }
  catch { return ""; }
  return url.protocol === "https:" && !url.username && !url.password &&
    !/[?#]/.test(value) && value.length <= 2048 &&
    (url.href === value || (url.pathname === "/" && url.href === value + "/"))
    ? url.hostname : "";
}

export function registryKeyword(term) {
  return typeof term === "string" && /^[a-zA-Z0-9][a-zA-Z0-9_.-]{1,79}$/.test(term);
}

// Mirror Connect's directory listing shape. A reverse-domain name and a
// same-origin website are only consistency checks, never proof of ownership.
const registryTerm = value => typeof value === "string" && /^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,79}$/.test(value);

function directoryHost(host) {
  const labels = host.split(".");
  const suffix = labels.at(-1);
  return host.length <= 253 && labels.length > 1 && /^[a-z]{2,}$/.test(suffix) &&
    !["localhost", "local", "internal", "invalid", "test", "example", "onion", "arpa", "home", "lan"].includes(suffix) &&
    labels.every(label => /^[a-z0-9-]{1,63}$/.test(label) && !label.startsWith("-") &&
      !label.endsWith("-") && !label.startsWith("xn--"));
}

function registryAddress(value, limit, path = /^[a-zA-Z0-9/_~.-]+$/) {
  if (typeof value !== "string" || value.length > limit || !endpointHost(value)) return;
  const url = new URL(value);
  if (url.href === value && !url.port && path.test(url.pathname)) return url;
}

export function validRegistryLead(item) {
  if (!item || typeof item !== "object" || Array.isArray(item) ||
      !["name", "version", "endpoint"].every(key => Object.hasOwn(item, key)) ||
      !Object.keys(item).every(key => ["name", "version", "endpoint", "website"].includes(key))) return false;
  const { name, version, endpoint, website } = item;
  if (typeof name !== "string" || name.length > 334 || !registryTerm(version)) return false;
  const [namespace, slug, extra] = name.split("/");
  if (!registryTerm(slug) || extra !== undefined || !namespace.includes(".")) return false;
  const url = registryAddress(endpoint, 512);
  if (!url || !directoryHost(url.hostname)) return false;
  const domain = namespace.split(".").reverse().join(".");
  if (url.hostname !== domain && !url.hostname.endsWith("." + domain)) return false;
  return !Object.hasOwn(item, "website") ||
    (website !== endpoint && registryAddress(website, 256)?.origin === url.origin);
}

// Release hosting may differ from the publisher domain. A directory
// digest is a claim, never a substitute for the operator’s independent pin.
export function validRegistryPackage(item) {
  if (!item || typeof item !== "object" || Array.isArray(item) || Object.keys(item).length !== 4 ||
      typeof item.name !== "string" || !registryTerm(item.version) ||
      typeof item.archive_sha256 !== "string" || !/^[a-f0-9]{64}$/.test(item.archive_sha256)) return false;
  const [namespace, slug, extra] = item.name.split("/");
  const url = registryAddress(item.archive_url, 512, /^[a-zA-Z0-9/_~.+-]+$/);
  return extra === undefined && registryTerm(slug) && directoryHost(namespace.split(".").reverse().join(".")) &&
    !!url && directoryHost(url.hostname) && /\/[^/]+\.mcpb$/.test(url.pathname);
}

// The host accepts an exact registry version. No npm tags, ranges, paths or
// command lines can become package selections.
export function validNpmSelection(name, version) {
  if (typeof name !== "string" || name.length > 214 || typeof version !== "string" || version.length > 128) return false;
  const parts = name.startsWith("@") ? name.slice(1).split("/") : [name];
  if (parts.length !== (name.startsWith("@") ? 2 : 1) || !parts.every(part =>
    /^[a-z0-9][a-z0-9_.-]*$/.test(part) && !part.endsWith(".") && !["node_modules", "favicon.ico"].includes(part))) return false;
  const match = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([\w.-]+))?(?:\+([\w.-]+))?$/.exec(version);
  const identifiers = part => part.split(".").every(id => /^[a-zA-Z0-9-]+$/.test(id));
  return !!match && match.slice(1, 4).every(n => BigInt(n) <= 18446744073709551615n) &&
    (!match[4] || (identifiers(match[4]) && !match[4].split(".").some(id => /^0\d+$/.test(id)))) &&
    (!match[5] || identifiers(match[5]));
}

export function validRegistryNpm(item) {
  if (!item || typeof item !== "object" || Array.isArray(item) || Object.keys(item).length !== 4 ||
      typeof item.name !== "string" || !registryTerm(item.version) || !validNpmSelection(item.package, item.package_version)) return false;
  const [namespace, slug, extra] = item.name.split("/");
  return extra === undefined && registryTerm(slug) && directoryHost(namespace.split(".").reverse().join("."));
}

// Preserve the entire suggested object and its types or offer manual entry.
// Never coerce a list, a null or a numeric identifier into a different value.
export function suggestedRows(values) {
  const rows = [];
  for (const [name, value] of Object.entries(values)) {
    const type = typeof value === "string" ? "identifier" : typeof value === "boolean" ? "boolean" :
      Number.isSafeInteger(value) ? "integer" : null;
    if (!type) return null;
    rows.push({ name, type, value: String(value) });
  }
  try { fixedArguments(rows); }
  catch { return null; }
  return rows;
}

// Catch straightforward mismatches before offering a draft. Only the host
// evaluates the full JSON Schema, including references and constraints.
export function matchesInputs(schema, values, { hostChecked = false } = {}) {
  if (!schema || typeof schema !== "object" || Array.isArray(schema)) return false;
  if (Array.isArray(schema.required) && schema.required.some(key => !Object.hasOwn(values, key))) return false;
  return Object.entries(values).every(([key, value]) => {
    if (!Object.hasOwn(schema.properties ?? {}, key)) {
      // Only an inspected draft has passed the host's full schema check.
      // Let the host evaluate server-supplied patterns, including keys
      // allowed by patternProperties when additionalProperties is false.
      return schema.additionalProperties !== false ||
        (hostChecked && Object.keys(schema.patternProperties ?? {}).length > 0);
    }
    const property = schema.properties[key];
    if (typeof property === "boolean") return property;
    if (!property || typeof property !== "object") return false;
    if (Object.hasOwn(property, "const") && property.const !== value) return false;
    if (Array.isArray(property.enum) && !property.enum.includes(value)) return false;
    const types = [property.type].flat();
    return property.type == null || types.includes(typeof value) ||
      (Number.isSafeInteger(value) && types.includes("integer"));
  });
}

const argumentName = value => typeof value === "string" && /^[A-Za-z][A-Za-z0-9_-]{0,63}$/.test(value);

// Only the host decides which schemas are eligible. Match its complete
// projection to this inspected schema before copying any names or types.
export function requiredArgumentRows(schema, fields) {
  if (schema?.type !== "object" || !Array.isArray(fields) || !fields.length || fields.length > 16) return null;
  const { required, properties } = schema;
  if (!properties || typeof properties !== "object" || Array.isArray(properties) ||
      Object.keys(properties).length !== fields.length || !Array.isArray(required) ||
      !required.length || required.length > fields.length || new Set(required).size !== required.length ||
      !required.every(name => typeof name === "string" && Object.hasOwn(properties, name))) return null;
  const names = new Set(Object.keys(properties));
  const rows = [];
  for (const field of fields) {
    if (!field || Object.keys(field).length !== 3) return null;
    const { name, type, required: needed } = field;
    if (!argumentName(name) || !names.delete(name) || !["string", "integer", "boolean"].includes(type) ||
        type !== properties[name]?.type || needed !== required.includes(name)) return null;
    if (needed) rows.push({ name, type: type === "string" ? "identifier" : type, value: "" });
  }
  return rows;
}

export function fixedArguments(rows = []) {
  if (rows.length > 16) throw new Error("Use at most 16 arguments.");
  const result = {};
  for (const { name, type, value } of rows) {
    if (!argumentName(name) || Object.hasOwn(result, name))
      throw new Error("Use distinct argument names starting with a letter, up to 64 letters, digits, underscores or dashes.");
    if (type === "integer" && /^(0|[1-9][0-9]*)$/.test(value) && Number.isSafeInteger(Number(value)))
      result[name] = Number(value);
    else if (type === "boolean" && ["true", "false"].includes(value))
      result[name] = value === "true";
    else if (type === "identifier" && /^[a-zA-Z0-9][a-zA-Z0-9._/:@-]{0,191}$/.test(value) &&
      !value.split("/").some(part => ["", ".", ".."].includes(part)))
      result[name] = value;
    else throw new Error("Each argument needs an identifier, a nonnegative safe integer or a boolean.");
  }
  return result;
}

// Keep the operator's exact order and spelling. Both are part of the
// destination the host saves and checks again on interrupted setup.
export function publicSearchError(search, fixed) {
  if (!search || typeof search !== "object" || Array.isArray(search) ||
      Object.keys(search).length !== 2 || !argumentName(search.parameter))
    return "Start the search parameter with a letter. Use up to 64 letters, digits, underscores or dashes.";
  if (!fixed || typeof fixed !== "object" || Array.isArray(fixed) || Object.keys(fixed).length >= 16)
    return "Use at most 15 fixed arguments with a search parameter.";
  if (Object.hasOwn(fixed, search.parameter))
    return "The search parameter must be different from every fixed argument name.";
  const { phrases } = search;
  if (!Array.isArray(phrases) || !phrases.length || phrases.length > 8 || new Set(phrases).size !== phrases.length)
    return "Enter 1 to 8 distinct public search phrases.";
  for (const [index, phrase] of phrases.entries()) {
    if (typeof phrase !== "string" || !phrase.length || phrase.length > 120 ||
        !phrase.split(" ").every(word => /^[A-Za-z0-9][A-Za-z0-9._+-]*$/.test(word)))
      return `Check phrase ${index + 1}. Use 1 to 120 characters from the allowed set, single spaces and no blank lines.`;
  }
}

export function hostedSource(services, hosted) {
  if (!hosted) return;
  const pin = canonicalJson(hosted);
  return services.hosted?.find(item => canonicalJson(item.hosted) === pin);
}

export function publicResultLimit({ public_result_kib = 16 }) {
  return `Result text limit · ${public_result_kib} KiB per read`;
}

export const slackEndpoint = "https://mcp.slack.com/mcp";
export const slackOperation = "slack_read_channel";
export const slackAddress = url => endpointHost(url).replace(/\.+$/, "") === "mcp.slack.com";
export const hasSavedSlack = services => services.saved_sources?.some(row =>
  row.kind === "account" && slackAddress(row.origin));

export function slackCallback(port) {
  if (/^[1-9]\d{0,4}$/.test(port) && Number(port) !== 80 && Number(port) <= 65535)
    return `http://127.0.0.1:${port}/mcp/oauth/callback`;
}

// Match the original spelling. URL normalization could discard path segments,
// whitespace or a port before the operator sees the extracted IDs.
export function slackChannelIds(link) {
  if (typeof link !== "string") return null;
  const client = /^https:\/\/app\.slack\.com\/client\/(T[A-Z0-9]{1,63})\/(C[A-Z0-9]{1,63})$/.exec(link);
  if (client) return { workspace: client[1], channel: client[2] };
  const archive = /^https:\/\/([a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)\.slack\.com\/archives\/(C[A-Z0-9]{1,63})$/.exec(link);
  if (!archive || ["app", "api", "mcp", "www"].includes(archive[1])) return null;
  return { channel: archive[2] };
}

// Inspect the destination's native spelling without rewriting it. The host
// validates the file and the review below compares the original string.
function localFileParts(path) {
  if (typeof path !== "string" || /\p{Cc}/u.test(path)) return null;
  let parts;
  if (path.startsWith("/")) {
    parts = path.slice(1).split("/");
  } else if (/^[a-zA-Z]:\\/.test(path)) {
    parts = path.slice(3).split("\\");
    if (parts.some(part => /[/:]|[. ]$/.test(part))) return null;
  } else {
    return null;
  }
  return parts.some(part => !part || part === "." || part === "..") ? null : parts;
}

function slackRegistration({ app_id, client_id, callback_port, browser_prompt, secret_file }) {
  if (typeof app_id !== "string" || !/^A[A-Z0-9]{1,63}$/.test(app_id))
    throw new Error("Enter a Slack app ID starting with A.");
  if (typeof client_id !== "string" || !/^[A-Za-z0-9._-]{1,128}$/.test(client_id))
    throw new Error("Enter a Slack client ID of up to 128 letters, digits, periods, underscores or dashes.");
  if (!slackCallback(callback_port))
    throw new Error("Enter the registered callback port from 1 to 65535, excluding 80.");
  const registration = { app_id, client_id, callback_port: Number(callback_port) };
  if (browser_prompt !== undefined) {
    if (browser_prompt !== true || secret_file !== undefined)
      throw new Error("Choose exactly one way to supply the Slack client secret.");
    return { ...registration, browser_prompt: true };
  }
  if (!localFileParts(secret_file) || new TextEncoder().encode(secret_file).length > 4096)
    throw new Error("Enter the absolute path to the private Slack client secret file on the host.");
  return { ...registration, secret_file };
}

function slackBinding(draft) {
  const { workspace, memberId, channel, limit, confirmed } = draft;
  const slack = slackRegistration(draft);
  if (typeof workspace !== "string" || !/^T[A-Z0-9]{1,63}$/.test(workspace))
    throw new Error("Enter a Slack workspace ID starting with T.");
  if (typeof memberId !== "string" || !/^[UW][A-Z0-9]{1,63}$/.test(memberId))
    throw new Error("Enter your Slack member ID starting with U or W.");
  const account = workspace + ":" + memberId;
  if (typeof channel !== "string" || !/^C[A-Z0-9]{1,63}$/.test(channel))
    throw new Error("Enter one public Slack channel ID starting with C.");
  if (!/^[1-9]\d{0,2}$/.test(limit) || Number(limit) > 100)
    throw new Error("Enter a Slack message limit from 1 to 100.");
  if (confirmed !== true) throw new Error("Verify the Slack app, account and public channel read.");
  return { kind: "slack", account, slack, channel, limit: Number(limit), confirm: "read" };
}

export function packageAllowed(services, optional) {
  return optional && !!services.addition && services.allow_packages === true;
}

// A host can replace an installation without advancing the update epoch.
// Only the exact reviewed receipt and software may keep their draft.
export function currentInstallation(services, tool, selected) {
  if (!Array.isArray(services.installed) || !selected || selected.tool !== tool) return false;
  const rows = services.installed.filter(item => item?.tool === tool);
  return rows.length === 1 && canonicalJson(rows[0]) === canonicalJson(selected);
}

export function installedCall({ raw_operation, receipt_sha256 }) {
  return typeof receipt_sha256 === "string" && /^[a-f0-9]{64}$/.test(receipt_sha256) &&
    typeof raw_operation === "string" && /^[a-zA-Z0-9][a-zA-Z0-9._/:@-]{0,191}$/.test(raw_operation) &&
    !raw_operation.split("/").some(part => ["", ".", ".."].includes(part));
}

export function studioUsage(services, scope) {
  const parts = localFileParts(services.studio_report_path);
  return services.allow_studio === true && parts?.at(-2) === ".studio" && parts.at(-1) === "usage.json" &&
    scope.member === "producer:main" && scope.operation === "analytics.read" &&
    scope.resource === "arcade-usage" && scope.purpose === "game-improvement";
}

function binding(draft, services, optional, scope) {
  const { tool } = scope;
  const { kind, text, path, age, url, operation, inspection, account, args, confirmed } = draft;
  if (draft.publicSearch !== undefined && kind !== "public")
    throw new Error("Search phrases require a public service without sign-in.");
  if (optional && !kind && !services.addition?.extension) return { kind: "skip" };
  if (kind === "text") {
    if (typeof text !== "string" || !text.trim())
      throw new Error("Enter an excerpt with more than whitespace.");
    if (/(?![\n\t])\p{Cc}/u.test(text))
      throw new Error("Remove control characters other than line feeds and tabs.");
    return { kind, text };
  }
  if (kind === "studio" && !optional && studioUsage(services, scope)) return { kind };
  if (kind === "report" && !optional && services.allow_report) {
    if (!localFileParts(path) || !/^[1-9]\d*$/.test(age) || Number(age) > 604800)
      throw new Error("Enter an absolute report path and an age between 1 and 604800 seconds.");
    return { kind, path, max_age_seconds: Number(age) };
  }
  if (kind === "installed") {
    const { installed } = draft;
    const call = { receipt_sha256: installed?.receipt_sha256, raw_operation: installed?.software?.raw_operation };
    if (!packageAllowed(services, optional) || !tool || !currentInstallation(services, tool, installed) || !installedCall(call))
      throw new Error("Choose an installed package for this optional read.");
    if (confirmed !== true) throw new Error("Verify the installed operation and its full read scope.");
    return { kind, ...call, public_arguments: fixedArguments(args) };
  }
  if (kind === "slack") return slackBinding(draft);
  if ((kind === "oauth" || kind === "public") && slackAddress(url))
    throw new Error("Switch to Slack channel history to review the registered app and channel.");
  if (!["public", "hosted", "oauth"].includes(kind))
    throw new Error("Choose a source for this read.");
  if (!operation) throw new Error("Choose a read-only operation.");
  if (kind !== "hosted" && !endpointHost(url)) throw new Error("Enter a canonical HTTPS endpoint.");
  const fixed = { kind, operation, public_arguments: fixedArguments(args), confirm: "read" };
  if (!confirmed) throw new Error("Verify the operation and its full read scope.");
  if (kind === "public") {
    if (!services.allow_public || !inspection || inspection.url !== url ||
      inspection.operation !== operation || !/^[a-f0-9]{64}$/.test(inspection.definition_sha256))
      throw new Error("Inspect the selected public operation again.");
    if (draft.publicSearch !== undefined) {
      const error = publicSearchError(draft.publicSearch, fixed.public_arguments);
      if (error) throw new Error(error);
      fixed.public_search = draft.publicSearch;
    }
    return { ...fixed, url, definition_sha256: inspection.definition_sha256,
      ...(draft.resultKib === 64 && { public_result_kib: 64 }) };
  }
  if (!account?.trim()) throw new Error("Enter the verified account subject ID.");
  if (kind === "oauth" && new URL(url).href !== url)
    throw new Error("Add a trailing slash to the root endpoint before continuing.");
  if (kind === "oauth") return { ...fixed, url, account };
  const pin = hostedSource(services, draft.hosted);
  if (!pin) throw new Error("Choose an available hosted service.");
  return { ...fixed, hosted: pin.hosted, account };
}

export function prepareReads(services, drafts) {
  const scopes = [...services.required, ...(services.optional ?? [])];
  const bindings = scopes.map((scope, index) => {
    const { member, resource } = scope;
    try { return binding(drafts[index], services, index >= services.required.length, scope); }
    catch (error) { throw new Error(`${member} · ${resource} — ${error.message}`); }
  });
  const slackReads = bindings.filter(row => row.kind === "slack").length;
  if (slackReads > 1 || (slackReads && hasSavedSlack(services)))
    throw new Error("Choose only one Slack channel read per destination, including saved sources.");
  return { action: "prepare", bindings };
}

export function approvalText(prepared) {
  return prepared.epoch == null ? prepared.review.project : `apply ${prepared.epoch}`;
}

export function approvalCommand(prepared, confirm) {
  const { review_id, destination_sha256 } = prepared;
  if (!confirm || confirm !== approvalText(prepared))
    throw new Error("Check the confirmation and review the destination again.");
  return { action: "authorize", review_id, destination_sha256, confirm };
}

export function scopeKey({ member, operation, resource, purpose, tool }) {
  return JSON.stringify([member, operation, resource, purpose, tool]);
}

// The host can allocate new tool names to avoid conflicts with a previous
// deployment. The member and declared scope must still match this team.
function readScope({ member, operation, resource, purpose }) {
  return JSON.stringify([member, operation, resource, purpose]);
}

export function matchesOptionalReads({ addition, required, optional, authorized, extend_members = [], live_reads = [] }) {
  if (!addition) return true;
  const { extension } = addition;
  if (authorized !== true || typeof addition.epoch !== "string" || !/^[1-9][0-9]*$/.test(addition.epoch) ||
      !Array.isArray(extend_members) || !extend_members.every(member => typeof member === "string" && member.trim()) ||
      !Array.isArray(addition.missing) || (!addition.missing.length &&
        (!extend_members.length || (!extension && (addition.pending || addition.retry_sha256))))) return false;
  if (extension != null && (!extend_members.includes(extension.member) ||
      (Object.hasOwn(extension, "operator_reviewed") && extension.operator_reviewed !== true) ||
      ![extension.operation, extension.resource, extension.purpose, extension.tool, extension.server]
        .every(value => typeof value === "string" && value.trim()) ||
      [...required, ...(optional ?? []), ...live_reads].some(row => row.member === extension.member &&
        row.operation === extension.operation && row.resource === extension.resource))) return false;
  const available = new Set((optional ?? []).map(readScope));
  return addition.missing.every(row => row?.tool && available.delete(readScope(row)));
}

const savedFields = new Set(["member", "operation", "resource", "purpose", "tool", "operator_reviewed", "kind",
  "origin", "max_age_seconds", "public_result_kib", "public_search_count", "receipt_sha256", "raw_operation"]);

export function validServiceOrigin(origin, kind) {
  if (typeof origin !== "string") return false;
  try {
    const url = new URL(origin);
    if (url.origin !== origin) return false;
    const loopback = url.hostname === "[::1]" || /^127(?:\.\d+){3}$/.test(url.hostname);
    return url.protocol === "https:" || (kind === "account" && url.protocol === "http:" && loopback);
  } catch { return false; }
}

function validSavedSource(row) {
  if (!row || typeof row !== "object" || Array.isArray(row) ||
      !Object.keys(row).every(key => savedFields.has(key)) ||
      ![row.member, row.operation, row.resource, row.purpose].every(value => typeof value === "string" && value.trim()) ||
      typeof row.tool !== "string" || !/^[a-zA-Z0-9_-]{1,64}$/.test(row.tool) ||
      typeof row.operator_reviewed !== "boolean") return false;
  if (Object.hasOwn(row, "receipt_sha256") !== (row.kind === "installed") ||
      Object.hasOwn(row, "raw_operation") !== (row.kind === "installed")) return false;
  const remote = row.kind === "account" || row.kind === "public";
  if (Object.hasOwn(row, "origin") !== remote ||
      (Object.hasOwn(row, "public_result_kib") && (row.kind !== "public" || ![16, 64].includes(row.public_result_kib))) ||
      (Object.hasOwn(row, "public_search_count") && (row.kind !== "public" ||
        !Number.isInteger(row.public_search_count) || row.public_search_count < 1 || row.public_search_count > 8)) ||
      Object.hasOwn(row, "max_age_seconds") !== (row.kind === "report")) return false;
  if (remote) return validServiceOrigin(row.origin, row.kind);
  if (row.kind === "report") return !row.operator_reviewed && Number.isInteger(row.max_age_seconds) &&
    row.max_age_seconds >= 1 && row.max_age_seconds <= 604800;
  if (row.kind === "installed") return row.operator_reviewed && installedCall(row);
  return row.kind === "excerpt";
}

// Each startup sign-in must describe the same tool and origin as the saved
// source. An interrupted update has no account controls until it is recovered.
function matchesSignIns({ servers, account_targets, addition }, required) {
  if (!Array.isArray(servers)) return false;
  if (addition?.retry_sha256) return servers.length === 0;
  const accounts = new Map(required.filter(row => row.kind === "account").map(row => [row.tool, row]));
  return servers.length === accounts.size && servers.every(server => {
    const target = account_targets?.[server];
    const row = target && accounts.get(target.tool);
    return row && row.origin === target.origin && readScope(row) === readScope(target) && accounts.delete(row.tool);
  });
}

// An absent projection is a legacy host. A malformed or incomplete projection
// must block deployment, even if the host independently reports readiness.
export function savedSourceSummary(services) {
  const { saved_sources: rows, required, optional = [], authorized, live_reads = [] } = services;
  if (!Array.isArray(live_reads)) return null;
  if (!Object.hasOwn(services, "saved_sources")) return live_reads.length ? null : undefined;
  if (!Array.isArray(rows)) return null;
  if (!authorized) return rows.length || live_reads.length ? null : undefined;
  // Live-only scopes always have a saved tool. They cannot be skipped,
  // applied as a stopped update or used to satisfy a missing plan slot.
  const live = new Set();
  for (const row of live_reads) {
    if (!row || Object.keys(row).length !== 5 || live.has(scopeKey(row))) return null;
    live.add(scopeKey(row));
  }
  const startup = new Set(required.map(readScope));
  const remaining = new Map(optional.map(row => [readScope(row), row]));
  const tools = new Set();
  const summary = { required: [], optional: [], skipped: [] };
  for (const row of rows) {
    if (!validSavedSource(row) || tools.has(row.tool)) return null;
    const expected = row.operator_reviewed ? remaining : startup;
    if (!expected.delete(readScope(row)) && !(row.operator_reviewed &&
        ["account", "public", "installed"].includes(row.kind) && live.delete(scopeKey(row)))) return null;
    tools.add(row.tool);
    (row.operator_reviewed ? summary.optional : summary.required).push(row);
  }
  if (live.size || startup.size || !matchesSignIns(services, summary.required)) return null;
  const pins = services.additions_sha256 ?? [];
  if (!Array.isArray(pins) || pins.length > summary.optional.length - live_reads.length ||
      (pins.length && remaining.size && !services.addition)) return null;
  // A stopped team can offer only the unconfigured optional scopes for
  // addition. Tool names can change when the host allocates these slots.
  for (const { member, operation, resource, purpose } of remaining.values())
    summary.skipped.push({ member, operation, resource, purpose });
  if (services.addition && (services.addition.missing?.length !== remaining.size ||
      !matchesOptionalReads({ ...services, optional: summary.skipped }))) return null;
  return summary;
}

export function reviewGroups(review) {
  const { snapshots = [], startup_reports = [], startup_http_reads = [], http_reads = [], installed_reads = [] } = review;
  return {
    required: [...snapshots.filter(row => row.operator_reviewed === false), ...startup_reports, ...startup_http_reads],
    optional: [...snapshots.filter(row => row.operator_reviewed === true), ...http_reads, ...installed_reads],
  };
}

// Mirror the destination's document shape. Check the whole row, including
// which fields are absent, so sign-in, public and local reads cannot mix.
function matchesSource(section, row, scope, selected, optional, services) {
  const { server, ...local } = scope;
  const { member, operation, resource, purpose, tool } = scope;
  let expected;
  if (selected.kind === "text") {
    if (section !== "snapshots" || !selected.text ||
        (row.description !== undefined && typeof row.description !== "string")) return false;
    expected = { ...local, operator_reviewed: optional, data: { text: selected.text },
      ...(row.description !== undefined && { description: row.description }) };
  } else if (selected.kind === "studio") {
    if (optional || section !== "startup_reports" || !studioUsage(services, scope)) return false;
    expected = { ...local, path: services.studio_report_path, max_age_seconds: 604800 };
  } else if (selected.kind === "report") {
    if (optional || section !== "startup_reports") return false;
    expected = { ...local, path: selected.path, max_age_seconds: selected.max_age_seconds };
  } else if (selected.kind === "installed") {
    if (section !== "installed_reads" || !packageAllowed(services, optional) || !installedCall(selected)) return false;
    const { raw_operation, receipt_sha256, public_arguments } = selected;
    expected = { member, operation, resource, purpose, tool, raw_operation, receipt_sha256, public_arguments };
  } else if (selected.kind === "slack") {
    if (section !== (optional ? "http_reads" : "startup_http_reads") || !server) return false;
    try {
      if (canonicalJson(slackRegistration(row.slack)) !== canonicalJson(row.slack)) return false;
    } catch { return false; }
    expected = { member, operation, resource, purpose, tool, server, url: slackEndpoint,
      raw_operation: slackOperation, account: selected.account, slack: selected.slack,
      public_arguments: { channel_id: selected.channel, limit: selected.limit } };
  } else {
    if (section !== (optional ? "http_reads" : "startup_http_reads") || !server || !selected.operation ||
        (selected.kind !== "hosted" && !selected.url)) return false;
    expected = { member, operation, resource, purpose, tool, server,
      raw_operation: selected.operation, public_arguments: selected.public_arguments };
    if (selected.kind === "public") {
      expected.url = selected.url;
      expected.public_definition_sha256 = selected.definition_sha256;
      if (selected.public_search !== undefined) expected.public_search = selected.public_search;
      // Accept the default limit both explicitly and by omission.
      if (selected.public_result_kib !== undefined || Object.hasOwn(row, "public_result_kib"))
        expected.public_result_kib = selected.public_result_kib ?? 16;
    } else {
      if (!selected.account) return false;
      expected.account = selected.account;
      if (selected.kind === "oauth") expected.url = selected.url;
      else if (selected.kind === "hosted" && hostedSource(services, selected.hosted))
        expected.hosted = selected.hosted;
      else return false;
    }
  }
  return canonicalJson(row) === canonicalJson(expected);
}

// The destination groups rows by source type. Match each to exactly one
// chosen scope, independently of row order and JSON object key order.
function matchesSources(review, services, bindings) {
  const { required, optional = [] } = services;
  const scopes = [...required, ...optional];
  if (scopes.length !== bindings.length) return false;
  const pending = new Map();
  for (const [i, scope] of scopes.entries()) {
    const selected = bindings[i];
    if (i >= required.length && selected.kind === "skip") continue;
    const key = scopeKey(scope);
    if (pending.has(key)) return false;
    pending.set(key, { scope, selected, optional: i >= required.length });
  }
  if (!pending.size) return false;
  for (const [section, rows] of Object.entries(review)) {
    if (section === "project") continue;
    if (!Array.isArray(rows) || (!rows.length && services.addition?.extension)) return false;
    if (section === "installed_reads") {
      if (!rows.length || !packageAllowed(services, true)) return false;
    } else if (!["snapshots", "startup_reports", "startup_http_reads", "http_reads"].includes(section)) return false;
    for (const row of rows) {
      const key = row && scopeKey(row);
      const choice = pending.get(key);
      if (!choice || !matchesSource(section, row, choice.scope, choice.selected, choice.optional, services))
        return false;
      pending.delete(key);
    }
  }
  return !pending.size;
}

export function checkPreview(prepared, services, bindings, project) {
  const addition = services.addition;
  const extension = addition?.extension;
  const review = extension ? prepared.review?.source : prepared.review;
  if (typeof review?.project !== "string" || !review.project || !prepared.review_id ||
      !/^[a-f0-9]{64}$/.test(prepared.destination_sha256))
    throw new Error("The destination preview is incomplete. Review the sources again.");
  if (prepared.epoch !== addition?.epoch ||
      (addition?.retry_sha256 && prepared.destination_sha256 !== addition.retry_sha256))
    throw new Error("The review does not match the current service update. Check the stopped colony again.");
  if (extension) {
    const { member, operation, resource, purpose } = extension;
    if (!project || Object.keys(prepared.review).length !== 2 ||
        canonicalJson(prepared.review.local_read_v1) !== canonicalJson({ member, operation, resource, purpose }) ||
        services.required.length || canonicalJson(services.optional) !== canonicalJson([extension]))
      throw new Error("The update does not match the new read and source. Check the stopped team again.");
  }
  if ((project !== undefined && review.project !== project) || !matchesSources(review, services, bindings))
    throw new Error("The destination preview does not match the selected reads. Check this team again.");
  return prepared;
}
