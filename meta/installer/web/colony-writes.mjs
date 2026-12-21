import { endpointHost } from "./colony-services.mjs";

const scopeFields = ["member", "operation", "resource", "purpose"];
const sourceFields = ["identity", "tool"];
const connection = ["origin", "account_required"];
const routeFields = ["server", "tool", "raw_operation"];
const proposalFields = ["proposal_id", "request_id", "run_id", "step"];
const terminal = ["acknowledged", "refused", "uncertain", "rejected"];
const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
const exact = (row, fields) => object(row) && Object.keys(row).length === fields.length &&
  fields.every(field => Object.hasOwn(row, field));
const matches = (a, b, fields) => fields.every(key => a[key] === b[key]);
const hex = value => typeof value === "string" && /^[a-f0-9]{64}$/.test(value);
const uuid = value => typeof value === "string" && /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(value);
const bounded = (value, bytes) => typeof value === "string" && new TextEncoder().encode(value).length <= bytes;
const writeId = value => typeof value === "string" && /^[A-Za-z0-9][A-Za-z0-9._:/@-]{0,191}$/.test(value) &&
  !value.split("/").some(part => !part || part === "." || part === "..");
const ids = (row, fields) => fields.every(field => writeId(row[field]));
const key = (row, fields) => JSON.stringify(fields.map(field => row[field]));
export const scopeKey = row => key(row, scopeFields);
const validRoute = row => ids(row, routeFields) && /^connect_write_[a-f0-9]{32}$/.test(row.tool) &&
  /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/.test(row.raw_operation);
const validOrigin = row => typeof row.account_required === "boolean" &&
  !!endpointHost(row.origin) && new URL(row.origin).origin === row.origin;
const unique = (rows, key) => rows.length === new Set(rows.map(key)).size;
export const writeActions = ["add_write_route", "review_write", "reject_write"];

// Only host inventory can create an actionable proposal. A member's reply,
// a suggestion or an incomplete listing cannot supply a write destination.
export function writeControls(controls) {
  if (Object.hasOwn(controls, "write_error")) return null;
  const { write_scopes: scopes, write_sources: sources, write_routes: routes, write_proposals: proposals } = controls;
  if ([scopes, sources, routes, proposals].every(value => value === undefined)) return;
  if (![scopes, sources, routes, proposals].every(Array.isArray) ||
      !scopes.every(row => exact(row, scopeFields) && ids(row, scopeFields) && row.operation !== "build.publish" && row.operation.includes(".")) ||
      !unique(scopes, scopeKey) ||
      !sources.every(row => exact(row, [...sourceFields, ...connection]) && ids(row, sourceFields) && validOrigin(row)) ||
      !unique(sources, row => key(row, sourceFields))) return null;
  const declared = new Set(scopes.map(scopeKey));
  if (!routes.every(row => exact(row, [...scopeFields, ...connection, ...routeFields]) &&
      declared.has(scopeKey(row)) && validRoute(row) && validOrigin(row)) || !unique(routes, scopeKey)) return null;
  const configured = new Map(routes.map(row => [scopeKey(row), row]));
  if (!proposals.every(row => exact(row, [...scopeFields, ...proposalFields, "status"]) &&
      configured.has(scopeKey(row)) && hex(row.proposal_id) && hex(row.request_id) &&
      uuid(row.run_id) && writeId(row.step) && (row.status === "pending" || terminal.includes(row.status))) ||
      !unique(proposals, row => row.proposal_id) || !unique(proposals, row => row.request_id)) return null;
  return { scopes, sources, configured, proposals };
}

export function writeDomain(url, accountRequired = false) {
  const domain = endpointHost(url);
  if (/^[a-z0-9][a-z0-9.-]*$/.test(domain) && !/^[0-9.]+$/.test(domain) &&
      (accountRequired || domain.replace(/\.+$/, "") !== "mcp.slack.com")) return domain;
}

export function routeCommand(scope, source, raw_operation, confirm) {
  const { identity, tool, url, origin } = source;
  const domain = writeDomain(origin ?? url, source.account_required);
  if (!domain || confirm !== "inspect " + domain || !writeId(raw_operation) || !/^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/.test(raw_operation) ||
      (source.account_required && identity !== scope.member)) return;
  return { action: "add_write_route", ...scope, ...(url ? { url } : { identity, tool }), raw_operation, confirm };
}

function validCall(value, depth = 0) {
  if (typeof value === "number") return Number.isSafeInteger(value);
  if (value === null || typeof value !== "object") return true;
  return depth < 16 && !Object.hasOwn(value, "_meta") &&
    Object.values(value).every(item => validCall(item, depth + 1));
}

