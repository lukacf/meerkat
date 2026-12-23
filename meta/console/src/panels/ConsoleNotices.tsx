import React from "react";
import { IconButton } from "@console-components";
import type { RetirementNotice } from "../lib/retirement";

/** Keep the workspace usable when several notices or a long gateway
 * message arrive. The newest action error starts at the top. */
export function ConsoleNotices({ error, panelErrors, update, dismiss, retirement, checkRetirement, dismissRetirement }: {
  retirement: RetirementNotice | null;
  checkRetirement: () => void;
  dismissRetirement: () => void;
  error: string;
  panelErrors: readonly string[];
  update: string | null;
  dismiss: () => void;
}) {
  const stack = React.useRef<HTMLDivElement>(null);
  React.useLayoutEffect(() => {
    if ((error || retirement) && stack.current) stack.current.scrollTop = 0;
  }, [error, retirement]);

  const stuck = retirement && retirement.kind !== "cleanup_warning"
    && (retirement.observation?.settlement ?? retirement.kind) === "stuck";
  if (!error && !retirement && !update && !panelErrors.length) return null;
  return (
    <div ref={stack} className="meta-notices">
      {error && (
        <div className="meta-action-error" data-testid="console-action-error" role="alert">
          <span>{error}</span>
          <DismissNotice label="Dismiss error" testId="console-action-error-dismiss" dismiss={dismiss} />
        </div>
      )}
      {retirement && (
        <div
          className={`meta-retirement-notice ${stuck ? "meta-action-error" : "meta-update-notice"}`}
          data-testid="console-retirement-notice"
          role={stuck ? "alert" : "status"}
        >
          <span>
            <strong>{retirement.identity}</strong> · {retirement.message}
            {retirement.kind !== "cleanup_warning" && <span>{retirement.observation?.message ?? "Checking agent status…"}</span>}
          </span>
          {retirement.kind !== "cleanup_warning" && (
            <button type="button" className="cc-btn cc-btn--sm" disabled={!retirement.observation} onClick={checkRetirement}>
              Check status
            </button>
          )}
          <DismissNotice label="Dismiss retirement notice" testId="console-retirement-dismiss" dismiss={dismissRetirement} />
        </div>
      )}
      {panelErrors.length > 0 && (
        <div className="meta-action-error" role="alert">
          <span>Custom panels could not load: {panelErrors.join("; ")}</span>
        </div>
      )}
      {update && (
        <div className="meta-update-notice" data-testid="console-bundle-notice" role="status">
          <span>{update}</span>
          <button type="button" className="cc-btn cc-btn--sm" onClick={() => window.location.reload()}>Reload</button>
        </div>
      )}
    </div>
  );
}

function DismissNotice({ label, testId, dismiss }: { label: string; testId: string; dismiss: () => void }) {
  const previous = React.useRef<HTMLElement | null>(null);
  return (
    <IconButton
      label={label}
      glyph="close"
      data-testid={testId}
      onFocus={event => {
        const from = event.relatedTarget;
        previous.current = from instanceof HTMLElement ? from : null;
      }}
      onClick={event => {
        const button = event.currentTarget;
        const shell = button.closest(".meta-shell");
        const from = previous.current;
        dismiss();
        if (button === button.ownerDocument.activeElement) {
          if (from && shell?.contains(from) && !from.closest("[inert]")) from.focus({ preventScroll: true });
          if (button === button.ownerDocument.activeElement) {
            shell?.querySelector<HTMLElement>('.shell[data-drawer="sidebar"] .sidebar, .shell[data-drawer="rail"] .rail, main:not([inert])')
              ?.focus({ preventScroll: true });
          }
        }
      }}
    />
  );
}
