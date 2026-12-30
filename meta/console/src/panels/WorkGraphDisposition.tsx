import React from "react";
import { Button, SelectField, plural } from "../../../packages/console-components/src/panel-kit";
import { jsonRpcErrorCode } from "../lib/errors";
import { WORKGRAPH_CONFLICT_CODE } from "../lib/workgraph-actions";
import {
  dispositionConfirmed, groupPreview, sameScope, selectWork,
  type DispositionApi, type GroupAction, type WorkDisposition, type WorkSelection,
} from "../lib/workgraph-disposition";
import type { QueueRow } from "../lib/workgraph-queue";

const actions = {
  consolidate: "Link sources to the retained item. Keep all statuses.",
  supersede: "Cancel the sources and link their replacement. Keep the retained item.",
  cancel: "Cancel all selected items without a replacement.",
};
type Phase = "edit" | "review" | "sending" | "unknown" | "conflict" | "refused" | "confirmed";
export type GroupControls = (row: QueueRow) => React.ReactNode;

export function WorkGraphDisposition({ api, rows, busy, onRefresh, children }: {
  api: DispositionApi;
  rows: QueueRow[];
  busy: boolean;
  onRefresh: () => void;
  children: (controls?: GroupControls) => React.ReactNode;
}) {
  const [open, setOpen] = React.useState(false);
  const [selection, setSelection] = React.useState<WorkSelection[]>([]);
  const [action, setAction] = React.useState<GroupAction>("consolidate");
  const [retain, setRetain] = React.useState("");
  const [reason, setReason] = React.useState("");
  const [phase, setPhase] = React.useState<Phase>("edit");
  const [request, setRequest] = React.useState<WorkDisposition>();
  const pending = React.useRef(false);
  const byId = new Map(rows.map(row => [row.id, row]));
  const chosen = selection.map(s => {
    const row = byId.get(s.id);
    const now = row && selectWork(row);
    return now && sameScope(s, now) && now.expected_revision === s.expected_revision ? row : undefined;
  });
  const stale = chosen.some(row => !row);
  const changedScope = selection.some(s => {
    const now = byId.get(s.id)?.item;
    return now && (s.namespace !== now.namespace || s.realm !== now.realm_id);
  });
  const preview = !stale && !busy && groupPreview(selection, action, retain, reason);
  function reset() {
    setOpen(false); setSelection([]); setAction("consolidate"); setRetain(""); setReason("");
    setPhase("edit"); setRequest(undefined);
  }
  async function submit() {
    if (!request || pending.current || busy || changedScope || (phase !== "review" && phase !== "unknown")
        || (phase === "review" && stale)) return;
    pending.current = true;
    setPhase("sending");
    try {
      const reply = await api.send(request);
      setPhase(dispositionConfirmed(reply, request, selection[0].realm, api.principal) ? "confirmed" : "unknown");
    } catch (err) {
      const code = jsonRpcErrorCode(err);
      setPhase(code === WORKGRAPH_CONFLICT_CODE ? "conflict" : code === null ? "unknown" : "refused");
    } finally {
      pending.current = false;
    }
  }
  const control = (row: QueueRow) => {
    const pin = selectWork(row);
    const checked = selection.some(s => s.id === row.id);
    return (
      <input type="checkbox" aria-label={"Select " + row.title} checked={checked}
        disabled={!checked && (!pin || selection.length >= 33 || (!!selection.length && !sameScope(pin, selection[0])))}
        onChange={() => {
          if (checked) {
            setSelection(selection.filter(s => s.id !== row.id));
            if (retain === row.id) setRetain("");
          } else if (pin) setSelection([...selection, pin]);
        }} />
    );
  };
  const editing = phase === "edit";
  return (
    <>
      <div className="work-queue__group">
        {!open ? <Button size="sm" onClick={() => setOpen(true)}>Group actions</Button> : (
          <>
            {editing ? (
              <>
                <SelectField label="Action" value={action} onChange={value => setAction(value as GroupAction)}
                  options={[{ value: "consolidate", label: "Consolidate" }, { value: "supersede", label: "Supersede" },
                    { value: "cancel", label: "Cancel items" }]} />
                {action !== "cancel" ? <SelectField label="Retain" value={retain} onChange={setRetain}
                  options={[{ value: "", label: "Choose from selection" }, ...selection.map((s, i) =>
                    ({ value: s.id, label: chosen[i] ? chosen[i]!.title + " · " + s.id : "Unavailable" }))]} /> : null}
                <label>Reason <input value={reason} onChange={e => setReason(e.target.value)} /></label>
                <Button size="sm" disabled={!preview}
                  onClick={() => { if (preview) { setRequest(preview()); setPhase("review"); } }}>Review group</Button>
                <p>{plural(selection.length, "item")} selected. Choose 1–32 sources in one namespace and enter a reason of up to 512 bytes.</p>
              </>
            ) : (
              <>
                <strong>Review · {plural(request!.items.length, "source")}</strong>
                <p>Reason · {request!.reason}</p>
                <p>Request key · <code>{request!.key}</code></p>
                {!stale ? <ul>{selection.map((s, i) => <li key={s.id}>
                  {request?.retained?.id === s.id ? "Retain" : "Source"} · {chosen[i]!.title} · {s.id} · revision {s.expected_revision}
                </li>)}</ul> : null}
              </>
            )}
            <p>{actions[action]} History and evidence remain available under existing access rules.</p>
            {stale && (editing || phase === "review") ? <p role="alert">Selection changed or became unavailable. Start a fresh review.</p> : null}
            {phase === "review" ? <>
              <Button size="sm" disabled={busy || stale} onClick={submit}>Apply reviewed group</Button>
              <Button size="sm" onClick={() => { setRequest(undefined); setPhase("edit"); }}>Edit selection</Button>
            </> : null}
            {phase === "sending" ? <p role="status">Applying reviewed group…</p> : null}
            {phase === "unknown" ? <>
              <p role="alert">Outcome unknown. Replay uses the original key and revisions. Later changes may prevent receipt recovery.</p>
              <Button size="sm" disabled={busy || changedScope} onClick={submit}>Replay same request</Button>
            </> : null}
            {phase === "conflict" ? <p role="alert">Revision conflict. Refresh and review the new revisions.</p> : null}
            {phase === "refused" ? <p role="alert">Group refused. Check access, dependencies, claims and running work before reviewing again.</p> : null}
            {phase === "confirmed" ? <p role="status">Group confirmed by receipt. Refresh for the latest status.</p> : null}
            {phase !== "sending" ? <Button size="sm" variant="ghost"
              onClick={() => { reset(); if (!editing && phase !== "review") onRefresh(); }}>
              {editing || phase === "review" ? "Discard group" : "Close and refresh"}
            </Button> : null}
          </>
        )}
      </div>
      {children(open && editing ? control : undefined)}
    </>
  );
}
