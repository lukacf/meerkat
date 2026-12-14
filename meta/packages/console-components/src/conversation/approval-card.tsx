import * as React from "react";
import { approvalAudience } from "../../../console-core/src/pending-approvals";
import { countedQuestionSets } from "../../../console-core/src/pending-questions";
import type { ApprovalAction, ApprovalAudience, ApprovalDecisionState, ApprovalViewer, DepartedApproval, PendingApproval, PendingApprovalSnapshot } from "../../../console-core/src/pending-approvals";
import type { HostAttentionItem, HostAttentionSourceConfig, HostDecideLink } from "../../../console-core/src/host-attention";
import type { ConsoleAttentionItem } from "../../../console-core/src/console-attention";
import {
  AgentAvatar,
  AgentName,
  Button,
  Chip,
  KeyValueList,
  KitGlyph,
  MiniBar,
  Notice,
  RelativeTime,
  TechnicalId,
  agentDisplayName,
  agentOpenable,
  countdownTone,
  cx,
  formatAbsoluteTime,
  formatCountdown,
  formatDuration,
  humanizeEnum,
  riskTierWord,
  riskTone,
  useAgentDirectory,
  useConsoleNavigation,
  useNow,
} from "../panel-kit";
import type { ButtonVariant, Tone } from "../panel-kit";
import { RowDetails } from "./presentation-policy";

const labels: Record<ApprovalAction, string> = { approve: "Approve", reject: "Reject", escalate: "Escalate" };
const variants: Record<ApprovalAction, ButtonVariant> = { approve: "positive", reject: "danger", escalate: "default" };

const HostDecideSourcesContext = React.createContext<readonly HostAttentionSourceConfig[] | undefined>(undefined);
/** The attention sources whose `decide_href` a read-only session's approval
 *  cards link to, for cards placed in a conversation. */
export const HostDecideSourcesProvider = HostDecideSourcesContext.Provider;
export function useHostDecideSources(): readonly HostAttentionSourceConfig[] | undefined {
  return React.useContext(HostDecideSourcesContext);
}

const ApprovalViewerContext = React.createContext<ApprovalViewer | undefined>(undefined);
/** Who looks at the approvals (`meta/console/whoami`): the cards then say
 * whether a request waits for them, and "Needs you" counts only those. While
 * it is unknown, the cards show no such mark and every request counts. */
export const ApprovalViewerProvider = ApprovalViewerContext.Provider;
export function useApprovalViewer(): ApprovalViewer | undefined {
  return React.useContext(ApprovalViewerContext);
}
/** Whom `request` waits for, for the viewer in context: `null` while the
 * viewer is unknown. */
function useApprovalAudience(request: PendingApproval): ApprovalAudience | null {
  const viewer = useApprovalViewer();
  return viewer ? approvalAudience(request, viewer) : null;
}
export interface ApprovalCardProps {
  /** Open the full review card from a row in a large batch. */
  onReview?: () => void;
  request: PendingApproval;
  resourceStatus: PendingApprovalSnapshot["status"];
  decision?: ApprovalDecisionState;
  readOnly?: boolean;
  /** Why the card is read-only, when known: `sign_in` names what lets the
   *  caller decide (only a signed-in person decides). */
  readOnlyReason?: PendingApprovalSnapshot["readOnlyReason"];
  /** Host pages where a read-only session's decision is made instead. */
  decideLinks?: readonly HostDecideLink[];
  onDecide(pendingId: string, action: ApprovalAction): void | Promise<void>;
}

type ApprovalCardState = "pending" | "submitting" | "stale" | "failed" | "refused" | "unavailable" | "expired" | "settled";

const STATE_WORDS: Record<ApprovalCardState, { text: string; tone: Tone }> = {
  pending: { text: "Approval needed", tone: "warn" },
  submitting: { text: "Submitting decision", tone: "info" },
  stale: { text: "Approval state may be out of date", tone: "warn" },
  failed: { text: "Decision unconfirmed", tone: "crit" },
  refused: { text: "Decision refused", tone: "crit" },
  unavailable: { text: "Decision unavailable", tone: "neutral" },
  expired: { text: "Expired", tone: "neutral" },
  settled: { text: "Resolved", tone: "ok" },
};

