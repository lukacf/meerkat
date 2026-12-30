import React from "react";
import { Button } from "../../../packages/console-components/src/panel-kit";
import type { WorkGraphWireItem } from "../types";
import { jsonRpcErrorCode } from "../lib/errors";
import { WORKGRAPH_CONFLICT_CODE } from "../lib/workgraph-actions";
import type { QueueRow } from "../lib/workgraph-queue";
import { selectWork } from "../lib/workgraph-disposition";

type Note = NonNullable<WorkGraphWireItem["wait_note"]>;
type Change = {
  id: string;
  namespace: string;
  expected_revision: number;
  wait_note: { op: "set"; value: Note } | { op: "clear" };
  snoozed_until?: string;
};
export type UpdateWait = (change: Change) => Promise<unknown>;

const validText = (text: string) => typeof text === "string" && !!text.trim() && !text.includes("\0") &&
  Array.from(text.trim()).length <= 512;
export function waitNote(note?: Note) {
  return note && validText(note.reason) && validText(note.resume_when) ? note : undefined;
}

function confirmed(answer: unknown, realm: string, change: Change) {
  const row = (answer as { item?: WorkGraphWireItem } | null)?.item;
  if (!row || row.realm_id !== realm || row.id !== change.id || row.namespace !== change.namespace
    || row.revision !== change.expected_revision + 1 || !Number.isSafeInteger(row.revision)
    || (change.snoozed_until && Date.parse(row.snoozed_until ?? "") !== Date.parse(change.snoozed_until))) return false;
  return change.wait_note.op === "clear" ? row.wait_note === undefined
    : row.wait_note?.reason === change.wait_note.value.reason && row.wait_note?.resume_when === change.wait_note.value.resume_when;
}

export function WorkGraphWait({ row, update, refresh, busy }: {
  row: QueueRow; update: UpdateWait; refresh: () => void; busy: boolean;
}) {
  const pin = selectWork(row);
  const note = waitNote(row.item.wait_note);
  const [editing, setEditing] = React.useState(false);
  const [why, setWhy] = React.useState(note?.reason ?? "");
  const [resume, setResume] = React.useState(note?.resume_when ?? "");
  const [until, setUntil] = React.useState("");
  const [outcome, setOutcome] = React.useState("");
  const sent = React.useRef(false);
  if (!pin || (row.item.wait_note !== undefined && !note)) return null;
  if (!editing) return <Button size="sm" onClick={() => setEditing(true)}>{note ? "Edit wait note" : "Add wait note"}</Button>;
  const value = { reason: why.trim(), resume_when: resume.trim() };
  const changed = value.reason !== note?.reason || value.resume_when !== note?.resume_when;
  const maySnooze = row.item.status === "open" && !row.item.claim && !row.run && !row.queued;
  const validTime = () => !until || (maySnooze && Date.parse(until) > Date.now());
  const ready = validText(why) && validText(resume) && (changed || !!until);
  async function save(clear: boolean) {
    if (!pin || busy || sent.current || (clear ? !note || !!until : !ready || !validTime())) return;
    const change: Change = {
      id: row.id, namespace: pin.namespace, expected_revision: pin.expected_revision,
      wait_note: clear ? { op: "clear" } : { op: "set", value },
      ...(until ? { snoozed_until: new Date(until).toISOString() } : {}),
    };
    sent.current = true;
    setOutcome("Saving…");
    try {
      const answer = await update(change);
      setOutcome(confirmed(answer, pin.realm, change) ? "Saved. Refreshing work." : "Change unconfirmed. Check the refreshed item.");
    } catch (error) {
      setOutcome(jsonRpcErrorCode(error) === WORKGRAPH_CONFLICT_CODE
        ? "Revision conflict. Review the latest item." : "Change unconfirmed. Check access and the refreshed item.");
    } finally {
      refresh();
    }
  }
  return (
    <div className="work-queue__wait">
      <p>Operator note · revision {pin.expected_revision}. A note cannot block, release or wake work. Both fields require 1–512 characters.</p>
      <label>Wait reason <textarea disabled={!!outcome} value={why} onChange={e => setWhy(e.target.value)} /></label>
      <label>Resume when <textarea disabled={!!outcome} value={resume} onChange={e => setResume(e.target.value)} /></label>
      {maySnooze ? <label>Defer until (optional, local time) <input disabled={!!outcome} type="datetime-local"
        value={until} onChange={e => setUntil(e.target.value)} /></label> : null}
      {row.item.snoozed_until ? <p>Leaving the time blank preserves the existing deferral, including when clearing this note.</p> : null}
      {until && !validTime() ? <p role="alert">Choose a future date and time.</p> : null}
      {outcome ? <p role="status">{outcome}</p> : <>
        <Button size="sm" disabled={busy || !ready || !validTime()} onClick={() => void save(false)}>
          {until ? "Save note and defer" : "Save wait note"}
        </Button>
        {note ? <Button size="sm" disabled={busy || !!until} onClick={() => void save(true)}>Clear wait note</Button> : null}
      </>}
      {outcome !== "Saving…" ? <Button size="sm" variant="ghost" onClick={() => {
        setWhy(note?.reason ?? ""); setResume(note?.resume_when ?? ""); setUntil(""); setEditing(false); setOutcome(""); sent.current = false;
      }}>{outcome ? "Close" : "Discard"}</Button> : null}
    </div>
  );
}
