import React from "react";
import { ConfirmAction } from "./ConfirmAction";
import type {
  ConsoleAccessConfig,
  ConsoleAccessEditBase,
  ConsoleAccessSaveFailure,
  ConsoleAccessSaveResult,
  ConsoleAccessRule,
  ConsoleAccessStatus,
} from "../types";
import { accessSaveNotice, type AccessSaveEdit } from "../lib/errors";
import { AccessGroupCard, AdminList, ApproverList, MEMBER_PAGE_SIZE, describeGroup, rulesByGroup } from "./access-lists";
import { RuleScope, hasLargeScope, ruleSearch, ruleTerms } from "./access-rule-scope";
import { RangePager, pageRange } from "../../../packages/console-components/src/panel-kit/page-controls";
import { useRecordPages } from "./record-pages";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import { SearchPicker } from "../../../packages/console-components/src/panel-kit/search-picker";
import { TOOLS_ASSIGN_ACTION, TOOL_HAND_BACK_ACTION, accessActionLabel, isAccessActionPattern, toolNameShown, toolsAssignEntry, toolsAssignEntryTool } from "../lib/access-actions";
import {
  Button,
  DetailDrawer,
  DrawerLayout,
  DrawerSection,
  EmptyState,
  IconButton,
  KeyValueList,
  KitGlyph,
  Notice,
  PanelBody,
  PanelHeader,
  PanelSection,
  PanelShell,
  PanelTabs,
  SectionHeader,
  SelectField,
  StatusMark,
  StatusPill,
  TechnicalDetails,
  TechnicalId,
  cx,
  joinMeta,
  plural,
  standardPanelMenu,
  useAgentDirectory,
  usePanelDensity,
  useShowTechnicalIds,
  type SummaryFact,
  type Tone,
} from "../../../packages/console-components/src/panel-kit";
import {
  accessApprovers,
  actionPatternIsKnown,
  cellVerdict,
  checkSubject,
  effectiveRules,
  familiesFor,
  matrixRows,
  ruleApplies,
  ruleCoverage,
  ruleNamesToolsAssign,
  rulePermissions,
  ruleUnits,
  type AccessFamily,
  type AccessPrincipal,
  type ActionVerdict,
  type CellState,
} from "./access-model";

export interface AccessPreviewResult {
  allowed?: boolean;
  reason?: string | null;
  groups?: string[];
  is_admin?: boolean;
}

interface AccessPanelProps {
  status: ConsoleAccessStatus | null;
  config: ConsoleAccessConfig | null;
  error?: string | null;
  loading?: boolean;
  readOnly?: boolean;
  agents: { identity: string; label: string }[];
  onRefresh: () => void | boolean | Promise<void | boolean>;
  onSetEnabled: (enabled: boolean, base: ConsoleAccessEditBase) => ConsoleAccessSaveResult | Promise<ConsoleAccessSaveResult>;
  onSaveAdmins: (admins: string[], base: ConsoleAccessEditBase) => ConsoleAccessSaveResult | Promise<ConsoleAccessSaveResult>;
  onUpsertRule: (rule: ConsoleAccessRule, base: ConsoleAccessEditBase) => ConsoleAccessSaveResult | Promise<ConsoleAccessSaveResult>;
  onDeleteRule: (id: string, base: ConsoleAccessEditBase) => ConsoleAccessSaveResult | Promise<ConsoleAccessSaveResult>;
  onSaveGroup: (name: string, group: { description?: string; members: string[] }, base: ConsoleAccessEditBase) => ConsoleAccessSaveResult | Promise<ConsoleAccessSaveResult>;
  onDeleteGroup: (name: string, base: ConsoleAccessEditBase) => ConsoleAccessSaveResult | Promise<ConsoleAccessSaveResult>;
  /** Asks the owner what a person (an empty `subject`: someone not signed
   *  in) may do. */
  onPreview: (subject: string, action: string, identity?: string) => Promise<AccessPreviewResult | null>;
}

type Tab = "overview" | "groups" | "rules" | "preview";


export function parseListInput(raw: string): string[] {
  return raw
    .split(/[,\n]/)
    .map((token) => token.trim())
    .filter((token) => token.length > 0);
}

export function formatListInput(values: string[] | undefined): string {
  return (values || []).join(", ");
}

// A row per name makes a bulk edit easier to scan, select and paste.
function formatListDraft(values: string[] | undefined): string {
  return values && values.length > MEMBER_PAGE_SIZE ? values.join("\n") : formatListInput(values);
}

export function parseLabelSelectorInput(raw: string): Record<string, string> {
  const labels: Record<string, string> = {};
  for (const token of parseListInput(raw)) {
    const eq = token.indexOf("=");
    if (eq <= 0) continue;
    const key = token.slice(0, eq).trim();
    const value = token.slice(eq + 1).trim();
    if (key) labels[key] = value;
  }
  return labels;
}

export function formatLabelSelectorInput(labels: Record<string, string> | undefined): string {
  return Object.entries(labels || {})
    .map(([key, value]) => `${key}=${value}`)
    .join(", ");
}

export function summarizeRuleSubjects(rule: ConsoleAccessRule): string {
  const parts: string[] = [];
  if (rule.groups?.length) parts.push(`groups: ${rule.groups.join(", ")}`);
  if (rule.subjects?.length) parts.push(rule.subjects.join(", "));
  return parts.length > 0 ? parts.join(" · ") : "everyone";
}

export function summarizeRuleResources(rule: ConsoleAccessRule): string {
  const parts: string[] = [];
  if (rule.agents?.length) parts.push(`agents: ${rule.agents.join(", ")}`);
  if (rule.roles?.length) parts.push(`roles: ${rule.roles.join(", ")}`);
  const labels = formatLabelSelectorInput(rule.match_labels);
  if (labels) parts.push(`labels: ${labels}`);
  if (rule.mobs?.length) parts.push(rule.mobs.includes("*") ? "every team" : `teams: ${rule.mobs.join(", ")}`);
  return parts.length > 0 ? parts.join(" · ") : "all agents";
}

/** A rule's title: its description, or "Unnamed rule". The rule ID is
 * secondary: a muted line under the title. */
export function ruleTitle(rule: Pick<ConsoleAccessRule, "description">): string {
  return rule.description?.trim() || "Unnamed rule";
}

/** The delete confirmation: the rule by its description (or as unnamed),
 * with its ID only as the parenthetical that tells two rules apart. */
export function ruleDeleteConfirmText(rule: Pick<ConsoleAccessRule, "id" | "description">): string {
  const description = rule.description?.trim();
  const which = description ? `the rule "${description}" (ID ${rule.id})` : `this unnamed rule (ID ${rule.id})`;
  return `Delete ${which}? Access it grants (or denies) stops immediately.`;
}

interface RuleDraft {
  id: string;
  description: string;
  effect: "allow" | "deny";
  subjects: string;
  groups: string;
  /** The permissions and patterns the rule names. A tool is no entry here:
   * the tools are `units`, and the save writes each as an entry. */
  actions: string[];
  agents: string;
  roles: string;
  matchLabels: string;
  /** The mobs the stored rule lists. The editor shows them and saves them
   * as they are; a new rule lists none (the default mob's). */
  mobs: string[];
  /** The tools a rule for adding single tools is about, as typed. */
  units: string;
}

/** What a rule that is about adding single tools says of the tools it
 * lists, by its effect: an allow rule gives the tools it lists and no
 * other, so one that lists none gives no tool; a deny rule denies the
 * tools it lists, and every tool where it names the permission without a
 * tool (by name or by a pattern), whatever it lists beside it. A name is
 * written as it is stored ({@link toolNameShown}). */
export function ruleUnitsWords(rule: Pick<ConsoleAccessRule, "effect" | "actions">): string {
  const units = ruleUnits(rule).map(toolNameShown);
  if (rule.effect === "deny") {
    if (units.length === 0) return "Lists no tool: it denies adding every tool.";
    return ruleNamesToolsAssign(rule)
      ? `Denies adding every tool, not only ${units.join(", ")}: it also covers the permission without a tool.`
      : `Denies adding ${units.join(", ")}.`;
  }
  return units.length ? `Gives ${units.join(", ")} to add.` : "Lists no tool: it gives no tool to add.";
}

/** What the rule editor says where a save would write a tool entry
 * otherwise than the stored rule holds it. A stored entry with space
 * around the name names no tool, and the editor writes the name a person
 * sees in the list, so the saved rule gives (or denies) a tool the stored
 * one did not: the line says that before the save. A stored entry that
 * holds only space is not kept at all, and the line says that too. Null
 * where the save writes every stored name as it stands, or drops it
 * because the person took it out of the list. */
export function ruleUnitsRewrittenWords(stored: Pick<ConsoleAccessRule, "actions"> | undefined, saved: Pick<ConsoleAccessRule, "effect" | "actions">): string | null {
  if (!stored) return null;
  const padded = ruleUnits(stored).filter((name) => name !== name.trim());
  const written = ruleUnits(saved);
  const rewritten = padded.filter((name) => name.trim().length > 0 && written.includes(name.trim()));
  const dropped = padded.filter((name) => name.trim().length === 0);
  const said: string[] = [];
  if (rewritten.length) {
    const one = rewritten.length === 1;
    const then = saved.effect === "deny" ? `denies adding ${one ? "it" : "them"}` : `gives ${one ? "it" : "them"} to add`;
    said.push(`As stored, ${rewritten.map(toolNameShown).join(", ")} ${one ? "has space around the name and names" : "have space around the name and name"} no tool. A save writes ${[...new Set(rewritten.map((name) => name.trim()))].join(", ")} instead, so the rule then ${then}.`);
  }
  if (dropped.length) {
    said.push(`${dropped.length === 1 ? "A stored entry holds" : `${dropped.length} stored entries hold`} only space where the tool's name stands; a save does not keep ${dropped.length === 1 ? "it" : "them"}.`);
  }
  return said.length ? said.join(" ") : null;
}

/** What the rule editor says under the tools of such a rule. What else a
 * person needs to add a tool, and what a hand-back needs, is the note's
 * ({@link TOOL_HAND_BACK_NOTE}). */
