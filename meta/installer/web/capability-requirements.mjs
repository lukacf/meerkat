import { canonicalJson, identities } from "./state.mjs";

export const requirementGroups = [
  ["needs", "Required at startup"],
  ["may_request", "Optional requests for operator review"],
];

// Use only the compiler's standalone projection. The caller guards its
// selection across validation. This file contains neither a deployable
// package nor evidence of installed or authorized tools.
export function compiledToolPlan(plan, validation) {
  const result = validation?.resolved?.requirements;
  if (validation?.valid !== true || !matchesRequirements(plan, result) ||
      !(result.needs.length || result.may_request.length)) return null;
  return result;
}

export function saveToolPlan(requirements) {
  saveJson(JSON.stringify(requirements, null, 2) + "\n", `${requirements.project}.requirements.json`);
}

function isWriteRequest(row) {
  return row?.role === "service_connector" && typeof row.operation === "string" && operationName.test(row.operation) &&
    row.effect === "write" && row.review === "operator";
}

// This only exposes the review action. The compiler checks eligibility and
// emits read-only runtime profiles even for members proposing a write.
export function canReviewPortableTeam(plan) {
  if (!plan?.agent_classes?.length) return false;
  const writers = plan.agent_classes.filter(agent => agent.tools?.read_only !== true);
  if (!writers.length) return true;
  return writers.every(agent => agent.instances > 0) &&
    identities({ agent_classes: writers }).every(({ id }) =>
      plan.requirements?.[id]?.may_request?.some(isWriteRequest));
}

// The compiler flattens member declarations and sorts them independently of
// the editor. Match complete rows within each group, including the exact member.
function matchesRequirements(plan, declaration) {
  if (declaration?.schema_version !== 1 || declaration.project !== plan?.project?.slug ||
      !/^[a-z][a-z0-9-]{1,39}$/.test(declaration.project)) return false;
  const members = Object.entries(plan.requirements || {});
  const scopes = new Set();
  for (const [group] of requirementGroups) {
    const expected = new Set();
    for (const [member, entry] of members) {
      const rows = entry?.[group] ?? [];
      if (!Array.isArray(rows)) return false;
      for (const row of rows) {
        if (row?.role !== "service_connector" ||
            !["read", "write", "destructive", "device_actuation"].includes(row.effect) ||
            typeof row.resource !== "string" || !logicalName.test(row.resource) ||
            typeof row.purpose !== "string" || !logicalName.test(row.purpose) ||
            typeof row.operation !== "string" || !operationName.test(row.operation) ||
            (group === "may_request" ? row.review !== "operator" : "review" in row)) return false;
        const scope = JSON.stringify([member, row.operation, row.resource]);
        if (scopes.has(scope)) return false;
        scopes.add(scope);
        expected.add(canonicalJson({ ...row, member }));
      }
    }
    if (!Array.isArray(declaration[group]) ||
        !declaration[group].every(row => expected.delete(canonicalJson(row))) || expected.size) return false;
  }
  return true;
}

// Standalone tool plans can describe effects a portable host cannot run.
function matchesPortableRequirements(plan, team) {
  if (!matchesRequirements(plan, team.requirements)) return false;
  const { needs, may_request } = team.requirements;
  const roster = new Set(team.roster.map(row => row?.identity));
  if (![...needs, ...may_request].every(row => roster.has(row.member))) return false;
  if (needs.some(row => row.effect !== "read")) return false;
  const requests = may_request.filter(row => row.effect !== "read");
  if (team.schema_version === 1) return !requests.length;
  if (!requests.length || !requests.every(isWriteRequest) ||
      [...needs, ...may_request].some(row => row.operation === "build.publish" && row.effect === "read")) return false;
  const writes = requests.filter(row => row.operation !== "build.publish");
  if (!writes.length) return team.schema_version === 2;
  const writers = new Set(identities({ agent_classes: plan.agent_classes.filter(agent => agent.tools?.read_only !== true) })
    .map(({ id }) => id));
  return team.schema_version === 3 && writes.every(({ member }) => writers.has(member) &&
    plan.flows?.some(flow => flow.steps?.some(step => step.agent === member)));
}

