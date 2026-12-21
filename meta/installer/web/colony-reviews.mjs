import { matchesStudioReview, studioControls } from "./colony-studio.mjs";
import { canonicalJson } from "./state.mjs";
import { validInstallation } from "./colony-package.mjs";
import { tokens } from "./colony-workbook.mjs";
import { endpointHost, hostedSource, publicSearchError, slackAddress, slackEndpoint, slackOperation, suggestedRows, validServiceOrigin } from "./colony-services.mjs";

// Controls are a snapshot from the running destination. Core checks grants
// and the calendar again when the operator confirms a host review.
const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
const text = value => typeof value === "string" && value.trim() !== "";

// Core emits canonical ToolGrantId values (minted v4 or approved v5).
// Compare deadlines exactly. Only the host decides whether a grant is active.
const grantId = /^[0-9a-f]{8}-[0-9a-f]{4}-[45][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

function validGrants(active, ids = new Set()) {
  if (!Array.isArray(active)) return false;
  for (const grant of active) {
    if (!text(grant?.grant_id) || !grantId.test(grant.grant_id) || ids.has(grant.grant_id) ||
        !Number.isSafeInteger(grant.expires_at_ms) || grant.expires_at_ms < 0 ||
        !Number.isFinite(new Date(grant.expires_at_ms).getTime())) return false;
    ids.add(grant.grant_id);
  }
  return true;
}

function validPublicRead({ public_read: read, server }) {
  if (read == null) return true;
  if (!object(read) || ![undefined, 16, 64].includes(read.public_result_kib)) return false;
  if (!Object.hasOwn(read, "public_search")) return true;
  // Account-free tools run locally. An account-backed MCP grant has a server.
  return server === null && !Object.hasOwn(read, "account") && !Object.hasOwn(read, "hosted") &&
    endpointHost(read.url) && !publicSearchError(read.public_search, read.public_arguments);
}

function validInstalledRead(row) {
  if (!Object.hasOwn(row, "installed_read")) return true;
  const read = row.installed_read;
  return row.server === null && !Object.hasOwn(row, "public_read") && object(read) &&
    read.member === row.identity && read.tool === row.tool && read.operation === row.operation &&
    read.resource === row.resource && read.purpose === row.purpose && readId(read.raw_operation) &&
    text(read.receipt_sha256) && /^[a-f0-9]{64}$/.test(read.receipt_sha256) && object(read.public_arguments);
}

function accountTarget({ server, target, tool }) {
  return readId(server) && exactFields(target, ["kind", "server", "tools"]) && target.kind === "mcp_server" &&
    target.server === server && Array.isArray(target.tools) && target.tools.length === 1 && target.tools[0] === tool;
}

// Older hosts omit the origin. It can identify only a specific account route.
function validReadOrigin(row) {
  return !Object.hasOwn(row, "origin") || (accountTarget(row) && !Object.hasOwn(row, "public_read") &&
    !Object.hasOwn(row, "installed_read") && validServiceOrigin(row.origin, "account"));
}

function readScope(row, ids) {
  return [row?.identity, row?.tool, row?.operation, row?.resource, row?.purpose].every(text) &&
    object(row.target) && (row.server === null || text(row.server)) &&
    !Object.hasOwn(row, "public_search") && validPublicRead(row) && validInstalledRead(row) && validReadOrigin(row) &&
    (!Object.hasOwn(row, "live_account") || (row.live_account === true && accountTarget(row) &&
      !Object.hasOwn(row, "public_read") && !Object.hasOwn(row, "installed_read"))) &&
    typeof row.complete === "boolean" && typeof row.gated === "boolean" &&
    validGrants(row.active, ids) &&
    (row.account_phase === undefined || (text(row.server) && row.public_read == null &&
      text(row.account_phase) && Object.hasOwn(accountPhases, row.account_phase))) &&
    (!Object.hasOwn(row, "can_verify_inputs") || canVerifyInputs(row));
}

const readFields = ["identity", "operation", "resource", "purpose"];
// These are Connect scope IDs. Only the optional search phrase is free text.
const readId = value => typeof value === "string" && /^[a-zA-Z0-9][a-zA-Z0-9._/:@-]{0,191}$/.test(value) &&
  !value.split("/").some(part => ["", ".", ".."].includes(part));
const visibleLine = value => text(value) && value.trim() === value &&
  !/[\p{C}\p{Default_Ignorable_Code_Point}\p{Grapheme_Extend}]|[^\S ]/u.test(value);
const readKey = row => JSON.stringify(readFields.map(field => row[field]));

export function validReadHint(hint) {
  if (!object(hint) || !readFields.every(field => Object.hasOwn(hint, field) && readId(hint[field])) ||
      !Object.keys(hint).every(field => readFields.includes(field) || field === "public_search")) return false;
  return !Object.hasOwn(hint, "public_search") ||
    (visibleLine(hint.public_search) && new TextEncoder().encode(hint.public_search).length <= 256);
}

const readName = value => typeof value === "string" && /^[a-z][a-z0-9_-]*$/.test(value);
export const validReadOperation = value => typeof value === "string" && value.length <= 192 &&
  value.includes(".") && value.split(".").every(readName);
export const validReadLabel = value => readName(value) && value.length <= 80;

export function validReadNames({ operation, resource, purpose }) {
  return validReadOperation(operation) && validReadLabel(resource) && validReadLabel(purpose);
}

function proposalScope(scope) {
  return validReadHint(scope) && validReadNames(scope) && scope.operation.endsWith(".read");
}

// A manual draft can only carry the operator's names and the observed member.
export function validManualRead(hint) {
  return exactFields(hint, ["manual", ...readFields]) && hint.manual === true &&
    readId(hint.identity) && validReadNames(hint);
}

export function readConflict({ identity, operation, resource }, reads, missing) {
  const matches = row => row.identity === identity && row.operation === operation && row.resource === resource;
  if (reads.some(matches)) return "This member already has this read. Check Service access.";
  if (missing.some(matches)) return "This read is already in the plan. Check Optional reads awaiting setup.";
}

// Only the browser attaches this marker when the operator opens stop review.
// A result carrying the marker itself fails the wire scope check above.
export function validProposedRead(hint) {
  if (!object(hint) || !Object.hasOwn(hint, "proposal")) return false;
  const { proposal, ...scope } = hint;
  return proposal === true && proposalScope(scope);
}

// Older hosts don't report missing reads. An inconsistent inventory disables
// setup suggestions without taking away the calendar or configured grants.
function checkedMissingReads({ missing_reads, reads }) {
  if (missing_reads === undefined) return undefined;
  if (!Array.isArray(missing_reads) || !Array.isArray(reads)) return null;
  const seen = new Set(reads.map(readKey));
  for (const row of missing_reads) {
    if (!validReadHint(row) || Object.hasOwn(row, "public_search")) return null;
    const key = readKey(row);
    if (seen.has(key)) return null;
    seen.add(key);
  }
  return missing_reads;
}

const exactFields = (row, fields) => object(row) && Object.keys(row).length === fields.length &&
  fields.every(field => Object.hasOwn(row, field));

const validTool = tool => typeof tool === "string" && /^[a-zA-Z0-9_-]{1,64}$/.test(tool);

// Required and optional tools both appear here. A missing or malformed
// observation inventory must leave access reviews and schedules usable.
function checkedPublicTools(tools) {
  if (tools === undefined) return undefined;
  if (!Array.isArray(tools)) return null;
  const seen = new Set();
  for (const row of tools) {
    if (!exactFields(row, ["identity", "tool", "result_kib"]) || !readId(row.identity) ||
        !validTool(row.tool) ||
        ![16, 64].includes(row.result_kib)) return null;
    const key = JSON.stringify([row.identity, row.tool]);
    if (seen.has(key)) return null;
    seen.add(key);
  }
  return tools;
}

export function checkedPublicReads(value, identity, tools) {
  const limits = new Map(tools.filter(row => row.identity === identity).map(row => [row.tool, row.result_kib * 1024]));
  if (!limits.size || !exactFields(value, ["identity", "earlier_messages", "more_reads", "reads"]) ||
      value.identity !== identity || typeof value.earlier_messages !== "boolean" ||
      typeof value.more_reads !== "boolean" || !Array.isArray(value.reads) ||
      value.reads.length > 8 || (value.more_reads && value.reads.length !== 8)) return null;
  for (const row of value.reads) {
    const fields = ["tool", "returned_bytes", "total_bytes", "truncated"];
    // Older hosts supply counts only. A partial result can never attest to the full text.
    if (object(row) && Object.hasOwn(row, "text_sha256")) {
      if (row.truncated !== false || !sha256(row.text_sha256)) return null;
      fields.push("text_sha256");
    }
    if (!exactFields(row, fields)) return null;
    const { tool, returned_bytes, total_bytes, truncated } = row;
    const limit = limits.get(tool);
    if (!limit || !Number.isSafeInteger(returned_bytes) || !Number.isSafeInteger(total_bytes) ||
        returned_bytes < 0 || returned_bytes > Math.min(total_bytes, limit) ||
        truncated !== (total_bytes > limit)) return null;
    // Connect rounds down to a UTF-8 character boundary at the limit.
    if (truncated ? returned_bytes < limit - 3 : returned_bytes !== total_bytes) return null;
  }
  return value;
}

export function configuredRead(controls, identity, tool) {
  if (!readId(identity) || !validTool(tool) || !Array.isArray(controls?.reads)) return;
  const matches = controls.reads.filter(row => row?.identity === identity && row.tool === tool);
  if (matches.length === 1 && readScope(matches[0])) return matches[0];
}

// False describes a failed verification. A missing or mismatched reply
// says nothing about the installation.
export function checkedInstallation(value, row) {
  if (!row?.installed_read || !readId(row.identity) || !validTool(row.tool) || !readScope(row) ||
      !exactFields(value, ["identity", "tool", "receipt_sha256", "verified"]) ||
      value.identity !== row.identity || value.tool !== row.tool ||
      value.receipt_sha256 !== row.installed_read.receipt_sha256 || typeof value.verified !== "boolean") return null;
  return value.verified;
}

// A request can point to one configured read. Only the current controls
// supply its scope, account state, grants and available actions.
export function accessRequestRead(controls, member, hint) {
  if (!exactFields(hint, ["identity", "tool"]) || hint.identity !== member) return;
  return configuredRead(controls, member, hint.tool);
}

// Only a verified step can suggest a read for its own member. Keep model
// text out of controls and carry it only as an optional, unsent Finder draft.
function suggestedRead(output, member, missing, controls) {
  if (!text(output.text)) return;
  if (Object.hasOwn(output, "access_request")) {
    if (Object.hasOwn(output, "proposed_read") || Object.hasOwn(output, "missing_read")) return;
    const row = accessRequestRead(controls, member, output.access_request);
    if (row) return { access_request: { identity: member, tool: row.tool } };
    return;
  }
  if (!missing) return;
  if (Object.hasOwn(output, "proposed_read")) {
    const hint = output.proposed_read;
    if (Object.hasOwn(output, "missing_read") || !proposalScope(hint) || hint.identity !== member) return;
    // The host treats the same operation on the same resource as a conflict
    // for this member, even with a different purpose.
    if (readConflict(hint, controls.reads, missing)) return;
    return { proposed_read: hint };
  }
  const hint = output.missing_read;
  if (!validReadHint(hint) || hint.identity !== member) return;
  const selected = missing.find(row => readFields.every(field => row[field] === hint[field]));
  if (selected) return { missing_read: Object.hasOwn(hint, "public_search")
    ? { ...selected, public_search: hint.public_search } : selected };
}

function workflow([flow, definition]) {
  return text(flow) && text(definition?.definition_digest) && definition.all_steps_receive_parameters === true &&
    Array.isArray(definition.steps) && definition.steps.length && definition.steps.every(step =>
      text(step?.step) && text(step.member) && Array.isArray(step.receives_outputs_from) &&
      step.receives_outputs_from.every(text));
}

function schedule(row) {
  return text(row?.id) && text(row.phase) && typeof row.current === "boolean" &&
    [row.flow, row.time, row.timezone, row.next_due_at_utc].every(field => field == null || text(field));
}

const sha256 = value => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
const sameScope = (row, other) => row.member === other?.member &&
  row.resource === other.resource && row.purpose === other.purpose;

function buildHistory(value) {
  const { publications, builds, builds_complete } = value;
  if (publications === undefined && builds === undefined && builds_complete === undefined) return true;
  return Array.isArray(publications) && publications.every(row =>
    text(row?.member) && text(row.resource) && text(row.purpose)) &&
    typeof builds_complete === "boolean" && Array.isArray(builds) && builds.every(build =>
      text(build?.run_id) && text(build.step) && text(build.flow) && text(build.completed_at) &&
      sha256(build.content_sha256) && Object.hasOwn(value.workflows, build.flow) &&
      publications.some(scope => sameScope(scope, build)));
}

const runStates = ["pending", "running", "completed", "failed", "canceled"];
const stepStates = ["dispatched", "completed", "failed", "skipped", "canceled", null];
const timestamp = value => text(value) && /^\d{4}-\d{2}-\d{2}T/.test(value) && Number.isFinite(Date.parse(value));

function matchesWorkflow(run, workflows) {
  if (!text(run?.run_id) || !text(run.flow) || !Object.hasOwn(workflows, run.flow) ||
      !runStates.includes(run.status) || !timestamp(run.created_at) ||
      !(run.completed_at === null || timestamp(run.completed_at)) || !Array.isArray(run.steps)) return false;

  const expected = workflows[run.flow].steps;
  const recorded = new Map(run.steps.map(row => [row?.step, row]));
  return run.steps.length === expected.length && recorded.size === expected.length &&
    expected.every(({ step, member }) => {
      const row = recorded.get(step);
      return row?.member === member && stepStates.includes(row.status);
    });
}

// Treat unavailable history separately from the calendar and access reviews.
// A run ID must select exactly one record and every step must belong to the
// reviewed workflow. Carry only metadata until the operator asks for results.
function checkedRuns({ workflows, runs, runs_complete }) {
  const unavailable = { runs: [], runs_complete: false };
  if (!Array.isArray(runs) || new Set(runs.map(run => run?.run_id)).size !== runs.length) return unavailable;
  const rows = runs.filter(run => matchesWorkflow(run, workflows)).map(run => ({
    run_id: run.run_id, flow: run.flow, status: run.status,
    ...(run.copy_inputs === false ? { copy_inputs: false } : {}),
    created_at: run.created_at, completed_at: run.completed_at,
    steps: run.steps.map(({ step, member, status }) => ({ step, member, status })),
  }));
  return { runs: rows, runs_complete: runs_complete === true && rows.length === runs.length };
}

// A paused schedule can still have a pending occurrence in the calendar.
export function nextRunAt(row) {
  const due = row.next_due_at_utc;
  if (!row.current || row.phase !== "active" ||
      !/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d{1,9})?(?:Z|\+00:00)$/.test(due)) return null;
  const next = Date.parse(due);
  return Number.isFinite(next) && new Date(next).toISOString().startsWith(due.slice(0, 19)) ? due : null;
}

