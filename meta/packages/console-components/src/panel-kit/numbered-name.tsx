import type { ReactNode } from "react";

/** Numbered workers often share the whole visible prefix. Let the name
 * shrink before the suffix. Keep the original text for search and copy. */
export function NumberedName({ children }: { children: ReactNode }) {
  if (typeof children !== "string" || children.length < 9) return <>{children}</>;
  // agentDisplayTitle shortens generated identities to e.g. "Reviewer
  // 4e5f60". Keep the whole code, including letters before a final digit.
  // Keep a separator with the suffix, too. On a wrapping title the
  // prefix can end a line well before the final " · #124".
  const code = /(?: [·•])?(?: [#_-]?|[#_-])[a-z0-9]{6}$/iu.exec(children);
  const suffix = code && /\d/u.test(code[0]) ? code : /(?: [·•])? ?[#_-]?\d{1,6}$/u.exec(children);
  if (!suffix || suffix.index < 3) return <>{children}</>;
  return (
    <span className="cc-numbered-name">
      <span>{children.slice(0, suffix.index)}</span>
      <span>{suffix[0]}</span>
    </span>
  );
}
