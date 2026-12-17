import type { ConsoleAgent } from "../types";

// A link can suggest a draft. Only the operator's ordinary chat submission
// can ask an agent to act. Keep model text and arbitrary arguments off the wire.
const prefix = "#meerkat-schedule=";
const cadences = new Set(["Every day", "Monday to Friday", "Every Monday", "Every Tuesday",
  "Every Wednesday", "Every Thursday", "Every Friday", "Every Saturday", "Every Sunday"]);

export interface ScheduleLink {
  mob: string;
  member: string;
  flow: string;
  cadence: string;
  time: string;
  zone: string;
}

export function parseScheduleLink(hash: string): ScheduleLink | null {
  if (hash.length > 2048 || !hash.startsWith(prefix)) return null;
  try {
    const { version, mob, member, flow, cadence, time, zone } = JSON.parse(decodeURIComponent(hash.slice(prefix.length)));
    const fields = { mob, member, flow, cadence, time, zone };
    // Require exactly the producer's v1 encoding, including field order. This
    // rejects repeated keys and unknown instructions before displaying a draft.
    if (version !== 1 || Object.values(fields).some(value => typeof value !== "string") ||
        hash !== prefix + encodeURIComponent(JSON.stringify({ version, ...fields })) ||
        !/^[a-z][a-z0-9-]{1,39}$/.test(mob) ||
        !/^[a-z][a-z0-9_-]{0,39}:([a-z][a-z0-9_-]{0,19}|[1-9][0-9]{0,19})$/.test(member) ||
        !/^[a-z][a-z0-9_-]{0,39}$/.test(flow) ||
        !cadences.has(cadence) || !/^([01]\d|2[0-3]):[0-5]\d$/.test(time) ||
        !/^[A-Za-z][A-Za-z0-9_+/-]{0,95}$/.test(zone)) return null;
    // The host may use a zone other than this browser's local zone.
    new Intl.DateTimeFormat("en", { timeZone: zone });
    return fields;
  } catch {
    return null;
  }
}

// Consume only the standalone loopback Console's initial schedule fragment.
// No listener, storage, network request or automatic send on navigation.
export function takeScheduleLink(baseUrl: string, page: Pick<Window, "location" | "history">): ScheduleLink | "invalid" | null {
  const { location, history } = page;
  if (!location.hash.startsWith(prefix) || location.origin !== baseUrl ||
      location.href !== baseUrl + "/console" + location.hash ||
      !/^http:\/\/127\.0\.0\.1:[1-9]\d{3,4}$/.test(baseUrl) || Number(location.port) < 1024) return null;
  const hash = location.hash;
  try {
    history.replaceState(history.state, "", "/console");
  } catch {
    return "invalid";
  }
  return parseScheduleLink(hash) ?? "invalid";
}

export function scheduleRecipient(link: ScheduleLink, mob: string | undefined, agents: readonly ConsoleAgent[]): ConsoleAgent | null {
  if (mob !== link.mob) return null;
  const matches = agents.filter(row => row.identity === link.member);
  const [agent] = matches;
  if (matches.length !== 1 || (agent.mob_id != null && agent.mob_id !== mob) ||
      agent.side_chat_of || agent.unobserved || agent.addressable === false ||
      agent.affordances?.addressable === false || agent.affordances?.can_send_message !== true ||
      agent.affordances?.can_manage_schedules === false ||
      !["active", "running"].includes(agent.state ?? "")) return null;
  return agent;
}

export function scheduleRequest({ mob, member, flow, cadence, time, zone }: ScheduleLink): string {
  return `As ${member}, schedule the installed flow ${flow} in mob ${mob}. ${cadence} at ${time} (${zone}), starting with the next occurrence. ` +
    "Skip overlaps, catch up only within five minutes and mark a missing target as misfired. " +
    "Check the flow and ask me for any missing inputs before scheduling. Keep existing approval requirements. " +
    "Use the native scheduler. Check existing schedules and their owners first. If one matches, report it without creating another. " +
    "If there is a conflict or an uncertain result, stop and check with me. " +
    "Read back the schedule ID, owner, target, timing, policies and next run. Report workflow results separately.";
}
