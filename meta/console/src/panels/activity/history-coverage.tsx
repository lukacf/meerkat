import React from "react";
import { Button, IconButton, KitGlyph, Popover, plural, type SummaryFact } from "../../../../packages/console-components/src/panel-kit";
import type { HistoryBackfill } from "./use-history-backfill";

type Coverage = NonNullable<HistoryBackfill["coverage"]>;

export function historyHint(status: ReturnType<Coverage["states"]["get"]>) {
  switch (status) {
    case "pending": return "Checking history";
    case "held": return "Mob not loaded";
    case "unavailable": return "History unavailable";
    case "failed": return "History request failed";
    case "limited": return "Recent history only";
    default: return "";
  }
}

/** Counts are from both live events and history. Keep their scope on
 * the counts line, even with the chart collapsed or no visible events. */
export function historyFact(coverage: HistoryBackfill["coverage"], selected: string, nameOf: (id: string) => string): SummaryFact | null {
  if (!coverage?.show) return null;
  const words = `Recent history for ${coverage.read} of ${plural(coverage.total, "agent")}`;
  return {
    key: "history", words, announce: false,
    tone: coverage.failed ? "warn" : undefined,
    text: <HistoryCoverage coverage={coverage} words={words} selected={selected} nameOf={nameOf} />,
  };
}

function HistoryCoverage({ coverage, words, selected, nameOf }: {
  coverage: Coverage;
  words: string;
  selected: string;
  nameOf: (id: string) => string;
}) {
  const anchor = React.useRef<HTMLButtonElement>(null);
  const progress = React.useRef<HTMLDivElement>(null);
  const [open, setOpen] = React.useState(false);
  const id = React.useId();
  const status = selected && historyHint(coverage.states.get(selected));
  const { read, total, pending, limited, failed, held, unavailable, next, retry } = coverage;
  const close = () => {
    setOpen(false);
    anchor.current?.focus({ preventScroll: true });
  };
  return (
    <>
      <button type="button" ref={anchor} className="activity-history__trigger"
        aria-haspopup="dialog" aria-expanded={open} aria-controls={open ? id : undefined}
        aria-label={words} title={words} data-testid="activity-history"
        onClick={() => setOpen(value => !value)}>
        History {read.toLocaleString()}/{total.toLocaleString()} <KitGlyph name="chevron" />
      </button>
      <Popover id={id} role="dialog" ariaLabel="Recent history" width={320} placement="bottom-start"
        open={open} anchorRef={anchor} onClose={() => setOpen(false)} className="activity-history">
        <div className="activity-history__head">
          <strong>Recent history</strong>
          <IconButton size="sm" label="Close history" glyph="close" onClick={close} />
        </div>
        <div role="status" ref={progress} tabIndex={-1}>
          {read.toLocaleString()} of {plural(total, "agent")}
          {pending ? ` · Checking ${pending}` : null}
          <div className="activity-history__bar" aria-hidden="true">
            <span style={{ width: `${100 * read / total}%` }} />
          </div>
        </div>
        <p>Counts include live events and history already in this console. Each check reads up to 1,000 recent records per agent, starting with the most recently active.</p>
        {status ? <strong>{nameOf(selected)} · {status}</strong> : null}
        {limited ? <p>Older records may exist for {plural(limited, "agent")}.</p> : null}
        {held ? <p>Waiting for a mob to load for {plural(held, "agent")}.</p> : null}
        {unavailable ? <p>History unavailable for {plural(unavailable, "agent")}.</p> : null}
        {failed ? <p className="activity-history__failed">Couldn’t read history for {plural(failed, "agent")}.</p> : null}
        {next || retry ? (
          <div className="activity-history__actions">
            {next ? (
              <Button size="sm" aria-disabled={Boolean(pending)} onClick={() => {
                if (pending) return;
                if (coverage.remaining === next) progress.current?.focus();
                coverage.loadMore();
              }}>
                Load next {next}
              </Button>
            ) : null}
            {retry ? (
              <Button size="sm" aria-disabled={Boolean(pending)} onClick={() => {
                if (pending) return;
                progress.current?.focus();
                coverage.retryFailed();
              }}>
                Retry {retry} failed
              </Button>
            ) : null}
          </div>
        ) : null}
      </Popover>
    </>
  );
}
