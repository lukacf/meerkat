import React from "react";
import { ApprovalCard, DepartedApprovalCard, HostAttentionCard, PrivateReplyCard, deadlineWords, useApprovalClock, useApprovalSearch, useApprovalViewer } from "../../../packages/console-components/src/conversation/approval-card";
import { QuestionSetList, useQuestionSetDrafts, type QuestionSetsView } from "../../../packages/console-components/src/conversation/question-set-card";
import { AlertList, type AlertsView } from "../../../packages/console-components/src/conversation/alert-card";
import { approvalAudience } from "../../../packages/console-core/src/pending-approvals";
import { countedQuestionSets } from "../../../packages/console-core/src/pending-questions";
import { countedAlerts } from "../../../packages/console-core/src/pending-alerts";
import type { GatingAuditEntryView } from "../../../packages/console-core/src/control-plane";
import type { ConsoleAttentionItem, ConsoleAttentionSnapshot } from "../../../packages/console-core/src/console-attention";
import { hostDecideLinks, type HostAttentionItem, type HostAttentionSnapshot, type HostAttentionSourceConfig } from "../../../packages/console-core/src/host-attention";
import { usePendingFocus } from "../../../packages/console-components/src/conversation/pending-pages";
import { useRecordPages } from "./record-pages";
import type { PendingApproval, PendingApprovalSnapshot } from "../../../packages/console-core/src/pending-approvals";
import {
  Button,
  Chip,
  Count,
  DotStrip,
  EmptyState,
  FigureTile,
  GlanceStrip,
  IconButton,
  KeyValueList,
  ListRow,
  LoadingState,
  Notice,
  PanelBody,
  PanelHeader,
  PanelShell,
  PanelTabPanel,
  PanelTabs,
  RelativeTime,
  RowList,
  SelectField,
  StatusDot,
  StatusMark,
  StatusRow,
  TechnicalId,
  agentDisplayName,
  formatAbsoluteTime,
  formatClockTime,
  formatDuration,
  humanizeEnum,
  joinMeta,
  plural,
  riskTierWord,
  riskTone,
  standardPanelMenu,
  toEpochMs,
  useAgentDirectory,
  usePanelDensity,
  useShowTechnicalIds,
} from "../../../packages/console-components/src/panel-kit";
import type { AgentDirectory, DotStripItem, EmptyStateKind, SummaryFact, Tone } from "../../../packages/console-components/src/panel-kit";
import {
  RISK_TIERS,
  actionTitles,
  auditRows,
  byDeadline,
  decidedSince,
  decisionEvents,
  groupByDay,
  inboxTiming,
  recordOf,
  riskMix,
  startOfDay,
  type AuditRow,
  type DecisionEvent,
  type DecisionKind,
  type RawRecord,
} from "./gating-model";
import { DecisionCardList } from "./DecisionCard";
import { decisionCardsBesideAlerts, decisionCardsBesideQuestions, type DecisionCardView, type OwnDecisionWithdrawal } from "./decision-cards";

interface GatingInboxPanelProps {
  pending: unknown[];
  audit: unknown[];
  onDecide: (pendingId: string, decision: "approve" | "reject" | "escalate") => void;
  readOnly?: boolean;
  resource?: PendingApprovalSnapshot;
  /** The question sets agents asked and how this console answers them,
   *  listed on Pending above the approvals. A gateway without question
   *  sets, a denied read and a read still loading show nothing. */
  questions?: QuestionSetsView;
  /** The alerts agents raised and how this console acknowledges them,
   *  listed on Pending above the question sets. A gateway without alerts, a
   *  denied read and a read still loading show nothing. */
  alerts?: AlertsView;
  /** Refreshes the pending queue (the Pending tab). */
  onRefresh?: () => void;
  refreshing?: boolean;
  /** Refreshes the recorded approvals (the Audit and Auto tabs). */
  onRefreshAudit?: () => void;
  refreshingAudit?: boolean;
  /** When the recorded approvals last loaded. */
  auditUpdatedAtMs?: number | null;
  /** False until the current runtime has provided its own audit. */
  auditLoaded?: boolean;
  /** Why the last refresh of the recorded approvals failed, if it did. */
  auditError?: string | null;
  /** How many records the audit read asks for: a full read is a window of
   * the newest records, and its counts say so. */
  auditLimit?: number;
  /** How long the gateway keeps the recorded approvals, as the audit read
   * reports it: `process` keeps them in the gateway's memory, so decisions
   * from before a gateway restart may be missing. */
  auditRetention?: string | null;
  selectedPendingId?: string;
  /** Host-provided attention items, listed on Pending after the approvals. */
  hostAttention?: HostAttentionSnapshot;
  /** Attention sources whose `decide_href` a read-only session links to. */
  hostDecideSources?: readonly HostAttentionSourceConfig[];
  /** The signed-in person's own attention items (replies meant for them
   *  alone), listed on Pending after the approvals, before the host's. */
  consoleAttention?: ConsoleAttentionSnapshot;
  /** Dismisses one of the person's items; absent on a read-only console,
   *  which offers no Dismiss. */
  onDismissAttention?: (item: ConsoleAttentionItem) => void | Promise<void>;
  /** Grows by one each time Needs you opens the inbox: each new value shows
   *  the Pending tab, also in an inbox that is already open on another tab. */
  showPending?: number;
  /** The durable decisions the caller may see, listed on Pending after the
   *  approvals. Read only: a decision is decided where it was presented. */
  decisions?: readonly DecisionCardView[];
  /** The cursor of the decisions' last page, while more may follow: the
   *  list then offers "Load more", which asks for the page after it. */
  decisionsNextAfter?: string;
  /** Read the page of decisions after `after`. */
  onLoadMoreDecisions?: (after: string) => void;
  /** Whether a further page of decisions is being read. */
  decisionsLoadingMore?: boolean;
  decisionsMoreFailed?: boolean;
  /** The withdrawal of this page's own requests from their decision cards. */
  ownDecisions?: OwnDecisionWithdrawal;
  /** Whether a person is signed in to the console. The decision cards offer
   *  no decision either way. */
  signedIn?: boolean;
}

type Tab = "pending" | "auto" | "audit" | "policies";

const DAY_MS = 24 * 3_600_000;

function textOf(value: unknown): string {
  return typeof value === "string" ? value.trim() : "";
}

function waitedMs(entry: RawRecord): number | null {
  const waited = entry.waited_ms ?? entry.waited ?? entry.age_ms;
  return typeof waited === "number" && Number.isFinite(waited) && waited >= 0 ? waited : null;
}