export function ruleUnitsHint(effect: "allow" | "deny"): string {
  return effect === "deny"
    ? "Tool names, separated by commas. A deny rule that lists no tool denies adding every tool."
    : "Tool names, separated by commas. An allow rule gives only the tools it lists: with none listed it gives no tool.";
}

/** What the access screen says wherever it says which tools a rule gives:
 * a tool listed in an allow rule is not enough to add it. The person also
 * needs the permission a hand-back needs, on the agent; and a hand-back
 * needs only that. */
export const TOOL_HAND_BACK_NOTE = `Adding a tool needs the tool listed in an allow rule here and "${accessActionLabel(TOOL_HAND_BACK_ACTION)}" on the agent. Handing an added tool back needs only "${accessActionLabel(TOOL_HAND_BACK_ACTION)}", and no tool.`;

function emptyRuleDraft(): RuleDraft {
  return {
    id: "",
    description: "",
    effect: "allow",
    subjects: "",
    groups: "",
    actions: [],
    agents: "",
    roles: "",
    matchLabels: "",
    mobs: [],
    units: "",
  };
}

/** A stored rule as the editor holds it. The tools it lists are read from
 * its action entries into the one list a person edits, and the permission
 * they are of stands among the permissions once. A deny rule that names
 * the permission without a tool by its name denies every tool, whatever it
 * lists beside it: it is held as what it is, a deny that lists no tool, so
 * that a save changes nothing of what it denies. What a person types in
 * that list is read without the space around each name
 * ({@link parseListInput}); a stored name is read as it stands. So a
 * stored entry with space around its name, which names no tool, is saved
 * as the tool the person sees in the list: the editor's line of what the
 * rule would say as saved says so before the save. */
function draftFromRule(rule: ConsoleAccessRule): RuleDraft {
  const deniesEveryTool = rule.effect === "deny" && rule.actions.includes(TOOLS_ASSIGN_ACTION);
  return {
    id: rule.id,
    description: rule.description || "",
    effect: rule.effect === "deny" ? "deny" : "allow",
    subjects: formatListDraft(rule.subjects),
    groups: formatListDraft(rule.groups),
    actions: rulePermissions(rule),
    agents: formatListDraft(rule.agents),
    roles: formatListDraft(rule.roles),
    matchLabels: formatLabelSelectorInput(rule.match_labels),
    mobs: [...(rule.mobs ?? [])],
    units: deniesEveryTool ? "" : formatListDraft(ruleUnits(rule)),
  };
}

/** The action entries a draft saves. Each tool the person listed is an
 * entry of its own (`agent.tools.assign:<tool name>`, once), where the
 * permission stands among the draft's permissions (at the end where it
 * does not). A rule that lists tools does not also name the permission
 * without a tool: in an allow rule that entry gives nothing, and in a deny
 * rule it would deny every tool, not the ones listed. Where the person
 * chose the permission and listed no tool it is kept as it is. */
function draftActions(draft: Pick<RuleDraft, "actions" | "units">): string[] {
  const entries = [...new Set(parseListInput(draft.units))].map(toolsAssignEntry);
  const actions: string[] = [];
  let placed = entries.length === 0;
  for (const action of draft.actions) {
    // A tool is the list's to write, never an entry of the draft's own.
    if (toolsAssignEntryTool(action) !== null) continue;
    if (action === TOOLS_ASSIGN_ACTION && entries.length) {
      if (!placed) actions.push(...entries);
      placed = true;
      continue;
    }
    actions.push(action);
  }
  if (!placed) actions.push(...entries);
  return actions;
}

export function ruleFromDraft(draft: RuleDraft): ConsoleAccessRule {
  const rule: ConsoleAccessRule = {
    id: draft.id.trim(),
    effect: draft.effect,
    actions: draftActions(draft),
  };
  const description = draft.description.trim();
  if (description) rule.description = description;
  const subjects = parseListInput(draft.subjects);
  if (subjects.length) rule.subjects = subjects;
  const groups = parseListInput(draft.groups);
  if (groups.length) rule.groups = groups;
  const agents = parseListInput(draft.agents);
  if (agents.length) rule.agents = agents;
  const roles = parseListInput(draft.roles);
  if (roles.length) rule.roles = roles;
  const labels = parseLabelSelectorInput(draft.matchLabels);
  if (Object.keys(labels).length) rule.match_labels = labels;
  if (draft.mobs.length) rule.mobs = [...draft.mobs];
  return rule;
}

/** Whether `id`, as it would be saved (without the space around it), is the
 * ID of a rule in one of `lists`. The runtime compares rule IDs exactly. */
function ruleIdIsTaken(id: string, ...lists: (ConsoleAccessRule[] | undefined)[]): boolean {
  const saved = id.trim();
  return saved.length > 0 && lists.some((rules) => (rules ?? []).some((rule) => rule.id === saved));
}

export const __accessTest = {
  parseListInput,
  formatListInput,
  parseLabelSelectorInput,
  formatLabelSelectorInput,
  summarizeRuleSubjects,
  summarizeRuleResources,
  ruleFromDraft,
  draftFromRule,
  emptyRuleDraft,
  ruleTitle,
  ruleDeleteConfirmText,
  ruleUnitsWords,
  ruleUnitsHint,
  partialWords,
};

const TAB_LABELS: Record<Tab, string> = {
  overview: "Overview",
  groups: "Groups",
  rules: "Rules",
  preview: "Preview",
};

