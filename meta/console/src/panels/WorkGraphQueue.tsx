import React from "react";
import { Button, SelectField, StatusPill, formatAbsoluteTime, humanizeEnum, plural } from "../../../packages/console-components/src/panel-kit";
import { SearchPicker } from "../../../packages/console-components/src/panel-kit/search-picker";
import { QUEUE_HINTS, QUEUE_SCOPES, queueOrder, workQueue, type QueueRow, type QueueScope } from "../lib/workgraph-queue";
import { formatWorkGraphTimestamp } from "../lib/workgraph-time";
import { useRecordPages } from "./record-pages";
import type { WorkGraphPanelData } from "./WorkGraphPanel";
import { groupHistory, type DispositionApi, type GroupReceipt } from "../lib/workgraph-disposition";
import { WorkGraphDisposition, type GroupControls } from "./WorkGraphDisposition";
import { WorkGraphWait, waitNote, type UpdateWait } from "./WorkGraphWait";

const scopes = Object.keys(QUEUE_SCOPES) as QueueScope[];
const stamp = (value?: string) => formatWorkGraphTimestamp(value, { date: true, seconds: true });
function claimText(row: QueueRow) {
  const name = row.holder?.name ?? "Unknown";
  switch (row.lease) {
    case "expired": return `Expired · former holder ${name}`;
    case "indefinite": return `${name} · no expiry`;
    case "held": return `${name} · expires ${stamp(row.item.claim?.lease_expires_at)}`;
    case "unknown": return "Claim unknown";
    default: return "No claim shown";
  }
}

function searchable(row: QueueRow) {
  const note = waitNote(row.item.wait_note);
  return [row.title, row.id, row.state, row.reason, claimText(row), row.item.claim?.owner?.key?.id,
    note?.reason, note?.resume_when,
    row.originalHolder !== row.holder ? row.item.operational?.display_holder?.id : undefined,
    row.assigned?.name, row.item.priority, ...(row.item.labels ?? [])].join(" ");
}

// Format times, notes and source IDs on the first search. A refresh
// supplies fresh rows, even for work items with the same ID.
function useSearchText<T extends object>(describe: (row: T) => string) {
  return React.useMemo(() => {
    const labels = new WeakMap<T, string>();
    return (row: T) => {
      let label = labels.get(row);
      if (label === undefined) {
        label = describe(row).toLowerCase();
        labels.set(row, label);
      }
      return label;
    };
  }, [describe]);
}

const actions = { consolidate: "Consolidation", supersede: "Supersession", cancel: "Cancellation" };
function receiptText(receipt: GroupReceipt) {
  return [actions[receipt.action], stamp(receipt.at), receipt.reason, receipt.namespace, receipt.key,
    receipt.retained?.id, ...receipt.items.map(pin => pin.id)].join(" ");
}

// Each item has at most eight receipts. The independent history above
// the queue can include receipts for every item in the snapshot.
function PagedHistory({ receipts }: { receipts: GroupReceipt[] }) {
  const pages = useRecordPages(receipts, useSearchText(receiptText), {
    label: "group actions", size: 8, testId: "workgraph-group-search", placeholder: "Find action, reason or item",
  });
  return (
    <div ref={pages.section}>
      <GroupHistory receipts={pages.visible}>{pages.filters}</GroupHistory>
    </div>
  );
}

function GroupHistory({ receipts, itemId, children }: {
  receipts: GroupReceipt[]; itemId?: string; children?: React.ReactNode;
}) {
  return (
    <section className="work-queue__history" data-testid="workgraph-group-history">
      <strong>Your recent group actions</strong> · Historical receipts from the loaded snapshot
      {children}
      {receipts.map(receipt => (
        <details key={JSON.stringify([receipt.realm_id, receipt.namespace, receipt.key])}>
          <summary>
            {actions[receipt.action]} · {stamp(receipt.at)}
            {itemId ? receipt.retained?.id === itemId ? " · Retained item" : " · Source item" : null}
            {" · "}{receipt.reason}
          </summary>
          <div>Namespace · {receipt.namespace} · Request key · {receipt.key}</div>
          {receipt.retained ? <div>Retained · {receipt.retained.id} · revision {receipt.retained.expected_revision}</div> : null}
          {receipt.items.map(pin => <div key={pin.id}>
            Source · {pin.id} · {receipt.action === "consolidate" ? `linked at revision ${pin.revision}`
              : `cancelled · revision ${pin.expected_revision} → ${pin.revision}`}
          </div>)}
        </details>
      ))}
    </section>
  );
}

