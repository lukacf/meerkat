import { NumberedName } from "../../../../packages/console-components/src/panel-kit/numbered-name";
import React from "react";
import { Button, KitGlyph, Popover, SearchField, plural } from "../../../../packages/console-components/src/panel-kit";
import type { ConsoleAgent } from "../../types";
import { VirtualRows, type VirtualRowsApi } from "./use-virtual-rows";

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
}

const estimate = () => 44;

/** Search the whole roster, without mounting an option per worker on
 * every event. The popover owns its search and scroll while it is open. */
export function ActivityAgentPicker(props: Props) {
  const { mode, value, nameOf } = props;
  const [open, setOpen] = React.useState(false);
  const anchor = React.useRef<HTMLButtonElement>(null);
  const popupId = React.useId();
  const timeline = mode === "timeline";
  const label = timeline ? "Find agent on timeline" : "Filter logs by agent";
  const caption = value ? nameOf(value) : timeline ? "Find agent" : "All agents";
  return (
    <>
      <Button
        ref={anchor}
        variant={timeline ? "ghost" : "default"}
        size="sm"
        className={timeline ? "today__find-agent" : "logs__agent"}
        data-testid={timeline ? "timeline-agent-picker" : "logs-agent-filter"}
        aria-label={value ? `${label}, ${caption}` : label}
        title={value ? `${label} · ${caption}` : label}
        aria-expanded={open}
        aria-controls={open ? popupId : undefined}
        aria-haspopup="dialog"
        onClick={() => setOpen(current => !current)}
      >
        {timeline && <KitGlyph name="search" />}
        <span className="activity-agent__caption"><NumberedName>{caption}</NumberedName></span>
        {!timeline && <KitGlyph name="chevron" />}
      </Button>
      <Popover
        id={popupId} open={open} anchorRef={anchor} role="dialog" ariaLabel={label}
        onClose={() => setOpen(false)} width={330} className="activity-agent"
      >
        {open && <AgentChoices {...props} onChange={key => {
          props.onChange(key);
          setOpen(false);
          anchor.current?.focus({ preventScroll: true });
        }} />}
      </Popover>
    </>
  );
}

const byName = new Intl.Collator(undefined, { numeric: true });

function AgentChoices({ agents, counts, identities, nameOf, value, onChange, mode, paused }: Props) {
  const [query, setQuery] = React.useState("");
  const [highlighted, setHighlighted] = React.useState<string | null>(value);
  const listId = React.useId();
  const api = React.useRef<VirtualRowsApi>(null);
  const scroll = React.useRef<HTMLDivElement>(null);
  const options = React.useMemo(() => {
    const roster = new Map<string, ConsoleAgent>();
    if (!paused) for (const agent of agents ?? []) {
      const key = (agent.identity || agent.member_id || "").trim();
      if (key && key !== "_system") roster.set(key, agent);
    }
    const keys = new Set([...identities, ...roster.keys()]);
    const choices = [...keys].map(key => {
      const agent = roster.get(key);
      const label = nameOf(key);
      const group = agent?.group?.trim() || agent?.role?.trim() || "";
      return { key, label, group, search: [label, group, key].join(" ").toLowerCase() };
    }).sort((a, b) => byName.compare(a.label, b.label) || byName.compare(a.key, b.key));
    return choices.map((choice, i) => ({
      ...choice,
      detail: choices[i - 1]?.label === choice.label || choices[i + 1]?.label === choice.label ? choice.key : choice.group,
    }));
  }, [agents, identities, nameOf, paused]);
  const matches = React.useMemo(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return words.length
      ? options.filter(option => words.every(word => option.search.includes(word)))
      : [{ key: "", label: mode === "timeline" ? "Busiest first" : "All agents", detail: "" }, ...options];
  }, [mode, options, query]);
  const index = Math.max(0, matches.findIndex(option => option.key === highlighted));
  const choose = (position: number) => {
    const key = matches[position]?.key;
    if (key !== undefined) onChange(key);
  };
  React.useLayoutEffect(() => {
    api.current?.scrollToIndex(index, "center");
  }, [index, query]);
  const keyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229 || event.altKey || event.metaKey || event.ctrlKey) return;
    let next: number;
    switch (event.key) {
      case "ArrowUp": next = index - 1; break;
      case "ArrowDown": next = index + 1; break;
      case "PageUp": next = index - 5; break;
      case "PageDown": next = index + 5; break;
      case "Home": if (query) return; next = 0; break;
      case "End": if (query) return; next = matches.length - 1; break;
      case "Enter":
        event.preventDefault();
        if (!event.repeat) choose(index);
        return;
      default: return;
    }
    event.preventDefault();
    const target = Math.min(matches.length - 1, Math.max(0, next));
    setHighlighted(matches[target]?.key ?? null);
    if (target === index) api.current?.scrollToIndex(index, "center");
  };

  return (
    <>
      <SearchField
        label="Search agents" placeholder="Search by name, group or ID" autoComplete="off"
        value={query} onChange={text => { setQuery(text); setHighlighted(null); }}
        role="combobox" aria-autocomplete="list" aria-expanded={true}
        aria-controls={listId} aria-activedescendant={matches.length ? `${listId}-${index}` : undefined}
        onKeyDown={keyDown}
      />
      <div className="activity-agent__choices" id={listId} ref={scroll} role="listbox" aria-label="Agents">
        <VirtualRows items={matches} estimate={estimate} density="picker" scrollRef={scroll} apiRef={api} overscanPx={180}>
          {({ start, end, padTop, padBottom, measureRef }) => (
            <>
              <div aria-hidden="true" style={{ height: padTop }} />
              {matches.slice(start, end).map(({ label, key, detail }, i) => (
                <div
                  role="option" key={key} ref={measureRef(key)} id={`${listId}-${i + start}`}
                  aria-selected={value === key} aria-posinset={i + start + 1} aria-setsize={matches.length}
                  className={i + start === index ? "is-active" : undefined}
                  onMouseDown={event => event.preventDefault()} onClick={() => choose(i + start)}
                  title={key || undefined}
                >
                  <span>{label}{detail && <small>{detail}</small>}</span>
                  {counts?.has(key) && <small>{counts.get(key)?.toLocaleString()}</small>}
                  {value === key && <KitGlyph name="check" />}
                </div>
              ))}
              <div aria-hidden="true" style={{ height: padBottom }} />
            </>
          )}
        </VirtualRows>
      </div>
      <div role="status" className="activity-agent__count">
        {matches.length ? plural(query.trim() ? matches.length : options.length, "agent") : "No matching agents"}
      </div>
    </>
  );
}
