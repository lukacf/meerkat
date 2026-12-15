import type { ConsoleAgent, ConsoleFrame } from "../types";
import type { CoordinationTrendInput } from "./coordination-trends";

type Bounds = Pick<CoordinationTrendInput, "fromMs" | "splitMs" | "untilMs">;

/** Keep Today on its existing, caller-visible live buffer and history.
 * A log key, sender, recipient or tool payload never establishes identity.
 * A loaded page may be capped or missing history, even after a refresh. */
export function trendFrames(
  identity: string, bounds: Bounds, agents: readonly ConsoleAgent[],
  live: readonly ConsoleFrame[], history: readonly ConsoleFrame[], shared: boolean,
) {
  if (!identity || identity === "_system" || shared) return null;
  const members = agents.filter(agent => (agent.identity || agent.member_id || agent.agent_id) === identity);
  if (members.length !== 1 || members[0].unobserved?.reason === "refresh_pending") return null;
  const frames: ConsoleFrame[] = [];
  let runtime: string | undefined;
  let previous = false;
  let current = false;
  for (const source of [live, history]) {
    for (const frame of source) {
      if (frame.identity !== identity || (frame.mobId && frame.mobId !== members[0].mob_id)) continue;
      const time = frame.timestampMs;
      if (time !== undefined && time >= bounds.untilMs) continue;
      // The transport has already mapped hosted members to their row keys.
      // Do not pool identically named agents from two runtimes.
      if (frame.runtimeKey) {
        if (runtime && frame.runtimeKey !== runtime) return null;
        runtime = frame.runtimeKey;
      }
      if (time !== undefined && time >= bounds.fromMs) {
        if (time < bounds.splitMs) previous = true;
        else current = true;
      }
      // Earlier starts can identify a later completion as the same call.
      frames.push(frame);
    }
  }
  return {
    frames,
    previousCoverage: previous ? "partial" : "unavailable",
    currentCoverage: current ? "partial" : "unavailable",
  } as const;
}
