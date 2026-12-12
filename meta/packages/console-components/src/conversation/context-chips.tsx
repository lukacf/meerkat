import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import type { ConsoleContextRecord } from "../../../console-core/src/context-record";
import { editConsoleContextQuote } from "../../../console-core/src/context-edit";
import { Button } from "../panel-kit/button";
import { useModalDialog } from "../panel-kit/use-modal-dialog";
import { RowDetails } from "./presentation-policy";

export interface QuoteContextChipsProps {
  records: readonly ConsoleContextRecord[];
  destinationLabel: string;
  onRemove?: (id: string) => void;
  onReorder?: (id: string, direction: "up" | "down") => void;
  /** Pause automatic submission while an editor is open. Return a release function. */
  onEditSession?: () => () => void;
  onEdit?: (id: string, quote: string) => void | Promise<void>;
}

function QuoteActionIcon({ action }: { action: "up" | "down" | "edit" | "remove" }) {
  return <svg viewBox="0 0 20 20" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    {action === "edit" ? <><path d="m12.8 3.2 4 4-9 9-5 1 1-5z" /><path d="m10.8 5.2 4 4" /></>
      : action === "remove" ? <path d="m5 5 10 10M15 5 5 15" />
        : action === "up" ? <path d="M10 16V4m-5 5 5-5 5 5" /> : <path d="M10 4v12m-5-5 5 5 5-5" />}
  </svg>;
}

function QuoteEditor({ record, records, onEdit, onClose, onEditSession }: {
  record: ConsoleContextRecord;
  records: readonly ConsoleContextRecord[];
  onEdit: NonNullable<QuoteContextChipsProps["onEdit"]>;
  onClose: () => void;
  onEditSession?: () => () => void;
}) {
  const titleId = useId();
  const errorId = useId();
  const [draft, setDraft] = useState(record.quote);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const input = useRef<HTMLTextAreaElement>(null);
  const dialog = useModalDialog(input);
  const begin = useRef(onEditSession);
  useLayoutEffect(() => begin.current?.(), []);

  async function save() {
    if (saving) return;
    try {
      editConsoleContextQuote(records, record.id, draft);
      setSaving(true);
      setError("");
      await onEdit(record.id, draft);
      onClose();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
      input.current?.focus();
    } finally {
      setSaving(false);
    }
  }

  return (
    <dialog
      className="cc-context-chip__editor"
      ref={dialog}
      aria-modal="true"
      aria-labelledby={titleId}
      onCancel={event => {
        event.preventDefault();
        if (!saving) onClose();
      }}
      onKeyDown={event => {
        event.stopPropagation();
        if (event.nativeEvent.isComposing || event.keyCode === 229 || event.repeat) return;
        if (event.key === "Escape") {
          event.preventDefault();
          if (!saving) onClose();
        } else if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
          event.preventDefault();
          void save();
        }
      }}
    >
      <h3 id={titleId}>Edit quote</h3>
      <label>
        Quote from {record.label}
        <textarea
          ref={input}
          value={draft}
          rows={7}
          readOnly={saving}
          aria-invalid={!!error}
          aria-describedby={error ? errorId : undefined}
          aria-keyshortcuts="Control+Enter Meta+Enter"
          onChange={event => { setDraft(event.target.value); setError(""); }}
        />
      </label>
      {error ? <p id={errorId} role="alert">{error}</p> : null}
      <div className="cc-context-chip__edit-actions">
        <Button onClick={onClose} disabled={saving} aria-label="Cancel quote edit">Cancel</Button>
        <Button variant="primary" onClick={() => void save()} disabled={saving}>
          {saving ? "Saving…" : "Save quote"}
        </Button>
      </div>
    </dialog>
  );
}

function preview(text: string): string {
  const value = text.trim();
  const end = /[\uD800-\uDBFF]/.test(value[127] ?? "") ? 127 : 128;
  const sample = value.slice(0, end).replace(/\s+/gu, " ");
  return `“${sample}${value.length > 128 ? "…" : ""}”`;
}