// Counts cover the host's whole run list, including earlier revisions.
// Older hosts supply only recent rows. Show those as a lower bound, even
// if every visible row is terminal. Never infer that stopping is safe.
export function stopActivity(controls) {
  if (!controls) return null;
  const { runs, schedules, workflow_activity: counts } = controls;
  const visible = { pending: 0, running: 0 };
  for (const run of runs) {
    if (run.status === "pending" || run.status === "running") visible[run.status]++;
  }
  const known = exactFields(counts, ["pending", "running"]) &&
    Object.entries(visible).every(([state, n]) => Number.isSafeInteger(counts[state]) &&
      counts[state] >= n && (!controls.runs_complete || counts[state] === n));
  let next = null, outdated = 0;
  for (const row of schedules) {
    if (!row.current) outdated++;
    const at = nextRunAt(row);
    if (at && (!next || Date.parse(at) < Date.parse(next.at))) next = { flow: row.flow, at };
  }
  return { ...(known ? counts : visible), known, saved: schedules.length, outdated, next };
}

export function checkedRunStatus(value, id, controls) {
  const [run] = checkedRuns({ workflows: controls.workflows, runs: [value] }).runs;
  if (!run || run.run_id !== id) throw new Error("The host could not verify this run for this team. Check the run ID.");
  return run;
}

