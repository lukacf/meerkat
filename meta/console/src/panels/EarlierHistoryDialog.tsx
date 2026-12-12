import React from "react";
import { Button, IconButton } from "@console-components";
import type { ConversationTimelineEntry } from "@console-core";
import { Icon } from "../icon";
import { useModalDialog } from "../../../packages/console-components/src/panel-kit/use-modal-dialog";

interface HistoryPage {
  before: string | null;
  entries: ConversationTimelineEntry[];
}

export interface EarlierHistory {
  before: string;
  load: (before: string) => Promise<HistoryPage>;
}

/** Beyond the live log, only one page stays in memory. Keep the boundaries
 * for returning to newer pages, never their messages or any live controls. */
export function EarlierHistoryDialog({ source, agentLabel, onClose, children }: {
  source: EarlierHistory;
  agentLabel: string;
  onClose: () => void;
  children: (entries: ConversationTimelineEntry[]) => React.ReactNode;
}) {
  const title = React.useId();
  const close = React.useRef<HTMLButtonElement>(null);
  const dialog = useModalDialog(close);
  const body = React.useRef<HTMLDivElement>(null);
  const load = React.useRef(source.load);
  load.current = source.load;
  // Freeze the initial boundary when the dialog opens. The live log can
  // advance while someone is paging through an earlier conversation.
  const [trail, setTrail] = React.useState([source.before]);
  const [attempt, setAttempt] = React.useState(0);
  const [page, setPage] = React.useState<HistoryPage | null>(null);
  const [failed, setFailed] = React.useState(false);
  const before = trail[trail.length - 1];
  const loading = !page && !failed;
  const fromOlder = React.useRef(false);

  React.useEffect(() => {
    let current = true;
    void load.current(before).then(
      result => { if (current) setPage(result); },
      () => { if (current) setFailed(true); },
    );
    return () => { current = false; };
  }, [before, attempt]);
  React.useLayoutEffect(() => {
    if (!page || !body.current) return;
    // Meet the message just beyond the page we left.
    body.current.scrollTop = fromOlder.current ? 0 : body.current.scrollHeight;
  }, [page]);
  function navigate(next: string[]) {
    // The paging buttons become disabled on request. Move keyboard focus
    // before then so Page Up/Down keep working when the results arrive.
    body.current?.focus({ preventScroll: true });
    fromOlder.current = next.length < trail.length;
    setPage(null);
    setFailed(false);
    setTrail(next);
  }
  const older = page?.before;
  return (
    <dialog
      className="conv-history"
      aria-labelledby={title}
      ref={dialog}
      onCancel={event => { event.preventDefault(); onClose(); }}
      onKeyDown={event => {
        if (event.key === "Escape" && !event.nativeEvent.isComposing && !event.defaultPrevented) {
          event.preventDefault();
          event.stopPropagation();
          onClose();
        }
      }}
    >
      <div className="conv-history__header">
        <h2 id={title}>Earlier history · {agentLabel}</h2>
        <IconButton ref={close} label="Close earlier history" icon={<Icon name="i-close" />} onClick={onClose} />
      </div>
      <div className="conv-history__nav">
        <Button size="sm" disabled={!older} onClick={() => { if (older) navigate([...trail, older]); }}>Older</Button>
        <span role="status">{loading ? "Loading history…" : `Page ${trail.length}`}</span>
        <Button size="sm" disabled={loading || trail.length < 2} onClick={() => navigate(trail.slice(0, -1))}>Newer</Button>
      </div>
      <div
        className="conv-history__body"
        role="region"
        aria-label="Earlier messages"
        aria-busy={loading}
        tabIndex={0}
        ref={body}
      >
        {failed && (
          <div className="conv-history__message" role="alert">
            Couldn’t load this page.
            <Button size="sm" onClick={() => {
              body.current?.focus({ preventScroll: true });
              setFailed(false);
              setAttempt(value => value + 1);
            }}>Try again</Button>
          </div>
        )}
        {page && (page.entries.length ? children(page.entries) : (
          <p className="conv-history__message">{older ? "No messages on this page." : "You’ve reached the beginning of the conversation."}</p>
        ))}
      </div>
      <div className="conv-history__footer">
        <span>Read-only</span>
        <Button size="sm" onClick={onClose}>Back to live chat</Button>
      </div>
    </dialog>
  );
}
