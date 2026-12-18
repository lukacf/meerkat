import React from "react";
import { CardNavigation, useWorkCardData, WorkGraphCards, type CardView } from "./WorkGraphCards";
import type { CardListHandle } from "./WorkCardList";
import type { CardGrouping } from "../lib/workgraph-cards";
import { groupCardPage, WorkGraphDependencyMap, WorkGraphOverview } from "./WorkGraphOverview";
import { RangePager } from "../../../packages/console-components/src/panel-kit/page-controls";
import { buildWorkGraphOverview, findWorkGroup, WORKGRAPH_OVERVIEW_THRESHOLD } from "../lib/workgraph-overview";
import { useRecordPages } from "./record-pages";
import type { workPanelAssignees } from "../lib/work-panel-door";
import { SearchPicker } from "../../../packages/console-components/src/panel-kit/search-picker";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import { CopyButton } from "../../../packages/console-components/src/copy-button";
import { CopyGlyph } from "../../../packages/console-components/src/copy-glyph";
import {
  AgentAvatar,
  Button,
  Chip,
  Countdown,
  DetailDrawer,
  DrawerLayout,
  DrawerSection,
  EmptyState,
  IconButton,
  KeyValueList,
  KitGlyph,
  ListRow,
  ProgressRing,
  RelativeTime,
  RowList,
  StatusDot,
  StatusPill,
  TechnicalDetails,
  formatAbsoluteTime,
  formatLocalDay,
  humanizeEnum,
  isPastTime,
  joinMeta,
  plural,
  priorityTone,
  statusTone,
  useAgentDirectory,
  useNow,
} from "../../../packages/console-components/src/panel-kit";
import type { AgentAvatarSize, TechnicalDetail } from "../../../packages/console-components/src/panel-kit";
import { waitNote } from "./WorkGraphWait";
import { GraphView, StatusSquare, ZOOM, itemCardGeometry } from "../../../packages/console-components/src/viz";
import type { GraphViewHandle, VizNode, VizNodeBox, VizRelation, VizViewport } from "../../../packages/console-components/src/viz";

import type { WorkGraphWireBinding, WorkGraphWireEdge, WorkGraphWireEvent, WorkGraphWireItem } from "../types";
import {
  buildWorkGraphGraph,
  buildWorkGraphModel,
  isWorkGraphTerminal,
  workGraphBindingStateText,
  workGraphBindingStatusLabel,
  workGraphBindingTarget,
  workGraphCompletionPolicyText,
  workGraphDependencies,
  workGraphDoneBy,
  workGraphEventItemId,
  workGraphEventSentence,
  workGraphGoalRevisionOf,
  workGraphItemOwner,
  workGraphModeWord,
  workGraphProgressText,
  workGraphStatusWord,
} from "../lib/workgraph-layout";
import type { WorkGraphGraph, WorkGraphModel, WorkGraphModelItem, WorkGraphNodeData, WorkGraphOwnerView } from "../lib/workgraph-layout";

/// The WorkGraph graph view (console v2 spec B2): goal frames holding their
/// items as a left-to-right DAG over "blocks" edges, the critical path in the
/// accent, and a drawer for the selected item or goal. The kit's GraphView
/// draws and navigates (one tab stop, arrow keys, Enter opens, zoom and pan
/// that a refresh never resets); this view maps the model onto it and owns
/// the drawers and their actions.

// ── Action handlers ──────────────────────────────────────────────────────

/// Without an observed revision, refresh and let the viewer decide again.
export interface WorkGraphItemHandlers {
  onClaim?: (input: { itemId: string; revision?: number; namespace?: string }) => void;
  onUnblock?: (input: { itemId: string; revision?: number; namespace?: string }) => void;
  canClaim?: (item: WorkGraphWireItem) => boolean;
  onClose?: (input: { itemId: string; revision?: number }) => void;
  /// Hands a claimed item back (in progress to open).
  onRelease?: (input: { itemId: string; revision?: number }) => void;
  /// Whether Release is offered for this item: only the claim's owner
  /// releases it. Absent: for every claim.
  canRelease?: (item: WorkGraphWireItem) => boolean;
}

/// Two CAS classes on the binding actions: goal actions (confirm /
/// request-close) carry the goal WORK ITEM's revision; attention actions
/// (pause / resume / reassign) carry the binding's machine revision.
export interface WorkGraphBindingHandlers {
  onGoalConfirm?: (input: { bindingId: string; revision?: number }) => void;
  onGoalRequestClose?: (input: { bindingId: string; revision?: number }) => void;
  onAttentionPause?: (input: { bindingId: string; revision?: number }) => void;
  onAttentionResume?: (input: { bindingId: string; revision?: number }) => void;
  reassignChoices?: () => ReturnType<typeof workPanelAssignees>;
  onAttentionReassign?: (input: { bindingId: string; revision?: number; identity: string }) => void;
}

export type WorkGraphActionHandlers = WorkGraphItemHandlers & WorkGraphBindingHandlers;

// ── People ───────────────────────────────────────────────────────────────

/// A person by name with the raw key in the tooltip: the kit's AgentName
/// markup, for names the work graph resolves itself (a stored display name
/// is preferred over a bare key the directory does not know).
export function WorkGraphPerson({
  person,
  avatar,
  className,
}: {
  person: WorkGraphOwnerView;
  avatar?: AgentAvatarSize;
  className?: string;
}): React.JSX.Element {
  return (
    <span className={className ? `cc-agent ${className}` : "cc-agent"} title={person.key || undefined}>
      {avatar ? <AgentAvatar name={person.name} size={avatar} /> : null}
      <span className="cc-agent__name"><NumberedName>{person.name}</NumberedName></span>
    </span>
  );
}

// ── Item actions ─────────────────────────────────────────────────────────

/// An explicit block needs a separate decision. Unblocking returns the
/// item to open and leaves claiming to the next readiness check.
export function workGraphItemActions(
  item: WorkGraphWireItem,
  itemId: string,
  canManage: boolean,
  { onClaim, onClose, onRelease, onUnblock, canRelease, canClaim }: WorkGraphItemHandlers,
  options: { variant?: "ghost" | "default"; release?: boolean } = {},
): React.ReactNode {
  const status = item.status || "open";
  const revision = Number.isSafeInteger(item.revision) && item.revision! > 0 ? item.revision : undefined;
  const title = item.title || "this work item";
  const reclaim = status === "in_progress";
  const claim = canManage && onClaim && (reclaim || (status === "open" && !workGraphItemOwner(item)))
    && (canClaim?.(item) ?? !reclaim);
  const claimLabel = reclaim ? "Reclaim" : "Claim";
  const unblock = canManage && onUnblock && status === "blocked" && !item.claim;
  const close = canManage && onClose && !isWorkGraphTerminal(status) && status !== "blocked";
  const release = options.release && canManage && onRelease && status === "in_progress"
    && (canRelease?.(item) ?? true);
  if (!claim && !close && !release && !unblock) return null;
  const variant = options.variant ?? "ghost";
  return (
    <>
      {unblock ? (
        <Button
          size="sm"
          variant={variant}
          aria-label={`Unblock ${title}`}
          title="Return to open. Prerequisites and time limits still apply."
          data-testid={`workgraph-panel-action:${itemId}:unblock`}
          onClick={() => onUnblock({ itemId, revision, namespace: item.namespace })}
        >
          Unblock
        </Button>
      ) : null}
      {release ? (
        <Button
          size="sm"
          variant={variant}
          aria-label={`Release ${title}`}
          title={`Hand ${title} back so someone else can take it`}
          data-testid={`workgraph-panel-action:${itemId}:release`}
          onClick={() => onRelease?.({ itemId, revision })}
        >
          Release
        </Button>
      ) : null}
      {claim ? (
        <Button
          size="sm"
          variant={variant}
          aria-label={`${claimLabel} ${title}`}
          title={`${claimLabel} ${title}`}
          data-testid={`workgraph-panel-action:${itemId}:claim`}
          onClick={() => onClaim?.({ itemId, revision, ...(item.namespace ? { namespace: item.namespace } : {}) })}
        >
          {claimLabel}
        </Button>
      ) : null}
      {close ? (
        <Button
          size="sm"
          variant={variant}
          aria-label={`Done · Mark ${title} as done`}
          title={`Mark ${title} as done`}
          data-testid={`workgraph-panel-action:${itemId}:close`}
          onClick={() => onClose?.({ itemId, revision })}
        >
          Done
        </Button>
      ) : null}
    </>
  );
}

// ── Attention bindings ───────────────────────────────────────────────────

/** One goal can have hundreds of assignments. Page the actions along
 * with their agents so a reassignment always names the right binding. */
export function WorkGraphAgents({ className, bindings, goalRevisionOf, canManage, handlers, subjectOf }: {
  className: string;
  bindings: readonly WorkGraphWireBinding[];
  goalRevisionOf: (binding: WorkGraphWireBinding) => number | undefined;
  canManage: boolean;
  handlers: WorkGraphBindingHandlers;
  subjectOf?: (binding: WorkGraphWireBinding) => React.ReactNode;
}) {
  const directory = useAgentDirectory();
  const describe = React.useCallback((binding: WorkGraphWireBinding) => {
    const target = workGraphBindingTarget(binding, directory);
    return [
      target?.name, target?.key, binding.binding_id, binding.mode, workGraphModeWord(binding.mode),
      binding.status?.state, workGraphBindingStateText(binding), subjectOf && binding.work_ref?.item_id,
    ].join(" ");
  }, [directory, subjectOf]);
  const { section, filters, visible } = useRecordPages(bindings, describe, {
    size: 8, label: "agents", testId: "workgraph-agents-search",
  });
  return (
    <div ref={section} className={`record-pages workgraph-agents ${className}`}>
      {filters}
      {visible.map((binding, index) => (
        <WorkGraphAttentionRow
          key={binding.binding_id || `binding-${index}`}
          binding={binding}
          goalRevision={goalRevisionOf(binding)}
          canManage={canManage}
          subject={subjectOf?.(binding)}
          handlers={handlers}
        />
      ))}
    </div>
  );
}