export function canViewResults(run) {
  return run?.status === "completed" && run.steps.some(row => row.status === "completed") &&
    run.steps.every(row => row.status === "completed" || row.status === "skipped");
}

export function checkedRunResults(value, run, controls) {
  const invalid = new Error("The host did not return matching results for this run. Refresh to check its status.");
  if (!canViewResults(run) || value?.run_id !== run.run_id || value.flow !== run.flow ||
      !Array.isArray(value.outputs)) throw invalid;
  const expected = run.steps.filter(row => row.status === "completed");
  const outputs = new Map(value.outputs.map(row => [row?.step, row]));
  if (outputs.size !== expected.length || value.outputs.length !== expected.length) throw invalid;
  const missing = controls && checkedMissingReads(controls);
  return { run_id: run.run_id, outputs: expected.map(({ step, member }) => {
    const output = outputs.get(step);
    if (output?.member !== member || typeof output.text !== "string") throw invalid;
    return { step, member, text: output.text, ...suggestedRead(output, member, missing, controls) };
  }) };
}

export function checkedControls(value) {
  const grantIds = new Set();
  if (!Array.isArray(value?.reads) || !value.reads.every(row => readScope(row, grantIds)) ||
      !object(value.workflows) || !Object.entries(value.workflows).every(workflow) ||
      !Array.isArray(value.schedules) || !value.schedules.every(schedule) || !buildHistory(value)) {
    throw new Error("The host returned incomplete colony information. Refresh to check again.");
  }
  return { ...value, ...checkedRuns(value), missing_reads: checkedMissingReads(value),
    public_read_tools: checkedPublicTools(value.public_read_tools) };
}

