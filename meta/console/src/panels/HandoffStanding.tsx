import React from "react";
import {
  Button, DrawerSection, KeyValueList, StatusPill, formatAbsoluteTime, plural,
} from "../../../packages/console-components/src/panel-kit";
import { teamStanding, type Handoff, type HandoffContext, type HandoffReport } from "../lib/handoff-standing";
import { workOrderMark } from "../lib/work-orders";
import type { ListedWorkOrder } from "../lib/work-orders-list";

export function HandoffStanding({ context, report, orders, partial, scope, refreshing, selected, onReview }: {
  context: HandoffContext;
  report: HandoffReport;
  orders: ListedWorkOrder[];
  partial: boolean;
  scope: "unavailable" | "all" | "own";
  refreshing: boolean;
  selected: string | null;
  onReview?: (id: string) => void;
}) {
  const team = teamStanding(context);
  const activity = [
    team.runs !== undefined ? `${plural(team.runs, "run")} accepted or in flight` : "",
    team.parked !== undefined ? plural(team.parked, "parked command") : "",
  ].filter(Boolean);
  let waiting = 0, accepted = 0, stale = 0, blocked = 0, unknown = 0;
  let unresolvedPrerequisites = false;
  const priority: string[] = [], other: string[] = [];
  for (const { order } of orders) {
    const row = report.rows.get(order.id);
    const mark = workOrderMark(order);
    if (mark === "offered") waiting++;
    if (mark === "accepted") accepted++;
    if (mark === "not_known") unknown++;
    if (row?.stale) stale++;
    if (mark !== "offered" && mark !== "accepted") continue;
    if (row?.blocked) blocked++;
    if (row?.dependencies?.some(dependency => dependency.unresolved)) unresolvedPrerequisites = true;
    // Review only orders the list already holds, in list order within each
    // group. The caller's unanswered offers lead that list.
    if (mark === "offered" || row?.blocked) priority.push(order.id);
    else other.push(order.id);
  }
  const review = team.standing === "idle" && scope !== "unavailable" && !refreshing ? [...priority, ...other] : [];
  const index = selected === null ? -1 : review.indexOf(selected);
  const unconfirmed = team.standing === "idle" && scope !== "unavailable" && !refreshing &&
    (report.unconfirmedParents > 0 || orders.length === 0);
  const next = review.length ? review[(index + 1) % review.length] : undefined;
  const facts = [
    `${waiting} awaiting acceptance`, `${accepted} accepted`,
    blocked ? `${blocked} with blocked work` : "",
    stale ? `${stale} out of date` : "",
    unknown ? `${unknown} status unknown` : "",
  ].filter(Boolean);
  return (
    <div className="work-orders__more" data-testid="handoff-standing" role="status">
      <StatusPill tone={review.length ? "warn" : team.standing === "busy" ? "live" : "neutral"}>Team {team.standing}</StatusPill>
      <span className="work-orders__note">
        {unconfirmed ? <strong className="work-orders__text" data-testid="handoff-unconfirmed">
          {report.unconfirmedParents ? `${plural(report.unconfirmedParents, "parent")} with open child work and no linked order shown for that child. ` : null}
          If you intended a handoff, no confirmation is visible here. A message or parent link alone cannot confirm acceptance or a start.
          Check for an accepted order and a current run.{" "}
        </strong> : null}
        {review.length ? (
          <strong className="work-orders__text" data-testid="handoff-idle-warning">
            Unresolved handoffs. {waiting ? "Review unanswered offers. " : ""}
            {unresolvedPrerequisites ? "Check unresolved prerequisites. " : blocked ? "Check blocked work. " : ""}
            {!waiting && !blocked ? "Follow up on accepted orders. " : ""}
            {index >= 0 && review.length > 1 ? `Viewing ${index + 1} of ${review.length}. ` : ""}
          </strong>
        ) : null}
        {team.members ? <>Visible members only · {team.members.read} read · {team.members.standing}. </> : null}
        {activity.length ? <>Team counts · {activity.join(" · ")}. </> : null}
        {scope === "unavailable" ? "Order data unavailable." : (
          <>
            {scope === "all" ? "Loaded orders" : "Your loaded orders"} · {facts.join(" · ")}.
            {partial ? " Order list incomplete." : null}
          </>
        )}
        {" "}{report.coverage}.
      </span>
      {next && next !== selected && onReview ? (
        <Button size="sm" onClick={() => onReview(next)} data-testid="handoff-review">
          {index === -1 ? "Review handoff" : "Next handoff"}
        </Button>
      ) : null}
      {context.checkWork ? (
        <Button size="sm" disabled={context.workRead === "loading"} onClick={context.checkWork} data-testid="handoff-check">
          Check handoffs
        </Button>
      ) : null}
    </div>
  );
}

export function HandoffFlag({ row }: { row: Handoff }) {
  if (row.stale) return null; // The existing order badge already names this state.
  const flag = row.outcome || row.activity || (row.blocked ? "Work blocked" : row.waiting ? "Waiting"
    : row.item && row.note ? "Check item" : row.acceptance === "Recorded" ? "Activity unknown" : null);
  return flag ? <StatusPill variant="quiet" tone={row.blocked || row.note ? "warn" : "neutral"}>{flag}</StatusPill> : null;
}

export function HandoffDetail({ row, capturedAt }: { row: Handoff; capturedAt?: number }) {
  return (
    <DrawerSection label="Handoff" testId="handoff-detail">
      <KeyValueList items={[
        { label: "Acceptance", value: row.acceptance },
        row.outcome ? { label: "Order outcome", value: row.outcome } : null,
        { label: "Work item", value: row.item ?? "Unknown" },
        { label: "Holder at snapshot", value: row.holder ?? "Unknown" },
        { label: "Visible dependencies", value: !row.dependencies ? "Unknown" : row.dependencies.length ? (
          <ul className="work-orders__history">
            {row.dependencies.map(({ title, relation, status, unresolved }, index) => (
              <li key={index}>
                <span className="work-orders__step">{relation} · {title} · {status}</span>
                {unresolved ? <StatusPill tone="warn" variant="quiet">Unresolved prerequisite</StatusPill> : null}
              </li>
            ))}
          </ul>
        ) : "None shown" },
        row.item && capturedAt !== undefined ? { label: "Snapshot", value: formatAbsoluteTime(capturedAt) } : null,
        row.waiting ? { label: "Waiting", value: row.waiting } : null,
        { label: "Runs or queue for this order", value: row.activity ? `${row.activity} · ${row.observation}` : "Unknown" },
      ]} />
      {row.note ? <p className="work-orders__text">{row.note}</p> : null}
      <p className="work-orders__note">
        Only an acceptance records agreement. Delivery and team activity do not show whether this work started.
      </p>
    </DrawerSection>
  );
}