/// One attention binding: what the agent does with the goal, its state and
/// who it rests on, then the actions (Pause or Resume, Confirm, Request
/// close, Reassign for a coordinating binding).
function WorkGraphAttentionRow({
  binding,
  goalRevision,
  canManage,
  subject,
  handlers,
}: {
  binding: WorkGraphWireBinding;
  /// Bound goal work item's revision: the CAS token for confirm/request-close.
  goalRevision?: number;
  canManage: boolean;
  /// What the binding is on, when it does not sit with that item.
  subject?: React.ReactNode;
  handlers: WorkGraphBindingHandlers;
}): React.JSX.Element | null {
  const directory = useAgentDirectory();
  const now = useNow();
  const inputId = React.useId();
  const reassignButton = React.useRef<HTMLButtonElement>(null);
  const [reassignOpen, setReassignOpen] = React.useState(false);
  const bindingId = binding.binding_id || "";
  const revision = binding.machine_state?.revision;
  const statusLabel = workGraphBindingStatusLabel(binding);
  const isActive = statusLabel === "active";
  const isPaused = statusLabel.startsWith("paused");
  const live = isActive || isPaused;
  // Reassign authority is machine-derived from the binding mode upstream:
  // only coordinate-mode bindings can reassign, so others get no affordance.
  const canReassign = live && binding.mode === "coordinate";
  const bindingInput = { bindingId, revision };
  const goalInput = { bindingId, revision: goalRevision };
  // The target may be known even when a partial read carries no
  // binding ID. Show its status without offering an unaddressed action.
  const manageable = canManage && Boolean(bindingId);
  const state = binding.status?.state || "active";
  const target = workGraphBindingTarget(binding, directory);
  const { onAttentionPause, onAttentionResume, onGoalConfirm, onGoalRequestClose, onAttentionReassign } = handlers;
  const pause = manageable && onAttentionPause && isActive;
  const resume = manageable && onAttentionResume && isPaused;
  const confirm = manageable && onGoalConfirm && live;
  const requestClose = manageable && onGoalRequestClose && live;
  const reassignable = manageable && onAttentionReassign && canReassign;
  const closeReassign = () => {
    setReassignOpen(false);
    reassignButton.current?.focus({ preventScroll: true });
    reassignButton.current?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  };
  const pausedUntil = isPaused ? binding.status?.until : undefined;
  return (
    <div className="workgraph-binding" data-testid={bindingId ? `workgraph-panel-binding:${bindingId}` : undefined} data-state={state}>
      <div className="workgraph-binding__line">
        <span className="workgraph-binding__summary">
          {target ? <AgentAvatar name={target.name} size={18} /> : <StatusDot tone={statusTone(state)} bound />}
          <span className="workgraph-binding__text">
            {target ? <><WorkGraphPerson person={target} className="workgraph-binding__agent" />{" · "}</> : null}
            <span className="workgraph-binding__mode" title={`Attention mode: ${binding.mode || "pursue"}`}>
              {workGraphModeWord(binding.mode)}
            </span>
            {" · "}
            <span className={`workgraph-binding__state is-${state}`}>{workGraphBindingStateText(binding, now)}</span>
            {subject ? <>{" · on "}{subject}</> : null}
          </span>
          {pausedUntil ? (
            <span className="workgraph-binding__countdown" title={`Resumes ${formatAbsoluteTime(pausedUntil)}`}>
              <Countdown to={pausedUntil} chip />
            </span>
          ) : null}
        </span>
        {pause || resume || confirm || requestClose || reassignable ? (
          <span className="workgraph-binding__actions">
            {pause ? (
              <Button size="sm" title="Pause this goal for its agent" onClick={() => onAttentionPause?.(bindingInput)}>
                Pause
              </Button>
            ) : null}
            {resume ? (
              <Button size="sm" title="Resume this goal for its agent" onClick={() => onAttentionResume?.(bindingInput)}>
                Resume
              </Button>
            ) : null}
            {confirm ? (
              <Button size="sm" title="Confirm the goal is complete" onClick={() => onGoalConfirm?.(goalInput)}>
                Confirm
              </Button>
            ) : null}
            {requestClose ? (
              <Button size="sm" title="Ask to close the goal" onClick={() => onGoalRequestClose?.(goalInput)}>
                Request close
              </Button>
            ) : null}
            {reassignable ? (
              <Button
                size="sm"
                ref={reassignButton}
                title="Hand the goal to another agent"
                aria-expanded={reassignOpen}
                aria-controls={reassignOpen ? `${inputId}-editor` : undefined}
                onClick={() => reassignOpen ? closeReassign() : setReassignOpen(true)}
              >
                Reassign
              </Button>
            ) : null}
          </span>
        ) : null}
      </div>
      {reassignOpen && reassignable ? (
        <ReassignAgent
          id={inputId} bindingId={bindingId} revision={revision}
          choices={handlers.reassignChoices} assign={onAttentionReassign}
          onCancel={closeReassign}
        />
      ) : null}
    </div>
  );
}

/** Keep the original revision through a background refresh. Choosing
 * a suggestion edits the field, never the actual assignment. */
function ReassignAgent({ id, bindingId, revision, choices, assign, onCancel }: {
  id: string;
  bindingId: string;
  revision?: number;
  choices?: WorkGraphBindingHandlers["reassignChoices"];
  assign: NonNullable<WorkGraphBindingHandlers["onAttentionReassign"]>;
  onCancel: () => void;
}) {
  const editor = React.useRef<HTMLDivElement>(null);
  const [initialRevision] = React.useState(revision);
  const [value, setValue] = React.useState({ text: "", picked: false });
  React.useLayoutEffect(() => {
    // The picker returns focus to Browse. Keep the selected ID and the
    // confirmation controls in view even in a short drawer.
    if (value.picked || !value.text) editor.current?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [value]);
  const agents = React.useMemo(() => choices?.() ?? [], [choices]);
  const identity = value.text.trim();
  const agent = identity && agents.find(option => option.key === identity);
  const problem = initialRevision !== revision
    ? "This assignment changed. Close and reopen Reassign to review it."
    : value.picked && !agent ? "This agent is no longer listed. Choose another agent." : null;
  const submit = () => {
    if (!identity || problem) return;
    assign({ bindingId, revision: initialRevision, identity });
    onCancel();
  };
  return (
    <div ref={editor} id={`${id}-editor`} className="workgraph-binding__reassign"
      onKeyDown={event => {
        if (event.defaultPrevented || event.nativeEvent.isComposing || event.keyCode === 229
          || !event.currentTarget.contains(event.target as Node)) return;
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          onCancel();
        }
      }}
    >
      <div className="workgraph-binding__choose">
        <label htmlFor={id}>New agent</label>
        {agents.length > 0 && (
          <SearchPicker
            noun="agent" label="Find an agent on this team" caption="Browse" searchIcon
            className="workgraph-binding__browse"
            testId={`workgraph-panel-reassign-browse:${bindingId}`}
            choices={() => agents}
            value={identity}
            onChange={key => setValue({ text: key, picked: true })}
          />
        )}
      </div>
      <input
        id={id}
        className="cc-input"
        autoFocus
        autoCapitalize="none"
        autoComplete="off"
        spellCheck={false}
        placeholder="Enter agent ID"
        aria-describedby={`${id}-status`}
        value={value.text}
        onChange={event => setValue({ text: event.target.value, picked: false })}
        onKeyDown={event => {
          if (event.key !== "Enter" || event.nativeEvent.isComposing || event.keyCode === 229) return;
          event.preventDefault();
          if (!event.repeat) submit();
        }}
        data-testid={`workgraph-panel-reassign-input:${bindingId}`}
      />
      <div id={`${id}-status`} className="workgraph-binding__selection" role="status" data-error={problem ? "" : undefined}>
        {problem || (agent ? agent.label : "")}
      </div>
      <div className="cc-btn-row">
        <Button size="sm" variant="primary" disabled={!identity || !!problem}
          data-testid={`workgraph-panel-reassign-submit:${bindingId}`} onClick={submit}>
          Assign
        </Button>
        <Button size="sm" variant="ghost" onClick={onCancel}>Cancel</Button>
      </div>
    </div>
  );
}

// ── Activity ─────────────────────────────────────────────────────────────

/// Activity rows: a sentence about the item by title, and when.
export function WorkGraphActivityList({
  events,
  titleOf,
  limit,
  onSelectItem,
  testId,
}: {
  events: readonly WorkGraphWireEvent[];
  titleOf: (itemId: string) => string | undefined;
  limit?: number;
  onSelectItem?: (itemId: string, row: HTMLButtonElement | null) => void;
  testId?: string;
}): React.JSX.Element {
  const directory = useAgentDirectory();
  const describe = React.useCallback((event: WorkGraphWireEvent) =>
    workGraphEventSentence(event, { titleOf, directory }), [titleOf, directory]);
  const shown = React.useMemo(() => typeof limit === "number" ? events.slice(0, limit) : events, [events, limit]);
  const { section, filters, visible, range } = useRecordPages(shown, describe, {
    size: 20,
    label: onSelectItem ? "work events" : "item events",
    testId: onSelectItem ? "workgraph-activity-search" : "workgraph-item-events-search",
    placeholder: "Search activity",
  });

  return (
    <div className="workgraph-history record-pages" ref={section}>
      {filters}
      <RowList className="workgraph-activity" testId={testId}>
        {visible.map((event, index) => {
          const sentence = describe(event);
          const itemId = workGraphEventItemId(event);
          const open = onSelectItem && itemId && titleOf(itemId) ? () => {
            const row = section.current?.querySelectorAll<HTMLButtonElement>(".workgraph-event")[index];
            onSelectItem(itemId, row ?? null);
          } : undefined;
          return (
            <ListRow
              key={event.seq ?? range.start + index}
              dense
              className="workgraph-event"
              title={sentence}
              titleAttr={sentence}
              onActivate={open}
              dataAttributes={{ "data-seq": event.seq?.toString() }}
              meta={(
                <span className="workgraph-event__time">
                  <RelativeTime value={event.at} title={formatAbsoluteTime(event.at)} />
                  {open ? <KitGlyph name="chevron" className="workgraph-event__open" /> : null}
                </span>
              )}
            />
          );
        })}
      </RowList>
      {!visible.length && shown.length ? <EmptyState inline title="No matching activity" /> : null}
    </div>
  );
}

