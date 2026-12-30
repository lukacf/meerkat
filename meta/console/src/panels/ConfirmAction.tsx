import React from "react";
import { Button, StatusMark } from "../../../packages/console-components/src/panel-kit";
import { useModalDialog } from "../../../packages/console-components/src/panel-kit/use-modal-dialog";

/** A native modal keeps the rest of the console inert, even in a split.
 * The safe choice is the initial focus. Escape returns to the opener. */
export function ConfirmAction({ title, description, testId, applyTestId, onConfirm, onCancel }: {
  title: string;
  description: string;
  testId: string;
  applyTestId?: string;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const titleId = React.useId();
  const descriptionId = React.useId();
  const cancel = React.useRef<HTMLButtonElement>(null);
  const ref = useModalDialog(cancel);
  return (
    <dialog
      ref={ref}
      className="console-confirm"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby={titleId}
      aria-describedby={descriptionId}
      onCancel={event => { event.preventDefault(); onCancel(); }}
      onKeyDown={event => {
        if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
        event.preventDefault();
        event.stopPropagation();
        onCancel();
      }}
    >
      <h3 id={titleId}><StatusMark tone="crit" />{title}</h3>
      <p id={descriptionId}>{description}</p>
      <div className="cc-btn-row">
        <Button ref={cancel} data-testid={`${testId}-cancel`} onClick={onCancel}>Cancel</Button>
        <Button variant="danger" data-testid={applyTestId ?? `${testId}-apply`} onClick={onConfirm}>{title}</Button>
      </div>
    </dialog>
  );
}
