import { useEffect, useRef, useState } from "react";

import { CopyGlyph, type CopyGlyphState } from "./copy-glyph";
import { copyTextToClipboard, type IconRenderer } from "./shared";

type CopyButtonProps = {
  /** A large block such as a tool transcript can be assembled on demand. */
  text: string | (() => string);
  label: string;
  copiedLabel?: string;
  failedLabel?: string;
  className?: string;
  Icon?: IconRenderer | null;
};

export function CopyButton({
  text,
  label,
  copiedLabel = "Copied",
  failedLabel = "Copy failed. Try again",
  className,
  Icon,
}: CopyButtonProps) {
  const [outcome, setOutcome] = useState<CopyGlyphState>("idle");
  const latest = useRef(0);
  const copied = outcome === "copied";
  const failed = outcome === "failed";
  const title = failed ? failedLabel : copied ? copiedLabel : label;
  const resetTimerRef = useRef<number | null>(null);
  const disabled = typeof text === "string" && !text.trim();

  useEffect(() => () => {
    latest.current += 1;
    if (resetTimerRef.current != null) window.clearTimeout(resetTimerRef.current);
  }, []);

  async function handleClick() {
    if (disabled) {
      return;
    }

    const attempt = ++latest.current;
    let wasCopied = false;
    try {
      const value = typeof text === "function" ? text() : text;
      wasCopied = Boolean(value) && await copyTextToClipboard(value);
    } catch {
      // A host may refuse clipboard access or fail to produce the text.
    }
    if (attempt !== latest.current) return;
    setOutcome(wasCopied ? "copied" : "failed");
    if (resetTimerRef.current != null) {
      window.clearTimeout(resetTimerRef.current);
    }
    resetTimerRef.current = window.setTimeout(() => {
      setOutcome("idle");
      resetTimerRef.current = null;
    }, 1600);
  }

  return (
    <button
      className={className ? `cc-copy-btn ${className}` : "cc-copy-btn"}
      type="button"
      aria-label={title}
      title={title}
      data-copy-outcome={outcome === "idle" ? undefined : outcome}
      data-copy-failed={failed ? "true" : undefined}
      data-copied={copied ? "true" : undefined}
      disabled={disabled}
      onClick={() => {
        void handleClick();
      }}
    >
      {Icon && !failed ? <Icon name={copied ? "i-check" : "i-copy"} /> : <CopyGlyph state={outcome} />}
    </button>
  );
}