// ── The drawer ───────────────────────────────────────────────────────────

function ItemCopyIcon({ name }: { name: string }) {
  return <CopyGlyph state={name === "i-check" ? "copied" : "idle"} />;
}

/// A linked item in the drawer: its square (no data-status: the drawer pins
/// exactly one), its title as a button that selects it, and a short meta.
function ItemLinkRow({ entry, meta, onSelect }: {
  entry: WorkGraphModelItem;
  meta?: string;
  onSelect?: (itemId: string) => void;
}) {
  return (
    <li className="workgraph-drawer__link">
      <StatusSquare status={entry.status} size={12} />
      {onSelect ? (
        <button type="button" className="workgraph-drawer__link-title" onClick={() => onSelect(entry.id)} title={entry.title}>
          {entry.title}
        </button>
      ) : (
        <span className="workgraph-drawer__link-title">{entry.title}</span>
      )}
      {meta ? <span className="workgraph-drawer__link-meta">{meta}</span> : null}
    </li>
  );
}

function linkMeta(entry: WorkGraphModelItem, directory: ReturnType<typeof useAgentDirectory>): string {
  const owner = workGraphItemOwner(entry.item, directory);
  const priority = entry.item.priority === "high" || entry.item.priority === "low" ? humanizeEnum(entry.item.priority) : "";
  return joinMeta(owner?.name ?? (isWorkGraphTerminal(entry.status) ? "" : "Unassigned"), priority, workGraphStatusWord(entry.status));
}

function WorkGraphLinks({ ids, model, label, testId, onSelect }: {
  ids: readonly string[];
  model: WorkGraphModel;
  label: string;
  testId: string;
  onSelect?: (itemId: string) => void;
}) {
  const directory = useAgentDirectory();
  const describe = React.useCallback((id: string) => {
    const entry = model.items.get(id);
    return entry ? [entry.title, linkMeta(entry, directory), id].join(" ") : "An item outside this view";
  }, [directory, model]);
  const { section, filters, visible } = useRecordPages(ids, describe, { size: 12, label, testId });
  return (
    <div className="record-pages" ref={section}>
      {filters}
      <ul className="workgraph-drawer__links">
        {visible.map(id => {
          const entry = model.items.get(id);
          return entry
            ? <ItemLinkRow key={id} entry={entry} meta={linkMeta(entry, directory)} onSelect={onSelect} />
            : <li key={id} className="workgraph-drawer__link is-missing">An item outside this view</li>;
        })}
      </ul>
    </div>
  );
}

type Evidence = NonNullable<WorkGraphWireItem["evidence_refs"]>[number];

function describeEvidence(evidence: Evidence): string {
  return [evidence.label || humanizeEnum(evidence.kind) || "Evidence", evidence.summary].join(" ");
}

function WorkGraphEvidence({ records }: { records: readonly Evidence[] }) {
  const { section, filters, visible } = useRecordPages(records, describeEvidence, {
    size: 8, label: "evidence", testId: "workgraph-evidence-search",
  });
  return (
    <div className="record-pages" ref={section}>
      {filters}
      <ul className="workgraph-drawer__evidence">
        {visible.map((evidence, index) => (
          <li key={`${evidence.kind ?? ""}:${evidence.id ?? index}`}>
            <span className="workgraph-drawer__evidence-label">{evidence.label || humanizeEnum(evidence.kind) || "Evidence"}</span>
            {evidence.summary ? <span className="workgraph-drawer__evidence-summary">{evidence.summary}</span> : null}
          </li>
        ))}
      </ul>
    </div>
  );
}

function timing(item: WorkGraphWireItem): Array<{ key: string; label: string; value: React.ReactNode } | null> {
  const at = (value: string | undefined, label: string, key: string) =>
    value ? { key, label, value: <RelativeTime value={value} title={formatAbsoluteTime(value)} /> } : null;
  // The target is said as a day, the same day the work item card names (the
  // viewer's own), and as passed on work that is not finished; then how far
  // off it is. Nothing is held back when it passes.
  const finishDay = formatLocalDay(item.finish_by);
  const finishBy = finishDay
    ? {
        key: "finish-by",
        label: "Finish by",
        value: (
          <>
            {`${finishDay}${!isWorkGraphTerminal(item.status) && isPastTime(item.finish_by) ? " (passed)" : ""}, `}
            <RelativeTime value={item.finish_by} title={formatAbsoluteTime(item.finish_by)} />
          </>
        ),
      }
    : null;
  return [
    at(item.created_at, "Created", "created"),
    at(item.claim?.claimed_at, "Claimed", "claimed"),
    at(item.claim?.lease_expires_at, "Lease ends", "lease"),
    at(item.due_at, "Available from", "due"),
    finishBy,
    at(item.not_before, "Not before", "not-before"),
    at(item.snoozed_until, "Snoozed until", "snoozed"),
    at(item.terminal_at, "Done", "done"),
    at(item.updated_at, "Updated", "updated"),
  ];
}

function ItemDetails({ itemId, item, bindings }: {
  itemId: string;
  item: WorkGraphWireItem | undefined;
  bindings: readonly WorkGraphWireBinding[];
}) {
  const technical: Array<TechnicalDetail | null> = [
    {
      label: "ID",
      value: (
        <span className="cc-tech-id workgraph-graph__detail-id">
          <code>{itemId}</code>
          <CopyButton text={itemId} label="Copy work item ID" copiedLabel="Work item ID copied" Icon={ItemCopyIcon} />
        </span>
      ),
    },
    item?.labels?.length ? {
      label: "Labels",
      value: <span className="cc-chips">{item.labels.map((label) => <Chip key={label} mono>{label}</Chip>)}</span>,
    } : null,
    typeof item?.revision === "number" ? { label: "Revision", value: item.revision } : null,
    ...bindings.flatMap((binding) => (binding.binding_id ? [{ label: "Attention binding ID", value: binding.binding_id }] : [])),
  ];
  return <TechnicalDetails className="workgraph-graph__metadata" summary="Item details" items={technical} />;
}

interface DrawerProps {
  model: WorkGraphModel;
  itemId: string;
  events: readonly WorkGraphWireEvent[];
  /// How the read of `events` stands; absent: they are what the host read.
  activity?: WorkGraphActivityRead;
  items: readonly WorkGraphWireItem[];
  doneBy: ReadonlyMap<string, string>;
  canManage: boolean;
  handlers: WorkGraphActionHandlers;
  onSelect?: (itemId: string | null) => void;
  /// A link in the drawer led to another item (an item under the goal, one
  /// that blocks this item, one it blocks). Absent: the link selects the
  /// item, as `onSelect` does.
  onFollow?: (itemId: string) => void;
  /// Draw this item alone with all that blocks it and all it blocks.
  onFocus?: (itemId: string) => void;
  returnFocus?: () => void;
  autoFocus?: boolean;
}

/// How the read of the ledger's events stands, as the drawer and the
/// activity views need it (the panel's `WorkGraphActivityState`).
export interface WorkGraphActivityRead {
  state: "unread" | "reading" | "read" | "failed";
  cut: boolean;
  readAt: number | null;
}

function ItemActivity({ events, activity, itemId, titleOf }: {
  events: readonly WorkGraphWireEvent[];
  activity?: WorkGraphActivityRead;
  itemId: string;
  titleOf: (itemId: string) => string | undefined;
}) {
  const [all, setAll] = React.useState(false);
  const own = events.filter((event) => workGraphEventItemId(event) === itemId);
  // The ledger's events are read when the drawer opens: until that read
  // answers, nothing is known about the item's activity.
  if (activity && activity.readAt === null && activity.state !== "read") {
    return (
      <p className="workgraph-drawer__empty" data-testid="workgraph-drawer-activity-state">
        {activity.state === "failed" ? "Activity could not be read." : "Reading activity…"}
      </p>
    );
  }
  return (
    <>
      {activity?.state === "failed" ? (
        <p className="workgraph-history__warning" role="status">
          Refresh failed. Showing activity from the last successful read.
        </p>
      ) : null}
      {activity?.cut ? <p className="workgraph-drawer__empty">The most recent events may be missing.</p> : null}
      {own.length ? (
        <WorkGraphActivityList key={all ? "all" : "latest"} events={own} titleOf={titleOf} limit={all ? undefined : 5} />
      ) : (
        <p className="workgraph-drawer__empty">
          {activity?.cut ? "No activity for this item in the events shown." : "No activity in the recent window."}
        </p>
      )}
      {own.length > 5 ? (
        <Button size="sm" variant="ghost" className="workgraph-drawer__more" onClick={() => setAll((value) => !value)}>
          {all ? "Show fewer" : `Show all ${own.length}`}
        </Button>
      ) : null}
    </>
  );
}

