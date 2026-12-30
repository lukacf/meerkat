import { displayAgentGroup } from "../../lib/agent-buckets";
import { compareDisplayNames } from "../../../../packages/console-core/src/display-order";
import React from "react";
import type { ConsoleAgent } from "../../types";
import { historyHint } from "./history-coverage";
import type { HistoryBackfill } from "./use-history-backfill";
import { SearchPicker } from "../../../../packages/console-components/src/panel-kit/search-picker";

interface Props {
  agents?: readonly ConsoleAgent[];
  /** Agents in the data can outlive their roster entries. */
  identities: readonly string[];
  nameOf: (identity: string) => string;
  counts?: ReadonlyMap<string, number>;
  value: string;
  onChange: (identity: string) => void;
  mode: "timeline" | "logs";
  /** A paused list stays at the snapshot captured when the reader stopped it. */
  paused?: boolean;
  coverage?: HistoryBackfill["coverage"];
}

/** The activity store can hold both live members and departed agents. */
export function ActivityAgentPicker({ agents, counts, identities, nameOf, value, onChange, mode, paused, coverage }: Props) {
  const timeline = mode === "timeline";
  const choices = React.useCallback(() => {
    const roster = new Map<string, ConsoleAgent>();
    if (!paused) for (const agent of agents ?? []) {
      const key = (agent.identity || agent.member_id || "").trim();
      if (key && key !== "_system") roster.set(key, agent);
    }
    const keys = new Set([...identities, ...roster.keys()]);
    const sorted = [...keys].map(key => {
      const agent = roster.get(key);
      const label = nameOf(key);
      const group = displayAgentGroup(agent) || agent?.role?.trim() || "";
      return { key, label, group, count: counts?.get(key), search: [label, group, agent?.role, key].join(" ").toLowerCase() };
    }).sort((a, b) => compareDisplayNames(a.label, b.label) || compareDisplayNames(a.key, b.key));
    return sorted.map((choice, i) => ({
      ...choice,
      detail: [sorted[i - 1]?.label === choice.label || sorted[i + 1]?.label === choice.label ? choice.key : choice.group,
        historyHint(coverage?.states.get(choice.key))].filter(Boolean).join(" · "),
    }));
  }, [agents, counts, identities, nameOf, paused, coverage]);
  return (
    <SearchPicker
      noun="agent"
      label={timeline ? "Find agent on timeline" : "Filter logs by agent"}
      caption={value ? nameOf(value) : timeline ? "Find agent" : "All agents"}
      reset={{ key: "", label: timeline ? "Busiest first" : "All agents" }}
      choices={choices} value={value} onChange={onChange} searchIcon={timeline}
      className={timeline ? "today__find-agent" : `logs__agent cc-filter-chip${value ? " is-pressed" : ""}`}
      testId={timeline ? "timeline-agent-picker" : "logs-agent-filter"}
    />
  );
}