function payloadSummary(entry: RawRecord): string {
  const payload = entry.payload;
  if (typeof payload === "string") return payload;
  if (payload && typeof payload === "object") {
    try {
      const parts: string[] = [];
      for (const [k, v] of Object.entries(payload).slice(0, 3)) {
        parts.push(`${k}=${String(v).slice(0, 20)}`);
      }
      return parts.join(" ");
    } catch { return ""; }
  }
  return String(entry.summary || entry.reason || "");
}

/// The action people read: the label the request carried ("Send message"),
/// else the label of another record of the same action (a decision row
/// carries none), else the action ID in words. The raw ID stays in the
/// row's tooltip.
function actionTitle(raw: RawRecord, record: GatingAuditEntryView, titles?: ReadonlyMap<string, string>): string {
  const label = textOf(recordOf(raw.detail).action) || textOf(raw.action) || (record.actionId ? titles?.get(record.actionId) : "") || "";
  if (label) return label;
  // An owner-minted id ("gate-action-v2-6dd2...-000066") reads as nothing
  // in words; a named action ("send-message") reads as its words.
  if (record.actionId && /[0-9a-f]{12,}|\d{5,}/i.test(record.actionId)) return "Untitled request";
  return humanizeEnum(record.actionId) || humanizeEnum(record.eventType) || "Unknown action";
}

const OUTCOME_WORDS: Record<string, string> = {
  allowed: "Allowed",
  allowed_with_audit: "Allowed with audit",
  safe_draft: "Kept as a draft",
  pending_approval: "Waiting for approval",
};

function outcomeWords(outcome: string | undefined): string {
  return outcome ? OUTCOME_WORDS[outcome] || humanizeEnum(outcome) : "";
}

/// The human decisions a recorded event shows as its chip (recordVerdict),
/// so its facts do not repeat them.
const DECISION_VERDICTS = new Set(["approve", "reject", "escalate"]);

/// The headline status of a recorded event: the human decision when there
/// was one, else what happened, else the outcome.
function recordVerdict(record: GatingAuditEntryView): { label: string; tone: Tone } | null {
  if (record.decision === "approve") return { label: "Approved", tone: "ok" };
  if (record.decision === "reject") return { label: "Rejected", tone: "crit" };
  if (record.decision === "escalate") return { label: "Escalated", tone: "warn" };
  if (record.automaticAllowance) return { label: "Allowed automatically", tone: "ok" };
  switch (record.eventType) {
    // No one decided in time and the safe fallback applied: a quiet mark,
    // as on the decisions strip.
    case "timeout_fallback": return { label: "Timed out", tone: "neutral" };
    // The requester withdrew it before anyone decided; nothing ran.
    case "request_withdrawn": return { label: "Withdrawn", tone: "neutral" };
    case "pending_created": return { label: "Requested", tone: "neutral" };
    case "approval_notification": return { label: "Approver notified", tone: "neutral" };
    case "conflict_blocked": return { label: "Blocked", tone: "warn" };
    default: break;
  }
  if (record.outcome === "pending_approval") return { label: "Waiting for approval", tone: "warn" };
  if (record.outcome === "safe_draft") return { label: "Kept as a draft", tone: "warn" };
  if (record.outcome === "allowed" || record.outcome === "allowed_with_audit") return { label: "Allowed", tone: "ok" };
  return record.eventType ? { label: humanizeEnum(record.eventType), tone: "neutral" } : null;
}

/// The risk in words with its tier code: "High (R3)"; a missing tier reads
/// "Unknown", an unrecognized one "Unknown (as recorded)".
function riskWords(record: GatingAuditEntryView): string {
  if (record.riskTier === "unknown") {
    return `Unknown${record.recordedRiskTier ? ` (${record.recordedRiskTier})` : ""}`;
  }
  const word = riskTierWord(record.riskTier);
  const code = record.riskTier.toUpperCase();
  return word ? `${word} (${code})` : code;
}

const ASSURANCE_WORDS: Record<string, string> = {
  person_authenticated: "person authenticated",
  service_credential: "service credential",
  device_trusted: "device trusted",
};

/// Who decided, in words: the verified principal the record names, the
/// approver label they decided as when it is another name, and the
/// assurance the decision was authenticated with:
/// "alice@example.test (as Release manager) - person authenticated".
function deciderWords(record: GatingAuditEntryView, directory: AgentDirectory): string {
  const principal = record.decidingPrincipal ?? "";
  const as = record.approverId && record.approverId !== principal
    ? ` (as ${agentDisplayName(record.approverId, directory)})`
    : "";
  const assurance = record.deciderAssurance
    ? ` - ${ASSURANCE_WORDS[record.deciderAssurance] ?? humanizeEnum(record.deciderAssurance).toLowerCase()}`
    : "";
  return `${principal}${as}${assurance}`;
}

/// The recorded facts of a row, each one "Label: value" string. People read
/// names; an identity the roster does not know reads as its key.
function recordFacts(
  record: GatingAuditEntryView,
  actor: string,
  directory: AgentDirectory,
  withDecision: boolean,
): string[] {
  const facts = [
    `Risk: ${riskWords(record)}`,
    `Actor: ${actor ? agentDisplayName(actor, directory) : "Not recorded"}`,
  ];
  if (withDecision) {
    // A recorded human decision is the row's chip (Approved, Rejected,
    // Escalated); the facts do not repeat it.
    if (!record.decision || !DECISION_VERDICTS.has(record.decision)) {
      facts.push(`Decision: ${record.decision ? humanizeEnum(record.decision) : "Not recorded"}`);
    }
    // A record that names the verified decider reads who decided, as which
    // approver and with what assurance; an older one keeps its label.
    if (record.decidingPrincipal) facts.push(`Decided by: ${deciderWords(record, directory)}`);
    else if (record.approverId) facts.push(`Approver: ${agentDisplayName(record.approverId, directory)}`);
    facts.push(`Outcome: ${outcomeWords(record.outcome) || "Not recorded"}`);
  }
  return facts;
}