/// The drawer for a selected item (or a goal: its progress, agents and
/// items first). Exactly one heading, one [data-status], one <details> and
/// one <code> (the item id), which the scenarios pin.
function WorkItemDrawer({ model, itemId, events, activity, items, doneBy, canManage, handlers, onSelect, onFollow, onFocus, returnFocus, autoFocus }: DrawerProps) {
  const directory = useAgentDirectory();
  const entry = model.items.get(itemId);
  const item = entry?.item;
  const status = entry?.status ?? "open";
  const note = waitNote(item?.wait_note);
  const titleOf = (id: string) => model.items.get(id)?.title;
  const owner = item ? workGraphItemOwner(item, directory) : null;
  const priority = priorityTone(item?.priority);
  const frame = entry?.frameId ? model.frames.find((candidate) => candidate.id === entry.frameId) : undefined;
  const goal = entry && (entry.isGoal || entry.isNestedGoal) ? model.frames.find((candidate) => candidate.id === entry.id) : undefined;
  const subtitle = goal
    ? `Goal · ${workGraphProgressText(goal.progress, model.historyComplete)}`
    : frame ? frame.label : entry?.isGoal ? "Goal" : undefined;
  const select = onFollow ?? (onSelect ? (id: string) => onSelect(id) : undefined);
  const actions = item && canManage ? workGraphItemActions(item, itemId, canManage, handlers, { variant: "default", release: true }) : null;
  const blockers = entry?.blockerIds ?? [];
  const dependents = entry?.dependentIds.filter(id => model.items.has(id)) ?? [];
  const ownerValue = owner
    ? <WorkGraphPerson person={owner} avatar={18} />
    : status === "completed"
      ? (doneBy.get(itemId) ? `Done by ${doneBy.get(itemId)}` : "Done")
      : isWorkGraphTerminal(status) ? workGraphStatusWord(status) : "Unassigned";
  return (
    <DetailDrawer
      key={itemId}
      testId="workgraph-graph-detail"
      title={item?.title || (item ? "Untitled work item" : "Work item unavailable in this snapshot")}
      titleClassName="workgraph-graph__detail-title"
      mark={goal ? <KitGlyph name="flag" /> : <StatusSquare status={status} size={16} />}
      status={item ? (
        <span className="workgraph-graph__detail-status" data-status={status}>
          <StatusPill tone={statusTone(status)}>{workGraphStatusWord(status)}</StatusPill>
        </span>
      ) : undefined}
      subtitle={subtitle}
      onClose={() => onSelect?.(null)}
      returnFocus={returnFocus}
      autoFocus={autoFocus}
    >
      <div className="workgraph-drawer__facts">
        {priority ? <Chip tone={priority} variant="outline">{humanizeEnum(item?.priority)}</Chip> : null}
        {entry?.ready && !isWorkGraphTerminal(status) ? <Chip tone="ok" mark>{status === "in_progress" ? "Ready to reclaim" : "Ready"}</Chip> : null}
        {entry?.critical ? <Chip tone="live" variant="quiet">On the critical path</Chip> : null}
        {item?.created_at ? (
          <span className="workgraph-drawer__created">created <RelativeTime value={item.created_at} /></span>
        ) : null}
      </div>
      {item?.description ? <p className="workgraph-graph__detail-description">{item.description}</p> : null}
      {status === "blocked" ? (
        <p className="workgraph-graph__detail-description">
          Manually blocked. Unblock returns this item to open. Prerequisites and time limits still apply.
          {note ? <> Operator note · {note.reason} · Resume when {note.resume_when}</> : null}
        </p>
      ) : null}
      {goal ? (
        <DrawerSection label="Progress" testId="workgraph-drawer:progress">
          <div className="workgraph-drawer__progress">
            {/* How much is done is known only with the finished items held. */}
            {model.historyComplete ? (
              <ProgressRing
                done={goal.progress.completed}
                inProgress={goal.progress.inProgress}
                blocked={goal.progress.blocked}
                total={goal.progress.total}
                size={24}
              />
            ) : null}
            <span>
              {joinMeta(
                model.historyComplete ? `${goal.progress.completed} done` : "",
                goal.progress.inProgress ? `${goal.progress.inProgress} in progress` : "",
                goal.progress.blocked ? `${goal.progress.blocked} blocked` : "",
                model.historyComplete && goal.progress.failed ? `${goal.progress.failed} failed` : "",
                goal.progress.open ? `${goal.progress.open} open` : "",
                model.historyComplete && goal.progress.cancelled ? `${goal.progress.cancelled} cancelled` : "",
              ) || "No open items"}
              {model.historyComplete ? null : model.finishedHeld
                ? " · history is incomplete" : " · finished items are not shown"}
            </span>
          </div>
          <p className="workgraph-drawer__policy">Completion: {workGraphCompletionPolicyText(item?.completion_policy, directory)}</p>
        </DrawerSection>
      ) : null}
      {entry && entry.bindings.length > 0 ? (
        <DrawerSection label={goal ? "Agents on this goal" : "Agents on this item"} count={entry.bindings.length}>
          <WorkGraphAgents
            className="workgraph-drawer__bindings"
            bindings={entry.bindings}
            goalRevisionOf={binding => workGraphGoalRevisionOf(binding, items)}
            canManage={canManage}
            handlers={handlers}
          />
        </DrawerSection>
      ) : null}
      {goal && goal.allItemIds.length > 0 ? (
        <DrawerSection label="Items" count={goal.allItemIds.length}>
          <WorkGraphLinks ids={goal.allItemIds} model={model} label="items" testId="workgraph-items-search" onSelect={select} />
        </DrawerSection>
      ) : null}
      {blockers.length > 0 ? (
        <DrawerSection label="Blocked by" count={blockers.length} testId="workgraph-drawer:blocked-by">
          <WorkGraphLinks ids={blockers} model={model} label="blockers" testId="workgraph-blockers-search" onSelect={select} />
        </DrawerSection>
      ) : null}
      {entry?.waitsUnseen ? (
        // The runtime says the item waits, on nothing the panel holds. Over
        // the working set a failed or cancelled item is the likely cause,
        // named as likely and not as the fact: an item this person is not
        // shown, and one beyond a cut read, bring the same state.
        <DrawerSection label="Waits on" testId="workgraph-drawer:waits-unseen">
          <p className="workgraph-drawer__empty">
            {model.finishedHeld || !model.liveComplete
              ? "An item that is not shown here."
              : "An item that is not shown here. Most often one that failed or was cancelled: it still holds this item back and is hidden with the finished items."}
          </p>
        </DrawerSection>
      ) : null}
      {dependents.length > 0 ? (
        <DrawerSection label="Unblocks" count={dependents.length} testId="workgraph-drawer:unblocks">
          <WorkGraphLinks ids={dependents} model={model} label="dependents" testId="workgraph-dependents-search" onSelect={select} />
        </DrawerSection>
      ) : null}
      {onFocus && entry && (blockers.some((id) => model.items.has(id)) || dependents.length > 0) ? (
        <div className="workgraph-drawer__focus">
          <Button
            size="sm"
            title="Draw this item alone with everything that blocks it and everything it blocks"
            data-testid="workgraph-focus-item"
            onClick={() => onFocus(itemId)}
          >
            Show its dependencies
          </Button>
        </div>
      ) : null}
      <DrawerSection label="Owner and timing">
        <KeyValueList
          className="workgraph-graph__detail-facts"
          items={[
            { key: "owner", label: "Owner", value: ownerValue },
            ...timing(item ?? {}),
            entry?.extraParentIds.length
              ? { key: "also-under", label: "Also under", value: entry.extraParentIds.map((id) => titleOf(id) ?? "another item").join(", ") }
              : null,
          ]}
        />
      </DrawerSection>
      <DrawerSection label="Evidence" count={item?.evidence_refs?.length || undefined}>
        {item?.evidence_refs?.length ? (
          <WorkGraphEvidence records={item.evidence_refs} />
        ) : <p className="workgraph-drawer__empty">None yet</p>}
      </DrawerSection>
      <DrawerSection label="Activity">
        <ItemActivity events={events} activity={activity} itemId={itemId} titleOf={titleOf} />
      </DrawerSection>
      {/* The actions sit after the sections and before the identifiers
          (spec B2), so they stay in the body rather than the drawer's
          trailing action row. */}
      {actions ? <div className="cc-drawer__actions workgraph-drawer__actions">{actions}</div> : null}
      <ItemDetails itemId={itemId} item={item} bindings={entry?.bindings ?? []} />
    </DetailDrawer>
  );
}

// ── The graph view ───────────────────────────────────────────────────────

/// The drawer of one item for a view other than the Graph (the Outline):
/// the same sections, links and actions, read from the same model.
export function WorkGraphItemDrawer({
  model,
  itemId,
  items,
  events = NO_EVENTS,
  activity,
  canManage = false,
  handlers = NO_HANDLERS,
  onSelect,
  onFocus,
}: {
  model: WorkGraphModel;
  itemId: string;
  items: readonly WorkGraphWireItem[];
  events?: readonly WorkGraphWireEvent[];
  activity?: WorkGraphActivityRead;
  canManage?: boolean;
  handlers?: WorkGraphActionHandlers;
  onSelect?: (itemId: string | null) => void;
  onFocus?: (itemId: string) => void;
}): React.JSX.Element {
  const directory = useAgentDirectory();
  const doneBy = React.useMemo(() => workGraphDoneBy(events, directory), [events, directory]);
  return (
    <div className="workgraph-drawer" data-testid="workgraph-drawer">
      <WorkItemDrawer
        model={model}
        itemId={itemId}
        events={events}
        activity={activity}
        items={items}
        doneBy={doneBy}
        canManage={canManage}
        handlers={handlers}
        onSelect={onSelect}
        onFocus={onFocus}
      />
    </div>
  );
}