// A reviewed portable file is the compiler's exact UTF-8, including its
// final newline. Do not rebuild it from the browser's blueprint or preview.
export async function verifiedPortableTeam(plan, validation) {
  const source = validation?.portable_team, digest = validation?.portable_team_sha256;
  if (validation?.valid !== true || typeof source !== "string" || typeof digest !== "string" ||
      !/^[a-f0-9]{64}$/.test(digest)) return null;
  let team;
  try { team = JSON.parse(source); } catch { return null; }
  if (team?.entrypoint !== plan.topology.entrypoint || typeof team.definition_toml !== "string" ||
      !team.definition_toml.trim() || !Array.isArray(team.roster) || !team.roster.length ||
      !matchesPortableRequirements(plan, team) || !globalThis.crypto?.subtle) return null;
  const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(source));
  if (Array.from(new Uint8Array(hash), byte => byte.toString(16).padStart(2, "0")).join("") !== digest) return null;
  return { portable_team: source, portable_team_sha256: digest };
}

export function savePortableTeam(plan, validation) {
  saveJson(validation.portable_team, `${plan.project.slug}.team.json`);
}

function saveJson(source, name) {
  const link = document.createElement("a");
  const blob = new Blob([source], { type: "application/json" });
  const url = URL.createObjectURL(blob);
  link.href = url;
  link.download = name;
  try { link.click(); }
  finally { setTimeout(() => URL.revokeObjectURL(url), 10000); }
}

// Count declarations per member. Neither a declaration nor a configured
// MCP server tells us which tools a running member can currently call.
export function connectionSummary(plan) {
  const connections = plan.connections.length;
  let declarations = 0;
  for (const member of Object.values(plan.requirements || {})) {
    for (const [group] of requirementGroups) declarations += member[group]?.length ?? 0;
  }
  const counts = [];
  if (declarations) counts.push(`${declarations} requirement${declarations === 1 ? "" : "s"}`);
  if (connections || !declarations)
    counts.push(`${connections} MCP connection${connections === 1 ? "" : "s"}`);
  return counts.join(" · ");
}

const logicalName = /^[a-z][a-z0-9_-]{0,79}$/;
const operationName = /^[a-z][a-z0-9_-]*(?:\.[a-z][a-z0-9_-]*)+$/;

// One form submission is one undo step, even when changing member or timing.
// Only the declaration changes. The host still verifies effect and access.
export function changeReadRequirement(plan, original, draft) {
  const requirements = structuredClone(plan.requirements || {});
  let position;
  if (original) {
    const { member, group, row } = original;
    position = plan.requirements?.[member]?.[group]?.indexOf(row);
    if (row.effect !== "read" || position === undefined || position < 0)
      throw new Error("Choose a current read requirement.");
    const entry = requirements[member];
    entry[group].splice(position, 1);
    if (draft?.member !== member && !entry.needs?.length && !entry.may_request?.length) delete requirements[member];
  }
  if (draft) {
    const { member, group, operation, resource, purpose } = draft;
    if (!identities(plan).some(({ id }) => id === member))
      throw new Error("Choose an existing member.");
    if (!requirementGroups.some(([key]) => key === group))
      throw new Error("Choose when the member needs this read.");
    if (operation.length > 192 || !operationName.test(operation))
      throw new Error("Use a dotted operation such as messages.history, up to 192 characters.");
    for (const [field, value] of [["Resource", resource], ["Purpose", purpose]]) {
      if (!logicalName.test(value))
        throw new Error(`${field} must start with a lowercase letter. Use up to 80 lowercase letters, numbers, hyphens or underscores.`);
    }
    for (const [id, entry] of Object.entries(requirements)) {
      for (const row of [...(entry.needs || []), ...(entry.may_request || [])]) {
        if (row.operation !== operation) continue;
        if (row.effect !== "read")
          throw new Error("This operation already has a different effect. Choose a read operation.");
        if (id === member && row.resource === resource)
          throw new Error("This member already has that operation and resource. Edit the existing requirement to change its timing.");
      }
    }
    const entry = requirements[member] ||= { needs: [], may_request: [] };
    const rows = entry[group] ||= [];
    if (rows.length >= 128) throw new Error("This member already has 128 requirements with this timing.");
    const sameList = original?.member === member && original.group === group;
    rows.splice(sameList ? position : rows.length, 0, {
      role: "service_connector", operation, effect: "read", resource, purpose,
      ...(group === "may_request" ? { review: "operator" } : {}),
    });
  }
  const next = { ...plan, requirements };
  if (!Object.keys(requirements).length) delete next.requirements;
  return next;
}
