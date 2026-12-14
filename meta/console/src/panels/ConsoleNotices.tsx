import React from "react";
import { IconButton } from "@console-components";

/** Keep the workspace usable when several notices or a long gateway
 * message arrive. The newest action error starts at the top. */
export function ConsoleNotices({ error, panelErrors, update, dismiss }: {
  error: string;
  panelErrors: readonly string[];
  update: string | null;
  dismiss: () => void;
}) {
  const stack = React.useRef<HTMLDivElement>(null);
  const previous = React.useRef<HTMLElement | null>(null);
  React.useLayoutEffect(() => {
    if (error && stack.current) stack.current.scrollTop = 0;
  }, [error]);

  if (!error && !update && !panelErrors.length) return null;
  return (
    <div ref={stack} className="meta-notices">
      {error && (
        <div className="meta-action-error" data-testid="console-action-error" role="alert">
          <span>{error}</span>
          <IconButton
            label="Dismiss error"
            glyph="close"
            data-testid="console-action-error-dismiss"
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
