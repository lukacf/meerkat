import * as React from "react";
import { SelectField } from "@console-components";

/** Each team owns a separate panel, including its local drafts and filters.
 * Keep keyboard focus in this pane when a team switch replaces its header
 * and again when the new header replaces the loading state. */
export function TeamPanel({
  name, value, options, onChange, testId, children,
}: {
  name: string;
  value: string;
  options: React.ComponentProps<typeof SelectField>["options"];
  onChange: (team: string) => void;
  testId?: string;
  children: (picker: React.ReactNode) => React.ReactNode;
}) {
  const restore = React.useRef(false);
  const connect = React.useCallback((select: HTMLSelectElement | null) => {
    if (!select) return;
    const doc = select.ownerDocument;
    if (restore.current && doc.activeElement === doc.body) select.focus({ preventScroll: true });
    restore.current = false;
    return () => { restore.current = doc.activeElement === select; };
  }, []);
  return children(options.length ? (
    <SelectField
      ref={connect}
      className="runtime-panel-control"
      label="Team"
      preserveSuffix
      ariaLabel={name}
      value={value}
      options={options}
      onChange={onChange}
      testId={testId}
    />
  ) : null);
}
