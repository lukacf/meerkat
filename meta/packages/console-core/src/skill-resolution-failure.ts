// The words for a `skill_resolution_failed` agent event: which skill did not
// load, and why. One reading for every place a console shows the event (the
// activity lists through the frame classifier, the transcript through the
// runtime event line), so they name the skill and the reason alike.
//
// The event carries an optional `skill_key` (`source_uuid`, `skill_name`) and
// a typed `reason` with a `reason_type` and that reason's own fields. The
// runtime sends no sentence of its own: the reason is the only owner of the
// cause, so the words are made here from its named fields. A reason this
// module does not know (a later runtime's) still names the skill, and gives
// the reason's name in plain words with its `message` when it has one.

export interface SkillResolutionFailureWords {
  /** The names of the skills the event is about: empty when it names none. */
  skills: string[];
  /** What happened, to follow an agent's name: "could not load the skill release-notes". */
  verb: string;
  /** Why, to follow the verb after a colon. Empty when the event gives no reason. */
  reason: string;
}

type Data = Record<string, unknown>;

function payloadRecord(value: unknown): Data | null {
  return value && typeof value === "object" && !Array.isArray(value) ? value as Data : null;
}

function payloadText(value: unknown): string {
  return typeof value === "string" ? value.trim() : "";
}

/** The parts of a skill key (`{ source_uuid, skill_name }`), or null. */
function skillKeyOf(value: unknown): { name: string; source: string } | null {
  const record = payloadRecord(value);
  if (!record) return null;
  const name = payloadText(record.skill_name);
  const source = payloadText(record.source_uuid);
  return name || source ? { name, source } : null;
}

/** `source/name`, as the runtime writes a skill key, from two loose fields. */
function pathOf(source: unknown, name: unknown): string {
  const parts = [payloadText(source), payloadText(name)].filter(Boolean);
  return parts.join("/");
}

/** "a", "a and b", "a, b and c". */
function listOf(names: string[]): string {
  if (names.length <= 1) return names[0] ?? "";
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

function skillNames(event: Data, reason: Data | null): string[] {
  // An agent without a skill engine fails every skill that was asked for.
  if (payloadText(reason?.reason_type) === "no_skill_engine" && Array.isArray(reason?.requested)) {
    const requested = reason.requested.map((key) => skillKeyOf(key)?.name ?? "").filter(Boolean);
    if (requested.length > 0) return [...new Set(requested)];
  }
  const named = skillKeyOf(event.skill_key)?.name
    || skillKeyOf(reason?.key)?.name
    || payloadText(reason?.skill_name)
    || payloadText(reason?.from_skill_name);
  return named ? [named] : [];
}

function reasonWords(event: Data, reason: Data | null): string {
  if (!reason) return "";
  const reasonType = payloadText(reason.reason_type);
  const message = payloadText(reason.message);
  const ownSource = skillKeyOf(event.skill_key)?.source ?? "";
  switch (reasonType) {
    case "not_found": {
      const source = skillKeyOf(reason.key)?.source || ownSource;
      return source ? `not found in source ${source}` : "not found";
    }
    case "capability_unavailable": {
      const capability = payloadText(reason.capability);
      return capability
        ? `it needs the capability ${capability}, which is not available`
        : "it needs a capability that is not available";
    }
    case "load":
      return message || "loading failed";
    case "parse":
      return message ? `its definition did not parse (${message})` : "its definition did not parse";
    case "source_uuid_collision": {
      const source = payloadText(reason.source_uuid);
      const prints = [payloadText(reason.existing_fingerprint), payloadText(reason.new_fingerprint)].filter(Boolean);
      return `${source ? `source ${source}` : "a source"} is registered with two different contents`
        + (prints.length === 2 ? ` (${prints[0]} and ${prints[1]})` : "");
    }
    case "source_uuid_mutation_without_lineage": {
      const from = payloadText(reason.existing_source_uuid);
      const to = payloadText(reason.mutated_source_uuid);
      return from && to
        ? `a source changed its id from ${from} to ${to} without a lineage record`
        : "a source changed its id without a lineage record";
    }
    case "missing_skill_remaps": {
      const id = payloadText(reason.event_id);
      const kind = payloadText(reason.event_kind);
      return `${id ? `lineage event ${id}${kind ? ` (${kind})` : ""}` : "a lineage event"} needs a remap entry for each skill`;
    }
    case "remap_without_lineage": {
      const from = pathOf(reason.from_source_uuid, reason.from_skill_name);
      const to = pathOf(reason.to_source_uuid, reason.to_skill_name);
      return from && to ? `a remap from ${from} to ${to} is not allowed by lineage` : "a remap is not allowed by lineage";
    }
    case "unknown_skill_alias": {
      const alias = payloadText(reason.alias);
      return alias ? `no skill is known by the alias ${alias}` : "no skill is known by that alias";
    }
    case "remap_cycle": {
      const source = payloadText(reason.source_uuid) || ownSource;
      return `its remaps form a cycle${source ? ` (source ${source})` : ""}`;
    }
    case "no_skill_engine":
      return "this agent was built without a skill engine";
    case "unknown":
      return message;
    default: {
      // A reason of a later runtime: its name in plain words, and its message.
      const words = reasonType.replace(/[._-]+/gu, " ").trim();
      return words && message ? `${words} (${message})` : words || message;
    }
  }
}

/** Which skill a `skill_resolution_failed` payload is about, and why. */
export function skillResolutionFailureWords(data: unknown): SkillResolutionFailureWords {
  const event = payloadRecord(data) ?? {};
  const reason = payloadRecord(event.reason);
  const skills = skillNames(event, reason);
  const verb = skills.length === 0
    ? "could not load a skill"
    : skills.length === 1
      ? `could not load the skill ${skills[0]}`
      : `could not load the skills ${listOf(skills)}`;
  return { skills, verb, reason: reasonWords(event, reason) };
}

/** The event as one line with no agent: "Could not load the skill release-notes: not found in source ...". */
export function skillResolutionFailureSentence(data: unknown): string {
  const { verb, reason } = skillResolutionFailureWords(data);
  const start = `${verb[0]!.toUpperCase()}${verb.slice(1)}`;
  const why = reason.replace(/[.\s]+$/u, "");
  return why ? `${start}: ${why}.` : `${start}.`;
}
