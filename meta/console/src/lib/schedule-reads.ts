import type { ConsoleCommandRequest, ConsoleCommandResult, MetaConsoleTransport } from "./headless";
import { CONSOLE_SCHEDULE_COMMANDS } from "./schedules";

type Request = ConsoleCommandRequest;
const scheduleCommands = new Set<string>(Object.values(CONSOLE_SCHEDULE_COMMANDS));

/** One connection. Only routine pane reads opt in. The fresh target object
 * carries the visit locally without adding anything to the wire request. */
export function createScheduleReads(source: MetaConsoleTransport) {
  const visits = new WeakMap<Request["target"], string>();
  const pending = new Map<string, { roster: unknown; table: unknown; read: Promise<ConsoleCommandResult> }>();
  return {
    allow(target: Request["target"], visit: string) {
      visits.set(target, visit);
    },
    execute(input: Request, generation: number): Promise<ConsoleCommandResult> {
      const send = () => source.executeCommand!(input);
      if (!scheduleCommands.has(input.command)) return send();
      const visit = visits.get(input.target);
      const identity = input.params?.identity;
      // Writes, post-write reads, manual refreshes and detail panes always
      // issue their own commands. Retire earlier flights, including reads
      // started while a write was pending.
      if (!visit || input.command !== CONSOLE_SCHEDULE_COMMANDS.list || !input.automatic ||
          input.signal || input.about || input.launchDoor || typeof identity !== "string" ||
          Object.keys(input.params!).length !== 1) {
        pending.clear();
        return send().finally(() => pending.clear());
      }
      const mobs = source.mobAddressing;
      // Let the transport apply its normal refusal for unavailable or
      // ambiguous rows, even when an older request is still outstanding.
      if (mobs?.heldBack(identity) || mobs?.sharedKey(identity)) {
        pending.clear();
        return send();
      }
      const door = mobs?.door(identity);
      const key = JSON.stringify([generation, input.expectedCallerScope, visit, identity,
        mobs?.enabled, mobs?.table.launchMobId, door?.mobId, door?.identity]);
      const existing = pending.get(key);
      if (existing && existing.roster === mobs?.listedSource && existing.table === mobs?.table) return existing.read;
      const read = send().finally(() => {
        if (pending.get(key)?.read === read) pending.delete(key);
      });
      pending.set(key, { roster: mobs?.listedSource, table: mobs?.table, read });
      return read;
    },
  };
}