// The host supplies a text rendering of the schedule for display. Compare
// the projections here but never use browser-parsed numbers for the review.
function matchesSchedule(details, command) {
  if (details.time !== command.time || details.timezone !== command.timezone ||
      !object(details.spec) || !text(details.spec_json)) return false;
  const { trigger, target } = details.spec;
  const [hour, minute] = command.time.split(":").map(Number);
  const at = (field, value) => field?.kind === "values" && Array.isArray(field.values) &&
    field.values.length === 1 && field.values[0] === value;
  if (trigger?.type !== "calendar" || trigger.timezone !== command.timezone ||
      !at(trigger.hour, hour) || !at(trigger.minute, minute) || trigger.year != null ||
      ![trigger.day_of_month, trigger.month, trigger.day_of_week].every(field => field?.kind === "any")) return false;
  const payload = target?.params;
  if (details.spec.name !== command.flow || target?.target_kind !== "host_runnable" ||
      payload?.deployment !== details.deployment || payload.definition !== details.definition_digest ||
      payload.request?.flow_id !== command.flow || target.runnable !== "portable.reviewed_flow" ||
      !object(payload.request.role_targets) || !Array.isArray(details.steps)) return false;
  const members = new Set(details.steps.map(step => step?.member));
  for (const recipients of Object.values(payload.request.role_targets)) {
    if (!Array.isArray(recipients) || recipients.length !== 1 || !members.delete(recipients[0])) return false;
  }
  if (members.size) return false;
  try {
    return canonicalJson(JSON.parse(details.spec_json)) === canonicalJson(details.spec) &&
      canonicalJson(JSON.parse(details.effective_params_json)) === canonicalJson(payload.request.params);
  } catch {
    return false;
  }
}

export const accountPhases = {
  authorized: "Signed in",
  authorization_required: "Sign-in required",
  reauth_required: "Sign in again",
};

// The running host emits only true flags. A missing prompt flag on a reload
// means the operator approved a private file, a different source of the secret.
const slackFlags = ["slack_prompt", "can_set_slack", "can_reload_slack"];
const accountReviewFields = new Set([...readFields, ...slackFlags, "can_verify_inputs", "can_read_slack_history", "tool", "target", "server", "public_arguments",
  "origin", "account_phase", "live_account", "gated", "running_build", "complete", "active"]);

function slackAction(row) {
  if (!slackFlags.some(key => Object.hasOwn(row, key))) return undefined;
  if (!text(row.server) || row.public_read != null ||
      slackFlags.some(key => Object.hasOwn(row, key) && row[key] !== true)) return null;
  if (row.can_set_slack) return row.slack_prompt && !row.can_reload_slack ? "set_slack" : null;
  // A timed-out profile check can leave just the prompt flag. The host
  // can still review status or sign-out, but cannot offer sign-in.
  return row.can_reload_slack ? "reload_slack" : "unknown";
}

// An account check needs the host's explicit offer for this one published
// tool. Local account status alone never authorizes contacting the provider.
function canVerifyInputs(row) {
  const { public_arguments: args } = row;
  return row.can_verify_inputs === true && row.account_phase === "authorized" &&
    (!Object.hasOwn(row, "running_build") || typeof row.running_build === "boolean") &&
    accountTarget(row) && !Object.hasOwn(row, "public_read") && slackAction(row) !== null &&
    (!Object.hasOwn(row, "public_arguments") || (object(args) && suggestedRows(args) !== null)) &&
    Object.keys(row).every(key => accountReviewFields.has(key));
}

export const accountOperations = ["account", "login", "logout", "set_slack", "reload_slack", "verify_inputs"];

// This offer is separate from the member's one-page read. A signed-in
// account, a grant or a member suggestion alone cannot enable the button.
export function canReadSlackHistory(row) {
  const args = row?.public_arguments;
  return row?.can_read_slack_history === true && row.origin === "https://mcp.slack.com" &&
    slackAction(row) === "reload_slack" && canVerifyInputs(row) &&
    row.complete === true && row.gated === true && row.active?.length === 1 &&
    validGrants(row.active) && exactFields(row.active[0], ["grant_id", "expires_at_ms"]) &&
    exactFields(args, ["channel_id", "limit"]) && typeof args.channel_id === "string" &&
    /^C[A-Z0-9]{1,63}$/.test(args.channel_id) && Number.isInteger(args.limit) && args.limit >= 1 && args.limit <= 100;
}

function matchesSlackHistory(details, command, controls) {
  const row = configuredRead(controls, command.identity, command.tool);
  return canReadSlackHistory(row) &&
    exactFields(command, ["action", "operation", "identity", "tool"]) &&
    exactFields(details, ["deployment", "operation", "read", "history"]) &&
    details.operation === command.operation && canonicalJson(row) === canonicalJson(details.read) &&
    canonicalJson(details.history) === canonicalJson({
      ...row.public_arguments, max_requests: 100, max_messages: 1000, max_bytes: 524288,
      operations: ["slack_read_channel", "slack_read_thread"],
    });
}

const incompleteHistory = {
  unsupported: "The service did not offer the required channel and thread operations.",
  provider: "Slack could not complete a request.",
  invalid_page: "The host could not verify a page returned by Slack.",
  coverage_gap: "The host could not account for every message and thread reply.",
  request_limit: "The read reached its request limit.",
  message_limit: "The read reached its message limit.",
  byte_limit: "The read reached its size limit.",
  timeout: "The read ran out of time.",
  authority_changed: "The host could no longer confirm access.",
};

// Only the response to this confirmation may supply workbook rows. Never
// accept Slack content from a workflow output, a pasted list or another read.
export function checkedSlackHistory(value, pending) {
  const { read, history } = pending.details;
  const result = value?.slack_history;
  if (!exactFields(value, ["slack_history"]) ||
      !exactFields(result, ["review_id", "identity", "tool", "channel_id", "complete", "reason", "requests", "messages"]) ||
      result.review_id !== pending.review_id || result.identity !== read.identity || result.tool !== read.tool ||
      result.channel_id !== history.channel_id || !Number.isInteger(result.requests) ||
      result.requests < 0 || result.requests > history.max_requests || !Array.isArray(result.messages) ||
      result.messages.length > history.max_messages) return null;
  if (result.complete === false && result.messages.length === 0 && typeof result.reason === "string" &&
      Object.hasOwn(incompleteHistory, result.reason)) return { ...result, problem: incompleteHistory[result.reason] };
  if (result.complete !== true || result.reason !== "exhausted" || result.requests < 1 ||
      new TextEncoder().encode(JSON.stringify(result.messages)).length > history.max_bytes) return null;
  const parents = new Set();
  const threads = new Set();
  let previous = "";
  for (const message of result.messages) {
    const reply = object(message) && Object.hasOwn(message, "thread_ts");
    if (!exactFields(message, reply ? ["id", "text", "thread_ts"] : ["id", "text"]) ||
        typeof message.id !== "string" || !/^[1-9][0-9]{9}\.[0-9]{6}$/.test(message.id) ||
        message.id <= previous || typeof message.text !== "string" ||
        (reply && !parents.has(message.thread_ts))) return null;
    if (reply) threads.add(message.thread_ts);
    else parents.add(message.id);
    previous = message.id;
  }
  // Each thread request must also return its parent once, and the channel
  // and each distinct thread require separate calls.
  if (result.requests < 1 + threads.size ||
      result.messages.length + threads.size > result.requests * history.limit) return null;
  return result;
}