/// Recorded events (Audit and Auto) or pending requests without the shared
/// approval resource. The fallback keys never double as decision targets.
function GatingRecordList({ rows, now, tab, titles, expandedId, toggle, onDecide }: {
  rows: AuditRow[];
  now: number;
  tab: "pending" | "audit" | "auto";
  titles: Map<string, string>;
  expandedId: string | null;
  toggle: (key: string) => void;
  onDecide?: GatingInboxPanelProps["onDecide"];
}) {
  const directory = useAgentDirectory();
  const pending = tab === "pending";
  const describe = React.useCallback(({ raw, record }: AuditRow) => {
    const actor = record.actorId || (pending ? textOf(raw.agent) || textOf(raw.identity) || textOf(raw.actor) : "");
    return [
      record.auditId, record.pendingId, record.actionId, actionTitle(raw, record, titles),
      record.eventType, record.decision, record.recordedRiskTier,
      record.approverId, record.decidingPrincipal, actor, textOf(recordOf(raw.detail).policy),
      pending ? "" : recordVerdict(record)?.label,
      ...recordFacts(record, actor, directory, !pending),
    ].join(" ");
  }, [titles, directory, pending]);
  const today = startOfDay(now);
  // Sort once before paging. Ties keep their original order within a day.
  const groups = React.useMemo(() => pending
    ? [{ key: "pending", label: "", rows }]
    : groupByDay(rows, today), [rows, today, pending]);
  const ordered = React.useMemo(() => groups.flatMap(group => group.rows), [groups]);
  const page = useRecordPages(ordered, describe, {
    size: 25, label: pending ? "approvals" : "records", testId: "gating-search",
  });
  const visible = new Set(page.visible);
  return (
    <div ref={page.section} className={pending ? "record-pages gating-inbox__requests" : "record-pages"} tabIndex={pending ? -1 : undefined}>
      {page.filters}
      {!page.visible.length ? <EmptyState inline title="No records match this search." /> : null}
      {groups.map(group => {
        const items = group.rows.filter(row => visible.has(row));
        if (!items.length) return null;
        return (
          <section key={group.key} className={pending ? undefined : "gating-day"} data-testid={pending ? undefined : `gating-day:${group.key}`}>
            {!pending ? (
              <div className="gating-day__label">
                {group.label}
                <Count value={items.length} />
              </div>
            ) : null}
            <RowList>
              {items.map(row => {
                const { raw, record } = row;
                const id = pending ? record.pendingId : record.auditId;
                const pid = id || `item-${pending ? "" : group.key + "-"}${group.rows.indexOf(row)}`;
                const key = `${tab}:${pid}`;
                return (
                  <GatingRecordRow
                    key={pid}
                    pid={pid}
                    raw={raw}
                    record={record}
                    kind={pending ? "pending" : "audit"}
                    expanded={expandedId === key}
                    onToggle={() => toggle(key)}
                    titles={titles}
                    actions={pending && onDecide && id ? (
                      <>
                        <Button size="sm" variant="positive" data-testid={`gating-action:${id}:approve`} onClick={() => onDecide(id, "approve")}>
                          Approve
                        </Button>
                        <Button size="sm" variant="danger" data-testid={`gating-action:${id}:reject`} onClick={() => onDecide(id, "reject")}>
                          Reject
                        </Button>
                        <Button size="sm" data-testid={`gating-action:${id}:escalate`} onClick={() => onDecide(id, "escalate")}>
                          Escalate
                        </Button>
                      </>
                    ) : undefined}
                  />
                );
              })}
            </RowList>
          </section>
        );
      })}
    </div>
  );
}

