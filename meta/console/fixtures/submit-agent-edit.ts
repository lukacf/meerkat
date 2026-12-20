import { fireEvent, within } from "@testing-library/react";

/** Exercise the operator's two clicks. A validation error stays in Edit
 * and has no confirmation button. */
export function submitAgentEdit(form: HTMLElement) {
  fireEvent.click(within(form).getByTestId("identity-review"));
  const save = within(form).queryByTestId("identity-submit");
  if (save) fireEvent.click(save);
}