/** A labelled text input with an optional hint under it. */
function TextField({
  label,
  hint,
  value,
  onChange,
  placeholder,
  disabled,
  readOnly,
  testId,
  inputRef,
  multiline,
  wide,
}: {
  label: string;
  hint?: string;
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  disabled?: boolean;
  /** Shown and copyable but not editable (an existing rule's ID). */
  readOnly?: boolean;
  testId?: string;
  inputRef?: React.Ref<HTMLInputElement>;
  multiline?: boolean;
  /** Spans the whole form row (lists of subjects). */
  wide?: boolean;
}): React.JSX.Element {
  const id = React.useId();
  const hintId = `${id}-hint`;
  const control = {
    id, value, placeholder, disabled, readOnly,
    className: "cc-input",
    "data-testid": testId,
    "aria-describedby": hint ? hintId : undefined,
    onChange: (event: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => {
      if (!readOnly) onChange(event.target.value);
    },
  };
  return (
    <div className={cx("cc-field", "access-panel__field", wide && "access-panel__field--wide")}>
      <label htmlFor={id} className="cc-field__label">{label}</label>
      {multiline
        ? <textarea {...control} rows={2} spellCheck={false} autoCapitalize="off" />
        : <input {...control} ref={inputRef} />}
      {hint ? <span id={hintId} className="access-panel__hint">{hint}</span> : null}
    </div>
  );
}

/** How a rule sits among the others: an allow rule a deny rule takes
 * permissions from, or a deny rule that overrides allow rules. Nothing when
 * no rule overlaps it. */
function RuleCoverageLine({ rule, rules, catalog }: { rule: ConsoleAccessRule; rules: readonly ConsoleAccessRule[]; catalog: readonly string[] }): React.JSX.Element | null {
  const coverage = React.useMemo(() => ruleCoverage(rule, rules, catalog), [rule, rules, catalog]);
  const [page, setPage] = React.useState<number | null>(null);
  const related = coverage.deniedBy.length ? coverage.deniedBy : coverage.overrides;
  const range = pageRange(related.length, 6, page ?? 0);
  const names = (overlap: { rule: ConsoleAccessRule }) => `"${ruleTitle(overlap.rule)}"`;
  const actions = (list: readonly string[]) => {
    const words = list.slice(0, 3).map(accessActionLabel);
    return list.length > 3 ? `${words.join(", ")} and ${list.length - 3} more` : words.join(", ");
  };
  let tone: Tone;
  let text: string;
  if (related.length > 3) {
    const summary = coverage.shadowed ? "Grants nothing" : coverage.deniedBy.length ? "Partly overridden" : "Overrides";
    const label = coverage.deniedBy.length ? "deny rules" : "allow rules";
    return (
      <div className="access-scope access-panel__coverage-list" data-testid={`access-rule-coverage:${rule.id}`}>
        <div className="access-scope__controls">
          <StatusMark tone={coverage.deniedBy.length ? "warn" : "info"} />
          <span>{summary}</span>
          <Button size="sm" aria-expanded={page !== null} onClick={() => setPage(page === null ? 0 : null)}>
            {page === null ? related.length + " " + label : "Collapse"}
          </Button>
        </div>
        {page !== null ? (
          <>
            <RangePager range={range} label={label + " for " + rule.id} onChange={setPage} />
            <ul>{related.slice(range.start, range.end).map(overlap => (
              <li key={overlap.rule.id}>
                {ruleTitle(overlap.rule)}
                {overlap.actions.length > 3 ? (
                  <details>
                    <summary>{plural(overlap.actions.length, "permission")}</summary>
                    {overlap.actions.map(accessActionLabel).join(", ")}
                  </details>
                ) : " · " + actions(overlap.actions)}
              </li>
            ))}</ul>
          </>
        ) : null}
      </div>
    );
  }
  if (coverage.shadowed) {
    tone = "warn";
    text = `Shadowed by deny rule ${coverage.deniedBy.map(names).join(" and ")}: it grants nothing.`;
  } else if (coverage.deniedBy.length) {
    tone = "warn";
    text = coverage.deniedBy.map((overlap) => `${actions(overlap.actions)} denied by ${names(overlap)}`).join("; ");
    text = `Partly overridden: ${text}.`;
  } else if (coverage.overrides.length) {
    tone = "info";
    text = `Overrides ${coverage.overrides.map((overlap) => `${names(overlap)} for ${actions(overlap.actions)}`).join("; ")}.`;
  } else {
    return null;
  }
  return (
    <p className="access-panel__coverage" data-tone={tone} data-testid={`access-rule-coverage:${rule.id}`}>
      <StatusMark tone={tone} />
      <span>{text}</span>
    </p>
  );
}

/** A rule as a card: what it does in words, who it covers, what it allows
 * or denies and where, and how it overlaps the other rules. A rule without
 * a description is an "Unnamed rule"; the rule ID is always a muted
 * secondary line. */
function RuleCard({
  rule,
  rules,
  catalog,
  actions,
  query,
}: {
  rule: ConsoleAccessRule;
  query: string;
  rules: readonly ConsoleAccessRule[];
  catalog: readonly string[];
  actions?: React.ReactNode;
}): React.JSX.Element {
  const directory = useAgentDirectory();
  const deny = rule.effect === "deny";
  const description = rule.description?.trim() || "";
  const title = ruleTitle(rule);
  const terms = React.useMemo(() => ruleTerms(rule, directory), [rule, directory]);
  const permissions = terms.what.map(term => term.title);
  const scope = (key: keyof typeof terms, label: string, empty: string) => terms[key].length
    ? <RuleScope key={query} terms={terms[key]} label={label + " for " + rule.id} query={query} />
    : empty;
  const tools = terms.tools.length > 6 ? (
    <>
      {deny ? ruleNamesToolsAssign(rule) ? "Denies adding every tool. Also lists" : "Denies adding" : "Allows adding"}
      {scope("tools", "tools", "")}
    </>
  ) : ruleUnitsWords(rule);
  return (
    <div className="access-panel__rule" data-effect={deny ? "deny" : "allow"} data-testid={`access-rule:${rule.id}`}>
      <div className="access-panel__rule-head">
        <h3 className="access-panel__rule-title" title={description || `Rule ${rule.id}`}>{title}</h3>
        <StatusPill tone={deny ? "crit" : "ok"}>{deny ? "Deny" : "Allow"}</StatusPill>
      </div>
      <TechnicalId value={rule.id} label="Rule ID" copy={false} className="access-panel__rule-id" />
      <KeyValueList
        items={[
          { label: "Who", value: scope("who", "people and groups", "Everyone") },
          { label: "What", value: scope("what", "permissions", "No actions") },
          { label: "On", value: scope("on", "targets", "All agents") },
          // What the rule says of adding single tools, where it lists tools, or names that permission and the runtime
          // lists it. What else adding a tool needs is the row's hint.
          ...(terms.tools.length || (catalog.includes(TOOLS_ASSIGN_ACTION) && ruleNamesToolsAssign(rule))
            ? [{ label: "Tools", value: <div data-testid={`access-rule-units:${rule.id}`} title={TOOL_HAND_BACK_NOTE}>{tools}</div> }]
            : []),
        ]}
      />
      <RuleCoverageLine rule={rule} rules={rules} catalog={catalog} />
      <TechnicalDetails
        className="access-panel__rule-tech"
        items={[
          permissions.length ? { label: "Permission keys", value: permissions.join(", "), plain: true } : null,
        ]}
      />
      {actions ? <div className="access-panel__rule-actions">{actions}</div> : null}
    </div>
  );
}

const CELL_WORDS: Record<CellState, string> = {
  all: "allowed on every agent",
  some: "partly allowed",
  none: "not allowed",
  denied: "denied by a rule",
};

const CELL_TONE: Record<CellState, Tone> = { all: "ok", some: "ok", none: "neutral", denied: "crit" };

/** A matrix cell's mark: a filled circle (allowed on every agent), a half
 * filled circle (partly), a hollow circle (not allowed), a diamond (denied
 * by a rule). The words are in the cell's name and tooltip. */
function CellMark({ state }: { state: CellState }): React.JSX.Element {
  return (
    <svg className="access-matrix__mark" data-state={state} viewBox="0 0 14 14" width="14" height="14" aria-hidden="true" focusable="false">
      {state === "denied" ? (
        <path d="M7 1.6 12.4 7 7 12.4 1.6 7Z" />
      ) : state === "some" ? (
        <>
          <circle cx="7" cy="7" r="5" className="access-matrix__ring" />
          <path d="M7 2a5 5 0 0 0 0 10Z" />
        </>
      ) : (
        <circle cx="7" cy="7" r={state === "all" ? 5.5 : 5} />
      )}
    </svg>
  );
}

function actionWords(verdict: ActionVerdict): string {
  const rule = verdict.rule ? `"${ruleTitle(verdict.rule)}"` : "";
  switch (verdict.state) {
    case "all": return rule ? `On every agent, by ${rule}` : "Admins can do everything";
    case "some": {
      const except = verdict.except?.length ? `, except where ${verdict.except.map((deny) => `"${ruleTitle(deny)}"`).join(" and ")} denies it` : "";
      // Adding single tools: a rule gives the tools it lists, and no other; and the tool alone is not enough.
      if (verdict.units) return `Only the tools the rules list (${verdict.units.map(toolNameShown).join(", ")}), by ${rule}${except}; adding one also needs "${accessActionLabel(TOOL_HAND_BACK_ACTION)}" on the agent`;
      return `On some agents, by ${rule}${except}`;
    }
    case "denied": return `Denied by ${rule}`;
    default: return verdict.action === TOOLS_ASSIGN_ACTION ? "No rule lists a tool to add" : "No rule allows it";
  }
}

/** What a partly allowed cell says of its partial permissions: one that
 * holds on some agents only, and the one for adding single tools, which is
 * partial by the tools the rules list and not by the agents. */
export function partialWords(actions: readonly ActionVerdict[]): string {
  const partial = actions.filter((action) => action.state === "some");
  const someAgents = partial.some((action) => !action.units);
  const someTools = partial.some((action) => action.units);
  return `${someAgents ? ", some on some agents only" : ""}${someTools ? ", adding only the tools the rules list" : ""}`;
}

/** What the check of a cell says of adding single tools: the runtime is
 * asked about a permission and an agent, and this permission is about a
 * tool. A check that names no tool would be an answer about no tool, so
 * none is asked and nothing is called verified. */
export const TOOLS_ASSIGN_NOT_CHECKED = "Not checked per tool";
export const TOOLS_ASSIGN_NOT_CHECKED_WHY = "A check of this permission needs a tool, and this check names none. The line beside it is computed from the rules.";

/** Who can do what (spec B13): a row per admin, group, person a rule names
 * and everyone; a column per family of permissions; a mark per cell. One
 * tab stop: the arrow keys, Home and End move between cells, Enter or
 * Space checks the cell. */
interface CheckedCell {
  row: string;
  family: string;
}

function describePrincipal(row: AccessPrincipal) {
  return `${row.label} ${row.kind} ${row.groups.join(" ")}`;
}

const AccessMatrix = React.memo(function AccessMatrix({
  config,
  rows,
  families,
  selected,
  onCheck,
}: {
  config: ConsoleAccessConfig;
  rows: readonly AccessPrincipal[];
  families: readonly AccessFamily[];
  selected: string | null;
  onCheck: (cell: CheckedCell) => void;
}): React.JSX.Element {
  const rules = React.useMemo(() => effectiveRules(config.rules ?? []), [config.rules]);
  const { section, filters, matches, visible, range, query, goToPage } = useRecordPages(rows, describePrincipal, {
    size: 12, label: "people and groups", testId: "access-matrix-search", placeholder: "Name or group",
  });
  const cells = React.useMemo(() => visible.map(row => {
    const applicable = row.kind === "admins" ? [] : rules.filter(rule => ruleApplies(rule, row));
    return families.map(family => cellVerdict(applicable, row, family));
  }), [visible, rules, families]);
  const [focus, setFocus] = React.useState<[number, number]>([0, 0]);
  const activeRow = focus[0] >= range.start && focus[0] < range.end ? focus[0] : range.start;
  const activeColumn = Math.min(families.length - 1, focus[1]);
  const tableRef = React.useRef<HTMLTableElement | null>(null);
  const scroll = React.useRef<HTMLDivElement>(null);
  const pending = React.useRef(false);
  const noteId = React.useId();
  const groups = config.groups ?? {};
  React.useLayoutEffect(() => {
    if (scroll.current) scroll.current.scrollTop = 0;
  }, [range.start, query]);
  React.useLayoutEffect(() => {
    if (!pending.current) return;
    pending.current = false;
    const button = tableRef.current?.querySelector<HTMLButtonElement>('button[tabindex="0"]');
    button?.focus({ preventScroll: true });
    // Bring the column labels along if the whole matrix was scrolled
    // above or below the panel, then reveal the individual cell.
    scroll.current?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    button?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [focus, range.start]);
  const move = (row: number, column: number) => {
    const next = Math.min(matches.length - 1, Math.max(0, row));
    pending.current = true;
    goToPage(Math.floor(next / range.size));
    setFocus([next, Math.min(families.length - 1, Math.max(0, column))]);
  };
  const onKeyDown = (event: React.KeyboardEvent<HTMLButtonElement>, row: number, column: number) => {
    const steps: Record<string, [number, number]> = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] };
    if (event.key === "PageDown" || event.key === "PageUp") {
      event.preventDefault();
      move(row + (event.key === "PageUp" ? -range.size : range.size), column);
    } else if (event.key in steps) {
      event.preventDefault();
      move(row + steps[event.key][0], column + steps[event.key][1]);
    } else if (event.key === "Home") {
      event.preventDefault();
      move(event.ctrlKey || event.metaKey ? 0 : row, 0);
    } else if (event.key === "End") {
      event.preventDefault();
      move(event.ctrlKey || event.metaKey ? matches.length - 1 : row, families.length - 1);
    }
  };
  if (!families.length) {
    return <EmptyState inline title="This runtime lists no permissions to show." />;
  }
  return (
    <div className="access-matrix record-pages" data-testid="access-matrix" ref={section}>
      {filters}
      <div className="access-matrix__scroll" ref={scroll}>
        <table className="access-matrix__table" role="grid" aria-label="Who can do what"
          aria-rowcount={matches.length + 1} aria-describedby={noteId} ref={tableRef}>
          <caption className="cc-visually-hidden">Who can do what, computed from the rules. Each cell checks itself with the runtime.</caption>
          <thead>
            <tr aria-rowindex={1}>
              <th scope="col" className="access-matrix__corner">Who</th>
              {families.map((family, index) => (
                <th key={family.id} scope="col" className="access-matrix__family" data-active={index === activeColumn || undefined}
                  title={family.actions.map(accessActionLabel).join(", ")}>
                  {family.label}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {visible.map((row, index) => {
              const rowIndex = range.start + index;
              const members = row.kind === "group" ? (groups[row.groups[0]]?.members ?? []).length : null;
              const sub = row.kind === "admins" ? "can do everything"
                : row.kind === "everyone" ? "signed in or not"
                : row.kind === "group" ? plural(members ?? 0, "member")
                : row.groups.length > 1 ? plural(row.groups.length, "group")
                : row.groups.length ? `in ${row.groups[0]}` : "named in a rule";
              return (
                <tr key={row.id} data-row={row.id} aria-rowindex={rowIndex + 2}>
                  <th scope="row" className="access-matrix__who">
                    <span className="access-matrix__who-name" title={row.label}><NumberedName>{row.label}</NumberedName></span>
                    <span className="access-matrix__who-sub" title={row.kind === "person" ? row.groups.join(", ") : undefined}>{sub}</span>
                  </th>
                  {families.map((family, columnIndex) => {
                    const verdict = cells[index]![columnIndex]!;
                    const key = `${row.id}:${family.id}`;
                    const words = verdict.state === "some"
                      ? `${CELL_WORDS.some}: ${verdict.actions.filter((action) => action.state === "all" || action.state === "some").length} of ${verdict.actions.length} permissions${partialWords(verdict.actions)}`
                      : CELL_WORDS[verdict.state];
                    const label = `${row.kind === "group" ? `${row.label} group` : row.label}, ${family.label}: ${words}`;
                    return (
                      <td key={family.id} role="gridcell" className="access-matrix__cell" data-state={verdict.state} aria-selected={selected === key}>
                        <button
                          type="button"
                          className={cx("access-matrix__button", selected === key && "is-selected")}
                          data-cell={`${rowIndex}:${columnIndex}`}
                          data-testid={`access-matrix-cell:${row.id}:${family.id}`}
                          data-state={verdict.state}
                          aria-label={label}
                          title={label}
                          tabIndex={activeRow === rowIndex && activeColumn === columnIndex ? 0 : -1}
                          onFocus={() => {
                            if (focus[0] !== rowIndex || focus[1] !== columnIndex) setFocus([rowIndex, columnIndex]);
                          }}
                          onKeyDown={(event) => onKeyDown(event, rowIndex, columnIndex)}
                          onClick={() => onCheck({ row: row.id, family: family.id })}
                        >
                          <CellMark state={verdict.state} />
                        </button>
                      </td>
                    );
                  })}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      {!matches.length ? <EmptyState inline title="No matching people or groups" /> : null}
      <div className="access-matrix__foot">
        <span className="access-matrix__legend" aria-hidden="true">
          {(["all", "some", "none", "denied"] as CellState[]).map((state) => (
            <span key={state} className="access-matrix__legend-item">
              <CellMark state={state} />
              {state === "all" ? "allowed on every agent" : state === "some" ? "partly (some agents or permissions)" : state === "none" ? "not allowed" : "denied by a rule"}
            </span>
          ))}
        </span>
        <span id={noteId} className="access-matrix__note">Computed from the rules; click a cell to check it.</span>
      </div>
    </div>
  );
});

function AccessAgentField({ agents, value, onChange, testId, className }: {
  agents: AccessPanelProps["agents"];
  value: string;
  onChange: (value: string) => void;
  testId: string;
  className?: string;
}) {
  const agent = value ? agents.find(entry => entry.identity === value) : null;
  const missing = value && !agent;
  const any = "No specific agent";
  const caption = agent?.label || value || any;
  const field = cx("access-panel__field", className);
  return (
    <div className={cx("cc-field", field)}>
      {agents.length > 12 ? (
        <>
          <span className="cc-field__label">Agent</span>
          <SearchPicker noun="agent" label="Choose an agent" caption={caption} searchPlaceholder="Search by name or ID"
            testId={testId} className="access-panel__agent-choice"
            value={value} onChange={onChange} reset={{ key: "", label: any }}
            choices={() => agents.map(({ identity, label }) => ({
              key: identity, label: label || identity, detail: identity,
              search: (label + " " + identity).toLowerCase(),
            }))} />
        </>
      ) : (
        <SelectField label="Agent" testId={testId} value={value} onChange={onChange}
          options={[
            { value: "", label: any },
            ...(missing ? [{ value, label: value }] : []),
            ...agents.map(({ identity, label }) => ({ value: identity, label: label || identity })),
          ]} />
      )}
      {missing ? <span className="access-panel__hint" role="status">This agent is no longer listed. Choose another agent.</span> : null}
    </div>
  );
}

interface CheckAnswer {
  action: string;
  allowed?: boolean;
  reason?: string | null;
  error?: boolean;
  /** The runtime was not asked: a check of this permission needs a tool. */
  notChecked?: boolean;
}

/** The checked answer for one cell (spec B13): the cell's permissions as the
 * rules decide them, then the owner's own answer for each (`verified`), as a
 * person of that row on no agent or on the agent picked. */
function AccessCheckDrawer({
  row,
  family,
  config,
  policyKey,
  current,
  agents,
  onPreview,
  onClose,
}: {
  row: AccessPrincipal;
  family: AccessFamily;
  config: ConsoleAccessConfig;
  policyKey: string;
  current: boolean;
  agents: { identity: string; label: string }[];
  onPreview: AccessPanelProps["onPreview"];
  onClose: () => void;
}): React.JSX.Element {
  const rules = React.useMemo(() => effectiveRules(config.rules ?? []), [config.rules]);
  const verdict = cellVerdict(rules, row, family);
  const as = checkSubject(row, config);
  // A permission allowed on some agents only is checked on one of them.
  const firstNamedAgent = verdict.actions.find((action) => action.state === "some")?.rule?.agents?.find((agent) => agent !== "*") ?? "";
  const [identity, setIdentity] = React.useState(firstNamedAgent && agents.some((agent) => agent.identity === firstNamedAgent) ? firstNamedAgent : "");
  // The host can replace its callback on every chat update or resize.
  // Only a new check, policy or target calls the runtime. Never display a
  // previous result against different rules, even for one render.
  const preview = React.useRef(onPreview);
  React.useLayoutEffect(() => { preview.current = onPreview; }, [onPreview]);
  const listed = !identity || agents.some(agent => agent.identity === identity);
  const request = React.useMemo(() => {
    if (!as || !listed) return null;
    return { subject: as.subject ?? "", actions: family.actions, identity: identity || undefined };
  }, [policyKey, family.actions, as?.subject, listed, identity]); // eslint-disable-line react-hooks/exhaustive-deps
  const [response, setResponse] = React.useState<{ request: NonNullable<typeof request>; answers: CheckAnswer[] } | null>(null);
  const answers = current && response && response.request === request ? response.answers : null;
  const checking = Boolean(current && request && !answers);
  const last = React.useRef<typeof request>(null);
  const run = React.useCallback(async () => {
    if (!request || !current) return;
    last.current = request;
    setResponse(null);
    const results = await Promise.all(request.actions.map(async (action): Promise<CheckAnswer> => {
      // Adding single tools is about a tool, and this check names none.
      if (action === TOOLS_ASSIGN_ACTION) return { action, notChecked: true };
      try {
        const result = await preview.current(request.subject, action, request.identity);
        if (result?.allowed === true || result?.allowed === false) return { action, allowed: result.allowed, reason: result.reason };
        return { action, error: true };
      } catch {
        return { action, error: true };
      }
    }));
    if (last.current === request) setResponse({ request, answers: results });
  }, [request, current]);
  React.useEffect(() => {
    if (last.current !== request) void run();
  }, [request, run]);
  React.useEffect(() => () => { last.current = null; }, []);
  const computedAllows = (action: ActionVerdict) => (identity
    ? action.state === "all" || (action.state === "some" && Boolean(action.rule?.agents?.includes(identity) || action.rule?.agents?.includes("*")))
    : action.state === "all");
  const differs = answers?.some((answer, index) => answer.allowed !== undefined
    && verdict.actions[index]?.state !== "some" && answer.allowed !== computedAllows(verdict.actions[index]));
  const rowName = row.kind === "group" ? `${row.label} group` : row.label;
  return (
    <DetailDrawer
      className="access-check"
      testId="access-check"
      closeTestId="access-check-close"
      title={`${rowName} · ${family.label}`}
      subtitle="Computed from the rules, checked with the runtime"
      status={<StatusPill tone={CELL_TONE[verdict.state]}>{verdict.state === "some" ? "Partly allowed" : CELL_WORDS[verdict.state].replace(/^./, (c) => c.toUpperCase())}</StatusPill>}
      ariaLabel={`Check access: ${rowName}, ${family.label}`}
      onClose={onClose}
    >
      <DrawerSection
        label="Checked with the runtime"
        action={as ? (
          <Button size="sm" variant="ghost" data-testid="access-check-run"
            disabled={!current || !request} aria-disabled={checking || undefined}
            onClick={() => { if (!checking) void run(); }}>
            {checking ? "Checking" : "Check again"}
          </Button>
        ) : null}
      >
        {as ? (
          <>
            <p className="access-check__as">{as.note}</p>
            <AccessAgentField agents={agents} testId="access-check-agent" className="access-check__agent"
              value={identity} onChange={setIdentity} />
            {!current ? <Notice tone="locked">Checks wait until Console access has loaded.</Notice> : null}
            {differs ? (
              <Notice tone="warn" testId="access-check-differs">
                The runtime's answer differs from the rules shown here: roles, labels or an agent's lineage decide it.
              </Notice>
            ) : null}
          </>
        ) : (
          <EmptyState inline title="No one to check as" body="This group has no members yet, so there is no one to check its access as." />
        )}
      </DrawerSection>
      <DrawerSection label="Permissions" count={verdict.actions.length}>
        <ul className="access-check__list" data-testid="access-check-answers" aria-busy={checking}>
          {verdict.actions.map((action, index) => {
            const answer = answers?.[index];
            const tone: Tone = !answer || answer.notChecked ? "neutral" : answer.error ? "warn" : answer.allowed ? "ok" : "crit";
            return (
              <li
                key={action.action}
                className="access-check__item"
                data-state={action.state}
                data-testid={`access-check-answer:${action.action}`}
                data-allowed={answer?.allowed === undefined ? undefined : String(answer.allowed)}
                data-checked={answer?.notChecked ? "false" : undefined}
              >
                <CellMark state={action.state} />
                <span className="access-check__main">
                  <span className="access-check__action" title={action.action}>{accessActionLabel(action.action)}</span>
                  <span className="access-check__why">{actionWords(action)}</span>
                  {answer?.reason && !answer.error && answer.allowed !== computedAllows(action) ? (
                    <span className="access-check__why access-check__why--runtime">{`The runtime says: ${answer.reason}`}</span>
                  ) : null}
                </span>
                {as ? (
                  <span className="access-check__answer" data-tone={tone} title={answer?.notChecked ? TOOLS_ASSIGN_NOT_CHECKED_WHY : answer && !answer.error ? "Checked with the runtime just now" : undefined}>
                    {!answer ? (checking ? "Checking" : "Not checked")
                      : answer.notChecked ? TOOLS_ASSIGN_NOT_CHECKED
                      : answer.error ? "No answer"
                        : (
                          <>
                            <StatusMark tone={tone} />
                            {answer.allowed ? "Allowed" : "Denied"}
                            <span className="access-check__verified">
                              <KitGlyph name="check" />
                              verified
                            </span>
                          </>
                        )}
                  </span>
                ) : null}
              </li>
            );
          })}
        </ul>
        {as ? <p className="access-check__note">Observation only, not permission for a later action.</p> : null}
      </DrawerSection>
    </DetailDrawer>
  );
}

type AccessChange =
  | { kind: "disable" }
  | { kind: "group"; name: string }
  | { kind: "rule"; rule: ConsoleAccessRule };

function AccessConfirmation({ change, onConfirm, onCancel }: {
  change: AccessChange;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const title = change.kind === "disable" ? "Disable enforcement" : change.kind === "group" ? "Delete group" : "Delete rule";
  const description = change.kind === "disable"
    ? "Access rules will stop limiting what people can see and do in this console. Your rules will be kept."
    : change.kind === "group"
      ? `Delete the group "${change.name}" and its membership list? This keeps the individual accounts.`
      : ruleDeleteConfirmText(change.rule);
  return <ConfirmAction title={title} description={description} testId="access-confirm" onConfirm={onConfirm} onCancel={onCancel} />;
}

export function AccessPanel({
  status,
  config,
  error,
  loading = false,
  readOnly = false,
  agents,
  onRefresh,
  onSetEnabled,
  onSaveAdmins,
  onUpsertRule,
  onDeleteRule,
  onSaveGroup,
  onDeleteGroup,
  onPreview,
}: AccessPanelProps): React.JSX.Element {
  const [tab, setTab] = React.useState<Tab>("overview");
  const tabIds = React.useId();
  const [ruleDraft, setRuleDraft] = React.useState<RuleDraft | null>(null);
  // The rule an open editor replaces in place; null for a new rule.
  const [editingRuleId, setEditingRuleId] = React.useState<string | null>(null);
  const [adminsDraft, setAdminsDraft] = React.useState<string | null>(null);
  const [groupNameDraft, setGroupNameDraft] = React.useState("");
  const [groupMembersDraft, setGroupMembersDraft] = React.useState("");
  const [editingGroup, setEditingGroup] = React.useState<string | null>(null);
  const [previewSubject, setPreviewSubject] = React.useState("");
  const [previewAction, setPreviewAction] = React.useState("agent.view");
  const [previewIdentity, setPreviewIdentity] = React.useState("");
  const [previewFeedback, setPreviewFeedback] = React.useState<{
    scope: string; result?: AccessPreviewResult; error?: string;
  } | null>(null);
  const [checkId, setCheck] = React.useState<CheckedCell | null>(null);
  const workspace = React.useRef<HTMLDivElement>(null);
  const restoreCell = React.useRef(false);
  const closeCheck = () => {
    restoreCell.current = true;
    setCheck(null);
  };
  React.useLayoutEffect(() => {
    if (checkId || !restoreCell.current) return;
    restoreCell.current = false;
    const target = workspace.current?.querySelector<HTMLButtonElement>('button[data-cell][tabindex="0"]');
    target?.focus({ preventScroll: true });
    target?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [checkId]);
  const [density, setDensity] = usePanelDensity("access");
  const [showTechnicalIds, setShowTechnicalIds] = useShowTechnicalIds("access");
  const previewSubjectInput = React.useRef<HTMLInputElement>(null);
  const inspectFocusPending = React.useRef(false);
  const actionsLabelId = React.useId();

  const actions = status?.actions ?? [];
  const [saving, setSaving] = React.useState(false);
  const [confirmation, setConfirmation] = React.useState<{
    change: AccessChange;
    base: ConsoleAccessEditBase;
  } | null>(null);
  const [saveFailure, setSaveFailure] = React.useState<(ConsoleAccessSaveFailure & { edit: AccessSaveEdit }) | null>(null);
  const [adminsBase, setAdminsBase] = React.useState<ConsoleAccessEditBase | null>(null);
  const [ruleBase, setRuleBase] = React.useState<ConsoleAccessEditBase | null>(null);
  const [groupBase, setGroupBase] = React.useState<ConsoleAccessEditBase | null>(null);
  const [previewPending, setPreviewPending] = React.useState(false);
  const previewVersion = React.useRef(0);
  const mayView = status?.available === true && status.can_administer === true;
  const current = mayView && !loading && !error && Boolean(config);
  const actionCatalogKey = JSON.stringify(actions);
  // A refresh can change a person's memberships or the actions in a
  // family without changing the open cell's address. Resolve it afresh.
  const families = React.useMemo(() => familiesFor(actions), [actionCatalogKey]); // eslint-disable-line react-hooks/exhaustive-deps
  const rows = React.useMemo(() => mayView && config ? matrixRows(config) : [], [mayView, config]);
  const checkedRow = checkId && rows.find(row => row.id === checkId.row);
  const checkedFamily = checkId && families.find(family => family.id === checkId.family);
  const check = checkedRow && checkedFamily ? { row: checkedRow, family: checkedFamily } : null;
  if (checkId && !check && !loading) setCheck(null);
  const scope = JSON.stringify([status?.subject, status?.available, status?.can_administer]);
  const mutationScope = React.useRef(scope);
  mutationScope.current = scope;
  // Edits belong to the scope they were opened under. A changed scope
  // discards them in the render that shows it: an effect would discard them
  // one passive flush later, so the first commit under the new scope still
  // showed the old edit, and an edit opened against that commit was dropped.
  const [editScope, setEditScope] = React.useState(scope);
  if (editScope !== scope) {
    setEditScope(scope);
    setRuleDraft(null); setEditingRuleId(null); setAdminsDraft(null); setGroupNameDraft("");
    setGroupMembersDraft(""); setEditingGroup(null); setSaveFailure(null);
    setAdminsBase(null); setRuleBase(null); setGroupBase(null); setCheck(null);
  }
  // When the shown configuration was read: the moment a read lands.
  const [loadedAt, setLoadedAt] = React.useState<number | null>(null);
  React.useEffect(() => {
    if (!loading && !error && config && status) setLoadedAt(Date.now());
  }, [loading, error, config, status]);
  // Refresh hides the observation until current state is available. An
  // unchanged snapshot must not discard an answer racing that refresh.
  const policyKey = React.useMemo(() => JSON.stringify([scope, status?.owner_instance, status?.revision,
    status?.enabled, config, actionCatalogKey]),
    [scope, status?.owner_instance, status?.revision, status?.enabled, config, actionCatalogKey]);
  const agentListed = !previewIdentity || agents.some(agent => agent.identity === previewIdentity);
  const previewScope = policyKey + JSON.stringify([error, readOnly, previewSubject, previewAction, previewIdentity, agentListed]);
  const currentPreview = current && agentListed && previewFeedback?.scope === previewScope ? previewFeedback : null;
  const previewResult = currentPreview?.result;
  const previewError = currentPreview?.error;
  const latestPreviewScope = React.useRef(previewScope);
  latestPreviewScope.current = previewScope;
  React.useEffect(() => {
    previewVersion.current += 1;
    setPreviewFeedback(null);
    setPreviewPending(false);
  }, [previewScope]);
  React.useEffect(() => {
    setPreviewAction(value => actions.includes(value) ? value : (actions[0] ?? ""));
  }, [actionCatalogKey]);
  React.useEffect(() => () => { previewVersion.current += 1; }, []);
  React.useEffect(() => {
    if (tab === "preview" && inspectFocusPending.current) {
      previewSubjectInput.current?.focus();
      inspectFocusPending.current = false;
    }
  }, [tab]);
  const rules = config?.rules || [];
  const directory = useAgentDirectory();
  const describeRule = React.useMemo(() => ruleSearch(directory), [directory]);
  const groups = React.useMemo(() => Object.entries(config?.groups ?? {}), [config?.groups]);
  const byGroup = React.useMemo(() => rulesByGroup(config?.rules ?? []), [config?.rules]);
  const largeGroups = groups.length > 8 || groups.some(([, group]) => (group.members?.length ?? 0) > MEMBER_PAGE_SIZE);
  const admins = config?.admins || [];
  const approvers = React.useMemo(() => accessApprovers(config), [config]);
  const focusEditor = React.useRef<string | null>(null);
  React.useLayoutEffect(() => {
    const id = focusEditor.current;
    if (!id) return;
    focusEditor.current = null;
    const target = Array.from(workspace.current?.querySelectorAll<HTMLElement>("[data-testid]") ?? [])
      .find(node => node.dataset.testid === id) ?? workspace.current?.querySelector<HTMLElement>(".cc-search__input");
    target?.focus({ preventScroll: true });
    (target?.closest(".access-panel__editor") ?? target)?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  });
  const enabled = config?.enabled === true;
  const checked = status?.conditional_mutations === "checked_v1"
    && typeof status.owner_instance === "string" && status.owner_instance.length > 0
    && Number.isSafeInteger(status.revision) && status.revision! >= 0;
  const canReview = current && checked && !readOnly && !saving;
  // An invalid draft or an ordinary failure stays editable against its own
  // base; owner, revision and capability failures need an explicit review.
  const requiresReview = saveFailure !== null && saveFailure.kind !== "failed" && saveFailure.kind !== "invalid";
  const canEdit = canReview && !requiresReview;
  const groupList = useRecordPages(groups, describeGroup, {
    size: 8, label: "groups", testId: "access-groups-search", placeholder: "Group or member", searchable: largeGroups,
    action: canEdit && !groupBase && largeGroups ? (
      <Button variant="primary" data-testid="access-group-new" onClick={() => startGroupEdit(null)}>New group</Button>
    ) : null,
  });
  const ruleList = useRecordPages(rules, describeRule, {
    size: 12, label: "rules", testId: "access-rules-search", placeholder: "Search rules",
    searchable: rules.length <= 8 && rules.some(hasLargeScope),
    action: canEdit && !ruleDraft ? (
      <Button variant="primary" data-testid="access-rule-new" onClick={() => {
        focusEditor.current = "access-rule-id";
        setRuleBase(captureBase());
        setEditingRuleId(null);
        setRuleDraft({ ...emptyRuleDraft(), actions: actions.slice(0, 1) });
      }}>New rule</Button>
    ) : null,
  });
  // Do not rebase an open confirmation onto a change the operator never
  // reviewed. A refresh, permission change or new owner closes it.
  if (confirmation && (!canEdit || editScope !== scope || status?.revision !== confirmation.base.revision
    || status?.owner_instance !== confirmation.base.owner_instance)) {
    setConfirmation(null);
  }
  function ask(change: AccessChange) {
    const base = captureBase();
    if (base && canEdit) setConfirmation({ change, base });
  }
  function confirmChange() {
    if (!confirmation || !canEdit) return;
    const { change, base } = confirmation;
    setConfirmation(null);
    if (change.kind === "disable") void mutate("toggle", base, saved => onSetEnabled(false, saved));
    else if (change.kind === "group") void mutate("group-delete", base, saved => onDeleteGroup(change.name, saved));
    else void mutate("rule-delete", base, saved => onDeleteRule(change.rule.id, saved));
  }

  function captureBase(): ConsoleAccessEditBase | null {
    if (!canReview || !config) return null;
    return { owner_instance: status!.owner_instance!, revision: status!.revision!, config: structuredClone(config) };
  }
  async function mutate(edit: AccessSaveEdit, base: ConsoleAccessEditBase | null,
    action: (base: ConsoleAccessEditBase) => ConsoleAccessSaveResult | Promise<ConsoleAccessSaveResult>, done = () => {}) {
    if (!canEdit || !base) return;
    const requestedScope = scope;
    setSaving(true); setSaveFailure(null);
    try {
      const result = await action(base);
      if (requestedScope !== mutationScope.current) return;
      if (result && typeof result === "object") setSaveFailure({ ...result, edit });
      else if (result !== false) done();
    } catch {
      if (requestedScope === mutationScope.current) setSaveFailure({ kind: "failed", edit });
    } finally { setSaving(false); }
  }
  function reviewAndReapply() {
    const base = captureBase();
    if (!base || !saveFailure || !requiresReview) return;
    if (saveFailure.edit === "admins") setAdminsBase(base);
    if (saveFailure.edit === "rule") setRuleBase(base);
    if (saveFailure.edit === "group") setGroupBase(base);
    setSaveFailure(null);
  }

  function startGroupEdit(name: string | null, members?: string[]) {
    focusEditor.current = name === null ? "access-group-name" : "access-group-members";
    setGroupBase(captureBase());
    setEditingGroup(name);
    setGroupNameDraft(name ?? "");
    setGroupMembersDraft(formatListDraft(members));
  }

  function closeGroupEditor() {
    focusEditor.current = editingGroup ? `access-group-edit:${editingGroup}` : largeGroups ? "access-group-new" : "access-group-name";
    setEditingGroup(null);
    setGroupNameDraft("");
    setGroupMembersDraft("");
    setGroupBase(null);
  }

  function closeRuleEditor() {
    focusEditor.current = editingRuleId ? `access-rule-edit:${editingRuleId}` : "access-rule-new";
    setRuleDraft(null); setEditingRuleId(null); setRuleBase(null);
  }

  function inspectSubject(subject: string) {
    if (!current || saving) return;
    previewVersion.current += 1;
    setPreviewFeedback(null); setPreviewPending(false);
    setPreviewSubject(subject);
    inspectFocusPending.current = true;
    setTab("preview");
  }

  const newGroupName = groupNameDraft.trim();
  const groupNameTaken = editingGroup === null && !!newGroupName
    && [config, groupBase?.config].some(source => Object.prototype.hasOwnProperty.call(source?.groups ?? {}, newGroupName));
  function submitGroup() {
    const name = editingGroup ?? newGroupName;
    if (!name || groupNameTaken) return;
    void mutate("group", groupBase, base => onSaveGroup(name, {
      ...base.config.groups?.[name], members: parseListInput(groupMembersDraft),
    }, base), closeGroupEditor);
  }

  async function runPreview() {
    const subject = previewSubject.trim();
    if (!current || !subject || !agentListed || !actions.includes(previewAction) || previewPending) return;
    const version = ++previewVersion.current;
    const requestedScope = previewScope;
    setPreviewPending(true); setPreviewFeedback(null);
    try {
      const result = await onPreview(subject, previewAction, previewIdentity.trim() || undefined);
      if (version === previewVersion.current && requestedScope === latestPreviewScope.current) {
        if (result?.allowed === true || result?.allowed === false) setPreviewFeedback({ scope: requestedScope, result });
        else setPreviewFeedback({ scope: requestedScope, error: "Access preview unavailable. No decision was returned." });
      }
    } catch {
      if (version === previewVersion.current && requestedScope === latestPreviewScope.current) {
        setPreviewFeedback({ scope: requestedScope, error: "Access preview unavailable. Refresh and try again." });
      }
    } finally {
      if (version === previewVersion.current) setPreviewPending(false);
    }
  }

  const refreshButton = (
    <IconButton label="Refresh access" glyph="refresh" busy={loading} onClick={() => void onRefresh()} data-testid="access-refresh" />
  );
  const menu = {
    label: "More actions for Console access",
    triggerTestId: "access-menu",
    items: standardPanelMenu({
      density,
      onDensityChange: setDensity,
      showTechnicalIds,
      onShowTechnicalIdsChange: setShowTechnicalIds,
      getCopyData: mayView ? () => ({ status, config }) : undefined,
      onRefresh: () => void onRefresh(),
      refreshing: loading,
      testIdPrefix: "access",
    }),
  };

  if (!mayView) return (
    <PanelShell className="access-panel" testId="access-panel">
      <PanelHeader title="Console access" tools={refreshButton} menu={menu} />
      <PanelBody>
        {loading ? (
          <Notice tone="info" role="status">Loading Console access...</Notice>
        ) : status?.available === false ? (
          <EmptyState
            kind="unavailable"
            illustration="not-configured"
            role="status"
            title="Not available here"
            body="Console access administration is not available on this runtime."
          />
        ) : (
          <EmptyState
            kind="no-access"
            illustration="no-access"
            role="status"
            title="Administrators only"
            body="Current administrator access is required to view this configuration."
          />
        )}
      </PanelBody>
    </PanelShell>
  );

  const summary: SummaryFact[] = [];
  if (config) {
    summary.push({ key: "rules", text: plural(rules.length, "rule") });
    summary.push({ key: "groups", text: plural(groups.length, "group") });
  }
  summary.push({ key: "who", text: status?.subject ? `Signed in as ${status.subject}` : "Not signed in", announce: false, testId: "access-summary-who" });
  const isAdmin = status?.is_admin === true || Boolean(status?.subject && admins.includes(status.subject));
  summary.push({
    key: "standing",
    text: isAdmin ? "admin" : "you manage access through a rule",
    title: isAdmin ? "You are one of the admins" : "The admins do not include you; a rule lets you manage Console access",
    announce: false,
    testId: "access-summary-standing",
  });
  const reviewNeeded = requiresReview && canReview;
  const alertText = error || (saveFailure ? accessSaveNotice(saveFailure, saveFailure.edit) : null);
  const groupFormShown = canEdit || groupBase !== null;
  const groupAtTop = largeGroups || editingGroup !== null;
  // The rule the editor was opened on, as it is stored: what a save's tool entries are compared with.
  const ruleUnitsRewritten = ruleDraft !== null && editingRuleId !== null
    ? ruleUnitsRewrittenWords((ruleBase?.config.rules ?? rules).find((rule) => rule.id === editingRuleId), ruleFromDraft(ruleDraft))
    : null;

  const groupForm = (
    <section className="access-panel__editor" aria-label={editingGroup ? `Edit group ${editingGroup}` : "New group"}>
      <h3 className="access-panel__editor-title">{editingGroup ? "Edit group" : "New group"}</h3>
      {/* Member inspection keeps this tab's fieldset enabled, so a
          retained draft is disabled here until it can be saved. */}
      <div className="access-panel__form">
        <TextField
          label="Group name"
          testId="access-group-name"
          value={groupNameDraft}
          onChange={(value) => { if (!groupBase) setGroupBase(captureBase()); setGroupNameDraft(value); }}
          placeholder="ops"
          hint={groupNameTaken ? "This group already exists. Edit its members or choose another name." : undefined}
          disabled={!canEdit || editingGroup !== null}
        />
        <TextField
          label="Members"
          hint="Email addresses or service names, separated by commas. You can also use one per line."
          testId="access-group-members"
          multiline
          value={groupMembersDraft}
          onChange={(value) => { if (!groupBase) setGroupBase(captureBase()); setGroupMembersDraft(value); }}
          placeholder="alice@example.com, bob@example.com"
          disabled={!canEdit}
          wide
        />
      </div>
      <div className="access-panel__form-actions">
        <Button variant="primary" data-testid="access-group-save" onClick={submitGroup} disabled={!canEdit || !newGroupName || groupNameTaken}>
          {editingGroup ? "Save members" : "Create group"}
        </Button>
        {groupBase ? (
          <Button variant="ghost" onClick={closeGroupEditor} disabled={!canEdit}>
            Cancel
          </Button>
        ) : null}
      </div>
    </section>
  );

  // A rule saved with patterns ("*", "agent.*") or with permissions this
  // runtime no longer lists can be edited: each such entry shows as a
  // removable choice, and only an entry the runtime would refuse blocks Save.
  // A tool a rule lists is none of them: the draft holds the tools in their
  // own list, and the permission they are of among the permissions.
  const extraActions = ruleDraft ? ruleDraft.actions.filter((action) => !actions.includes(action)) : [];
  const unknownActions = extraActions.filter((action) => !actionPatternIsKnown(action, actions));
  // The draft without one of its permissions. The tools a person listed go
  // with the permission they are of: they are listed for it.
  const withoutAction = (draft: RuleDraft, action: string): RuleDraft => ({
    ...draft,
    actions: draft.actions.filter((candidate) => candidate !== action),
    ...(action === TOOLS_ASSIGN_ACTION ? { units: "" } : {}),
  });
  // A new rule never takes the ID of an existing rule. The runtime replaces
  // a rule whole under its ID, so that save would drop what this form does
  // not show: the teams the existing rule lists. The rules on screen count,
  // and so do the rules of the configuration the save is made against.
  const newRuleIdTaken = ruleDraft !== null && editingRuleId === null
    && ruleIdIsTaken(ruleDraft.id, rules, ruleBase?.config.rules);
  const ruleEditor = ruleDraft ? (
    <div className="access-panel__rule access-panel__rule--editor" data-testid="access-rule-editor">
      <h3 className="access-panel__editor-title">{editingRuleId !== null ? "Edit rule" : "New rule"}</h3>
      <SectionHeader as="h4" label="Rule" className="access-panel__form-head" />
      <div className="access-panel__form">
        <TextField
          label="Rule ID"
          testId="access-rule-id"
          value={ruleDraft.id}
          // An existing rule keeps its ID: saving under a new ID would add a
          // second rule and leave this one in force.
          readOnly={editingRuleId !== null}
          hint={editingRuleId !== null ? "An existing rule keeps its ID. To rename it, create a new rule and delete this one." : undefined}
          onChange={(value) => setRuleDraft({ ...ruleDraft, id: value })}
          placeholder="ops-view-all"
        />
        <TextField
          label="Description"
          testId="access-rule-description"
          value={ruleDraft.description}
          onChange={(value) => setRuleDraft({ ...ruleDraft, description: value })}
          placeholder="Ops can see every agent"
        />
        <SelectField
          label="Effect"
          className="access-panel__field"
          testId="access-rule-effect"
          value={ruleDraft.effect}
          onChange={(value) => setRuleDraft({ ...ruleDraft, effect: value === "deny" ? "deny" : "allow" })}
          options={[{ value: "allow", label: "Allow" }, { value: "deny", label: "Deny" }]}
        />
      </div>
      {newRuleIdTaken ? (
        <p className="access-panel__form-note access-panel__form-note--warn" data-testid="access-rule-id-taken">
          {`The ID "${ruleDraft.id.trim()}" is the ID of an existing rule. A new rule needs an ID of its own; to change that rule, edit it.`}
        </p>
      ) : null}
      <SectionHeader as="h4" label="Who" className="access-panel__form-head" />
      <div className="access-panel__form">
        <TextField
          label="Groups"
          hint="Separated by commas."
          testId="access-rule-groups"
          multiline
          value={ruleDraft.groups}
          onChange={(value) => setRuleDraft({ ...ruleDraft, groups: value })}
          placeholder="ops"
        />
        <TextField
          label="People and services"
          hint="Email addresses or service names, separated by commas."
          multiline
          value={ruleDraft.subjects}
          onChange={(value) => setRuleDraft({ ...ruleDraft, subjects: value })}
          placeholder="alice@example.com"
        />
      </div>
      <p className="access-panel__form-note">With no groups and no people or services, the rule covers everyone.</p>
      <SectionHeader as="h4" id={actionsLabelId} label="What" className="access-panel__form-head" />
      <div className="access-panel__actions" role="group" aria-labelledby={actionsLabelId}>
        {extraActions.map((action) => {
          const unknown = !actionPatternIsKnown(action, actions);
          return (
            <button
              key={action}
              type="button"
              className={cx("access-panel__action", "is-active", "access-panel__action--extra", unknown && "is-unknown")}
              aria-pressed={true}
              aria-label={`Remove ${accessActionLabel(action)}`}
              data-selected="true"
              data-testid={`access-rule-action:${action}`}
              title={unknown ? `${action}: this runtime does not list it` : action}
              onClick={() => setRuleDraft(withoutAction(ruleDraft, action))}
            >
              {unknown ? <StatusMark tone="warn" /> : null}
              {isAccessActionPattern(action) || !unknown ? accessActionLabel(action) : action}
              <KitGlyph name="close" className="access-panel__action-remove" />
            </button>
          );
        })}
        {actions.map((action) => {
          const selected = ruleDraft.actions.includes(action);
          return (
            <button
              key={action}
              type="button"
              className={cx("access-panel__action", selected && "is-active")}
              aria-pressed={selected}
              data-selected={selected ? "true" : "false"}
              data-testid={`access-rule-action:${action}`}
              title={action}
              onClick={() =>
                setRuleDraft(selected ? withoutAction(ruleDraft, action) : { ...ruleDraft, actions: [...ruleDraft.actions, action] })
              }
            >
              {selected ? <KitGlyph name="check" className="access-panel__action-mark" /> : null}
              {accessActionLabel(action)}
            </button>
          );
        })}
      </div>
      {unknownActions.length ? (
        <p className="access-panel__form-note access-panel__form-note--warn" data-testid="access-rule-unknown-actions">
          {`This runtime does not list ${unknownActions.join(", ")}. Remove ${unknownActions.length === 1 ? "it" : "them"} to save the rule.`}
        </p>
      ) : null}
      <SectionHeader as="h4" label="On" className="access-panel__form-head" />
      <div className="access-panel__form">
        <TextField
          label="Agents"
          hint="Agent identities, separated by commas."
          testId="access-rule-agents"
          multiline
          value={ruleDraft.agents}
          onChange={(value) => setRuleDraft({ ...ruleDraft, agents: value })}
          placeholder={agents.slice(0, 2).map((agent) => agent.identity).join(", ") || "ops-lead"}
        />
        <TextField
          label="Roles"
          hint="Separated by commas."
          multiline
          value={ruleDraft.roles}
          onChange={(value) => setRuleDraft({ ...ruleDraft, roles: value })}
          placeholder="analyst"
        />
        <TextField
          label="Labels"
          hint="key=value pairs, separated by commas."
          multiline
          value={ruleDraft.matchLabels}
          onChange={(value) => setRuleDraft({ ...ruleDraft, matchLabels: value })}
          placeholder="org=payments"
        />
      </div>
      <p className="access-panel__form-note">Leave agents, roles and labels empty to cover every agent.</p>
      {(actions.includes(TOOLS_ASSIGN_ACTION) && ruleNamesToolsAssign(ruleDraft)) || ruleDraft.units.trim() ? (
        <>
          <SectionHeader as="h4" label="Tools" className="access-panel__form-head" />
          <div className="access-panel__form">
            <TextField
              label={`Tools for "${accessActionLabel(TOOLS_ASSIGN_ACTION)}"`}
              hint={ruleUnitsHint(ruleDraft.effect)}
              testId="access-rule-units"
              multiline
              value={ruleDraft.units}
              onChange={(value) => setRuleDraft({ ...ruleDraft, units: value })}
              placeholder="web_search, read_file"
              wide
            />
          </div>
          {/* What the rule would say of tools as it would be saved, then what else adding a tool needs. */}
          <p className="access-panel__form-note" data-testid="access-rule-units-says">
            {`${ruleUnitsWords(ruleFromDraft(ruleDraft))} ${TOOL_HAND_BACK_NOTE}`}
          </p>
          {/* Where the save would write a tool entry otherwise than it is stored: said before the save. */}
          {ruleUnitsRewritten ? (
            <p className="access-panel__form-note" role="status" data-testid="access-rule-units-rewritten">{ruleUnitsRewritten}</p>
          ) : null}
        </>
      ) : null}
      {ruleDraft.mobs.length ? (
        <p className="access-panel__form-note" data-testid="access-rule-mobs">
          {`Teams: ${ruleDraft.mobs.map((mob) => (mob === "*" ? "every team" : mob)).join(", ")}. This rule keeps the teams it lists; they are set in the access file, not here.`}
        </p>
      ) : null}
      <div className="access-panel__form-actions">
        <Button
          variant="primary"
          data-testid="access-rule-save"
          disabled={!canEdit || !ruleDraft.id.trim() || newRuleIdTaken || ruleDraft.actions.length === 0 || unknownActions.length > 0}
          onClick={() => {
            void mutate("rule", ruleBase, base => onUpsertRule(ruleFromDraft(ruleDraft), base), closeRuleEditor);
          }}
        >
          Save rule
        </Button>
        <Button variant="ghost" onClick={closeRuleEditor}>Cancel</Button>
      </div>
    </div>
  ) : null;

  const tabBody = (
    <PanelBody key={tab} tabPanel={{ idBase: tabIds, tab }} className="access-panel__body">
      <p className="access-panel__intro">
        Manage who can see and do what in this console and the runtime behind it. These rules do not give anyone access to agents' tools, data sources or connected accounts.
      </p>
      {tab === "overview" ? (
        <PanelSection
          label="Enforcement"
          padded
          action={canEdit ? (
            <Button
              data-testid="access-toggle-enabled"
              onClick={() => enabled ? ask({ kind: "disable" }) : void mutate("toggle", captureBase(), base => onSetEnabled(true, base))}
            >
              {enabled ? "Disable enforcement" : "Enable enforcement"}
            </Button>
          ) : null}
        >
          <p className="access-panel__text">
            {enabled
              ? "Deny by default: everyone using this console sees and does only what a rule allows. Admins can do everything."
              : "Access control is set up but not enforced. Turning it on needs at least one admin."}
          </p>
        </PanelSection>
      ) : null}
      {/* The matrix reads the rules and checks with the owner, which a
          read-only or refreshing session may do too: it stays outside the
          edit fieldset. */}
      {tab === "overview" && config ? (
        <PanelSection label="Who can do what" testId="access-matrix-section">
          <AccessMatrix
            config={config}
            families={families}
            rows={rows}
            selected={check ? `${check.row.id}:${check.family.id}` : null}
            onCheck={setCheck}
          />
        </PanelSection>
      ) : null}
      <fieldset className="access-panel__fieldset" disabled={tab === "preview" ? !current : tab === "groups" ? !current || saving : false}>
        {tab === "overview" ? (
          <>
            <PanelSection
              label="Admins"
              count={admins.length}
              action={canEdit && adminsDraft === null ? (
                <Button
                  data-testid="access-edit-admins"
                  onClick={() => { setAdminsBase(captureBase()); setAdminsDraft(formatListDraft(config?.admins)); }}
                >
                  Edit admins
                </Button>
              ) : null}
            >
              <p className="access-panel__text access-panel__text--inset">
                Admins can do everything, whatever the rules say, and manage these settings.
              </p>
              {adminsDraft === null ? (
                admins.length === 0 ? (
                  <EmptyState inline title="No admins configured" />
                ) : (
                  <AdminList admins={admins} />
                )
              ) : (
                <fieldset className="access-panel__fieldset access-panel__inset" disabled={!canEdit}>
                  <div className="access-panel__form">
                    <TextField
                      label="Admins"
                      hint="One per line or separated by commas."
                      testId="access-admins-input"
                      multiline
                      value={adminsDraft}
                      onChange={setAdminsDraft}
                      placeholder="root@example.com, ops-lead@example.com"
                      wide
                    />
                  </div>
                  <div className="access-panel__form-actions">
                    <Button
                      variant="primary"
                      data-testid="access-save-admins"
                      onClick={() => {
                        void mutate("admins", adminsBase, base => onSaveAdmins(parseListInput(adminsDraft), base), () => { setAdminsDraft(null); setAdminsBase(null); });
                      }}
                    >
                      Save
                    </Button>
                    <Button variant="ghost" onClick={() => { setAdminsDraft(null); setAdminsBase(null); }}>Cancel</Button>
                  </div>
                </fieldset>
              )}
            </PanelSection>
            {approvers.length ? (
              <PanelSection label="Approvers" count={approvers.length} testId="access-approvers">
                <p className="access-panel__text access-panel__text--inset">
                  Who may decide an approval that asks for a named approver. Set in the access configuration; shown here read only.
                </p>
                <ApproverList approvers={approvers} />
              </PanelSection>
            ) : null}
          </>
        ) : null}

        {tab === "groups" ? (
          <>
            {groups.length === 0 && editingGroup === null ? (
              <EmptyState
                title="No groups yet"
                body="Groups gather people so one rule can cover all of them. Create a group, then use it in a rule."
              />
            ) : null}
            {groupAtTop && groupBase ? groupForm : null}
            <div className="record-pages access-groups" ref={groupList.section}>
              {groupList.filters}
              {groups.length && !groupList.matches.length ? <EmptyState inline title="No matching groups or members" /> : null}
              {groupList.visible.map(([name, group]) => name === editingGroup ? null : (
                <AccessGroupCard key={name} name={name} group={group} query={groupList.query}
                  inspect={inspectSubject} rules={byGroup.get(name) ?? []} titleOf={ruleTitle}
                  onEdit={canEdit && !groupBase ? () => startGroupEdit(name, group.members) : undefined}
                  onDelete={canEdit && !groupBase ? () => ask({ kind: "group", name }) : undefined} />
              ))}
            </div>
            {groupFormShown && !groupAtTop ? groupForm : null}
          </>
        ) : null}

        {tab === "rules" ? (
          <>
            {rules.length === 0 && !ruleDraft ? (
              <EmptyState
                title="No rules yet"
                body="While enforcement is on, only admins can see or do anything until a rule grants access."
              />
            ) : null}
            {ruleEditor ? (
              <fieldset className="access-panel__fieldset access-panel__rules" disabled={!canEdit}>{ruleEditor}</fieldset>
            ) : null}
            <div className="record-pages access-rules" ref={ruleList.section}>
              {ruleList.filters}
              {rules.length && !ruleList.matches.length ? <EmptyState inline title="No matching rules" /> : null}
              {ruleList.visible.length ? (
                <div className="access-panel__rules">
                  {ruleList.visible.map(rule => rule.id === editingRuleId ? null : (
                    <RuleCard
                      key={rule.id}
                      rule={rule}
                      rules={rules}
                      query={ruleList.query}
                      catalog={actions}
                      actions={canEdit && !ruleDraft ? (
                        <>
                          <Button
                            size="sm"
                            data-testid={`access-rule-edit:${rule.id}`}
                            onClick={() => {
                              focusEditor.current = "access-rule-description";
                              setRuleBase(captureBase());
                              setEditingRuleId(rule.id);
                              setRuleDraft(draftFromRule(rule));
                            }}
                          >
                            Edit
                          </Button>
                          <Button
                            size="sm"
                            variant="danger"
                            data-testid={`access-rule-delete:${rule.id}`}
                            onClick={() => ask({ kind: "rule", rule })}
                          >
                            Delete
                          </Button>
                        </>
                      ) : null}
                    />
                  ))}
                </div>
              ) : null}
            </div>
          </>
        ) : null}

        {tab === "preview" ? (
          <PanelSection label="Check access as someone else" padded>
            <p className="access-panel__text">
              Check what a person or service may do in this console.
            </p>
            <div className="access-panel__form">
              <TextField
                label="Person or service"
                testId="access-preview-subject"
                inputRef={previewSubjectInput}
                value={previewSubject}
                onChange={setPreviewSubject}
                placeholder="alice@example.com"
              />
              <SelectField
                label="Action"
                className="access-panel__field"
                testId="access-preview-action"
                value={previewAction}
                onChange={(value) => setPreviewAction(value)}
                options={actions.map((action) => ({ value: action, label: accessActionLabel(action) }))}
              />
              <AccessAgentField agents={agents} testId="access-preview-agent"
                value={previewIdentity} onChange={setPreviewIdentity} />
            </div>
            <div className="access-panel__form-actions">
              <Button
                variant="primary"
                data-testid="access-preview-run"
                disabled={!current || !previewSubject.trim() || !agentListed || !actions.includes(previewAction) || previewPending}
                onClick={() => void runPreview()}
              >
                Evaluate
              </Button>
            </div>
            {previewError ? (
              <Notice tone="warn" role="status" testId="access-preview-error" className="access-panel__result">
                {previewError}
              </Notice>
            ) : null}
            {previewResult ? (
              <div
                className="access-panel__result"
                data-testid="access-preview-result"
                data-allowed={previewResult.allowed ? "true" : "false"}
              >
                <Notice tone={previewResult.allowed ? "ok" : "crit"}>
                  <span className="access-panel__verdict">{previewResult.allowed ? "Allowed" : "Denied"}</span>
                  {" "}
                  {joinMeta(
                    previewResult.reason,
                    previewResult.is_admin ? "Admin" : null,
                    previewResult.groups?.length ? `Groups ${previewResult.groups.join(", ")}` : null,
                  )}
                  <span className="access-panel__alert-hint">Observation only, not permission for a later action.</span>
                </Notice>
              </div>
            ) : null}
          </PanelSection>
        ) : null}
      </fieldset>
    </PanelBody>
  );

  return (
    <PanelShell className="access-panel" testId="access-panel" density={density} showTechnicalIds={showTechnicalIds}>
      <PanelHeader
        title="Console access"
        scope={config ? (
          <StatusPill tone={enabled ? "ok" : "neutral"} className="access-panel__state" testId="access-state">
            {enabled ? "Enforcing" : "Not enforced"}
          </StatusPill>
        ) : undefined}
        summary={summary}
        summaryTestId="access-summary"
        freshness={loadedAt ? { at: loadedAt, updating: loading } : undefined}
        refreshing={loading && Boolean(config)}
        tools={refreshButton}
        menu={menu}
        divider={false}
      />
      <PanelTabs<Tab>
        ariaLabel="Console access sections"
        idBase={tabIds}
        active={tab}
        onSelect={next => { if (next !== tab) setCheck(null); setTab(next); }}
        tabs={(["overview", "groups", "rules", "preview"] as Tab[]).map((candidate) => ({
          id: candidate,
          label: TAB_LABELS[candidate],
          count: candidate === "groups" ? groups.length : candidate === "rules" ? rules.length : null,
          testId: `access-tab:${candidate}`,
        }))}
      />
      {/* Owner-state feedback comes and goes with every refresh, and stream
          events start refreshes at any moment. It renders below the tabs so a
          refresh never moves them under a click in progress. */}
      {readOnly || loading || alertText ? (
        <div className="access-panel__notices">
          {readOnly ? <Notice tone="locked" role="status" flush>This connection is read-only.</Notice> : null}
          {loading ? <Notice tone="info" role="status" flush>Refreshing owner state. Changes are temporarily unavailable.</Notice> : null}
          {alertText ? (
            <Notice
              tone="crit"
              role="alert"
              flush
              action={reviewNeeded ? <Button variant="primary" size="sm" onClick={reviewAndReapply}>Review and reapply</Button> : null}
            >
              <span data-testid="access-error">{alertText}</span>
              {error ? (
                <span className="access-panel__alert-hint">Last loaded configuration may be out of date. Refresh before making changes.</span>
              ) : null}
            </Notice>
          ) : null}
        </div>
      ) : null}
      {confirmation && (
        <AccessConfirmation change={confirmation.change} onConfirm={confirmChange} onCancel={() => setConfirmation(null)} />
      )}
      <div className="access-panel__workspace" ref={workspace}>
        <DrawerLayout
          main={tabBody}
          open={Boolean(check && tab === "overview" && config)}
          onClose={closeCheck}
          persistKey="access"
          backLabel="Who can do what"
          backTestId="access-check-back"
          drawer={check && tab === "overview" && config ? (
            <AccessCheckDrawer
              key={`${check.row.id}:${check.family.id}`}
              row={check.row}
              family={check.family}
              policyKey={policyKey}
              config={config}
              current={current}
              agents={agents}
              onPreview={onPreview}
              onClose={closeCheck}
            />
          ) : null}
        />
      </div>
    </PanelShell>
  );
}
