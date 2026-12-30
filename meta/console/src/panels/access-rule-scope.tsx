import React from "react";
import {
  Button, Chip, agentDisplayName, type AgentDirectory,
} from "../../../packages/console-components/src/panel-kit";
import { RangePager, pageRange } from "../../../packages/console-components/src/panel-kit/page-controls";
import { accessActionLabel, isKnownAccessAction, toolNameShown } from "../lib/access-actions";
import type { ConsoleAccessRule } from "../types";
import { rulePermissions, ruleUnits } from "./access-model";

type Term = { text: string; title: string; mono?: boolean };

export function ruleTerms(rule: ConsoleAccessRule, directory: AgentDirectory) {
  const who: Term[] = [];
  const on: Term[] = [];
  for (const name of rule.groups ?? []) who.push({ text: name + " group", title: "Group " + name });
  for (const name of rule.subjects ?? []) who.push({ text: name === "*" ? "Anyone signed in" : name, title: name });
  for (const id of rule.agents ?? []) on.push({ text: id === "*" ? "Any agent" : agentDisplayName(id, directory), title: id });
  for (const role of rule.roles ?? []) on.push({ text: role + " role", title: "Role " + role });
  for (const [key, value] of Object.entries(rule.match_labels ?? {})) {
    const text = key + "=" + value;
    on.push({ text, title: "Label " + text, mono: true });
  }
  for (const mob of rule.mobs ?? []) on.push({
    text: mob === "*" ? "Every team" : mob + " team", title: mob === "*" ? "Every team" : "Team " + mob,
  });
  const what: Term[] = rulePermissions(rule).map(title => ({
    text: accessActionLabel(title), title, mono: !isKnownAccessAction(title),
  }));
  const tools: Term[] = ruleUnits(rule).map(toolNameShown).map(text => ({ text, title: text, mono: true }));
  return { who, what, on, tools };
}

function termText(term: Term) {
  return term.title === term.text ? term.text : term.text + " " + term.title;
}

/** Index only the terms shown on the card, including the names behind
 * collapsed lists. Build the text on the first search, never on tab open. */
export function ruleSearch(directory: AgentDirectory) {
  const cache = new WeakMap<ConsoleAccessRule, string>();
  return (rule: ConsoleAccessRule) => {
    let result = cache.get(rule);
    if (result === undefined) {
      const { who, what, on, tools } = ruleTerms(rule, directory);
      result = [
        rule.id, rule.description?.trim() || "Unnamed rule", rule.effect,
        who.length ? who.map(termText).join(" ") : "Everyone",
        what.length ? what.map(termText).join(" ") : "No actions",
        on.length ? on.map(termText).join(" ") : "All agents",
        tools.map(termText).join(" "),
      ].join(" ");
      cache.set(rule, result);
    }
    return result;
  };
}

const MAX_INLINE = 6;
export function hasLargeScope(rule: ConsoleAccessRule) {
  return (rule.subjects?.length ?? 0) + (rule.groups?.length ?? 0) > MAX_INLINE
    || (rule.agents?.length ?? 0) + (rule.roles?.length ?? 0) + (rule.mobs?.length ?? 0)
      + Object.keys(rule.match_labels ?? {}).length > MAX_INLINE
    || rule.actions.length > MAX_INLINE;
}

function chips(terms: readonly Term[]) {
  return (
    <span className="cc-chips">
      {terms.map(({ text, title, mono }, index) => <Chip key={index} mono={mono} title={title}>{text}</Chip>)}
    </span>
  );
}

/** A search for a particular worker should put that worker in the preview.
 * Never remove terms from the rule or present a partial list as complete. */
function preview(terms: readonly Term[], query: string) {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return terms.slice(0, 3);
  let best = 0;
  let hits: Term[] = [];
  for (const term of terms) {
    const value = termText(term).toLowerCase();
    let score = 0;
    for (const word of words) if (value.includes(word)) score++;
    if (score > best) {
      best = score;
      hits = [];
    }
    if (score && score === best && hits.length < 3) hits.push(term);
    if (best === words.length && hits.length === 3) break;
  }
  return hits.length ? hits : terms.slice(0, 3);
}

export function RuleScope({ terms, query, label }: {
  terms: readonly Term[]; query: string; label: string;
}) {
  const [page, setPage] = React.useState<number | null>(null);
  if (terms.length <= MAX_INLINE) return chips(terms);
  const range = pageRange(terms.length, 12, page ?? 0);
  const expanded = page !== null;
  const shown = expanded ? terms.slice(range.start, range.end) : preview(terms, query);
  return (
    <div className="access-scope">
      <div className="access-scope__controls">
        <Button size="sm" aria-expanded={expanded}
          aria-label={expanded ? "Collapse " + label : "Browse " + terms.length + " " + label}
          onClick={() => setPage(expanded ? null : 0)}>
          {expanded ? "Collapse" : "Browse all " + terms.length}
        </Button>
        {expanded ? <RangePager range={range} label={label} onChange={setPage} /> : null}
      </div>
      {chips(shown)}
    </div>
  );
}