const SECOND = 1000;
const MINUTE = 60 * SECOND;

/** The time now, from the shared 15 s clock, ticking every second while any
 * of `deadlines` is within two minutes (and the page is visible): a
 * deadline's last minutes count down second by second. */
export function useApprovalClock(deadlines: ReadonlyArray<number | undefined>): number {
  const shared = useNow();
  const near = deadlines.some((deadline) => deadline !== undefined && Math.abs(deadline - shared) < 2 * MINUTE + 15 * SECOND);
  const [fine, setFine] = React.useState<number | null>(null);
  React.useEffect(() => {
    if (!near || typeof window === "undefined") {
      setFine(null);
      return undefined;
    }
    let timer: ReturnType<typeof setInterval> | null = null;
    const start = () => {
      if (timer === null && !document.hidden) {
        setFine(Date.now());
        timer = setInterval(() => setFine(Date.now()), SECOND);
      }
    };
    const stop = () => {
      if (timer !== null) clearInterval(timer);
      timer = null;
    };
    const onVisibility = () => (document.hidden ? stop() : start());
    start();
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      stop();
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [near]);
  return near && fine !== null ? Math.max(fine, shared) : shared;
}

/** The deadline in words and its tone: "in 4m 12s" (by distance: neutral
 * over an hour, info, warn under 10 minutes), or, once it has passed while
 * the owner still lists the request, "Expired, waiting for refresh". */
export function deadlineWords(deadlineAtMs: number, now: number): { text: string; tone: Tone; past: boolean } {
  const remaining = deadlineAtMs - now;
  if (remaining <= 0) return { text: "Expired, waiting for refresh", tone: "crit", past: true };
  return { text: formatCountdown(remaining), tone: countdownTone(remaining), past: false };
}

/** The tone of the time-used bar: info, warn under 10 minutes left, crit
 * under 1 minute (and once past). */
function deadlineBarTone(remaining: number): Tone {
  if (remaining < MINUTE) return "crit";
  if (remaining < 10 * MINUTE) return "warn";
  return "info";
}

/** The deadline as a chip with the clock glyph (A3.5): its tone by distance,
 * the absolute time in the tooltip. */
export function DeadlineChip({ deadlineAtMs, now, testId, className }: {
  deadlineAtMs: number;
  now: number;
  testId?: string;
  className?: string;
}) {
  const words = deadlineWords(deadlineAtMs, now);
  return (
    <span className={cx("cc-countdown", "cc-countdown--chip", "cc-approval__deadline", className)} data-tone={words.tone} data-past={words.past ? "true" : undefined} data-testid={testId}>
      <KitGlyph name="clock" className="cc-countdown__glyph" />
      <time dateTime={new Date(deadlineAtMs).toISOString()} title={`Deadline ${formatAbsoluteTime(deadlineAtMs)}`}>
        {words.text}
      </time>
    </span>
  );
}

/** A risk tier for people: "High risk", with "Risk tier R3" as the tooltip.
 * A tier outside R0 to R3 reads as recorded. */
function riskChip(tier: string): { text: string; title: string } {
  const word = riskTierWord(tier);
  const code = /^r\d$/i.test(tier) ? tier.toUpperCase() : tier;
  return { text: word ? `${word} risk` : code, title: `Risk tier ${code}` };
}

/** Who asked and where: "Billing asked · in Billing's chat · Waiting 18 min".
 * The chat opens from here when the host can open agents. */
function AskedLine({ request, waiting, testId }: { request: PendingApproval; waiting: string; testId: string }) {
  const directory = useAgentDirectory();
  const navigation = useConsoleNavigation();
  const actor = request.actorId;
  const origin = request.origin?.identity;
  const originName = origin ? agentDisplayName(origin, directory) || origin : "";
  const openChat = origin && navigation?.openAgent && agentOpenable(origin, directory) ? () => navigation.openAgent?.(origin, "chat") : null;
  // A request from the actor's own chat names that chat once: "Open the
  // chat" when the host can open it, nothing more when it cannot.
  const ownChat = Boolean(origin && actor && origin === actor);
  if (!actor && !origin && !waiting) return null;
  return (
    <p className="cc-approval__asked" data-testid={testId}>
      {actor ? (
        <span className="cc-approval__asker">
          <AgentAvatar name={agentDisplayName(actor, directory) || actor} size={22} />
          <AgentName id={actor} link className="cc-approval__actor" />
          {" "}
          <span className="cc-approval__asked-verb">asked</span>
        </span>
      ) : null}
      {origin && ownChat && openChat ? (
        <span className="cc-approval__origin">
          <button type="button" className="cc-approval__origin-link" onClick={openChat} aria-label={`Open ${originName}'s chat`} title={`Open ${originName}'s chat`}>
            Open the chat
          </button>
        </span>
      ) : origin && !ownChat ? (
        <span className="cc-approval__origin">
          {openChat ? (
            <button type="button" className="cc-approval__origin-link" onClick={openChat} aria-label={`Open ${originName}'s chat`} title={`Open ${originName}'s chat`}>
              in <AgentName id={origin} />'s chat
            </button>
          ) : (
            <>in <AgentName id={origin} />'s chat</>
          )}
        </span>
      ) : null}
      {waiting ? <span className="cc-approval__waiting">{`Waiting ${waiting}`}</span> : null}
    </p>
  );
}

/** Search only the facts a person can inspect on the card. */
export function useApprovalSearch() {
  const directory = useAgentDirectory();
  return React.useCallback((request: PendingApproval) => [
    request.pendingId, request.actionId, humanizeEnum(request.actionId), request.action,
    request.rationale, request.requestedApprover, request.approvalRecipient, request.approvalChannel,
    request.riskTier, riskTierWord(request.riskTier), request.actorId, request.origin?.identity,
    request.actorId && agentDisplayName(request.actorId, directory),
    request.origin && agentDisplayName(request.origin.identity, directory),
  ].join(" "), [directory]);
}

/** The same request and decision owner can feed an inbox and several panes. */
export function ApprovalCard({ onReview, request, resourceStatus, decision, readOnly = false, readOnlyReason, decideLinks, onDecide }: ApprovalCardProps) {
  const now = useApprovalClock([request.deadlineAtMs]);
  const pending = request.status === "pending" && decision?.phase !== "settled";
  const submitting = decision?.phase === "submitting";
  const stale = resourceStatus !== "ready";
  // Personal cards: a request routed to an approver the viewer does not hold
  // waits for that approver and offers this viewer no decision; one for the
  // viewer says so when they decide in this console.
  const viewer = useApprovalViewer();
  const audience = useApprovalAudience(request);
  const waitingFor = pending && audience?.kind === "other" ? audience.approver : null;
  const forYou = pending && audience?.kind === "you" && viewer?.decides === true;
  // A session that cannot decide shows the host's decide pages, never a dead Approve.
  const hostDecide = readOnly && pending && decideLinks?.length ? decideLinks : null;
  const state: ApprovalCardState = submitting ? "submitting"
    : decision?.phase === "failed" ? "failed"
      : request.status === "expired" ? "expired"
        : !pending ? "settled"
          : stale ? "stale"
            : decision?.phase === "refused" ? "refused"
              : decision?.phase === "unavailable" ? "unavailable"
                : "pending";
  const words = STATE_WORDS[state];
  const waiting = pending && request.createdAtMs !== undefined
    ? formatDuration(Math.max(0, now - request.createdAtMs))
    : "";
  // A request without its own label falls back to the action ID: read it as
  // words, with the exact ID in the tooltip (and in the request details).
  const titleIsId = request.action === request.actionId;
  const title = titleIsId ? humanizeEnum(request.actionId) || request.action : request.action;
  const risk = request.riskTier ? riskChip(request.riskTier) : null;
  // Escalation needs a route the owner knows; a request it says it cannot
  // escalate (or that it refused to) offers Escalate disabled, with the reason.
  const noEscalationRoute = request.escalation === "unavailable"
    || (decision?.phase === "refused" && decision.refusal?.kind === "no_escalation_route");
  const shownActions: ApprovalAction[] = noEscalationRoute && !request.actions.includes("escalate")
    ? [...request.actions, "escalate"]
    : [...request.actions];
  const deadline = pending && request.deadlineAtMs !== undefined ? request.deadlineAtMs : undefined;
  if (onReview) {
    const actor = request.actorId || request.origin?.identity;
    return (
      <button type="button" className="cc-approval-row" data-conversation-reveal="" data-inbox-card={request.pendingId} data-testid={`chat-request:${request.pendingId}`}
        onClick={onReview}>
        <span className="cc-approval-row__main">
          <span className="cc-approval-row__title">
            <strong title={title}>{title}</strong>
            {request.rationale ? <span>{request.rationale}</span> : null}
          </span>
          <span className="cc-approval-row__facts">
            {risk ? <Chip tone={riskTone(request.riskTier)} mark title={risk.title}>{risk.text}</Chip> : null}
            {state !== "pending" ? <Chip tone={words.tone}>{words.text}</Chip> : null}
            {forYou ? <Chip tone="info">For you</Chip> : null}
            {actor ? <AgentName id={actor} /> : null}
            {waitingFor ? <span>Waiting for {waitingFor}</span> : null}
          </span>
        </span>
        {deadline !== undefined ? <DeadlineChip deadlineAtMs={deadline} now={now} /> : null}
        <span className="cc-approval-row__open">Review <KitGlyph name="chevron" /></span>
      </button>
    );
  }
  const span = deadline !== undefined && request.createdAtMs !== undefined && deadline > request.createdAtMs
    ? deadline - request.createdAtMs
    : null;
  const remaining = deadline !== undefined ? deadline - now : null;
  return (
    <article
      className="cc-approval"
      data-state={state}
      data-risk={request.riskTier || undefined}
      data-testid={`gating-pending:${request.pendingId}`}
    >
      <header className="cc-approval__header">
        <div className="cc-approval__heading">
          <strong className="cc-approval__title" title={titleIsId ? request.actionId : undefined}>
            {title}
          </strong>
          {risk ? (
            <Chip tone={riskTone(request.riskTier)} mark title={risk.title} className="cc-approval__risk">{risk.text}</Chip>
          ) : null}
          {forYou ? (
            <Chip tone="info" className="cc-approval__audience" testId={`gating-for-you:${request.pendingId}`}>For you</Chip>
          ) : waitingFor ? (
            <Chip className="cc-approval__audience" title={`This request asks ${waitingFor} to decide it`} testId={`gating-waiting-for:${request.pendingId}`}>
              {`Waiting for ${waitingFor}`}
            </Chip>
          ) : null}
        </div>
        {deadline !== undefined ? (
          <DeadlineChip deadlineAtMs={deadline} now={now} testId={`gating-countdown:${request.pendingId}`} />
        ) : null}
      </header>
      {span !== null && remaining !== null ? (
        <MiniBar
          className="cc-approval__time-used"
          value={Math.min(span, Math.max(0, now - request.createdAtMs!))}
          max={span}
          tone={deadlineBarTone(remaining)}
          label={remaining > 0
            ? `${formatDuration(remaining)} left of ${formatDuration(span)} to decide`
            : `The ${formatDuration(span)} to decide have passed`}
          testId={`gating-time-used:${request.pendingId}`}
        />
      ) : null}
      <AskedLine request={request} waiting={waiting} testId={`gating-asked:${request.pendingId}`} />
      {request.rationale ? <p className="cc-approval__rationale">{request.rationale}</p> : null}
      <KeyValueList
        className="cc-approval__scope"
        items={[
          { key: "approver", label: "Requested approver", value: request.requestedApprover || "Not specified" },
          request.approvalRecipient ? { key: "recipient", label: "Notification recipient", value: request.approvalRecipient } : null,
          request.approvalChannel ? { key: "channel", label: "Notification channel", value: request.approvalChannel } : null,
        ]}
      />
      {decision?.error ? (
        <Notice tone={decision.phase === "refused" ? "warn" : "crit"} role="alert">
          {decision.error}
          {decision.phase === "refused" && decision.refusal?.kind === "refused" && request.requestedApprover
            ? ` This request asks ${request.requestedApprover} to decide it.`
            : ""}
        </Notice>
      ) : null}
      {decision?.result?.next_pending_id ? (
        <Notice tone="info">
          Escalated to a new request <TechnicalId value={decision.result.next_pending_id} label="Request ID" />
        </Notice>
      ) : null}
      {readOnly && !hostDecide ? (
        <Notice tone="locked">{readOnlyReason === "sign_in" ? "Sign in as yourself to decide" : "Read-only access"}</Notice>
      ) : null}
      {resourceStatus === "forbidden" ? <Notice tone="locked">Approval access denied</Notice> : null}
      <footer className="cc-approval__footer">
        <span className="cc-approval__status" role="status">
          <Chip tone={words.tone} mark variant={state === "pending" ? "quiet" : undefined}>{words.text}</Chip>
        </span>
        {hostDecide ? <div className="cc-approval__actions">{hostDecide.map((link) => (
          <a
            key={link.sourceId}
            className="cc-btn cc-host-attention__open"
            href={link.href}
            target="_top"
            aria-label={`Decide in ${link.label}: ${title}`}
            data-testid={`gating-decide-link:${request.pendingId}:${link.sourceId}`}
          >
            Decide in {link.label}
          </a>
        ))}</div> : pending && !waitingFor ? <div className="cc-approval__actions">{shownActions.map((action) => {
          const noRoute = action === "escalate" && noEscalationRoute;
          return (
            <Button
              key={action}
              variant={variants[action]}
              disabled={readOnly || stale || submitting || noRoute}
              title={noRoute ? "No escalation route" : undefined}
              data-action={action}
              data-testid={`gating-action:${request.pendingId}:${action}`}
              onClick={() => { void onDecide(request.pendingId, action); }}
            >
              {labels[action]}
            </Button>
          );
        })}
          {noEscalationRoute ? <span className="cc-approval__hint" data-testid={`gating-no-escalation:${request.pendingId}`}>No escalation route</span> : null}
        </div> : null}
        <RowDetails part={`approval-details:${request.pendingId}`} className="cc-approval__details cc-tech">
          <summary className="cc-tech__summary">Complete request details</summary>
          <div className="cc-tech__body">
            <KeyValueList
              items={[
                { key: "request", label: "Request", value: <code>{request.pendingId}</code> },
                { key: "scope", label: "Action scope", value: <code>{request.actionId}</code> },
                request.riskTier ? { key: "risk", label: "Risk tier", value: <code>{request.riskTier}</code> } : null,
                request.deadlineAtMs !== undefined ? { key: "deadline", label: "Deadline", value: formatAbsoluteTime(request.deadlineAtMs) } : null,
                request.approvalRouteId ? { key: "route", label: "Route reference", value: <code>{request.approvalRouteId}</code> } : null,
                request.approvalDeliveryId ? { key: "delivery", label: "Delivery reference", value: <code>{request.approvalDeliveryId}</code> } : null,
              ]}
            />
            {request.approvalRouteId || request.approvalDeliveryId ? (
              <p className="cc-approval__note">Notification references do not confirm receipt or a human decision.</p>
            ) : null}
            <pre>{JSON.stringify(request.raw, null, 2)}</pre>
          </div>
        </RowDetails>
      </footer>
    </article>
  );
}

const DECIDED_WORDS: Record<NonNullable<DepartedApproval["decided"]>["action"], { text: string; tone: Tone }> = {
  approve: { text: "Approved", tone: "ok" },
  reject: { text: "Rejected", tone: "warn" },
  escalate: { text: "Escalated", tone: "info" },
  expired: { text: "Expired before anyone decided", tone: "neutral" },
  withdrawn: { text: "Withdrawn by the requester", tone: "neutral" },
};

/** A request decided elsewhere: its card stays where it was, saying who
 * decided it (from the gating audit), and offers nothing to decide. */
export function DepartedApprovalCard({ departed }: { departed: DepartedApproval }) {
  const { request, decided } = departed;
  const titleIsId = request.action === request.actionId;
  const title = titleIsId ? humanizeEnum(request.actionId) || request.action : request.action;
  const words = decided ? DECIDED_WORDS[decided.action] : { text: "Decided elsewhere", tone: "neutral" as Tone };
  const text = decided && decided.action !== "expired" && decided.action !== "withdrawn" ? `${words.text} ${decided.by ? `by ${decided.by}` : "elsewhere"}` : words.text;
  return (
    <article className="cc-approval cc-approval--departed" data-state="departed" data-testid={`gating-departed:${request.pendingId}`}>
      <header className="cc-approval__header">
        <div className="cc-approval__heading">
          <strong className="cc-approval__title" title={titleIsId ? request.actionId : undefined}>{title}</strong>
        </div>
      </header>
      <footer className="cc-approval__footer">
        <span className="cc-approval__status" role="status">
          <Chip tone={words.tone} mark>{text}</Chip>
        </span>
      </footer>
    </article>
  );
}

/** A host-provided attention item, in the approval card's family: its title,
 * its source as a chip, the host's details and one Open link drawn as a
 * console button. It has no status and no decision: the console never
 * decides it, and Open loads the host's own page top-level, which does. */
export function HostAttentionCard({ item }: { item: HostAttentionItem }) {
  // The chip cuts a long source label short; its tooltip keeps the whole one.
  const source = item.sourceLabel ? `From ${item.sourceLabel}` : "";
  return (
    <article
      className="cc-approval cc-host-attention"
      data-kind="host"
      data-inbox-card={JSON.stringify([item.sourceId, item.id])}
      data-tone={item.tone || "attention"}
      data-testid={`host-attention:${item.sourceId}:${item.id}`}
    >
      <header className="cc-approval__header">
        <div className="cc-approval__heading">
          <strong className="cc-approval__title">{item.title}</strong>
        </div>
        {source ? <Chip className="cc-host-attention__source" title={source}>{source}</Chip> : null}
      </header>
      <KeyValueList
        className="cc-approval__scope"
        items={item.details.map((detail, index) => ({ key: `${detail.label}:${index}`, label: detail.label, value: detail.value }))}
      />
      <div className="cc-approval__actions">
        <a
          className="cc-btn cc-host-attention__open"
          href={item.href}
          target="_top"
          aria-label={`Open: ${item.title}`}
          data-testid={`host-attention-open:${item.sourceId}:${item.id}`}
        >
          Open
        </a>
      </div>
    </article>
  );
}

/** A reply meant for the signed-in person alone (`meta/console/attention`),
 * in the approval card's family: which agent answered, when, and the text,
 * or that a payload policy hid its content when the policy left no text.
 * The chat it answers opens from here when the host can open agents.
 * Dismiss takes it off the person's list (the reply stays delivered); a
 * read-only console passes no `onDismiss` and offers none. */
export function PrivateReplyCard({ item, onDismiss }: {
  item: ConsoleAttentionItem;
  onDismiss?: (item: ConsoleAttentionItem) => void | Promise<void>;
}) {
  const [dismissal, setDismissal] = React.useState<"busy" | "failed" | null>(null);
  const dismissing = dismissal === "busy";
  const directory = useAgentDirectory();
  const navigation = useConsoleNavigation();
  const identity = item.origin.identity;
  const name = agentDisplayName(identity, directory) || identity;
  const openChat = navigation?.openAgent && agentOpenable(identity, directory) ? () => navigation.openAgent?.(identity, "chat") : null;
  return (
    <article
      className="cc-approval cc-private-reply"
      data-kind="private-reply"
      data-inbox-card={item.id}
      tabIndex={-1}
      aria-label={`Reply from ${name}`}
      data-redacted={item.redacted ? "true" : undefined}
      data-testid={`console-attention:${item.id}`}
    >
      <header className="cc-approval__header">
        <div className="cc-approval__heading">
          <strong className="cc-approval__title">{`Reply from ${name}`}</strong>
        </div>
        <Chip className="cc-private-reply__audience" title="Only you can see this reply">Only you</Chip>
      </header>
      {item.text === null ? (
        <p className="cc-private-reply__text cc-private-reply__text--hidden">Content hidden by policy</p>
      ) : (
        <p className="cc-private-reply__text">{item.text}</p>
      )}
      <p className="cc-approval__asked">
        <RelativeTime value={item.createdAtMs} prefix="Answered" />
      </p>
      {openChat || onDismiss ? (
        <div className="cc-approval__actions">
          {openChat ? (
            <Button
              size="sm"
              onClick={openChat}
              aria-label={`Open ${name}'s chat`}
              data-testid={`console-attention-open:${item.id}`}
            >
              Open the chat
            </Button>
          ) : null}
          {onDismiss ? (
            <Button
              size="sm"
              aria-disabled={dismissing}
              onClick={() => {
                if (dismissing) return;
                const waiting = onDismiss(item);
                if (waiting) {
                  setDismissal("busy");
                  void waiting.then(() => setDismissal(null), () => setDismissal("failed"));
                }
              }}
              aria-label={`Dismiss the reply from ${name}`}
              data-testid={`console-attention-dismiss:${item.id}`}
            >
              {dismissing ? "Dismissing…" : "Dismiss"}
            </Button>
          ) : null}
          {dismissal === "failed" ? <span role="alert">Could not dismiss this reply. Try again.</span> : null}
        </div>
      ) : null}
    </article>
  );
}

export function ApprovalAttention({ snapshot, onOpen, hostItems = 0, replies = 0, questionSets = 0, questionStatus, alerts = 0 }: {
  snapshot?: PendingApprovalSnapshot;
  onOpen(pendingId?: string): void;
  /** Host-provided attention items, counted with the approvals. */
  hostItems?: number;
  /** Replies meant for the signed-in person alone, counted with them too. */
  replies?: number;
  /** The open alerts agents raised to a person, of a list that was read
   *  (`countedAlerts`), counted with them too: an alert waits for someone's
   *  acknowledgement. */
  alerts?: number;
  /** The open sets of questions agents asked a person, counted with them
   *  too: a question waits for someone as an approval does. */
  questionSets?: number;
  /** The state of the read of the question sets, when the host knows it.
   *  While it is not ready its sets are not counted, and the words say so
   *  ("Checking questions", "Questions may be out of date", "Questions
   *  unavailable"); what was read keeps its count. A gateway without
   *  question sets and a denied read show nothing of them. */
  questionStatus?: "loading" | "ready" | "stale" | "unavailable" | "forbidden" | "unsupported";
}) {
  // Approvals count only where the connection can show them; host items,
  // replies and question sets count on any connection, so an aggregate
  // console still names them.
  const approvalsShown = Boolean(snapshot) && snapshot?.status !== "forbidden" && snapshot?.status !== "unsupported";
  // A request routed to an approver the viewer does not hold waits for
  // someone else: it does not need this viewer.
  const viewer = useApprovalViewer();
  const questionsShown = questionStatus !== "forbidden" && questionStatus !== "unsupported";
  // The sets the number holds: those of a list that was read.
  const sets = countedQuestionSets(questionStatus, questionSets);
  const questionsReady = !questionsShown || questionStatus === undefined || questionStatus === "ready";
  // A read of the question sets that failed, or a list that may be out of
  // date, is said even where nothing else is shown.
  const questionsUnread = questionsShown && (questionStatus === "stale" || questionStatus === "unavailable");
  if (!approvalsShown && hostItems === 0 && replies === 0 && sets === 0 && alerts === 0 && !questionsUnread) return null;
  const requests = approvalsShown && snapshot ? snapshot.requests.filter((request) => request.status === "pending"
    && snapshot.decisions[request.pendingId]?.phase !== "settled"
    && (!viewer || approvalAudience(request, viewer).kind === "you")) : [];
  const ready = !approvalsShown || snapshot?.status === "ready";
  const approvalStatus = !approvalsShown ? "" : ready ? `${requests.length} pending approval${requests.length === 1 ? "" : "s"}` : snapshot?.status === "loading" ? "Checking approvals" : snapshot?.status === "stale" ? "Approvals may be out of date" : "Approvals unavailable";
  const questionWords = questionsReady ? (sets ? `${sets} question set${sets === 1 ? "" : "s"}` : "")
    : questionStatus === "loading" ? "Checking questions" : questionStatus === "stale" ? "Questions may be out of date" : "Questions unavailable";
  const alertWords = alerts ? `${alerts} alert${alerts === 1 ? "" : "s"}` : "";
  const hostStatus = hostItems ? `${hostItems} item${hostItems === 1 ? "" : "s"} from the host` : "";
  const replyStatus = replies ? `${replies} ${replies === 1 ? "reply" : "replies"} for you` : "";
  const status = [approvalStatus, alertWords, questionWords, hostStatus, replyStatus].filter(Boolean).join(", ");
  // A known count is never hidden. The number is the count of what was
  // read: the approvals of a list that is ready, the sets of a list that is
  // ready, and what the host gives. The words say what is still being read
  // or could not be read.
  const count = (ready ? requests.length : 0) + sets + alerts + hostItems + replies;
  const allReady = ready && questionsReady;
  // A placeholder stands alone only when nothing was read: "..." while
  // what is not ready is only still being read, "!" when a list is out of
  // date or could not be read. A zero is shown once the approvals were
  // read; beside approvals that were not, it would read as "nothing needs
  // you" while they are unknown.
  const numbered = allReady || count > 0 || (approvalsShown && ready);
  const reading = (ready || snapshot?.status === "loading") && (questionsReady || questionStatus === "loading");
  return (
    <section className="cc-approval-attention" aria-label="Needs you" data-testid="approval-attention" data-state={approvalsShown ? snapshot?.status : "ready"} data-pending={count > 0}>
      <button className="cc-approval-attention__open" type="button" aria-label={`Needs you, ${status}`} title={status}
        // One approval and nothing else opens on that approval; alerts and
        // question sets head the inbox's Pending list, so with them, and
        // while the sets are not read, the list opens.
        onClick={() => onOpen(allReady && requests.length === 1 && sets === 0 && alerts === 0 ? requests[0].pendingId : undefined)}>
        <svg className="cc-approval-attention__icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
          <path d="m4 5-2 9v5h20v-5l-2-9H4Z" /><path d="M2 14h6l2 3h4l2-3h6" />
        </svg>
        <span className="cc-approval-attention__label">Needs you</span>
        <span className="cc-approval-attention__count" aria-hidden="true">{numbered ? count : reading ? "..." : "!"}</span>
        <svg className="cc-approval-attention__chevron" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m6 4 4 4-4 4" /></svg>
      </button>
      <span className="cc-approval-attention__status" role="status">{status}</span>
    </section>
  );
}