// An absent or unfamiliar offer keeps the original ten-minute command.
// Never infer support for a longer grant from a review reply.
const supportedWindows = ["1h", "8h", "24h"];
export function grantWindows(controls) {
  const windows = controls?.grant_windows;
  return Array.isArray(windows) && windows.length === supportedWindows.length &&
    supportedWindows.every((duration, index) => duration === windows[index]) ? windows : [];
}

function matchesAccessFields(details, command, controls) {
  const extra = [];
  if (command.operation === "revoke") extra.push("grant_id");
  if (command.operation === "grant" && Object.hasOwn(command, "grant_window")) {
    if (!grantWindows(controls).includes(command.grant_window) || details.grant_window !== command.grant_window)
      return false;
    extra.push("grant_window");
  }
  return exactFields(command, ["action", "operation", "identity", "tool", ...extra]) &&
    exactFields(details, ["deployment", "operation", "read", ...extra]) &&
    !Object.hasOwn(details.read, "grant_window");
}

function matchesAccess(details, command, controls) {
  const read = details.read;
  const candidates = controls?.reads?.filter(row => row.identity === command.identity && row.tool === command.tool);
  if (candidates?.length !== 1) return false;
  const [selected] = candidates;
  const scope = row => canonicalJson([row.operation, row.resource, row.purpose, row.server, row.target, row.origin,
    row.public_arguments, row.public_read, row.installed_read, row.live_account]);
  if (!readScope(selected) || scope(selected) !== scope(read)) return false;
  if (selected.live_account && !Object.keys(read).every(key => accountReviewFields.has(key) ||
      (key === "session" && ["grant", "respawn"].includes(command.operation)))) return false;
  if (command.operation === "respawn") return true;
  // A local sign-in review can proceed even when the host cannot list grants.
  // Older hosts report the phase only in the review.
  if (accountOperations.includes(command.operation)) {
    if (!read.account_phase ||
        (Object.hasOwn(selected, "account_phase") && selected.account_phase !== read.account_phase)) return false;
    // The full review is visible in Forge. A Slack action carries flags, never
    // client configuration, a secret value, or a URL for entering it.
    if (slackAction(read) && !Object.keys(read).every(key => accountReviewFields.has(key))) return false;
    return slackFlags.every(key => selected[key] === read[key]) &&
      accessOperations(selected).includes(command.operation) && accessOperations(read).includes(command.operation);
  }
  if (!read.complete || !selected.complete || selected.active.length !== read.active.length) return false;
  if (command.operation === "grant") return selected.gated && read.gated && read.active.length === 0 &&
    (!selected.live_account || (selected.account_phase === "authorized" &&
      (read.account_phase === undefined || read.account_phase === "authorized") &&
      (read.session === null || text(read.session))));
  if (command.operation !== "revoke" || details.grant_id !== command.grant_id) return false;
  const deadlines = new Map(selected.active.map(grant => [grant.grant_id, grant.expires_at_ms]));
  return deadlines.has(command.grant_id) &&
    read.active.every(grant => deadlines.get(grant.grant_id) === grant.expires_at_ms);
}

function sameWorkflow(selected, candidate) {
  return selected?.all_steps_receive_parameters === true &&
    candidate.definition_digest === selected.definition_digest &&
    Array.isArray(candidate.steps) && candidate.steps.length === selected.steps.length &&
    candidate.steps.every((step, index) => {
      const expected = selected.steps[index];
      return step?.step === expected.step && step.member === expected.member &&
        JSON.stringify(step.receives_outputs_from) === JSON.stringify(expected.receives_outputs_from);
    });
}

function validInputText(params) {
  // Validate the container only. Keep the actual JSON text intact, even
  // for numbers outside the browser's exact integer range.
  if (!text(params) || new TextEncoder().encode(params).length > 16 * 1024) return false;
  try { return object(JSON.parse(params)); } catch { return false; }
}

// Keep a reference, never the prior inputs or outputs, across a service stop.
// The destination must independently recheck the saved run on an explicit read.
export function runSource(run, controls) {
  const workflow = controls.workflows[run.flow];
  if (!canViewResults(run) || run.copy_inputs === false || !matchesWorkflow(run, controls.workflows) ||
      !/^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(run.run_id) ||
      !/^sha256:[a-f0-9]{64}$/.test(workflow.definition_digest)) return null;
  return { run_id: run.run_id, flow: run.flow, definition_digest: workflow.definition_digest,
    steps: workflow.steps.map(({ step, member, receives_outputs_from }) => ({ step, member, receives_outputs_from })) };
}

export function sameRunWorkflow(source, controls) {
  return source && Object.hasOwn(controls.workflows, source.flow) &&
    sameWorkflow(controls.workflows[source.flow], source);
}

// Only restore the message editor when it can reproduce the host's exact
// input. A textarea normalizes CR and the form omits blank messages. Keep
// all other JSON verbatim, including duplicate keys and large integers.
export function workflowInputDraft(params) {
  const { text: message } = JSON.parse(params);
  if (text(message) && !message.includes("\r") && JSON.stringify({ text: message }) === params)
    return { format: "text", drafts: { text: message } };
  return { format: "json", drafts: { json: params } };
}

export function checkedRunInputs(reply, source, controls) {
  if (!sameRunWorkflow(source, controls) ||
      !exactFields(reply, ["run_id", "flow", "definition_digest", "params_json"]) ||
      reply.run_id !== source.run_id || reply.flow !== source.flow ||
      reply.definition_digest !== source.definition_digest || !validInputText(reply.params_json))
    throw new Error("The host could not verify these inputs for the current workflow.");
  return { ...source, ...workflowInputDraft(reply.params_json) };
}