// Keep schema and arguments as the host's exact strings for review. The
// destination verifies the digest again on confirmation.
export function checkedWriteReview(offer, command, controls) {
  const invalid = new Error("Could not verify the write review. Refresh to check the destination and proposal.");
  const snapshot = writeControls(controls);
  const setup = command.action === "add_write_route";
  const details = offer?.details;
  const destination = details?.destination;
  const fields = ["deployment", "operation", "destination", "definition_sha256", "provider_description", "input_schema_json"];
  if (!snapshot || !writeActions.includes(command.action) || !exact(offer, ["review_id", "summary", "details"]) ||
      !uuid(offer.review_id) || offer.review_id[14] !== "4" || !/[89ab]/.test(offer.review_id[19]) || typeof offer.summary !== "string" ||
      !exact(details, [...fields, ...(setup ? ["source"] : [...proposalFields, "arguments_json", "session"])]) ||
      details.operation !== command.action || !details.deployment || typeof details.deployment !== "string" ||
      !exact(destination, ["project", ...scopeFields, ...routeFields, "url", "account"]) ||
      !ids(destination, ["project", ...scopeFields]) || !validRoute(destination) || !writeDomain(destination.url, destination.account !== null) ||
      !(destination.account === null || (typeof destination.account === "string" && /^[!-~]{1,255}$/.test(destination.account))) ||
      !hex(details.definition_sha256) || !bounded(details.provider_description, 4096) ||
      !bounded(details.input_schema_json, 16384)) throw invalid;
  const origin = new URL(destination.url).origin;
  const account = destination.account !== null;
  const route = snapshot.configured.get(scopeKey(destination));
  try {
    if (!object(JSON.parse(details.input_schema_json))) throw invalid;
    if (!setup) {
      if (!bounded(details.arguments_json, 16384)) throw invalid;
      const args = JSON.parse(details.arguments_json);
      if (!object(args) || !validCall(args)) throw invalid;
    }
  } catch { throw invalid; }
  if (setup) {
    const scope = snapshot.scopes.find(row => matches(row, destination, scopeFields));
    const direct = Object.hasOwn(command, "url");
    const source = direct ? { url: command.url } : snapshot.sources.find(row => matches(row, command, sourceFields));
    const keys = direct ? ["url"] : sourceFields;
    if (!scope || route || !source || !exact(command, ["action", ...scopeFields, ...keys, "raw_operation", "confirm"]) ||
        !matches(scope, command, scopeFields) || !exact(details.source, keys) || !matches(details.source, command, keys) ||
        destination.raw_operation !== command.raw_operation || !routeCommand(scope, source, command.raw_operation, command.confirm) ||
        (direct ? account || new URL(command.url).href !== new URL(destination.url).href : account !== source.account_required || origin !== source.origin))
      throw invalid;
  } else {
    const proposal = snapshot.proposals.find(row => row.proposal_id === command.proposal_id);
    if (!exact(command, ["action", "proposal_id"]) || !route || !matches(route, destination, routeFields) ||
        origin !== route.origin || account !== route.account_required || proposal?.status !== "pending" ||
        !matches(proposal, destination, scopeFields) || !matches(proposal, details, proposalFields) ||
        (command.action === "reject_write" ? details.session !== null : !uuid(details.session))) throw invalid;
  }
  return offer;
}

export function decisionSubmitted(row, last) {
  if (!last) return false;
  const sameRequest = last.request_id === row.request_id;
  const sameProposal = last.digest === row.proposal_id;
  if (sameRequest && sameProposal) return last.status !== "pending";
  return sameRequest || sameProposal;
}

export function recordedWrite(controls, last) {
  if (!last || !["unverified", "pending", "uncertain"].includes(last.status)) return last;
  const row = writeControls(controls)?.proposals.find(row =>
    row.request_id === last.request_id && row.proposal_id === last.digest);
  // A missing reply can precede a fresh review of the same pending proposal.
  // A recorded uncertain attempt may already have reached the service.
  if (!row || row.status === last.status || (last.status === "uncertain" && row.status === "pending")) return last;
  return { ...last, status: row.status };
}

export function writeReceipt(result, details) {
  const receipt = result?.write_receipt;
  if (!exact(receipt, ["request_id", "digest", "status"]) || receipt.request_id !== details.request_id ||
      receipt.digest !== details.proposal_id || !terminal.includes(receipt.status) ||
      (details.operation === "reject_write") !== (receipt.status === "rejected")) return null;
  return receipt;
}