function QueueItem({ row, receipts, editor }: { row: QueueRow; receipts?: GroupReceipt[]; editor?: React.ReactNode }) {
  const { item, state, lease } = row;
  const note = waitNote(item.wait_note);
  const tone = state === "Ready" || state === "Completed" ? "ok" : state === "Failed" ? "crit"
    : state === "Waiting" || state === "Unknown" || lease === "expired" ? "warn" : "neutral";
  return (
    <details className="work-queue__item" data-testid={`workgraph-queue-item:${row.id}`}>
      <summary>
        <span className="work-queue__title">
          <strong>{row.title}</strong><span>{row.reason}</span>
          {note && row.scopes.includes("waiting") ? <span>Operator note · {note.reason} · Resume when {note.resume_when}</span> : null}
        </span>
        <span><StatusPill tone={tone}>{state}</StatusPill> {item.priority ? humanizeEnum(item.priority) : "Priority unknown"}</span>
        <span>{claimText(row)} {row.stale ? <StatusPill tone="warn">Stale</StatusPill> : null}</span>
        <span>{row.progressAt === undefined
          ? <>Evidence · {row.evidenceAt === undefined ? "Time unknown" : formatAbsoluteTime(row.evidenceAt)}</>
          : <>Progress · {formatAbsoluteTime(row.progressAt)}</>}</span>
      </summary>
      <div className="work-queue__detail">
        <span>Recorded status · {item.status ? humanizeEnum(item.status) : "Unknown"}</span>
        <span>Assigned owner · {row.assigned?.name ?? "None shown"}</span>
        {item.claim ? <span>Claimed · {stamp(item.claim.claimed_at) || "Unknown"}</span> : null}
        {item.claim?.lease_expires_at ? <span>Lease end · {stamp(item.claim.lease_expires_at) || "Unknown"}</span> : null}
        <span>Item · {row.id} · revision {item.revision ?? "unknown"}</span>
        {row.originalHolder ? <span>Claim key · {item.claim?.owner?.key?.kind} · {item.claim?.owner?.key?.id}</span> : null}
        {row.originalHolder !== row.holder ? <span>Verified member · {item.operational?.display_holder?.id}</span> : null}
        <span>Execution · {row.run ? `${row.run.mob_id} / ${row.run.flow_id} / ${row.run.run_id}` : "Unknown"}</span>
        {row.queued ? <span>Queued flow · {row.queued.mob_id} / {row.queued.flow_id} / {row.queued.run_id}</span> : null}
        <span>Substantive progress · {row.progressAt === undefined ? "Unknown" : formatAbsoluteTime(row.progressAt)}</span>
        {item.claim ? <span>Staleness · {row.stale === undefined ? "Unknown" : row.stale ? "Review overdue" : "Within policy"}</span> : null}
        {item.evidence_refs?.length ? <span>{plural(item.evidence_refs.length, "visible evidence reference")}</span> : null}
        {item.labels?.length ? <span>Labels · {item.labels.join(", ")}</span> : null}
        {item.description ? <p>{item.description}</p> : null}
        {note ? <p>Operator wait note · {note.reason}{"\n"}Resume when · {note.resume_when}{"\n"}Guidance only. No automatic wake.</p> : null}
        {editor}
        {receipts?.length ? <GroupHistory receipts={receipts} itemId={row.id} /> : null}
      </div>
    </details>
  );
}