// Only a stale schedule selected in this calendar can supply a draft. An
// absent or unusable draft never takes away the ordinary removal decision.
export function replacementDraft(details, controls) {
  const { id, flow, time, timezone, revision, replacement, deployment } = details;
  const rows = controls.schedules.filter(row => row.id === id);
  if (rows.length !== 1 || details.current !== false || details.phase !== "active" ||
      !["flow", "time", "timezone", "current", "phase", "revision"].every(key => rows[0][key] === details[key]) ||
      !Number.isSafeInteger(revision) || revision < 1 ||
      !text(deployment) || !text(flow) || !text(time) || !text(timezone) ||
      !/^[a-zA-Z][a-zA-Z0-9_+/-]{0,127}$/.test(timezone) || timezone.split("/").includes("") ||
      !dailyReview({ flow, time, timezone, inputs: "" }) ||
      !object(replacement) || !sameWorkflow(controls.workflows[flow], replacement)) return null;
  const { params_json, definition_digest, steps } = replacement;
  if (!validInputText(params_json)) return null;
  return { id, flow, time, timezone, params_json, definition_digest, steps, deployment };
}

export function replacementAvailable(draft, controls) {
  return !controls.schedules.some(row => row.id === draft.id || row.flow === draft.flow) &&
    sameWorkflow(controls.workflows[draft.flow], draft);
}

function matchesSlackPage(details) {
  if (!Object.hasOwn(details, "slack_page")) return true;
  const page = details.slack_page;
  return object(page) && Object.keys(page).length === 2 &&
    Number.isInteger(page.limit) && page.limit >= 1 && page.limit <= 100 &&
    details.steps.some(step => step.member === page.member);
}

export const validInventoryId = id => typeof id === "string" &&
  /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(id);
export const validListedOperation = name => typeof name === "string" && /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/.test(name);

function matchesPublicAddition(details, command, controls) {
  const fields = ["inventory_id", "url", "definition_sha256", "member", "read_operation", "resource",
    "purpose", "arguments_json", "result_kib"];
  const search = Object.hasOwn(command, "public_search");
  const expected = search ? [...fields, "public_search"] : fields;
  if (search) {
    if (controls?.live_public_search !== true) return false;
    let fixed;
    try { fixed = JSON.parse(command.arguments_json); }
    catch { return false; }
    if (publicSearchError(details.public_search, fixed) ||
        canonicalJson(details.public_search) !== canonicalJson(command.public_search)) return false;
  }
  return controls?.live_public_reads === true && controls.preview_public === true &&
    exactFields(command, ["action", "operation", ...expected]) &&
    exactFields(details, ["deployment", "operation", "raw_operation", "tool", ...expected]) &&
    details.operation === command.action && validTool(details.tool) &&
    validListedOperation(command.operation) && details.raw_operation === command.operation &&
    fields.every(key => text(command[key]) && details[key] === command[key]) &&
    validInventoryId(command.inventory_id) && endpointHost(command.url) && !slackAddress(command.url) &&
    sha256(command.definition_sha256) && [command.member, command.read_operation, command.resource, command.purpose].every(readId) &&
    ["16", "64"].includes(command.result_kib) && new TextEncoder().encode(command.arguments_json).length <= 16 * 1024;
}

const additionScope = ["member", "read_operation", "resource", "purpose"];

export function liveAccounts(controls) {
  if (controls?.live_account_reads !== true) return;
  const hosted = Array.isArray(controls.hosted) ? controls.hosted.filter(item => {
    if (!exactFields(item, ["hosted", "endpoint"]) || !endpointHost(item.endpoint) ||
        slackAddress(item.endpoint) || !exactFields(item.hosted, ["identity", "strategy", "library_digest"])) return false;
    const { identity, strategy, library_digest } = item.hosted;
    return exactFields(identity, ["publisher", "name", "version"]) && readId(identity.publisher) &&
      readId(identity.name) && visibleLine(identity.version) && readId(strategy) && sha256(library_digest);
  }) : [];
  return { hosted, slack: controls.live_slack_available === true };
}

function matchesAccountAddition(details, command, controls) {
  const services = liveAccounts(controls);
  if (!services || !exactFields(command, ["action", "binding_json", ...additionScope]) ||
      !additionScope.every(key => readId(command[key]) && details[key] === command[key]) ||
      details.operation !== command.action || !validTool(details.tool) || !readId(details.server) ||
      !(details.session === null || text(details.session)) || !text(command.binding_json) ||
      new TextEncoder().encode(command.binding_json).length > 16 * 1024) return false;
  let binding;
  try { binding = JSON.parse(command.binding_json); } catch { return false; }
  if (binding?.confirm !== "read" || !text(binding.account) || binding.account !== details.account) return false;
  const fields = ["deployment", "operation", ...additionScope, "tool", "server", "session",
    "account", "url", "raw_operation", "arguments_json"];
  if (binding.kind === "slack") {
    return services.slack && exactFields(details, [...fields, "slack"]) &&
      exactFields(binding.slack, ["app_id", "client_id", "callback_port", "browser_prompt"]) &&
      binding.slack.browser_prompt === true && canonicalJson(details.slack) === canonicalJson(binding.slack) &&
      details.url === slackEndpoint && details.raw_operation === slackOperation &&
      details.arguments_json === canonicalJson({ channel_id: binding.channel, limit: binding.limit });
  }
  if (!text(binding.operation) || details.raw_operation !== binding.operation ||
      !object(binding.public_arguments) || details.arguments_json !== canonicalJson(binding.public_arguments)) return false;
  if (binding.kind === "hosted") return exactFields(details, [...fields, "hosted"]) &&
    canonicalJson(details.hosted) === canonicalJson(binding.hosted) &&
    text(details.url) && details.url === hostedSource(services, binding.hosted)?.endpoint;
  return binding.kind === "oauth" && exactFields(details, fields) && endpointHost(binding.url) &&
    !slackAddress(binding.url) && details.url === binding.url;
}

// The host allocates the tool. No model-provided search text or previous
// package selection belongs to this read.
function matchesPackageScope(selected, command) {
  return exactFields(selected, ["selection_id", "tool", ...additionScope]) &&
    validInventoryId(selected.selection_id) && validTool(selected.tool) &&
    additionScope.every(key => readId(command[key]) && selected[key] === command[key]);
}

