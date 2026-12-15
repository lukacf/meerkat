import React from "react";
import {
  Button, DrawerSection, KeyValueList, StatusPill, formatAbsoluteTime, plural,
} from "../../../packages/console-components/src/panel-kit";
import { teamStanding, type Handoff, type HandoffContext, type HandoffReport } from "../lib/handoff-standing";
import { workOrderMark } from "../lib/work-orders";
import type { ListedWorkOrder } from "../lib/work-orders-list";

export function HandoffStanding({ context, report, orders, partial, scope }: {
  context: HandoffContext;
  report: HandoffReport;
  orders: ListedWorkOrder[];
  partial: boolean;
  scope: "unavailable" | "all" | "own";
}) {
  const team = teamStanding(context);
  const activity = [
    team.runs !== undefined ? plural(team.runs, "run") : "",
    team.parked !== undefined ? plural(team.parked, "parked command") : "",
  ].filter(Boolean);
  let waiting = 0, accepted = 0, stale = 0, blocked = 0, unknown = 0;
  for (const { order } of orders) {
    const row = report.rows.get(order.id);
    const mark = workOrderMark(order);
    if (mark === "offered") waiting++;
    if (mark === "accepted") accepted++;
    if (mark === "not_known") unknown++;
    if (row?.stale) stale++;
    if (row?.blocked && (mark === "offered" || mark === "accepted")) blocked++;
  }
  const facts = [
    `${waiting} awaiting acceptance`, `${accepted} accepted`,
    blocked ? `${blocked} with blocked work` : "",
    stale ? `${stale} out of date` : "",
    unknown ? `${unknown} status unknown` : "",
  ].filter(Boolean);
  return (
    <div className="work-orders__more" data-testid="handoff-standing" role="status">
      <StatusPill tone={team.standing === "busy" ? "live" : "neutral"}>Team {team.standing}</StatusPill>
      <span className="work-orders__note">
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
  const flag = row.blocked ? "Work blocked" : row.outcome || (row.item && row.note ? "Check item" : null);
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
            {row.dependencies.map(({ title, relation, status }, index) => (
              <li key={index}><span className="work-orders__step">{relation} · {title} · {status}</span></li>
            ))}
          </ul>
        ) : "None shown" },
        row.item && capturedAt !== undefined ? { label: "Snapshot", value: formatAbsoluteTime(capturedAt) } : null,
        { label: "Runs or queue for this order", value: "Unknown" },
      ]} />
      {row.note ? <p className="work-orders__text">{row.note}</p> : null}
      <p className="work-orders__note">
        Only an acceptance records agreement. Delivery and team activity do not show whether this work started.
      </p>
    </DrawerSection>
  );
}