function GatingRecordRow({
  pid,
  raw,
  record,
  kind,
  expanded,
  onToggle,
  actions,
  titles,
}: {
  /// The row's key in its test ID: the request or audit ID, or a position.
  pid: string;
  raw: RawRecord;
  record: GatingAuditEntryView;
  kind: "pending" | "audit";
  expanded: boolean;
  onToggle: () => void;
  actions?: React.ReactNode;
  titles?: ReadonlyMap<string, string>;
}) {
  const directory = useAgentDirectory();
  const actor = record.actorId || (kind === "pending" ? textOf(raw.agent) || textOf(raw.identity) || textOf(raw.actor) : "");
  const verdict = kind === "audit" ? recordVerdict(record) : null;
  const facts = recordFacts(record, actor, directory, kind === "audit");
  const payload = kind === "pending" ? payloadSummary(raw) : "";
  if (payload) facts.push(`Details: ${payload}`);
  const recordedAt = toEpochMs((raw.timestamp_ms ?? raw.decided_at_ms ?? raw.recorded_at_ms) as number | undefined);
  const waited = kind === "pending" ? waitedMs(raw) : null;
  const policy = textOf(recordOf(raw.detail).policy);
  return (
    <div className="gitem-group">
      <ListRow
        className={expanded ? "gitem is-expanded" : "gitem"}
        testId={`gating-${kind}:${pid}`}
        dataAttributes={{ "data-risk": record.riskTier }}
        lead={<StatusDot tone={riskTone(record.riskTier)} className="gitem__risk" />}
        title={actionTitle(raw, record, titles)}
        titleAttr={record.actionId || undefined}
        subtitle={(
          <span className="gitem__facts">
            {facts.map((fact) => <span key={fact} className="gitem__fact">{fact}</span>)}
          </span>
        )}
        meta={(
          <>
            {verdict ? <Chip tone={verdict.tone} mark variant="quiet">{verdict.label}</Chip> : null}
            {waited !== null ? <span className="gitem__waited">{`Waiting ${formatDuration(waited)}`}</span> : null}
            {recordedAt !== null ? <RelativeTime value={recordedAt} /> : null}
          </>
        )}
        actions={actions}
        onActivate={onToggle}
        ariaExpanded={expanded}
      />
      {expanded ? (
        <div className="gitem__details">
          <KeyValueList
            items={[
              record.auditId ? { key: "audit", label: "Audit record ID", value: <TechnicalId value={record.auditId} label="Audit record ID" /> } : null,
              record.pendingId ? { key: "pending", label: "Request ID", value: <TechnicalId value={record.pendingId} label="Request ID" /> } : null,
              record.eventType ? { key: "event", label: "Event", value: <code className="gitem__code">{record.eventType}</code> } : null,
              policy ? { key: "policy", label: "Policy", value: <code className="gitem__code">{policy}</code> } : null,
              recordedAt !== null ? { key: "recorded", label: "Recorded", value: formatAbsoluteTime(recordedAt) } : null,
            ]}
          />
          {!record.auditId && !record.pendingId && !record.eventType && !policy && recordedAt === null ? (
            <p className="gitem__none">No technical details were recorded.</p>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

const RESOURCE_STATE: Record<
  Exclude<PendingApprovalSnapshot["status"], "ready">,
  { text: string; empty: EmptyStateKind; tone: Tone }
> = {
  forbidden: { text: "Approval access denied", empty: "no-access", tone: "locked" },
  unsupported: { text: "Approvals are not available for this connection", empty: "not-configured", tone: "locked" },
  loading: { text: "Loading approvals", empty: "empty", tone: "neutral" },
  stale: { text: "Approvals may be out of date", empty: "unavailable", tone: "warn" },
  unavailable: { text: "Approvals unavailable", empty: "unavailable", tone: "warn" },
};

const DECISION_MARK: Record<DecisionKind, { shape: DotStripItem["shape"]; tone: Tone; word: string; plural: string }> = {
  approve: { shape: "dot", tone: "ok", word: "Approved", plural: "approved" },
  reject: { shape: "diamond", tone: "crit", word: "Rejected", plural: "rejected" },
  escalate: { shape: "triangle", tone: "warn", word: "Escalated", plural: "escalated" },
  timeout: { shape: "hollow", tone: "neutral", word: "Timed out", plural: "timed out" },
};

/** The width of an element, followed as it resizes (a fallback where the
 * browser cannot observe it). */
function useWidth(fallback: number): [React.RefCallback<HTMLElement>, number] {
  const [width, setWidth] = React.useState(fallback);
  const observer = React.useRef<ResizeObserver | null>(null);
  const ref = React.useCallback((element: HTMLElement | null) => {
    observer.current?.disconnect();
    observer.current = null;
    if (!element || typeof ResizeObserver === "undefined") return;
    const measure = () => {
      const next = Math.floor(element.clientWidth);
      if (next > 0) setWidth((current) => (Math.abs(current - next) >= 2 ? next : current));
    };
    observer.current = new ResizeObserver(measure);
    observer.current.observe(element);
    measure();
  }, []);
  React.useEffect(() => () => observer.current?.disconnect(), []);
  return [ref, width];
}

/** Decisions (or automatic allowances) on the last day's axis: one mark per
 * decision, in its tone's shape, with the legend counted below. */
function DecisionsStrip({
  events,
  now,
  automatic,
}: {
  events: ReadonlyArray<{ id: string; at: number; kind: DecisionKind | "auto"; title: string; approverId?: string }>;
  now: number;
  automatic: boolean;
}) {
  const directory = useAgentDirectory();
  const [ref, width] = useWidth(560);
  // The axis spans the last day, or less when everything happened lately:
  // the last hour, 3, 6 or 12 hours, so recent marks do not pile up at "now".
  const recent = events.filter((event) => event.at >= now - DAY_MS && event.at <= now + 60_000);
  const oldest = recent.reduce((min, event) => Math.min(min, event.at), now);
  const hours = [1, 3, 6, 12, 24].find((span) => now - oldest <= span * 3_600_000 * 0.92) ?? 24;
  const start = now - hours * 3_600_000;
  const windowWords = hours === 1 ? "last hour" : `last ${hours} hours`;
  const shown = recent.filter((event) => event.at >= start);
  const counts = new Map<string, number>();
  for (const event of shown) counts.set(event.kind, (counts.get(event.kind) ?? 0) + 1);
  const items: DotStripItem[] = shown.map((event) => {
    const mark = event.kind === "auto" ? { shape: "dot" as const, tone: "ok" as Tone, word: "Allowed automatically" } : DECISION_MARK[event.kind];
    const by = event.approverId ? ` by ${agentDisplayName(event.approverId, directory)}` : "";
    return {
      id: event.id,
      t: event.at,
      shape: mark.shape,
      tone: mark.tone,
      label: `${mark.word}${by}: ${event.title}, ${formatClockTime(event.at)}`,
    };
  });
  const legend = automatic
    ? [{ key: "auto", tone: "ok" as Tone, text: `${counts.get("auto") ?? 0} allowed automatically` }]
    : (Object.keys(DECISION_MARK) as DecisionKind[]).map((kind) => ({ key: kind, tone: DECISION_MARK[kind].tone, text: `${counts.get(kind) ?? 0} ${DECISION_MARK[kind].plural}` }));
  const label = automatic
    ? `${plural(shown.length, "action")} allowed automatically in the ${windowWords}`
    : `${plural(shown.length, "decision")} in the ${windowWords}: ${legend.map((entry) => entry.text).join(", ")}`;
  return (
    <section className="gating-strip" aria-label={automatic ? `Allowed automatically, ${windowWords}` : `Decisions, ${windowWords}`}>
      <div className="gating-strip__head">
        <span className="gating-strip__label" data-testid="gating-strip-window">{automatic ? `Allowed automatically · ${windowWords}` : `Decisions · ${windowWords}`}</span>
        <span className="gating-strip__legend">
          {legend.map((entry) => (
            <span key={entry.key} className="gating-strip__legend-item" data-tone={entry.tone}>
              <StatusMark tone={entry.tone} />
              {entry.text}
            </span>
          ))}
        </span>
      </div>
      <div className="gating-strip__plot" ref={ref}>
        <DotStrip
          testId="gating-decisions-strip"
          testIdPrefix="gating-decision"
          items={items}
          start={start}
          end={now}
          width={Math.max(160, width)}
          height={20}
          markSize={8}
          axis
          now={now}
          label={label}
        />
      </div>
    </section>
  );
}

function riskLegend(mix: ReturnType<typeof riskMix>, includeEmpty = false): string[] {
  const words = RISK_TIERS.filter(tier => includeEmpty || mix[tier] > 0)
    .map(tier => `${riskTierWord(tier)} ${mix[tier]}`);
  if (mix.unknown) words.push(`Unknown ${mix.unknown}`);
  return words;
}

/** The risk mix of the recorded window as an ordinal ink ramp, R0 lightest
 * to R2 darkest, R3 in the negative tone; the words in the legend. */
function RiskMix({ mix }: { mix: ReturnType<typeof riskMix> }) {
  const words = riskLegend(mix, true).join(", ");
  return (
    <span className="gating-risk" data-testid="gating-risk-mix">
      <span className="gating-risk__bar" role="img" aria-label={`Risk of the recorded actions: ${words}`}>
        {RISK_TIERS.map((tier) => (mix[tier] > 0 ? (
          <span
            key={tier}
            className="gating-risk__seg"
            data-tier={tier}
            style={{ flexGrow: mix[tier] }}
            title={`${riskTierWord(tier)} risk (${tier.toUpperCase()}): ${plural(mix[tier], "action")}`}
          />
        ) : null))}
        {mix.unknown > 0 && (
          <span
            className="gating-risk__seg"
            data-tier="unknown"
            style={{ flexGrow: mix.unknown }}
            title={`Unknown risk: ${plural(mix.unknown, "action")}`}
          />
        )}
      </span>
    </span>
  );
}

function focusInboxCard(selected: HTMLElement, body: HTMLElement | null, section?: Element | null) {
  // Review may jump from another queue or the end of a long page.
  // Leave the title, risk and deadline clear of the pinned search bar,
  // even when a card is taller than the pane or the bar wraps.
  if (body) {
    const bar = section?.querySelector(".record-pages__filters");
    const inset = bar && getComputedStyle(bar).position === "sticky" ? bar.getBoundingClientRect().height : 0;
    const bounds = body.getBoundingClientRect();
    const card = selected.getBoundingClientRect();
    const top = bounds.top + inset + 8;
    if (card.top < top || card.bottom > bounds.bottom - 8) body.scrollTop += card.top - top;
  }
  selected.focus({ preventScroll: true });
}

// Keep the focus on the next reply after Dismiss, never on a new
// dismissal action. A reader who moved away while the host answered
// keeps their place. With no matches left, return to that list's search.
function useDismissReply(
  body: React.RefObject<HTMLDivElement | null>,
  replies: readonly ConsoleAttentionItem[],
  onDismiss: GatingInboxPanelProps["onDismissAttention"],
) {
  const restoring = React.useRef<{ id: string; index: number } | null>(null);
  React.useLayoutEffect(() => {
    const was = restoring.current;
    if (!was || replies.some(item => item.id === was.id)) return;
    restoring.current = null;
    const root = body.current;
    if (!root || root.ownerDocument.activeElement !== root.ownerDocument.body) return;
    const list = root.querySelector(".gating-inbox__replies");
    const rows = list?.querySelectorAll<HTMLElement>("[data-inbox-card]");
    const next = rows?.[Math.min(was.index, rows.length - 1)]
      ?? list?.querySelector<HTMLElement>("input")
      ?? root.closest(".cc-panel")?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
    if (next?.hasAttribute("data-inbox-card")) focusInboxCard(next, root, list);
    else next?.focus();
  }, [body, replies]);
  return onDismiss ? (item: ConsoleAttentionItem) => {
    const root = body.current;
    const rows = root?.querySelectorAll<HTMLElement>(".gating-inbox__replies [data-inbox-card]");
    const index = rows ? Array.from(rows).findIndex(row => row.contains(row.ownerDocument.activeElement)) : -1;
    restoring.current = index < 0 ? null : { id: item.id, index };
    return onDismiss(item);
  } : undefined;
}

function PrivateReplies({ items, dismiss }: {
  items: readonly ConsoleAttentionItem[];
  dismiss: GatingInboxPanelProps["onDismissAttention"];
}) {
  const directory = useAgentDirectory();
  const describe = React.useCallback((item: ConsoleAttentionItem) => [
    item.origin.identity, agentDisplayName(item.origin.identity, directory),
    item.text ?? "Content hidden by policy",
  ].join(" "), [directory]);
  const { focus, events } = usePendingFocus();
  const page = useRecordPages(items, describe, {
    size: 5, label: "private replies", testId: "reply-search",
    keepVisible: item => item.id === focus.current,
  });
  return (
    <div ref={page.section} {...events} className="gating-inbox__cards gating-inbox__replies record-pages"
      role="region" aria-label="Private replies" tabIndex={-1} data-testid="console-attention-list">
      {page.filters}
      {!page.visible.length ? <EmptyState inline title="No private replies match this search." /> : null}
      {page.visible.map(item => <PrivateReplyCard key={item.id} item={item} onDismiss={dismiss} />)}
    </div>
  );
}

function hostRequestText(item: HostAttentionItem) {
  return [item.title, item.sourceLabel, ...item.details.flatMap(detail => [detail.label, detail.value])].join(" ");
}

function HostRequests({ items, failed }: {
  items: readonly HostAttentionItem[];
  failed: readonly string[];
}) {
  const { focus, events } = usePendingFocus();
  const page = useRecordPages(items, hostRequestText, {
    size: 6, label: "host requests", testId: "host-request-search",
    keepVisible: focus.current ? item => JSON.stringify([item.sourceId, item.id]) === focus.current : undefined,
  });
  return (
    <div ref={page.section} {...events} className="gating-inbox__cards gating-inbox__host record-pages"
      role="region" aria-label="Host requests" tabIndex={-1} data-testid="host-attention-list">
      {page.filters}
      {failed.length ? (
        <Notice tone="warn" role="status" className="gating-inbox__host-note">
          {`Could not read: ${failed.join(", ")}`}
        </Notice>
      ) : null}
      {page.query && !page.visible.length ? <EmptyState inline title="No host requests match this search." /> : null}
      {page.visible.map(item => <HostAttentionCard key={JSON.stringify([item.sourceId, item.id])} item={item} />)}
    </div>
  );
}

export function GatingInboxPanel({
  pending,
  audit,
  onDecide,
  readOnly = false,
  resource,
  questions,
  alerts,
  onRefresh,
  refreshing = false,
  onRefreshAudit,
  refreshingAudit = false,
  auditUpdatedAtMs,
  auditLoaded = true,
  auditError,
  auditLimit,
  auditRetention,
  selectedPendingId,
  hostAttention,
  hostDecideSources,
  consoleAttention,
  onDismissAttention,
  showPending,
  decisions: durableDecisions,
  decisionsNextAfter,
  onLoadMoreDecisions,
  decisionsLoadingMore = false,
  decisionsMoreFailed = false,
  ownDecisions,
  signedIn = false,
}: GatingInboxPanelProps): React.JSX.Element {
  const [tab, setTab] = React.useState<Tab>("pending");
  const viewer = useApprovalViewer();
  const tabIds = React.useId();
  const [selectedId, setSelectedId] = React.useState<string | null>(null);
  const [expandedId, setExpandedId] = React.useState<string | null>(null);
  const [density, setDensity] = usePanelDensity("gating");
  const [showTechnicalIds, setShowTechnicalIds] = useShowTechnicalIds("gating");
  const bodyRef = React.useRef<HTMLDivElement>(null);
  const pendingRequests = React.useMemo(() => resource?.requests.filter((request) =>
    request.status === "pending" && resource.decisions[request.pendingId]?.phase !== "settled",
  ), [resource]);
  const pendingKnown = !resource || resource.status === "ready";
  // A connection without approvals (an aggregate console) says so instead of
  // showing counts that cannot apply to it.
  const approvalsUnsupported = resource?.status === "unsupported";
  const pendingCount = pendingRequests ? pendingRequests.length : pending.length;
  const cards = React.useMemo(() => byDeadline(resource?.requests ?? []), [resource?.requests]);
  const describeRequest = useApprovalSearch();
  const queue = useRecordPages(cards, describeRequest, { size: 12, label: "approvals", testId: "gating-search" });
  const selectedRef = React.useRef<HTMLDivElement>(null);
  const target = React.useRef<string | null>(null);
  const focusRequest = React.useRef<string | null>(null);
  // Accept a fresh Review even for the same ID. The resource can arrive
  // later. Once revealed, refreshes must not steal focus or reset a search.
  React.useLayoutEffect(() => {
    if (!selectedPendingId && !showPending) return;
    setTab("pending");
    setSelectedId(null);
    focusRequest.current = null;
    target.current = selectedPendingId ?? null;
    if (!selectedPendingId) {
      queue.reveal(0);
      if (bodyRef.current) bodyRef.current.scrollTop = 0;
    }
  }, [selectedPendingId, showPending, queue.reveal]);
  React.useLayoutEffect(() => {
    if (tab !== "pending" || !target.current) return;
    const index = cards.findIndex(request => request.pendingId === target.current);
    if (index < 0) return;
    queue.reveal(index);
    setSelectedId(target.current);
    focusRequest.current = target.current;
    target.current = null;
  }, [tab, cards, selectedPendingId, showPending, queue.reveal]);
  React.useLayoutEffect(() => {
    if (tab !== "pending") {
      focusRequest.current = selectedId;
      return;
    }
    const selected = selectedRef.current;
    if (!selected || selected.dataset.approvalId !== focusRequest.current) return;
    focusRequest.current = null;
    focusInboxCard(selected, bodyRef.current, queue.section.current);
  });

  const auditEntries = React.useMemo(() => auditRows(audit), [audit]);
  const legacyRequests = React.useMemo(() => resource ? [] : auditRows(pending), [resource, pending]);
  const automaticallyAllowed = React.useMemo(() => auditEntries.filter(entry => entry.record.automaticAllowance), [auditEntries]);
  const automaticCount = automaticallyAllowed.length;
  const auditCapped = auditLimit !== undefined && audit.length >= auditLimit;
  // Titles seen in this session stay known: a request decided here leaves
  // the queue, and its own record may be older than the audit window.
  const titleMemory = React.useRef(new Map<string, string>());
  const titles = React.useMemo(() => {
    const read = actionTitles(auditEntries, resource?.requests ?? []);
    for (const [action, title] of read) titleMemory.current.set(action, title);
    return new Map(titleMemory.current);
  }, [auditEntries, resource?.requests]);
  const decisions = React.useMemo(() => decisionEvents(auditEntries, titles), [auditEntries, titles]);
  const openQuestions = countedQuestionSets(questions?.snapshot.status, questions?.snapshot.sets.length ?? 0);
  const openAlerts = countedAlerts(alerts?.snapshot.status, alerts?.snapshot.alerts.length ?? 0);
  const waiting = pendingCount + openQuestions + openAlerts;
  const { oldest, next } = React.useMemo(() => inboxTiming(
    pendingRequests ?? [],
    openQuestions && questions ? questions.snapshot.sets : [],
    openAlerts && alerts ? alerts.snapshot.alerts : [],
  ), [pendingRequests, openQuestions, questions, openAlerts, alerts]);
  const now = useApprovalClock([next?.deadlineAtMs]);
  const nextWords = next ? deadlineWords(next.deadlineAtMs, now) : null;
  const decidedToday = decidedSince(decisions, startOfDay(now));
  const mix = React.useMemo(() => riskMix(auditEntries), [auditEntries]);
  const highRisk = pendingRequests?.filter((request) => request.riskTier === "r3" || request.riskTier === "r4").length ?? 0;

  const toggle = (key: string) => setExpandedId((current) => (current === key ? null : key));

  // The person's own replies follow the approvals on Pending, then the
  // host-provided attention items: link cards that the host decides on its
  // own page, then the sources that could not be read. None hides an
  // approval. While any show, an empty approval list says so in one line, so
  // the items stay in view.
  const replyItems = tab === "pending" ? consoleAttention?.items ?? [] : [];
  const dismiss = useDismissReply(bodyRef, replyItems, onDismissAttention);
  const hostItems = tab === "pending" ? hostAttention?.items ?? [] : [];
  const hostFailedSources = tab === "pending" ? hostAttention?.failedSources ?? [] : [];
  // Durable decisions follow the approvals too, read only: each one is
  // decided where it was presented. "Load more" follows the list's cursor.
  // A question set the question list holds is not among them: it is
  // answered on its own card above, and listed once. An alert the alert
  // list holds is not among them either, by the same rule.
  const decisionCards = tab === "pending"
    ? decisionCardsBesideAlerts(decisionCardsBesideQuestions(durableDecisions ?? [], questions?.snapshot), alerts?.snapshot)
    : [];
  const decisionCursor = tab === "pending" && onLoadMoreDecisions ? decisionsNextAfter : undefined;
  const hostCardsShown = hostItems.length > 0 || hostFailedSources.length > 0;
  const hostShown = replyItems.length > 0 || hostCardsShown || decisionCards.length > 0
    || decisionCursor !== undefined;
  const hostList = hostShown ? (
    <>
      {decisionCards.length || decisionCursor !== undefined ? (
        <DecisionCardList
          cards={decisionCards}
          signedIn={signedIn}
          nextAfter={decisionCursor}
          onLoadMore={onLoadMoreDecisions}
          loadingMore={decisionsLoadingMore}
          moreFailed={decisionsMoreFailed}
          own={ownDecisions}
        />
      ) : null}
      {replyItems.length ? <PrivateReplies items={replyItems} dismiss={dismiss} /> : null}
      {hostCardsShown ? <HostRequests items={hostItems} failed={hostFailedSources} /> : null}
    </>
  ) : null;
  // The agents' question sets head Pending (the only tab that lists what
  // waits): each is answered on its card. The ones still open count with the
  // requests that wait, once their list was read: a list that may be out of
  // date keeps its cards and is not counted, as on the sidebar's badge. A
  // set the gateway no longer lists leaves one line where its card was; the
  // list shows it only when it showed the card. A first read that failed is
  // said there too, with a way to try again. What sits beside the list (the
  // empty inbox, small or large) follows what the list shows, which only
  // the list knows.
  const [questionListShows, setQuestionListShows] = React.useState(false);
  const questionsShown = questions !== undefined && questionListShows;
  const inboxDrafts = useQuestionSetDrafts(questions?.snapshot);
  const questionList = questions !== undefined ? (
    <QuestionSetList view={questions} inboxDrafts={inboxDrafts} readOnly={readOnly} className="gating-inbox__cards gating-inbox__questions" testId="question-set-list" onContent={setQuestionListShows} />
  ) : null;
  // The agents' alerts stand first on Pending, above the question sets, by
  // the same rules: each is acknowledged on its card; the open ones count
  // once their list was read; an alert the gateway no longer lists leaves
  // one line where its card was.
  const [alertListShows, setAlertListShows] = React.useState(false);
  const alertsShown = alerts !== undefined && alertListShows;
  const alertList = alerts !== undefined ? (
    <AlertList view={alerts} readOnly={readOnly} className="gating-inbox__cards gating-inbox__alerts" testId="alert-list" onContent={setAlertListShows} />
  ) : null;
  const listsShown = questionsShown || alertsShown;

  // Long alerts and question sets can put the first approval many
  // screens away. Jump within the same Pending list, preserving every
  // search, page and draft. No category is hidden.
  const sections = tab === "pending" ? [
    { key: "alerts", name: "Alerts", count: alerts ? alerts.snapshot.alerts.length + alerts.snapshot.closed.length : 0 },
    { key: "questions", name: "Questions", count: questions ? questions.snapshot.sets.length + questions.snapshot.closed.length : 0 },
    { key: "requests", name: "Approvals", count: cards.length || legacyRequests.length },
    { key: "decisions", name: "Decisions", count: decisionCards.length },
    { key: "replies", name: "Replies", count: replyItems.length },
    { key: "host", name: "Host requests", count: hostItems.length + hostFailedSources.length },
  ].filter(section => section.count) : [];
  const jumpTo = (key: string) => {
    const body = bodyRef.current;
    const section = body?.querySelector<HTMLElement>(`.gating-inbox__${key}`);
    if (!body || !section) return;
    section.focus({ preventScroll: true });
    body.scrollTop += section.getBoundingClientRect().top - body.getBoundingClientRect().top;
  };
  const jumps = sections.length > 1 && sections.some(section => section.count > 1) ? (
    <nav aria-label="Pending sections" className="gating-inbox__jumps">
      {sections.length > 4 ? (
        <SelectField className="gating-inbox__pick" label="Jump to pending section" showLabel={false}
          testId="gating-section" value="" onChange={jumpTo}
          options={[{ value: "", label: "Jump to section…", disabled: true }, ...sections.map(({ key, name }) => ({ value: key, label: name }))]} />
      ) : null}
      <span>Jump to</span>
      {sections.map(({ key, name }) => (
        <Button key={key} variant="ghost" size="sm" aria-label={`Go to ${name.toLowerCase()}`}
          onClick={() => jumpTo(key)} data-testid={`gating-jump:${key}`}>
          {name}
        </Button>
      ))}
    </nav>
  ) : null;

  let content: React.ReactNode;
  if (tab === "pending" && resource) {
    const state = resource.status === "ready" ? null : RESOURCE_STATE[resource.status];
    // Requests decided elsewhere that waited for this viewer (all of them
    // while the viewer is unknown) stay, saying who decided them.
    const departed = (resource.departed ?? []).filter((item) => !viewer || approvalAudience(item.request, viewer).kind === "you");
    content = (
      <>
        {alertList}
        {questionList}
        {state && resource.requests.length === 0 ? (
          resource.status === "loading"
            ? <LoadingState variant="cards" rows={2} label={state.text} />
            : <EmptyState kind={state.empty} role="status" title={state.text} inline={hostShown || listsShown} />
        ) : state ? (
          <Notice tone={state.tone} role="status">{state.text}</Notice>
        ) : null}
        {resource.status === "ready" && pendingRequests?.length === 0 ? (
          <EmptyState
            illustration={hostShown || listsShown ? undefined : "approvals-clear"}
            title="No pending approvals."
            body="Requests that need a decision appear here, soonest deadline first."
            inline={hostShown || listsShown}
          />
        ) : null}
        {cards.length ? (
          <div ref={queue.section} className="record-pages gating-inbox__requests" tabIndex={-1} role="region" aria-label="Approval requests">
            {queue.filters}
            {queue.visible.length === 0 ? (
              <EmptyState inline title="No approvals match this search." />
            ) : (
              <div className="gating-inbox__cards">
                {queue.visible.map((request) => (
                  <div
                    key={request.pendingId}
                    ref={selectedId === request.pendingId ? selectedRef : undefined}
                    tabIndex={-1}
                    data-approval-id={request.pendingId}
                    data-selected={selectedId === request.pendingId}
                    className={selectedId === request.pendingId ? "is-selected" : undefined}
                  >
                    <ApprovalCard
                      request={request}
                      resourceStatus={resource.status}
                      decision={resource.decisions[request.pendingId]}
                      readOnly={readOnly || resource.readOnly}
                      readOnlyReason={readOnly ? undefined : resource.readOnlyReason}
                      decideLinks={readOnly || resource.readOnly ? hostDecideLinks(hostDecideSources, request.pendingId) : undefined}
                      onDecide={onDecide}
                    />
                  </div>
                ))}
              </div>
            )}
          </div>
        ) : null}
        {departed.length ? (
          <div className="gating-inbox__cards gating-inbox__departed" data-testid="gating-departed-list">
            {departed.map((item) => <DepartedApprovalCard key={item.request.pendingId} departed={item} />)}
          </div>
        ) : null}
        {hostList}
      </>
    );
  } else if (tab === "policies") {
    content = <EmptyState kind="unavailable" role="status" title="Policy details are not available in this console." />;
  } else if (tab === "pending") {
    const rows = legacyRequests;
    content = (
      <>
        {alertList}
        {questionList}
        {rows.length === 0 ? (
          <EmptyState title="No pending items." inline={hostShown || listsShown} />
        ) : (
          <GatingRecordList rows={rows} now={now} tab={tab} titles={titles} expandedId={expandedId} toggle={toggle}
            onDecide={readOnly ? undefined : onDecide} />
        )}
        {hostList}
      </>
    );
  } else if (!auditLoaded) {
    content = auditError && !refreshingAudit ? (
      <EmptyState
        kind="unavailable"
        role="alert"
        testId="gating-audit-error"
        title="Couldn’t load approval records"
        body={auditError}
        action={onRefreshAudit && <Button size="sm" onClick={onRefreshAudit}>Retry</Button>}
      />
    ) : <LoadingState label="Loading approval records" rows={4} />;
  } else {
    const rows: AuditRow[] = tab === "auto" ? automaticallyAllowed : auditEntries;
    const stripEvents = tab === "auto"
      ? automaticallyAllowed.flatMap(({ record, at, raw }, index) => (at === null ? [] : [{
        id: record.auditId || `auto-${index}`,
        at,
        kind: "auto" as const,
        title: actionTitle(raw, record, titles),
      }]))
      : decisions;
    content = (
      <>
        <Notice className="gating-inbox__note">Approval records do not confirm execution.</Notice>
        {rows.length > 0 ? <DecisionsStrip events={stripEvents as ReadonlyArray<DecisionEvent | { id: string; at: number; kind: "auto"; title: string }>} now={now} automatic={tab === "auto"} /> : null}
        {auditCapped ? (
          <p className="gating-inbox__window" data-testid="gating-audit-window">
            {`The newest ${audit.length.toLocaleString()} records. ${tab === "auto" ? `${automaticCount.toLocaleString()} of them were allowed automatically.` : "Older records are not loaded."}`}
          </p>
        ) : null}
        {auditRetention === "process" ? (
          <p className="gating-inbox__window" data-testid="gating-audit-retention">
            Kept in the gateway's memory: decisions from before a gateway restart may be missing.
          </p>
        ) : null}
        {rows.length === 0 ? (
          <EmptyState title={`No ${tab} items.`} inline={hostShown} />
        ) : (
          <GatingRecordList key={tab} rows={rows} now={now} tab={tab} titles={titles} expandedId={expandedId} toggle={toggle} />
        )}
        {hostList}
      </>
    );
  }

  // Refresh and freshness belong to the list on screen: the pending queue on
  // Pending, the recorded approvals on Audit and Auto, nothing on Policies.
  const refreshShown = tab === "pending" ? onRefresh : tab === "policies" ? undefined : onRefreshAudit;
  const loadingAudit = !auditLoaded && (!auditError || refreshingAudit);
  const refreshingShown = tab === "pending" ? refreshing : tab !== "policies" && (refreshingAudit || loadingAudit);
  const updatedShown = tab === "pending" ? resource?.updatedAtMs : tab === "policies" ? undefined : auditUpdatedAtMs ?? undefined;
  // A failed refresh keeps the records already loaded and says so.
  const errorShown = auditLoaded && (tab === "auto" || tab === "audit") && auditError
    ? `Couldn't refresh the approval records (${auditError}). Showing the ones loaded before.`
    : null;

  const automaticWords = `${automaticCount.toLocaleString()} allowed automatically${auditCapped ? ` in the last ${audit.length.toLocaleString()} records` : ""}`;
  const summary: Array<SummaryFact | null> = approvalsUnsupported
    ? [{ key: "unsupported", text: "Not available on this connection", announce: false }]
    : [
      pendingKnown ? { key: "pending", text: `${pendingCount.toLocaleString()} pending`, tone: pendingCount > 0 ? "warn" : undefined, testId: "gating-summary-pending" } : null,
      openAlerts > 0 ? { key: "alerts", text: plural(openAlerts, "alert"), tone: "warn", testId: "gating-summary-alerts" } : null,
      openQuestions > 0 ? { key: "questions", text: plural(openQuestions, "question set"), tone: "warn", testId: "gating-summary-questions" } : null,
      auditLoaded ? { key: "auto", text: automaticWords } : null,
      nextWords ? { key: "deadline", text: nextWords.past ? "a deadline has passed" : `next deadline ${nextWords.text}`, announce: false, testId: "gating-summary-deadline" } : null,
    ];
  const glance = approvalsUnsupported ? null : (
    <GlanceStrip ariaLabel="Approvals at a glance" testId="gating-glance" className="gating-glance">
      <FigureTile
        label="Waiting"
        value={pendingKnown ? waiting : 0}
        loading={!pendingKnown}
        tone={pendingKnown && waiting > 0 ? "warn" : undefined}
        foot={pendingKnown ? joinMeta(
          highRisk ? `${highRisk.toLocaleString()} high risk` : null,
          oldest !== null ? `oldest ${formatDuration(Math.max(0, now - oldest))}` : waiting === 0 ? "nothing needs you" : null,
        ) : undefined}
        testId="gating-glance:waiting"
      />
      <FigureTile
        label="Next deadline"
        value={nextWords ? (nextWords.past ? "Overdue" : nextWords.text) : "None"}
        tone={nextWords?.tone === "neutral" ? undefined : nextWords?.tone}
        loading={!pendingKnown}
        foot={next ? (nextWords?.past ? `waiting for refresh · ${next.action}` : next.action) : pendingKnown ? "no request has a deadline" : undefined}
        title={next?.deadlineAtMs !== undefined ? `Deadline ${formatAbsoluteTime(next.deadlineAtMs)}` : undefined}
        className="gating-glance__deadline"
        testId="gating-glance:deadline"
      />
      <FigureTile
        label="Decided today"
        loading={loadingAudit}
        value={auditLoaded ? decidedToday.total : "–"}
        foot={loadingAudit ? undefined : !auditLoaded ? "records unavailable" : decidedToday.total
          ? joinMeta(
            decidedToday.approve ? `${decidedToday.approve} approved` : null,
            decidedToday.reject ? `${decidedToday.reject} rejected` : null,
            decidedToday.escalate ? `${decidedToday.escalate} escalated` : null,
            decidedToday.timeout ? `${decidedToday.timeout} timed out` : null,
          )
          : "no decisions yet today"}
        title={auditCapped ? `Counted in the newest ${audit.length.toLocaleString()} records` : undefined}
        testId="gating-glance:decided"
      />
      <FigureTile
        label="Risk mix"
        loading={loadingAudit}
        value={auditLoaded ? mix.total : "–"}
        unit={!auditLoaded ? undefined : mix.total === 1 ? "action" : "actions"}
        meter={mix.total ? <RiskMix mix={mix} /> : undefined}
        foot={loadingAudit ? undefined : !auditLoaded ? "records unavailable" : mix.total ? riskLegend(mix).join(" · ") : "no actions recorded"}
        title={riskLegend(mix, true).join(", ")}
        className="gating-glance__risk"
        testId="gating-glance:risk"
      />
    </GlanceStrip>
  );

  return (
    <PanelShell className="gating-inbox" testId="gating-panel" density={density} showTechnicalIds={showTechnicalIds}>
      <PanelHeader
        className="gating__head"
        title="Approvals"
        summary={summary}
        summaryScope={auditLoaded ? resource?.scopeKey : "unavailable"}
        summaryTestId="gating-summary"
        refreshing={refreshingShown}
        freshness={{ at: updatedShown ?? undefined, updating: refreshingShown }}
        divider={false}
        tools={refreshShown ? (
          <IconButton label="Refresh approvals" glyph="refresh" busy={refreshingShown} data-testid="gating-refresh" onClick={refreshShown} />
        ) : undefined}
        menu={{
          label: "More actions for Approvals",
          triggerTestId: "gating-menu",
          items: standardPanelMenu({
            density,
            onDensityChange: setDensity,
            showTechnicalIds,
            onShowTechnicalIdsChange: setShowTechnicalIds,
            getCopyData: () => ({ pending: resource ? resource.requests.map((request) => request.raw) : pending, audit }),
            onRefresh: refreshShown,
            refreshing: refreshingShown,
            testIdPrefix: "gating",
          }),
        }}
      />
      {glance}
      <PanelTabs<Tab>
        ariaLabel="Approval views"
        idBase={tabIds}
        active={tab}
        onSelect={setTab}
        tabs={[
          { id: "pending", label: "Pending", count: pendingKnown ? waiting : null, testId: "gating-tab:pending" },
          { id: "auto", label: "Auto", count: auditLoaded ? automaticCount : null, testId: "gating-tab:auto" },
          { id: "audit", label: "Audit", count: auditLoaded ? audit.length : null, testId: "gating-tab:audit" },
          { id: "policies", label: "Policies", testId: "gating-tab:policies" },
        ]}
      />
      {jumps}
      <StatusRow mode="toast" error={errorShown} errorTestId="gating-audit-error" updatedAt={updatedShown ?? undefined} onRetry={refreshShown} />
      <PanelBody className="gating-inbox__body" scrollRef={bodyRef}>
        <PanelTabPanel className="gating-inbox__content" idBase={tabIds} tab={tab}>{content}</PanelTabPanel>
      </PanelBody>
    </PanelShell>
  );
}