export function checkedPackageSelection(value, command) {
  if (command.action !== "begin_live_package" || !exactFields(command, ["action", ...additionScope]) ||
      !matchesPackageScope(value, command)) throw new Error("Could not verify the host’s package selection.");
  return value;
}

function matchesInstalledAddition(details, command, controls, selection) {
  const fields = [...additionScope, "selection_id", "receipt_sha256", "raw_operation", "arguments_json"];
  const { selected, installed } = selection ?? {};
  return controls?.live_installed_reads === true && exactFields(command, ["action", ...fields]) &&
    exactFields(details, ["deployment", "operation", "tool", "software", ...fields]) &&
    matchesPackageScope(selected, command) && selected.selection_id === command.selection_id &&
    details.tool === selected.tool && validInstallation(installed, selected.tool, controls.live_npm_packages === true) &&
    installed.receipt_sha256 === command.receipt_sha256 && installed.software.raw_operation === command.raw_operation &&
    canonicalJson(installed.software) === canonicalJson(details.software) && details.operation === command.action &&
    fields.every(key => text(command[key]) && details[key] === command[key]) &&
    new TextEncoder().encode(command.arguments_json).length <= 16 * 1024;
}

// Only the running host can mark a binding as a live addition. Check its
// source projection as well as the member and tool before offering removal.
export function retirementSource(row) {
  if (row?.can_retire !== true || row.server !== null || !row.complete || !row.gated || row.active.length ||
      !exactFields(row.target, ["kind", "name"]) || row.target.kind !== "tool" || row.target.name !== row.tool) return;
  if (row.installed_read) {
    if (!exactFields(row.installed_read, ["member", "operation", "resource", "purpose", "tool",
      "receipt_sha256", "raw_operation", "public_arguments"])) return;
    const { receipt_sha256, raw_operation, public_arguments } = row.installed_read;
    return { receipt_sha256, raw_operation, public_arguments };
  }
  const read = row.public_read;
  const fields = ["server", "url", "raw_operation", "public_arguments", "public_definition_sha256", "public_result_kib"];
  if (read && Object.hasOwn(read, "public_search")) {
    if (publicSearchError(read.public_search, read.public_arguments)) return;
    fields.push("public_search");
  }
  if (!exactFields(read, fields) ||
      read.server !== row.tool || !endpointHost(read.url) || !validListedOperation(read.raw_operation) ||
      !object(read.public_arguments) || !sha256(read.public_definition_sha256) || ![16, 64].includes(read.public_result_kib)) return;
  const { server, ...source } = read;
  return source;
}

function matchesRetirement(details, command, controls) {
  const row = configuredRead(controls, command.identity, command.tool);
  const source = retirementSource(row);
  return !!source && exactFields(command, ["action", "identity", "tool"]) &&
    exactFields(details, ["deployment", "operation", "tool", ...additionScope, "source", "row_sha256"]) &&
    details.operation === command.action && details.member === row.identity && details.tool === row.tool &&
    details.read_operation === row.operation && details.resource === row.resource && details.purpose === row.purpose &&
    sha256(details.row_sha256) && canonicalJson(details.source) === canonicalJson(source);
}

// Never label a host offer with a different operation or selection.
function matchesSelection(details, command, controls, selection) {
  if (command.action?.startsWith("studio_")) return matchesStudioReview(details, command, controls, selection);
  if (command.action === "retire_live_read") return matchesRetirement(details, command, controls);
  if (command.action === "add_account_read") return matchesAccountAddition(details, command, controls);
  if (command.action === "add_installed_read") return matchesInstalledAddition(details, command, controls, selection);
  if (command.action === "add_public_read") return matchesPublicAddition(details, command, controls);
  if (command.action === "review") {
    if (command.operation === "slack_history") return matchesSlackHistory(details, command, controls);
    return details.operation === command.operation && readScope(details.read) &&
      matchesAccessFields(details, command, controls) &&
      details.read.identity === command.identity && details.read.tool === command.tool &&
      matchesAccess(details, command, controls);
  }
  if (Object.hasOwn(command, "grant_window") || Object.hasOwn(details, "grant_window")) return false;
  if (command.action === "run_once" || command.action === "daily") {
    if (command.action === "daily" && !matchesSchedule(details, command)) return false;
    const studio = command.action === "daily" && studioControls(controls?.studio) && ["prototype", "improve"].includes(command.flow);
    if (studio ? details.studio !== true : Object.hasOwn(details, "studio")) return false;
    const selected = controls?.workflows[command.flow];
    return details.operation === command.action && details.flow === command.flow &&
      details.params_json === (command.params_json ?? "{}") && text(details.effective_params_json) &&
      workflow([command.flow, details]) && sameWorkflow(selected, details) && matchesSlackPage(details);
  }
  return command.action === "unschedule" && schedule(details) && details.id === command.id;
}

export function checkedReview(value, command, controls, selection) {
  if (command.action === "daily" && typeof value?.error === "string") {
    throw new Error("The host could not prepare this schedule. Check the time, time zone and workflow. Use up to 16 KiB of inputs. For JSON, enter an object with unique keys. Refresh to check existing schedules. Nothing was confirmed.");
  }
  if (command.action === "run_once" && typeof value?.error === "string") {
    throw new Error("The host could not prepare this run. Check the workflow and use up to 16 KiB of inputs. For JSON, enter an object with unique keys. Nothing was confirmed.");
  }
  if (!text(value?.review_id) || !text(value.summary) || !text(value.details?.deployment) ||
      !exactFields(value, ["review_id", "summary", "details"]) || !matchesSelection(value.details, command, controls, selection)) {
    throw new Error("The host did not provide a complete review for this selection. Nothing was confirmed.");
  }
  return value;
}