function QueueList({ rows, scope, control, history, editor }: {
  rows: QueueRow[]; scope: QueueScope; control?: GroupControls; history: Map<string, GroupReceipt[]>;
  editor?: (row: QueueRow) => React.ReactNode;
}) {
  const [priority, setPriority] = React.useState("");
  const [holder, setHolder] = React.useState("");
  const holders = React.useMemo(() => {
    const options = new Map<string, string>();
    for (const row of rows) if (row.scopes.includes(scope) && row.holder) options.set(row.holder.key, row.holder.name);
    if (holder && !options.has(holder)) options.set(holder, "Unavailable");
    return options;
  }, [rows, scope, holder]);
  const list = React.useMemo(() => rows.filter(row => row.scopes.includes(scope)
    && (!holder || row.holder?.key === holder)
    && (!priority || row.item.priority === priority)).sort(queueOrder), [rows, priority, holder, scope]);
  const changeHolder = (value: string) => { setHolder(value); pages.goToPage(0); };
  const pages = useRecordPages(list, useSearchText(searchable), {
    label: list.length === 1 ? "queue item" : "queue items", size: 30, searchable: true,
    placeholder: "Find work, holder or label", testId: "workgraph-queue-search",
    action: <>
      {holders.size > 12 ? <SearchPicker noun="holder" label="Filter by holder" value={holder}
        className="cc-filter-chip workgraph__facet" testId="workgraph-queue-holder"
        caption={holders.get(holder) ?? "All holders"} reset={{ key: "", label: "All holders" }}
        choices={() => Array.from(holders, ([key, label]) => ({ key, label }))}
        onChange={changeHolder} /> : holders.size ? <SelectField label="Holder" value={holder}
        options={[{ value: "", label: "All holders" }, ...Array.from(holders, ([value, label]) => ({ value, label }))]}
        onChange={changeHolder} /> : null}
      <SelectField label="Priority" value={priority} testId="workgraph-queue-priority"
      options={[{ value: "", label: "All priorities" }, ...["high", "medium", "low"].map(value => ({ value, label: humanizeEnum(value) }))]}
      onChange={value => { setPriority(value); pages.goToPage(0); }} />
    </>,
  });
  return (
    <div ref={pages.section}>
      {pages.filters}
      {pages.visible.map(row => <div key={row.id} className="work-queue__row">
        {control?.(row)}<QueueItem row={row} receipts={history.get(row.id)} editor={editor?.(row)} />
      </div>)}
      {!pages.visible.length ? <p className="work-queue__note" role="status">No matching items in the loaded snapshot.</p> : null}
    </div>
  );
}

export function pendingHistory(data: WorkGraphPanelData, scope: QueueScope) {
  return scope === "history" && data.finishedHeld === false && !data.denied && !data.unavailable
    && !data.moved && !data.error && data.historyPreview?.capturedAt ? data.historyPreview : undefined;
}

/** A scope is a lens on this snapshot. No selection, activity, goal or
 * mutation handler from the other views is needed to inspect a row. */
