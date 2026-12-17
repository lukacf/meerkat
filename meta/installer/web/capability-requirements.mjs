import { identities } from "./state.mjs";

export const requirementGroups = [
  ["needs", "Required at startup"],
  ["may_request", "Optional requests for operator review"],
];

// Use only the compiler's standalone projection. The caller guards its
// selection across validation. This file contains neither a deployable
// package nor evidence of installed or authorized tools.
export function compiledToolPlan(plan, validation) {
  const result = validation?.resolved?.requirements;
  if (validation?.valid !== true || result?.schema_version !== 1 ||
      result.project !== plan?.project?.slug || !/^[a-z][a-z0-9-]{1,39}$/.test(result.project) ||
      !Array.isArray(result.needs) || !Array.isArray(result.may_request) ||
      !(result.needs.length || result.may_request.length)) return null;
  return result;
}

export function saveToolPlan(requirements) {
  saveJson(JSON.stringify(requirements, null, 2) + "\n", `${requirements.project}.requirements.json`);
}

// A reviewed portable file is the compiler's exact UTF-8, including its
// final newline. Do not rebuild it from the browser's blueprint or preview.
export async function verifiedPortableTeam(plan, validation) {
  const source = validation?.portable_team, digest = validation?.portable_team_sha256;
  if (validation?.valid !== true || typeof source !== "string" || typeof digest !== "string" ||
      !/^[a-f0-9]{64}$/.test(digest)) return null;
  let team;
  try { team = JSON.parse(source); } catch { return null; }
  if (team?.schema_version !== 1 || team.requirements?.project !== plan.project.slug ||
      team.entrypoint !== plan.topology.entrypoint || typeof team.definition_toml !== "string" ||
      !team.definition_toml.trim() || !Array.isArray(team.roster) || !team.roster.length ||
      !globalThis.crypto?.subtle) return null;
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
