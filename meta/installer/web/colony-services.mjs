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

export function fixedArguments(rows = []) {
  if (rows.length > 16) throw new Error("Use at most 16 arguments.");
  const result = {};
  for (const { name, type, value } of rows) {
    if (!/^[A-Za-z][A-Za-z0-9_-]{0,63}$/.test(name) || Object.hasOwn(result, name))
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

export function hostedSource(services, hosted) {
  return services.hosted?.find(item => item.hosted.library_digest === hosted?.library_digest &&
    item.hosted.strategy === hosted.strategy);
}

export function publicResultLimit({ public_result_kib = 16 }) {
  return `Result text limit · ${public_result_kib} KiB per read`;
}

function binding(draft, services, optional) {
  const { kind, text, path, age, url, operation, inspection, account, args, confirmed } = draft;
  if (optional && !kind) return { kind: "skip" };
  if (kind === "text") {
    if (!text || text.trim() !== text || /\p{Cc}/u.test(text))
      throw new Error("Enter one line without surrounding spaces.");
    return { kind, text };
  }
  if (kind === "report" && !optional && services.allow_report) {
    if (!path?.startsWith("/") || !/^[1-9]\d*$/.test(age) || Number(age) > 604800)
      throw new Error("Enter an absolute report path and an age between 1 and 604800 seconds.");
    return { kind, path, max_age_seconds: Number(age) };
  }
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
    return { ...fixed, url, definition_sha256: inspection.definition_sha256,
      ...(draft.resultKib === 64 && { public_result_kib: 64 }) };
  }
  if (!account?.trim()) throw new Error("Enter the verified account subject ID.");
  if (kind === "oauth") return { ...fixed, url, account };
  const pin = hostedSource(services, draft.hosted);
  if (!pin) throw new Error("Choose an available hosted service.");
  return { ...fixed, hosted: pin.hosted, account };
}

export function prepareReads(services, drafts) {
  const scopes = [...services.required, ...(services.optional ?? [])];
  const bindings = scopes.map(({ member, resource }, index) => {
    try { return binding(drafts[index], services, index >= services.required.length); }
    catch (error) { throw new Error(`${member} · ${resource} — ${error.message}`); }
  });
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

export function matchesOptionalReads({ addition, optional, authorized }) {
  if (!addition) return true;
  if (!authorized || typeof addition.epoch !== "string" || !/^[1-9][0-9]*$/.test(addition.epoch) ||
      !Array.isArray(addition.missing) || !addition.missing.length) return false;
  const available = new Set((optional ?? []).map(readScope));
  return addition.missing.every(row => row?.tool && available.delete(readScope(row)));
}

const savedFields = new Set(["member", "operation", "resource", "purpose", "tool", "operator_reviewed", "kind",
  "origin", "max_age_seconds", "public_result_kib"]);

function validSavedSource(row) {
  if (!row || typeof row !== "object" || Array.isArray(row) ||
      !Object.keys(row).every(key => savedFields.has(key)) ||
      ![row.member, row.operation, row.resource, row.purpose].every(value => typeof value === "string" && value.trim()) ||
      typeof row.tool !== "string" || !/^[a-zA-Z0-9_-]{1,64}$/.test(row.tool) ||
      typeof row.operator_reviewed !== "boolean") return false;
  const remote = row.kind === "account" || row.kind === "public";
  if (Object.hasOwn(row, "origin") !== remote ||
      (Object.hasOwn(row, "public_result_kib") && (row.kind !== "public" || ![16, 64].includes(row.public_result_kib))) ||
      Object.hasOwn(row, "max_age_seconds") !== (row.kind === "report")) return false;
  if (remote) {
    if (typeof row.origin !== "string") return false;
    try {
      const url = new URL(row.origin);
      if (url.origin !== row.origin) return false;
      const loopback = url.hostname === "[::1]" || /^127(?:\.\d+){3}$/.test(url.hostname);
      return url.protocol === "https:" || (row.kind === "account" && url.protocol === "http:" && loopback);
    } catch { return false; }
  }
  if (row.kind === "report") return !row.operator_reviewed && Number.isInteger(row.max_age_seconds) &&
    row.max_age_seconds >= 1 && row.max_age_seconds <= 604800;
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
  if (!Object.hasOwn(services, "saved_sources")) return undefined;
  const { saved_sources: rows, required, optional = [], authorized } = services;
  if (!Array.isArray(rows)) return null;
  if (!authorized) return rows.length ? null : undefined;
  const startup = new Set(required.map(readScope));
  const remaining = new Map(optional.map(row => [readScope(row), row]));
  const tools = new Set();
  const summary = { required: [], optional: [], skipped: [] };
  for (const row of rows) {
    if (!validSavedSource(row) || tools.has(row.tool)) return null;
    const expected = row.operator_reviewed ? remaining : startup;
    if (!expected.delete(readScope(row))) return null;
    tools.add(row.tool);
    (row.operator_reviewed ? summary.optional : summary.required).push(row);
  }
  if (startup.size || !matchesSignIns(services, summary.required)) return null;
  const pins = services.additions_sha256 ?? [];
  if (!Array.isArray(pins) || pins.length > summary.optional.length ||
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
  const { snapshots = [], startup_reports = [], startup_http_reads = [], http_reads = [] } = review;
  return {
    required: [...snapshots.filter(row => row.operator_reviewed === false), ...startup_reports, ...startup_http_reads],
    optional: [...snapshots.filter(row => row.operator_reviewed === true), ...http_reads],
  };
}

// Check both timing and membership. Optional sources must never appear in the
// startup section, even if their member and resource also occur there.
export function checkPreview(prepared, services, bindings) {
  const { review } = prepared;
  if (!review?.project || !prepared.review_id || !/^[a-f0-9]{64}$/.test(prepared.destination_sha256))
    throw new Error("The destination preview is incomplete. Review the sources again.");
  const addition = services.addition;
  if (prepared.epoch !== addition?.epoch ||
      (addition?.retry_sha256 && prepared.destination_sha256 !== addition.retry_sha256))
    throw new Error("The review does not match the current service update. Check the stopped colony again.");
  const groups = reviewGroups(review);
  function matches(scopes, rows, optional) {
    const pending = new Map();
    scopes.forEach((scope, i) => {
      const selected = bindings[optional ? services.required.length + i : i];
      if (!optional || selected.kind !== "skip") pending.set(scopeKey(scope), selected);
    });
    return rows.every(row => {
      const key = scopeKey(row);
      const selected = pending.get(key);
      if (!selected) return false;
      pending.delete(key);
      if (selected.kind !== "public") return !row.public_definition_sha256 && row.public_result_kib === undefined;
      const { public_result_kib = 16 } = row;
      return row.server && row.public_definition_sha256 === selected.definition_sha256 &&
        public_result_kib === (selected.public_result_kib ?? 16);
    }) && !pending.size;
  }
  if (!matches(services.required, groups.required, false) || !matches(services.optional ?? [], groups.optional, true) ||
      review.snapshots?.some(row => typeof row.operator_reviewed !== "boolean" || !row.data?.text) ||
      [...(review.startup_http_reads ?? []), ...(review.http_reads ?? [])].some(row =>
        !row.server || !row.raw_operation || !(row.url || hostedSource(services, row.hosted))))
    throw new Error("The destination preview does not match the selected reads. Check this team again.");
  return prepared;
}
