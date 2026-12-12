import React from "react";

/** Show a mounted dialog in the top layer, making every other pane inert.
 * Return to its opener on dismissal without moving the underlying page. */
export function useModalDialog(initialFocus: React.RefObject<HTMLElement | null>) {
  const ref = React.useRef<HTMLDialogElement>(null);
  React.useLayoutEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    const opener = dialog.ownerDocument.activeElement;
    if (dialog.showModal) dialog.showModal();
    else dialog.setAttribute("open", "");
    initialFocus.current?.focus({ preventScroll: true });
    return () => {
      dialog.close?.();
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus({ preventScroll: true });
    };
  }, [initialFocus]);
  return ref;
}