export function accessOperations(row) {
  if (!validReadOrigin(row)) return [];
  const { server, complete, gated, active } = row;
  const operations = [];
  if (complete && gated && active.length === 0 && (!row.live_account || row.account_phase === "authorized"))
    operations.push("grant");
  if (complete && active.length && validGrants(active)) {
    if (server && gated && active.length === 1) operations.push("respawn");
    operations.push("revoke");
  }
  const slack = slackAction(row);
  if (server && row.public_read == null && slack !== null) {
    if (canVerifyInputs(row)) operations.unshift("verify_inputs");
    operations.push("account");
    if (!slack || slack === "reload_slack") operations.push("login");
    operations.push("logout");
    if (slack && slack !== "unknown") operations.push(slack);
    if ((operations.includes("grant") || row.live_account) && row.account_phase !== "authorized") {
      const next = slack === "set_slack" ? slack
        : row.account_phase && operations.includes("login") ? "login" : "account";
      return [next, ...operations.filter(action => action !== next)];
    }
  }
  return operations;
}

function withInputs(command, format, inputs) {
  // Preserve raw JSON so the host can reject duplicate keys and read large
  // numbers without a lossy round trip through the browser.
  if (inputs.trim()) command.params_json = format === "json" ? inputs : JSON.stringify({ text: inputs });
  return command;
}

export function runOnceReview(flow, format, inputs) {
  return withInputs({ action: "run_once", flow }, format, inputs);
}

export function dailyReview({ flow, time, timezone, inputs, format = "json" }) {
  if (!flow || !/^([01]\d|2[0-3]):[0-5]\d$/.test(time) || !timezone) return null;
  return withInputs({ action: "daily", flow, time, timezone }, format, inputs);
}

// Offer only producer steps named in the reviewed team. A manual run ID
// selects older history, never an arbitrary writer, filename or HTML body.
export function publicationOptions({ publications, workflows }) {
  const options = [];
  for (const scope of publications) {
    for (const [flow, { steps }] of Object.entries(workflows)) {
      for (const { step, member } of steps) {
        if (member === scope.member && steps.some(next =>
          next.member !== member && next.receives_outputs_from.includes(step))) {
          options.push({ ...scope, flow, step });
        }
      }
    }
  }
  return options;
}

export function buildSelection(action, { member, resource, purpose, step, run_id }) {
  return { action, member, resource, purpose, step, run_id };
}

async function sourceDigest(html) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(html));
  return Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, "0")).join("");
}

const revisionFields = ["run_id", "step", "member", "resource", "purpose", "content_sha256"];

export function revisionCommand(selection, feedback) {
  if (!text(feedback) || new TextEncoder().encode(feedback).length > 4096 ||
      !text(selection?.flow) || !revisionFields.every(key => text(selection[key])) ||
      !sha256(selection.content_sha256)) return null;
  return { ...buildSelection("revise_build", selection), flow: selection.flow,
    content_sha256: selection.content_sha256, feedback };
}

// The destination retrieves the private file. No source text or arbitrary
// workflow inputs can be supplied by this form, including on confirmation.
export async function checkedRevisionReview(value, command, controls) {
  const invalid = new Error("The host review does not match this revision. Nothing was confirmed.");
  const details = value?.details;
  const fields = ["operation", "flow", "definition_digest", "steps", "all_steps_receive_parameters",
    "deployment", "record_sha256", "effective_params_json"];
  if (details && Object.hasOwn(details, "slack_page")) fields.push("slack_page");
  if (controls?.revise_build !== true || !exactFields(command, ["action", "flow", "feedback", ...revisionFields]) ||
      command.action !== "revise_build" || !revisionCommand(command, command.feedback) ||
      !controls.builds?.some(row => row.flow === command.flow && revisionFields.every(key => row[key] === command[key])) ||
      !publicationOptions(controls).some(row => row.flow === command.flow && row.step === command.step && sameScope(row, command)) ||
      !exactFields(value, ["review_id", "summary", "details"]) || !text(value.summary) || !text(value.review_id) ||
      !exactFields(details, fields) || !text(details.deployment) || !sha256(details.record_sha256) ||
      details.operation !== command.action ||
      details.flow !== command.flow || !workflow([command.flow, details]) ||
      !sameWorkflow(controls.workflows[command.flow], details) || !matchesSlackPage(details) ||
      !details.steps.every(step => exactFields(step, ["step", "member", "receives_outputs_from"])) ||
      !text(details.effective_params_json)) throw invalid;

  let inputs;
  try {
    inputs = JSON.parse(details.effective_params_json);
    // Reject duplicate fields, even when the last occurrence matches.
    if (tokens(details.effective_params_json) !== JSON.stringify(inputs)) throw invalid;
  } catch { throw invalid; }
  const revision = inputs?.private_revision;
  if (!exactFields(inputs, ["private_revision"]) ||
      !exactFields(revision, ["source_html", "feedback", ...revisionFields]) ||
      !revisionFields.every(key => revision[key] === command[key]) || revision.feedback !== command.feedback ||
      !text(revision.source_html) || await sourceDigest(revision.source_html) !== command.content_sha256) throw invalid;
  return value;
}

export async function checkedBuildReview(value, selection, controls, teamSha256) {
  const details = value?.details;
  const source = details?.workflow;
  const flow = controls.workflows[selection.flow];
  const invalid = new Error("The host review does not match this workflow build. Refresh before reviewing again.");
  if (!text(value?.summary) || !text(value.review_id) || details?.review_id !== value.review_id ||
      [selection, value, details].some(row => Object.hasOwn(row, "grant_window")) ||
      details.operation !== "build.publish" || !sameScope(selection, details.request) ||
      !text(details.deployment) || !sha256(teamSha256) || details.team_sha256 !== teamSha256 ||
      !text(details.local_file) || !text(details.html) || !sha256(details.content_sha256) ||
      (selection.content_sha256 && selection.content_sha256 !== details.content_sha256) ||
      source?.run_id !== selection.run_id || source.step !== selection.step || source.flow_id !== selection.flow ||
      !flow || source.definition_sha256 !== flow.definition_digest || !sha256(source.record_sha256) ||
      !flow.steps.some(step => step.step === selection.step && step.member === selection.member)) throw invalid;

  const reviewers = flow.steps.filter(step => step.member !== selection.member &&
    step.receives_outputs_from.includes(selection.step));
  if (!reviewers.length || !Array.isArray(source.responses) || source.responses.length !== reviewers.length ||
      !reviewers.every(({ member, step }) => source.responses.some(reply =>
        reply?.member === member && reply.step === step && text(reply.output)))) throw invalid;

  if (await sourceDigest(details.html) !== details.content_sha256) throw invalid;
  return value;
}