export interface WorkGraphGraphViewProps {
  items: WorkGraphWireItem[];
  edges: WorkGraphWireEdge[];
  attention: WorkGraphWireBinding[];
  events?: WorkGraphWireEvent[];
  /// How the read of `events` stands; absent: they are what the host read.
  activity?: WorkGraphActivityRead;
  readyItemIds?: string[] | null;
  /// The panel's model of the same snapshot; built here when absent.
  model?: WorkGraphModel;
  selectedId?: string;
  onSelect?: (itemId: string | null) => void;
  showDone?: boolean;
  showCancelled?: boolean;
  highlightCriticalPath?: boolean;
  density?: "comfortable" | "compact";
  canManage?: boolean;
  handlers?: WorkGraphActionHandlers;
  /// Drawn under the canvas, inside the drawer layout's main column (the
  /// panel's activity strip).
  footer?: React.ReactNode;
  /// Shown in the drawer column while no item is selected (the activity).
  aside?: { title: string; content: React.ReactNode; onClose: () => void; testId?: string } | null;
  /// "<scope>": the view's per-panel caches (minimap toggle) key on it.
  cacheKey?: string;
  /// Bring this item into view once it is drawn (a link from another panel
  /// opened it). A new object asks again, even for the same item.
  revealRequest?: { id: string } | null;
  /// Link kinds the person hid from the header menu ("blocks", "related",
  /// "parent").
  hiddenRelations?: readonly VizRelation[];
  /// The items the panel's filters show, and of them the ones kept only as
  /// context. Absent: every item, under `showDone` and `showCancelled`.
  visible?: ReadonlySet<string>;
  context?: ReadonlySet<string>;
  /// Goals drawn open although every item under them is finished.
  openedGoals?: ReadonlySet<string>;
  /// Asked to open or fold a finished goal (double-click or Enter on its
  /// folded header).
  onToggleGoal?: (goalId: string) => void;
  onShowOutline?: () => void;
  cardView?: CardView;
  browseGroup?: React.Ref<() => boolean>;
  onBrowse?: (by?: CardGrouping, group?: string, anchor?: string, compact?: boolean) => void;
  onGraph?: () => void;
  /** Reset the view on explicit filter changes, retaining zoom on a refresh. */
  filterKey?: string;
  /// Draw this item alone with all that blocks it and all it blocks.
  focusId?: string | null;
  /// Asked to focus on an item, or (null) to go back to all work.
  onFocus?: (itemId: string | null) => void;
  /// Links between items of different goals: drawn for the selected item
  /// only (the default), or all of them.
  crossFrameLinks?: "selected" | "all";
}

const NO_EVENTS: WorkGraphWireEvent[] = [];
const NO_HANDLERS: WorkGraphActionHandlers = {};
const NO_RELATIONS: readonly VizRelation[] = [];
/// Below this zoom the Graph is an overview: edge words show on hover only.
const WORKGRAPH_OVERVIEW_SCALE = 0.6;
const COMPACT_CARD_SCALE = 0.5;
const READABLE_FIT_SCALE = 0.8;
const SMALL_GRAPH = 8;

/// The graph's zoom controls, in a bar of their own under the canvas: no
/// control sits on the picture. The level follows the view as it moves
/// (one update a frame, outside the view's own render).
function WorkGraphZoomBar({
  graphRef,
  listen,
  notDrawn,
  onOverview,
  compactOnZoom,
  onFit,
  inFocus,
  inGroup,
  onShowOutline,
  crossFrameHidden,
}: {
  graphRef: React.RefObject<GraphViewHandle | null>;
  listen: (onScale: (scale: number) => void) => () => void;
  notDrawn: number;
  onOverview?: () => void;
  compactOnZoom: boolean;
  onFit: () => void;
  inFocus?: boolean;
  inGroup?: boolean;
  onShowOutline?: () => void;
  crossFrameHidden: number;
}): React.JSX.Element {
  const [scale, setScale] = React.useState(() => graphRef.current?.viewport().scale ?? 1);
  React.useEffect(() => listen(setScale), [listen]);
  const percent = `${Math.round(scale * 100)}%`;
  const toCards = compactOnZoom && scale / ZOOM.buttonStep < COMPACT_CARD_SCALE;
  return (
    <div className="workgraph-graph__bar">
      <div className="workgraph-graph__zoom" role="toolbar" aria-label="Zoom">
        <IconButton
          label="Zoom out"
          title={toCards ? "Zoom out to compact cards (-)" : "Zoom out (-)"}
          glyph="zoom-out"
          size="sm"
          data-testid="workgraph-graph-zoom:out"
          onClick={() => graphRef.current?.zoomBy(1 / ZOOM.buttonStep)}
        />
        <button
          type="button"
          className="workgraph-graph__zoom-level"
          aria-label={`Zoom ${percent}, reset to 100%`}
          title="Reset to 100%"
          data-testid="workgraph-graph-zoom:reset"
          onClick={() => graphRef.current?.zoomBy(1 / scale)}
        >
          <span className="cc-viz-zoom-value">{percent}</span>
        </button>
        <IconButton
          label="Zoom in"
          title="Zoom in (+)"
          glyph="zoom-in"
          size="sm"
          data-testid="workgraph-graph-zoom:in"
          onClick={() => graphRef.current?.zoomBy(ZOOM.buttonStep)}
        />
        <IconButton
          label="Fit the whole picture"
          title={onOverview ? "Fit the graph or show its overview" : "Fit the graph"}
          glyph="fit"
          size="sm"
          data-testid="workgraph-graph-fit"
          onClick={onFit}
        />
      </div>
      {onOverview ? (
        <Button size="sm" data-testid="workgraph-show-overview" onClick={onOverview}>{inFocus ? "Trace" : inGroup ? "Back to group" : "Overview"}</Button>
      ) : null}
      <span className="workgraph-graph__hint">
        <span>{toCards ? "Zoom out to compact cards" : "Scroll to move, Ctrl + scroll to zoom"}</span>
        <span>Drag to move, pinch to zoom</span>
      </span>
      {crossFrameHidden > 0 ? (
        <span
          className="workgraph-graph__links-note"
          data-testid="workgraph-graph-links-note"
          title="A link between two goals is drawn when you select one of its items. The number on a card counts its links to other goals."
        >
          {plural(crossFrameHidden, "link")}<span> between goals</span>
        </span>
      ) : null}
      {notDrawn > 0 && onShowOutline ? (
        <Button
          size="sm"
          className="workgraph-graph__overflow"
          data-testid="workgraph-graph-overflow"
          onClick={onShowOutline}
          title="The most pressing items are drawn first. See the list in the outline."
          aria-label={`+${notDrawn} more · Outline. ${plural(notDrawn, "item")} not drawn.`}
        >
          +{notDrawn} more · Outline
        </Button>
      ) : notDrawn > 0 ? (
        <span
          className="workgraph-graph__overflow"
          data-testid="workgraph-graph-overflow"
          title="The most pressing items are drawn first. Narrow the view with the filters to draw the rest."
        >
          {`+${notDrawn} more ${notDrawn === 1 ? "item" : "items"} not drawn`}
        </span>
      ) : null}
    </div>
  );
}

/// What the panel draws on a card over the kit's own marks: the goal ring
/// around an attention-bound node's mark (the item's status square, or the
/// goal header's flag), and the count of the card's links to other goals
/// that are not drawn (they are drawn while the item is selected).
function renderNodeDecor(node: VizNode, box: VizNodeBox, twoLines = Boolean(node.sublabel), overview = false): React.ReactNode {
  const data = node.data as WorkGraphNodeData | undefined;
  if (!data) return null;
  let ring: React.ReactNode = null;
  if (data.bound) {
    if (node.kind === "goal") {
      ring = <circle className="workgraph-graph__node-goal-ring" cx={-box.w / 2 + 14} cy={0} r={10} />;
    } else {
      // Around the card's status square, wherever the kit's card puts it.
      const { square } = itemCardGeometry(box.w, box.h, twoLines);
      ring = <circle className="workgraph-graph__node-goal-ring" cx={square.x} cy={square.y} r={10} />;
    }
  }
  const links = data.crossLinks ?? 0;
  if (!ring && links === 0) return null;
  // A 14px plate straddles the text on small cards and the header
  // immediately above. Retain the count in the tooltip and accessible name.
  const compact = overview || box.h < 32 || (twoLines && box.h < 44);
  const label = String(links);
  const width = 12 + label.length * 6;
  return (
    <>
      {ring}
      {links > 0 && compact ? (
        <circle className="workgraph-graph__node-link-dot" cx={box.w / 2 - 2} cy={-box.h / 2 + 1} r={2.25} />
      ) : links > 0 ? (
        // On the card's top right corner, half over its edge.
        <g className="workgraph-graph__node-links" transform={`translate(${box.w / 2 - width / 2 - 8} ${-box.h / 2})`}>
          <rect x={-width / 2} y={-7} width={width} height={14} rx={7} />
          <text x={0} y={0} textAnchor="middle" dominantBaseline="central">{label}</text>
        </g>
      ) : null}
    </>
  );
}

// No layout, route calculation or SVG tree is needed at the group level.
const NO_CANVAS: WorkGraphGraph = {
  nodes: [], edges: [], frames: [], accentPath: null, lod: false, notDrawn: 0,
  hiddenCancelled: 0, edgeLabels: "hover", crossFrameHidden: 0, focus: null,
};

