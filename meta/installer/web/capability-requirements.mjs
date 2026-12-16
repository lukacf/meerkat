import { identities } from "./state.mjs";

export const requirementGroups = [
  ["needs", "Required at startup"],
  ["may_request", "Optional requests for operator review"],
];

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
