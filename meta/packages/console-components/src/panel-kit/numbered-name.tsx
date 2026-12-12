import type { ReactNode } from "react";

/** Numbered workers often share the whole visible prefix. Let the name
 * shrink before the suffix. Keep the original text for search and copy. */
export function NumberedName({ children }: { children: ReactNode }) {
  if (typeof children !== "string" || children.length < 9) return <>{children}</>;
  const suffix = /(?:[ #_-]?\d{1,6})$/u.exec(children);
  if (!suffix || suffix.index < 3) return <>{children}</>;
  return (
    <span className="cc-numbered-name">
      <span>{children.slice(0, suffix.index)}</span>
      <span>{suffix[0]}</span>
    </span>
  );
}