export function WorkGraphQueue({ data, scope, onScope, onReadActivity, disposition, onRefresh, observer, updateWait, recovery }: {
  data: WorkGraphPanelData;
  observer?: string;
  updateWait?: UpdateWait;
  recovery?: (row: QueueRow) => React.ReactNode;
  scope: QueueScope;
  onScope: (scope: QueueScope) => void;
  onReadActivity?: () => void;
  disposition?: DispositionApi;
  onRefresh: () => void;
}) {
  const { items, edges, readyItemIds, outsideSnapshotIds, unreadableItemIds,
    operational, capturedAt, events, activity, denied, unavailable, moved, error } = data;
  const result = React.useMemo(() => {
    const queue = workQueue({ items, edges, readyItemIds, outsideSnapshotIds, unreadableItemIds,
      operational, capturedAt, events, activity, denied, unavailable, moved, error });
    if (!queue) return null;
    const counts = new Map<QueueScope, number>();
    const holders = new Set<string>();
    const keys = new Set<string>();
    let next: QueueRow | undefined;
    for (const row of queue.rows) {
      for (const key of row.scopes) counts.set(key, (counts.get(key) ?? 0) + 1);
      if (row.scopes.includes("held") && row.holder && row.originalHolder) {
        holders.add(row.holder.key);
        keys.add(row.originalHolder.key);
      }
      if (row.scopes.includes("ready") && (!next || queueOrder(row, next) < 0)) next = row;
    }
    return { ...queue, counts, holderCount: holders.size, keyCount: keys.size, next };
  }, [items, edges, readyItemIds, outsideSnapshotIds, unreadableItemIds,
    operational, capturedAt, events, activity, denied, unavailable, moved, error]);
  const history = React.useMemo(() => groupHistory(result?.rows ?? [],
    data.supportsDisposition === true ? observer : undefined, data.capturedAt, data.unreadableItemIds),
    [result, data.supportsDisposition, observer, data.capturedAt, data.unreadableItemIds]);
  const pending = pendingHistory(data, scope);
  const preview = React.useMemo(() => pending && workQueue({
    ...pending, operational: true, events: [], edges: [], readyItemIds: [],
    denied: false, unavailable: false, error: null, unreadableItemIds,
  }), [pending, unreadableItemIds]);
  if (!result) return <p className="work-queue__note" role="status">Queue unavailable. Refresh the snapshot before comparing claims.</p>;
  const { counts, holderCount, keyCount, next } = result;
  const missingHistory = data.finishedHeld === false;
  const editor = (row: QueueRow) => <>
    {recovery?.(row)}
    {updateWait ? <WorkGraphWait key={JSON.stringify([observer, row.item.realm_id, row.item.namespace, row.id, row.item.revision])}
      row={row} update={updateWait} refresh={onRefresh} busy={!!data.refreshing || !!data.readingMore} /> : null}
  </>;
  const list = (control?: GroupControls) =>
    <QueueList key={scope} rows={preview?.rows ?? result.rows} scope={scope} control={control}
      history={preview ? new Map() : history.byItem} editor={preview ? undefined : editor} />;
  return (
    <section className="work-queue" aria-label="Work queue" data-testid="workgraph-queue">
      <div role="group" aria-label="Queue scope" className="work-queue__scopes">
        {scopes.map(key => {
          const count = key === "history" && missingHistory
            ? (preview ? undefined : data.finishedCounts?.total) : counts.get(key) ?? 0;
          return <Button key={key} size="sm" variant={key === scope ? "default" : "ghost"}
            data-testid={`workgraph-queue:${key}`} title={QUEUE_HINTS[key]} aria-pressed={key === scope}
            onClick={() => onScope(key)}>{QUEUE_SCOPES[key]} {count !== undefined ? <span className="cc-count">{count.toLocaleString()}</span> : null}</Button>;
        })}
      </div>
      <div className="work-queue__note" role="status">
        {(scope === "current" || scope === "ready") && next
          ? <p><strong>Next ready in this snapshot · {next.title}</strong></p> : null}
        <strong>{QUEUE_HINTS[scope]}</strong>{" "}
        {scope !== "history" ? "Higher priority and recent progress come first within each state. " : ""}
        Only observed runs count as executing. Evidence times cover the activity window.
        {holderCount ? <strong> {plural(holderCount, "holder")} across {plural(keyCount, "claim key")}.</strong> : null}
        {result.incomplete || data.truncated || data.liveComplete === false ? " Counts cover only loaded, identifiable items." : null}
        {data.activity?.state === "failed" ? " Activity unavailable." : data.activity?.cut ? " Activity incomplete." : null}
        {onReadActivity ? (
          <Button size="sm" variant="ghost" data-testid="workgraph-queue-activity"
            disabled={data.activity?.state === "reading"} onClick={onReadActivity}>
            {data.activity?.state === "reading" ? "Reading activity…" : "Read recent activity"}
          </Button>
        ) : null}
      </div>
      {preview && pending?.capturedAt ? <p className="work-queue__note" role="status" data-testid="workgraph-history-preview">
        Showing recent finished work as of <time dateTime={pending.capturedAt}>{stamp(pending.capturedAt)}</time>. Loading more…
      </p> : null}
      {scope === "history" && !preview && history.recent.length ? <PagedHistory key={observer} receipts={history.recent} /> : null}
      {scope === "history" && missingHistory && !preview
        ? <p className="work-queue__note" role="status">Finished rows are not loaded yet.</p>
        : disposition && scope !== "history" ? (
          <WorkGraphDisposition key={disposition.principal} api={disposition} rows={result.rows}
            busy={!!data.refreshing || !!data.readingMore} onRefresh={onRefresh}>{list}</WorkGraphDisposition>
        ) : list()}
    </section>
  );
}