export function QuoteContextChips({
  records, destinationLabel, onEdit, onEditSession, onRemove, onReorder,
}: QuoteContextChipsProps) {
  const [editing, setEditing] = useState<string | null>(null);
  const [expanded, setExpanded] = useState(true);
  const listId = useId();
  const list = useRef<HTMLUListElement>(null);
  const pendingFocus = useRef<{ id: string; index: number; remove: boolean } | null>(null);
  const current = onEdit && editing ? records.find(record => record.id === editing) : undefined;
  useEffect(() => { if (editing && !current) setEditing(null); }, [current, editing]);
  const count = records.length;
  const priorCount = useRef(count);
  useLayoutEffect(() => {
    // Surface the quote that was just added, without moving the caret or
    // opening a list the user deliberately collapsed.
    if (count > priorCount.current && list.current && expanded) list.current.scrollTop = list.current.scrollHeight;
    priorCount.current = count;
  }, [count, expanded]);

  // A move may disable the button that was used. Keep the same quote in
  // view, or the next quote after a removal, once the host commits it.
  useLayoutEffect(() => {
    const target = pendingFocus.current;
    if (!target) return;
    const index = records.findIndex(record => record.id === target.id);
    if (index === target.index || (target.remove && index !== -1)) return;
    pendingFocus.current = null;
    const next = index === -1 ? Math.min(target.index, records.length - 1) : index;
    const control = list.current?.children[next]?.querySelector("summary");
    if (control && (list.current?.contains(document.activeElement) || document.activeElement === document.body)) {
      control.focus();
    }
  }, [records]);

  if (!count) return null;
  return (
    <section className="cc-context-chips" aria-label={`Quoted context for ${destinationLabel}`}>
      <button
        type="button" className="cc-context-chips__destination"
        aria-controls={listId} aria-expanded={expanded}
        onClick={() => setExpanded(value => !value)}
      >
        <span>{count} {count === 1 ? "quote" : "quotes"}<span className="cc-context-chips__recipient"> for {destinationLabel}</span></span>
      </button>
      <ul ref={list} id={listId} hidden={!expanded}>
        {records.map((record, index) => (
          <li key={record.id} className="cc-context-chip">
            <RowDetails part={`quote:${record.id}`}>
              <summary>
                <span className="cc-context-chip__source" title={record.label}>{record.label}</span>
                <span className="cc-context-chip__preview">{preview(record.quote)}</span>
              </summary>
              <blockquote>{record.quote}</blockquote>
              <small>User-provided snapshot{record.sourceRange ? "" : " · original source range unavailable"}</small>
            </RowDetails>
            <div className="cc-context-chip__actions">
              {onReorder && count > 1 ? (["up", "down"] as const).map(direction => {
                const where = direction === "up" ? "earlier" : "later";
                return (
                  <button
                    key={direction}
                    type="button"
                    disabled={direction === "up" ? index === 0 : index === count - 1}
                    onClick={() => {
                      pendingFocus.current = { id: record.id, index, remove: false };
                      onReorder(record.id, direction);
                    }}
                    aria-label={`Move quote from ${record.label} ${where}`}
                    title={`Move quote ${where}`}
                  ><QuoteActionIcon action={direction} /></button>
                );
              }) : null}
              {onEdit ? (
                <button
                  type="button" aria-label={`Edit quote from ${record.label}`} title="Edit quote"
                  aria-haspopup="dialog"
                  onClick={event => {
                    event.currentTarget.focus({ preventScroll: true });
                    setEditing(record.id);
                  }}
                ><QuoteActionIcon action="edit" /></button>
              ) : null}
              {onRemove ? (
                <button
                  type="button" aria-label={`Remove quote from ${record.label}`} title="Remove quote"
                  onClick={() => {
                    pendingFocus.current = { id: record.id, index, remove: true };
                    onRemove(record.id);
                  }}
                ><QuoteActionIcon action="remove" /></button>
              ) : null}
            </div>
          </li>
        ))}
      </ul>
      {current && onEdit ? (
        <QuoteEditor key={current.id} record={current} records={records} onEdit={onEdit}
          onEditSession={onEditSession} onClose={() => setEditing(null)} />
      ) : null}
    </section>
  );
}