export function WorkGraphGraphView({
  items,
  edges,
  attention,
  events = NO_EVENTS,
  activity,
  readyItemIds,
  model: givenModel,
  selectedId,
  onSelect,
  showDone = false,
  showCancelled = false,
  highlightCriticalPath = false,
  density = "comfortable",
  canManage = false,
  handlers = NO_HANDLERS,
  footer,
  aside,
  cacheKey,
  revealRequest = null,
  hiddenRelations = NO_RELATIONS,
  visible,
  context,
  openedGoals,
  onToggleGoal,
  onShowOutline,
  cardView,
  browseGroup,
  onBrowse,
  onGraph,
  filterKey,
  focusId = null,
  onFocus,
  crossFrameLinks = "selected",
}: WorkGraphGraphViewProps): React.JSX.Element {
  const directory = useAgentDirectory();
  const now = useNow();
  const builtModel = React.useMemo(
    () => (givenModel ? null : buildWorkGraphModel({ items, edges, attention, readyItemIds })),
    [givenModel, items, edges, attention, readyItemIds],
  );
  const model = givenModel ?? builtModel!;
  const doneBy = React.useMemo(() => workGraphDoneBy(events, directory), [events, directory]);
  // Ages and "Done by" move slowly; the graph rebuilds at most once a minute
  // for the clock, so a refresh that changes nothing redraws nothing.
  const minute = Math.floor(now / 60_000);
  // A selection from the outline or a navigation link asks to see that
  // particular item. Start with its card, even on a large graph.
  const [cards, setCards] = React.useState<boolean | null>(selectedId || focusId ? true : null);
  const returnTarget = React.useRef<HTMLButtonElement | null>(null);
  const canGroup = visible && visible.size > SMALL_GRAPH;
  // A short chain can be much wider than hundreds of independent tasks.
  // Check the actual layout once per filter, before paint. After that
  // preserve a person's choice even as the drawer or a refresh changes it.
  const key = filterKey ?? "";
  const measured = React.useRef<string | null>(null);
  const [tooLarge, setTooLarge] = React.useState<string | null>(null);
  const fitScale = React.useRef(1);
  const onFitScale = React.useCallback((scale: number) => {
    fitScale.current = scale;
    if (!canGroup || cards !== null || focusId || measured.current === key) return;
    measured.current = key;
    setTooLarge(!selectedId && scale < READABLE_FIT_SCALE ? key : null);
  }, [canGroup, cards, focusId, key, selectedId]);
  const autoGroup = visible && (visible.size > WORKGRAPH_OVERVIEW_THRESHOLD || tooLarge === key);
  const keepOverview = canGroup && !revealRequest && (cards === null ? autoGroup : !cards);
  const browsing = !!(cardView && visible && !focusId);
  const cardList = React.useRef<CardListHandle>(null);
  const cardData = useWorkCardData(model, browsing ? visible : undefined, context, cardView?.options);
  const cardIndex = React.useMemo(() => selectedId ? cardData.cards.findIndex(row => row.key === selectedId) : -1,
    [cardData.cards, selectedId]);
  const [paged, setPaged] = React.useState<string>();
  React.useLayoutEffect(() => {
    if (paged && (selectedId !== paged || !browsing)) setPaged(undefined);
  }, [selectedId, paged, browsing]);
  const returnToCard = React.useRef<string | null>(null);
  React.useLayoutEffect(() => {
    if (!selectedId && browsing && returnToCard.current) cardList.current?.focus(returnToCard.current);
    returnToCard.current = null;
  }, [selectedId, browsing]);
  const overview = keepOverview && !focusId && !browsing;
  // Only a switch from the overview has a return point. Keep its page,
  // trace and grouping state, without mounting a second set of work rows.
  const [cardOrigin, setCardOrigin] = React.useState<{
    key: string; group?: string; anchor?: string; page?: number;
  } | null>(null);
  const fromMap = !!(cards && canGroup && !revealRequest && cardOrigin?.key === key);
  const visitedMap = React.useRef(false);
  React.useLayoutEffect(() => { if (overview) visitedMap.current = true; }, [overview]);
  const needMap = (keepOverview || fromMap) && (!browsing || visitedMap.current);
  const map = React.useMemo(() => needMap && visible
    ? buildWorkGraphOverview(model, visible, context, hiddenRelations, directory) : null,
    [needMap, visible, model, context, hiddenRelations, directory]);
  // Use fresh membership after every refresh. Keep only navigation state
  // across a view switch, never a copy of the items or their permissions.
  const group = map && fromMap ? findWorkGroup(map, cardOrigin?.group) : undefined;
  const groupPage = React.useMemo(() => group && groupCardPage(group, cardOrigin?.anchor, cardOrigin?.page),
    [group, cardOrigin]);
  const outsideGroup = !!(selectedId && groupPage && !groupPage.ids.has(selectedId));
  const cardGroup = !browsing && !focusId && !outsideGroup ? group : undefined;
  const page = cardGroup ? groupPage : undefined;
  React.useLayoutEffect(() => {
    if (!cardOrigin) return;
    if (!fromMap) setCardOrigin(null);
    else if (cardOrigin.group && (!group || (outsideGroup && !focusId))) setCardOrigin({ key });
  }, [fromMap, key, cardOrigin, group, outsideGroup, focusId]);
  // Fitting a long path or a wide fan down to 25% still loses most
  // nodes. Trace the full reachable set before the canvas cap applies.
  const [detailCards, setDetailCards] = React.useState(false);
  const [detailReveal, setDetailReveal] = React.useState<{ id: string } | null>(null);
  const detailTarget = React.useRef<HTMLButtonElement | null>(null);
  const dependencies = React.useMemo(() => {
    if (!focusId || model.items.size <= 4) return null;
    const scope = workGraphDependencies(model, focusId);
    if (!scope || scope.items.length <= 4) return null;
    const links = scope.links.filter(link => !hiddenRelations.includes(link.relation));
    if (!links.some(link => link.from === focusId || link.to === focusId)) return null;
    return { ...scope, links };
  }, [model, focusId, hiddenRelations]);
  const trace = detailCards ? null : dependencies;
  React.useLayoutEffect(() => {
    setDetailCards(false);
    setDetailReveal(null);
    detailTarget.current = null;
  }, [focusId]);
  const graph = React.useMemo(
    () => trace ? { ...NO_CANVAS, focus: trace.focus } : overview || browsing ? NO_CANVAS : buildWorkGraphGraph(model, {
      selectedId: selectedId ?? null,
      showDone,
      showCancelled,
      highlightCriticalPath,
      directory,
      now: minute * 60_000,
      doneBy,
      visible: page?.ids ?? visible,
      context: page?.context ?? context,
      openedGoals: page?.headers ?? openedGoals,
      focusId,
      crossFrameLinks,
    }),
    [overview, browsing, trace, model, selectedId, showDone, showCancelled, highlightCriticalPath, directory, minute, doneBy, page, visible, context, openedGoals, focusId, crossFrameLinks],
  );
  const graphRef = React.useRef<GraphViewHandle | null>(null);
  const mainRef = React.useRef<HTMLDivElement>(null);
  const rememberPosition = useMapPosition(mainRef, Boolean(overview || trace || browsing), Boolean(selectedId || aside));
  const switched = React.useRef(false);
  const switchView = (individual: boolean, group?: string, anchor?: string) => {
    switched.current = true;
    if (dependencies) setDetailCards(individual);
    else {
      setCardOrigin(individual && overview ? { key, group, anchor } : null);
      pendingReveal.current = individual ? selectedId ?? anchor ?? null : null;
      setCards(individual);
    }
  };
  const browseOverviewGroup = React.useRef<(() => boolean) | null>(null);
  React.useImperativeHandle(browseGroup, () => () => {
    if (overview) return browseOverviewGroup.current?.() ?? false;
    if (!cardGroup || !onBrowse) return false;
    onBrowse(cardGroup.type, cardGroup.key, selectedId ?? cardOrigin?.anchor);
    return true;
  });
  // At low magnification a large diagram becomes a grid of identical
  // marks. Move into the compact browser while the text is still legible.
  // Read the latest group and selection when the viewport frame arrives.
  const compact = React.useRef<(() => void) | null>(null);
  const compactOnZoom = Boolean(onBrowse && canGroup && !focusId && !overview && !browsing);
  compact.current = compactOnZoom ? () => {
    switched.current = true;
    onBrowse?.(cardGroup?.type, cardGroup?.key, selectedId ?? cardOrigin?.anchor, true);
  } : null;
  React.useLayoutEffect(() => {
    if (!switched.current) return;
    switched.current = false;
    if (browsing) {
      mainRef.current?.querySelector<HTMLElement>('[data-testid="workgraph-card-size"]')?.focus({ preventScroll: true });
      return;
    }
    const target = trace ? "workgraph-focus-cards" : overview ? "workgraph-show-diagram" : "workgraph-show-overview";
    mainRef.current?.querySelector<HTMLElement>(`[data-testid="${target}"]`)?.focus();
    if (dependencies && !trace) graphRef.current?.reveal(dependencies.focus.id);
  }, [overview, dependencies, trace, browsing]);
  const canvasRef = React.useRef<HTMLDivElement | null>(null);
  // The zoom bar's level: the view reports every move from inside its own
  // state update, so the bar hears of it on the next frame instead.
  const scaleListener = React.useRef<((scale: number) => void) | null>(null);
  const scaleFrame = React.useRef(0);
  const latestScale = React.useRef<number | null>(null);
  // Zoomed far out the picture is an overview: the edges' words, which keep
  // their size, would cover the cards, so they wait for a hover there.
  const [farOut, setFarOut] = React.useState(false);
  const listenToScale = React.useCallback((onScale: (scale: number) => void) => {
    scaleListener.current = onScale;
    if (latestScale.current !== null) onScale(latestScale.current);
    return () => {
      if (scaleListener.current === onScale) scaleListener.current = null;
    };
  }, []);
  const onViewportChange = React.useCallback((viewport: VizViewport) => {
    if (latestScale.current === viewport.scale) return;
    latestScale.current = viewport.scale;
    if (scaleFrame.current) return;
    const deliver = () => {
      scaleFrame.current = 0;
      if (latestScale.current === null) return;
      if (latestScale.current < COMPACT_CARD_SCALE && compact.current) {
        compact.current();
        return;
      }
      scaleListener.current?.(latestScale.current);
      const far = latestScale.current < WORKGRAPH_OVERVIEW_SCALE;
      setFarOut((current) => (current === far ? current : far));
    };
    if (typeof requestAnimationFrame === "function") scaleFrame.current = requestAnimationFrame(deliver);
    else {
      scaleFrame.current = 1;
      queueMicrotask(deliver);
    }
  }, []);
  React.useEffect(() => () => {
    if (scaleFrame.current && typeof cancelAnimationFrame === "function") cancelAnimationFrame(scaleFrame.current);
  }, []);
  const selection = React.useMemo(() => (selectedId ? [selectedId] : []), [selectedId]);

  // A link from elsewhere asked for an item: once its card is drawn, pan it
  // into view, and again over the next frames while the drawer docks and
  // narrows the canvas.
  const pendingReveal = React.useRef<string | null>(selectedId ?? null);
  const canReturn = dependencies || (canGroup && !focusId && !revealRequest);
  const fitCards = (target: string | null) => {
    const view = graphRef.current;
    if (!view) return;
    if (!visible || fitScale.current >= READABLE_FIT_SCALE) view.fitAll();
    else {
      view.fit();
      if (target) view.reveal(target);
    }
  };
  // The focus on one item and the whole ledger are two pictures: entering
  // or leaving the focus shows the new one, wherever the person had moved
  // the old one. Small dependency views fit again over the next frames
  // while a drawer that gave way lets the canvas take its room. Larger
  // sets already place the requested item in the middle of its links.
  const focusKey = graph.focus?.id ?? null;
  const previousPage = React.useRef(page?.range.index);
  const previousFilter = React.useRef(filterKey);
  React.useLayoutEffect(() => {
    if (!focusKey && (filterKey !== previousFilter.current || (previousPage.current !== undefined && previousPage.current !== page?.range.index))) {
      pendingReveal.current = null;
      graphRef.current?.fit();
    }
    previousFilter.current = filterKey;
    previousPage.current = page?.range.index;
  }, [filterKey, focusKey, page?.range.index]);
  // Nothing was shown before the first render: a view that is built on one
  // item's dependencies (they were asked for in the Outline) opens them
  // whole as well.
  const shownFocus = React.useRef<string | null>(null);
  React.useEffect(() => {
    if (shownFocus.current === focusKey) return undefined;
    const from = shownFocus.current;
    const leaving = focusKey === null;
    shownFocus.current = focusKey;
    // The button that was pressed is gone when the other picture is shown,
    // and the keyboard focus went with it: "Back to all work" stood in the
    // bar of the picture that was left; "Show its dependencies" in a drawer
    // that gave way, or that stays and no longer offers it for the item the
    // picture is of. A card takes the lost focus, as when a drawer is
    // closed, so Enter opens that item's drawer again. A focus that rests on
    // something that is still there (a control, a drawer that was just
    // built) is left alone.
    const focusLost = () => typeof document !== "undefined"
      && (document.activeElement === null || document.activeElement === document.body);
    if (leaving) {
      if (browsing) {
        if (focusLost()) cardList.current?.focus(selectedId ?? from ?? undefined);
        return undefined;
      }
      if (overview) {
        if (focusLost()) (returnTarget.current?.isConnected ? returnTarget.current
          : mainRef.current?.querySelector<HTMLElement>(".work-map"))?.focus();
        return undefined;
      }
      graphRef.current?.fit();
      // The item the person came from: the one whose drawer is open, else
      // the one the picture was of, whose drawer gave way to it or was
      // closed there.
      const back = selectedId ?? (from && graph.nodes.some((node) => node.id === from) ? from : null);
      if (back) {
        pendingReveal.current = back;
        if (focusLost()) graphRef.current?.focusNode(back);
      }
      return undefined;
    }
    if (trace) {
      if (focusLost()) mainRef.current?.querySelector<HTMLButtonElement>(".work-map--focus .work-links__center button")?.focus();
      return undefined;
    }
    // A view that was just built draws its cards a frame later: the frames
    // below fit and hand the focus over again.
    const show = () => {
      fitCards(focusKey);
      if (focusLost()) graphRef.current?.focusNode(focusKey);
    };
    show();
    if (typeof requestAnimationFrame !== "function") return undefined;
    let frames = 2;
    let frame = requestAnimationFrame(function again() {
      show();
      frames -= 1;
      if (frames > 0) frame = requestAnimationFrame(again);
    });
    return () => cancelAnimationFrame(frame);
  }, [focusKey, selectedId]);
  React.useEffect(() => {
    if (revealRequest) pendingReveal.current = revealRequest.id;
  }, [revealRequest]);
  // A link in the drawer led to another item: once that item is the selected
  // one, its card is brought into view as for a link from another panel (the
  // zoom stays). A selection that went elsewhere drops the wish.
  const followed = React.useRef<string | null>(null);
  const follow = (itemId: string) => {
    if (browsing) {
      onSelect?.(itemId);
      return;
    }
    if (trace) setDetailReveal({ id: itemId });
    else {
      if (overview) {
        setCardOrigin({ key });
        setCards(true);
      } else if (cardGroup && !page?.ids.has(itemId)) {
        setCardOrigin({ key, group: cardGroup.key, anchor: itemId });
      }
      followed.current = itemId;
    }
    onSelect?.(itemId);
  };
  React.useEffect(() => {
    if (!followed.current) return;
    if (followed.current === selectedId) pendingReveal.current = selectedId;
    followed.current = null;
  }, [selectedId]);
  React.useEffect(() => {
    const id = pendingReveal.current;
    if (!id || !graph.nodes.some((node) => node.id === id)) return undefined;
    const align = !selectedId && cardOrigin?.anchor === id ? "start" : "nearest";
    const drawn = () => Array.from(canvasRef.current?.querySelectorAll('[data-testid="workgraph-graph-node"]') ?? [])
      .some((element) => element.getAttribute("data-item-id") === id);
    if (typeof requestAnimationFrame !== "function") {
      if (drawn()) {
        graphRef.current?.reveal(id, align);
        pendingReveal.current = null;
      }
      return undefined;
    }
    let waited = 0;
    let settled = 0;
    let handle = 0;
    const step = () => {
      if (drawn()) {
        graphRef.current?.reveal(id, align);
        if (settled++ < 3) handle = requestAnimationFrame(step);
        else pendingReveal.current = null;
      } else if (waited++ < 60) {
        handle = requestAnimationFrame(step);
      }
    };
    step();
    return () => cancelAnimationFrame(handle);
  }, [graph.nodes, revealRequest, selectedId, cardOrigin?.anchor]);
  const drawnItems = graph.nodes.filter((node) => node.kind === "item").length;
  const goals = graph.nodes.length - drawnItems;
  const ariaLabel = joinMeta(
    plural(drawnItems, "item"),
    goals ? plural(goals, "goal") : "",
    plural(graph.edges.length, "link"),
  ).replace(/ · /g, ", ");

  if (model.items.size === 0) {
    return <EmptyState inline title="No work items yet" />;
  }

  // An item opened from Activity sits above it. Keep the event list
  // mounted so Back preserves the search, page and reading position.
  const drawer = selectedId || aside ? (
    <div className="workgraph-drawer" data-testid="workgraph-drawer" onKeyDown={event => {
      if (!browsing || !selectedId || event.defaultPrevented || event.nativeEvent.isComposing) return;
      if (event.key === "Escape" && (event.target as HTMLElement).closest(".work-cards__nav")) {
        returnToCard.current = selectedId;
        onSelect?.(null);
      } else {
        if (cardIndex < 0 || !(event.target as HTMLElement).closest(".work-cards__nav, .workgraph-graph__detail-title")
          || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
        const row = cardData.cards[cardIndex + (event.key === "ArrowDown" ? 1 : -1)];
        if (row) onSelect?.(row.key);
      }
      event.preventDefault();
      event.stopPropagation();
    }}>
      {aside ? (
        <div className="workgraph-activity-host" hidden={Boolean(selectedId)}>
          <DetailDrawer
            testId={aside.testId}
            title={aside.title}
            mark={<KitGlyph name="clock" />}
            onClose={aside.onClose}
          >
            {aside.content}
          </DetailDrawer>
        </div>
      ) : null}
      {browsing && selectedId && !aside ? (
        <CardNavigation cards={cardData.cards} index={cardIndex}
          onShowAll={cardIndex < 0 && cardData.group && cardData.rows.some(row => row.key === selectedId)
            ? () => cardView?.change({ group: undefined }) : undefined}
          onChange={id => { setPaged(id); onSelect?.(id); }} />
      ) : null}
      {selectedId ? <WorkItemDrawer
        autoFocus={!paged || paged !== selectedId}
        model={model}
        itemId={selectedId}
        events={events}
        activity={activity}
        items={items}
        doneBy={doneBy}
        canManage={canManage}
        handlers={handlers}
        onSelect={onSelect}
        onFollow={onSelect ? follow : undefined}
        onFocus={onFocus && graph.focus?.id !== selectedId ? onFocus : undefined}
        returnFocus={() => {
          if (aside) return;
          if (browsing) returnToCard.current = selectedId;
          else if (trace) {
            const button = detailTarget.current;
            if (button?.isConnected && button.dataset.itemId === selectedId) button.focus({ preventScroll: true });
            else mainRef.current?.querySelector<HTMLButtonElement>(".work-map--focus .work-links__center button")?.focus();
          } else if (overview) {
            const button = returnTarget.current;
            if (button?.isConnected) button.focus({ preventScroll: true });
            else mainRef.current?.querySelector<HTMLElement>(".work-map")?.focus();
          } else graphRef.current?.focusNode(selectedId);
        }}
      /> : null}
    </div>
  ) : null;

  const main = (
    <div className="workgraph-graph__main" ref={mainRef} onClickCapture={rememberPosition} onKeyDown={event => {
      if (event.key !== "Escape" || event.defaultPrevented || event.nativeEvent.isComposing
        || event.target instanceof HTMLSelectElement || (!trace && !overview && !cardGroup)) return;
      if (selectedId) onSelect?.(null);
      else if (trace) onFocus?.(null);
      else if (cardGroup && !aside) switchView(false);
      else return;
      event.preventDefault();
      event.stopPropagation();
    }}>
      {graph.focus ? (
        <div className="workgraph-graph__focus" data-testid="workgraph-focus" data-focus-id={graph.focus.id}>
          {/* The way back comes first: on a pane too narrow to hold the
              item's drawer beside the picture, the drawer lies over the
              right of this bar. */}
          <Button size="sm" data-testid="workgraph-focus-exit" onClick={() => onFocus?.(null)}>
            {cardView ? "Back to cards" : "Back to all work"}
          </Button>
          <span className="workgraph-graph__focus-text">
            <span className="workgraph-graph__focus-label">Dependencies of</span>
            {" "}
            <strong className="workgraph-graph__focus-title" title={graph.focus.title}><NumberedName>{graph.focus.title}</NumberedName></strong>
            <span className="workgraph-graph__focus-counts">
              {joinMeta(
                graph.focus.blockers ? `${graph.focus.blockers} before it` : "nothing before it",
                graph.focus.dependents ? `${graph.focus.dependents} after it` : "nothing after it",
              )}
            </span>
          </span>
          {trace ? (
            <Button size="sm" data-testid="workgraph-focus-cards" onClick={() => switchView(true)}>Diagram</Button>
          ) : null}
        </div>
      ) : null}
      {trace ? (
        <WorkGraphDependencyMap
          key={trace.focus.id}
          focusId={trace.focus.id}
          model={model}
          links={trace.links}
          highlightCriticalPath={highlightCriticalPath}
          onSelect={onSelect}
          selectedId={selectedId}
          returnTarget={detailTarget}
          reveal={detailReveal}
        />
      ) : null}
      {cardGroup ? (
        <div className="workgraph-graph__focus is-group" data-testid="workgraph-card-group">
          <strong className="workgraph-graph__focus-title" title={cardGroup.name}><NumberedName>{cardGroup.name}</NumberedName></strong>
          {page && page.range.total > 1 ? (
            <RangePager range={page.range} label="cards in this group" onChange={index => {
              if (selectedId) onSelect?.(null);
              setCardOrigin({ key, group: cardGroup.key, page: index });
            }} />
          ) : <span className="workgraph-graph__focus-counts">{plural(cardGroup.items.length, "item")}</span>}
          <Button size="sm" data-testid="workgraph-all-cards" onClick={() => {
            setCardOrigin({ key });
            mainRef.current?.querySelector<HTMLButtonElement>('[data-testid="workgraph-show-overview"]')?.focus();
          }}>All cards</Button>
        </div>
      ) : null}
      {map ? (
        <WorkGraphOverview
          filterKey={filterKey}
          model={model}
          map={map}
          context={context}
          inCards={fromMap || browsing}
          browseGroup={browseOverviewGroup}
          onBrowse={onBrowse && ((by, key, anchor) => {
            switched.current = true;
            onBrowse(by, key, anchor);
          })}
          highlightCriticalPath={highlightCriticalPath}
          onSelect={onSelect}
          selectedId={selectedId}
          onCards={(group, anchor) => switchView(true, group, anchor)}
          returnTarget={returnTarget}
          hidden={!overview}
          footer={footer}
        />
      ) : null}
      {browsing && cardView && visible ? (
        <WorkGraphCards model={model} data={cardData} filterKey={key}
          view={cardView} selectedId={selectedId} onSelect={onSelect} now={minute * 60_000}
          listRef={cardList} footer={footer} onGraph={() => {
            onGraph?.();
            mainRef.current?.closest(".workgraph")?.querySelector<HTMLElement>('[data-testid="workgraph-view-toggle:graph"]')?.focus();
          }} />
      ) : null}
      {!browsing && !overview && !trace ? (<>
        <div className="workgraph-graph__canvas" ref={canvasRef}>
          <GraphView
            ref={graphRef}
            nodes={graph.nodes}
            edges={graph.edges}
            frames={graph.frames}
            layout="layered"
            // Cards with no dependency wrap across the pane instead of running
            // down one column, and a link that skips a step does not run
            // through the card between.
            wrapLoose
            wrapSmallFrames
            wrapItemTitles
            clearSkippedRows
            density={density}
            selection={selection}
            onSelect={(ids) => onSelect?.(ids.length > 0 ? ids[ids.length - 1] : null)}
            onOpen={(id) => {
              onSelect?.(id);
              const frame = graph.frames.find((candidate) => candidate.id === id);
              if (!frame) return;
              // Double-click (or Enter on) a goal's header: a folded finished
              // goal opens; any other goal is zoomed to.
              if (frame.collapsed && onToggleGoal) onToggleGoal(id);
              else graphRef.current?.fitTo([id]);
            }}
            hoverHighlight="chain"
            accentPath={graph.accentPath}
            edgeLabels={farOut ? "hover" : graph.edgeLabels}
            // Nothing floats on the picture: the edges carry their words (the
            // legend's link toggles are in the header menu), the zoom controls
            // sit in the bar below, and the minimap stays off.
            legend="off"
            controls={false}
            minimap="off"
            // The picture reads top to bottom like a page: the wheel scrolls
            // it, and zooms with Ctrl or Cmd held.
            wheelZoom="scroll"
            hiddenRelations={hiddenRelations}
            onViewportChange={onViewportChange}
            onFitScale={onFitScale}
            renderer="svg"
            labels="all"
            ariaLabel={ariaLabel}
            testIdPrefix="workgraph-graph"
            testIds={{
              root: "workgraph-graph-frame",
              svg: "workgraph-graph",
              viewport: "workgraph-graph-viewport",
              node: "workgraph-graph-node",
              edge: "workgraph-graph-edge",
              edgeLabel: "workgraph-graph-edge-label",
            }}
            classNames={{
              node: "workgraph-graph__node",
              itemTitle: "workgraph-graph__node-title",
              itemMeta: "workgraph-graph__node-meta",
              edge: "workgraph-graph__edge",
              edgeLabel: "workgraph-graph__edge-label",
              frame: "workgraph-graph__frame",
            }}
            renderNodeDecor={renderNodeDecor}
            cacheKey={cacheKey ? `workgraph:${cacheKey}` : "workgraph:default"}
            className="workgraph-graph__view"
          />
        </div>
        <div className="workgraph-graph__footer is-canvas">
          <WorkGraphZoomBar
            graphRef={graphRef}
            listen={listenToScale}
            notDrawn={graph.notDrawn}
            compactOnZoom={compactOnZoom}
            inFocus={!!dependencies}
            inGroup={!!cardGroup}
            onOverview={canReturn ? () => switchView(false) : undefined}
            onFit={() => {
              if (canReturn && (graph.notDrawn > 0 || fitScale.current < READABLE_FIT_SCALE)) switchView(false);
              else fitCards(focusKey ?? selectedId ?? null);
            }}
            onShowOutline={onShowOutline}
            crossFrameHidden={graph.crossFrameHidden}
          />
          {footer}
        </div>
      </>) : null}
      {trace ? footer : null}
    </div>
  );

  return (
    <div className="workgraph-graph" data-lod={graph.lod ? "true" : undefined} data-focus={graph.focus ? "true" : undefined}>
      <DrawerLayout
        main={main}
        drawer={drawer}
        open={Boolean(drawer)}
        onClose={() => {
          if (selectedId) {
            if (browsing && !aside) returnToCard.current = selectedId;
            onSelect?.(null);
          } else aside?.onClose();
        }}
        persistKey="workgraph"
        backLabel={selectedId && aside ? "Back to activity" : browsing ? "Back to cards" : "Back to the graph"}
        testId="workgraph-graph-layout"
      />
    </div>
  );
}

/** A short graph scrolls inside the panel, whose scroll range shrinks
 * while the drawer takes over. Restore the opening position once the map
 * is visible again. On resize track keyboard focus across both layouts. */
function useMapPosition(main: React.RefObject<HTMLDivElement | null>, active: boolean, drawer: boolean) {
  const saved = React.useRef<{ target: HTMLElement; top: number; activity: boolean } | null>(null);
  React.useLayoutEffect(() => {
    if (drawer) return;
    const root = main.current;
    const panel = root?.closest<HTMLElement>(".workgraph");
    if (!root || !panel) return;
    const position = saved.current;
    saved.current = null;
    if (position) {
      // The first read replaces "Show activity" with the loaded count.
      const target = position.activity
        ? root.querySelector<HTMLElement>(".workgraph-strip__all, .workgraph-strip button")
        : position.target;
      if (target && root.contains(target) && !target.closest("[hidden]")) {
        panel.scrollTop = position.top;
        if (position.activity) target.focus({ preventScroll: true });
        target.scrollIntoView?.({ block: "nearest", inline: "nearest" });
      }
    }
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      const focused = root.ownerDocument.activeElement;
      if (!focused || !root.contains(focused)) return;
      const toolbar = focused.closest(".workgraph-graph__footer");
      if (toolbar || focused.closest(".work-map")) {
        // If a narrow toolbar wraps, keep its second row reachable too.
        (toolbar ?? focused).scrollIntoView?.({ block: "nearest", inline: "nearest" });
      }
    });
    observer.observe(panel);
    return () => observer.disconnect();
  }, [active, drawer, main]);

  return (event: React.MouseEvent<HTMLDivElement>) => {
    if (drawer || !(event.target instanceof Element)) return;
    const activity = event.target.closest<HTMLElement>(".workgraph-strip__all, .workgraph-strip__read");
    const target = activity ?? (active && event.target.closest<HTMLElement>(".work-map__item"));
    if (!target) return;
    const panel = target.closest<HTMLElement>(".workgraph");
    if (panel) saved.current = { target, top: panel.scrollTop, activity: Boolean(activity) };
  };
}
