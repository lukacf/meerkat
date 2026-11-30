/**
 * Whether a "selectionchange" event announces a change of a text field's own
 * selection: the caret, or the selected text, of a textarea or an input.
 *
 * A browser that announces those fires the event at the field itself, and it
 * bubbles to the document; a change of the document's selection fires at the
 * document. So the event's target tells the two apart without a read of the
 * selection. That matters while a reply streams: reading the selection makes
 * the browser lay the page out at once when a streamed token has just changed
 * it, and every typed key moves a caret.
 *
 * A browser that fires every selection change at the document answers false
 * here, and its listeners read the selection as before.
 */
export function selectionChangeIsInTextField(event: Event | undefined): boolean {
  const target = event?.target as { nodeName?: unknown } | null | undefined;
  return target?.nodeName === "TEXTAREA" || target?.nodeName === "INPUT";
}
