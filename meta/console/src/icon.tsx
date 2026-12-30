import React from "react";

export function SpriteSheet() {
  return (
    <svg className="sprite-root" width="0" height="0" style={{ position: "absolute" }} aria-hidden="true">
      <symbol id="i-image" viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="16" rx="3" /><circle cx="8.5" cy="9.5" r="1.5" /><path d="m5 19 5-5 2 2 5-6 4 5" /></symbol>
      <symbol id="i-plus" viewBox="0 0 24 24"><path d="M12 5v14M5 12h14" /></symbol>
      <symbol id="i-compose" viewBox="0 0 24 24"><path d="m4 20 4.5-1 9.5-9.5-3.5-3.5L5 15.5 4 20z" /><path d="m13.5 4.5 3.5 3.5" /><path d="M9 19h11" /></symbol>
      <symbol id="i-new-thread" viewBox="0 0 24 24"><rect x="4" y="4" width="16" height="16" rx="3" /><path d="m9 15 5.5-5.5 2 2L11 17H9v-2z" /><path d="m13 9 2 2" /></symbol>
      <symbol id="i-bolt" viewBox="0 0 24 24"><path d="M13 2 6 13h5l-1 9 8-12h-5z" /></symbol>
      <symbol id="i-sliders" viewBox="0 0 24 24"><path d="M4 6h16M4 12h16M4 18h16" /><circle cx="8" cy="12" r="2" /></symbol>
      <symbol id="i-folder" viewBox="0 0 24 24"><path d="M3 6h7l2 2h9v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6z" /></symbol>
      <symbol id="i-play" viewBox="0 0 24 24"><path d="m9 7 9 5-9 5z" /></symbol>
      <symbol id="i-stop" viewBox="0 0 24 24"><path d="M8 8h8v8H8z" /></symbol>
      <symbol id="i-chevron" viewBox="0 0 24 24"><path d="m7 10 5 5 5-5" /></symbol>
      <symbol id="i-terminal" viewBox="0 0 24 24"><path d="m4 6 7 6-7 6" /><path d="M13 18h7" /></symbol>
      <symbol id="i-team" viewBox="0 0 24 24"><circle cx="9" cy="9" r="3" /><circle cx="17" cy="10" r="2.5" /><path d="M4 19a5 5 0 0 1 10 0" /><path d="M13.5 19a4 4 0 0 1 7 0" /></symbol>
      <symbol id="i-branch" viewBox="0 0 24 24"><path d="M6 3v6a4 4 0 0 0 4 4h8" /><path d="M14 7h4v4" /><circle cx="6" cy="3" r="2" /><circle cx="6" cy="15" r="2" /><circle cx="18" cy="13" r="2" /></symbol>
      <symbol id="i-shield" viewBox="0 0 24 24"><path d="M12 3 4 6v6c0 5 3.5 8 8 9 4.5-1 8-4 8-9V6z" /></symbol>
      <symbol id="i-dot" viewBox="0 0 24 24"><circle cx="12" cy="12" r="4" /></symbol>
      <symbol id="i-clock" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" /><path d="M12 7v6l4 2" /></symbol>
      <symbol id="i-cube" viewBox="0 0 24 24"><path d="m12 3 8 4.5v9L12 21l-8-4.5v-9z" /><path d="m12 12 8-4.5" /><path d="m12 12-8-4.5" /></symbol>
      <symbol id="i-sidebar-toggle" viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="2" /><path d="M9 5v14" /><path d="m14 12 3-3" /><path d="m14 12 3 3" /></symbol>
      <symbol id="i-open" viewBox="0 0 24 24"><path d="M4 12V6a2 2 0 0 1 2-2h12" /><path d="M20 4v6h-6" /><path d="m20 4-9 9" /><path d="M20 14v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-4" /></symbol>
      <symbol id="i-swap" viewBox="0 0 24 24"><path d="M15 7h6" /><path d="m18 4 3 3-3 3" /><path d="M9 17H3" /><path d="m6 14-3 3 3 3" /><path d="M21 7H9a4 4 0 0 0-4 4v6" /></symbol>
      <symbol id="i-copy" viewBox="0 0 24 24"><rect x="9" y="9" width="11" height="11" rx="2" /><rect x="4" y="4" width="11" height="11" rx="2" /></symbol>
      <symbol id="i-check" viewBox="0 0 24 24"><path d="m5 12 4.2 4.2L19 6.5" /></symbol>
      <symbol id="i-archive" viewBox="0 0 24 24"><path d="M4 7h16" /><path d="M6 7v11a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2V7" /><path d="M9 11h6" /><path d="M10 3h4l1 2H9l1-2z" /></symbol>
      <symbol id="i-square-plus" viewBox="0 0 24 24"><rect x="3" y="3" width="18" height="18" rx="3" /><path d="M12 8v8M8 12h8" /></symbol>
      <symbol id="i-info" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" /><path d="M12 10v6" /><path d="M12 7h.01" /></symbol>
      <symbol id="i-refresh" viewBox="0 0 24 24"><path d="M21 12a9 9 0 0 1-15.4 6.4" /><path d="M3 12A9 9 0 0 1 18.4 5.6" /><path d="M3 16v-4h4" /><path d="M21 8v4h-4" /></symbol>
      <symbol id="i-mic" viewBox="0 0 24 24"><path d="M12 3a3 3 0 0 1 3 3v6a3 3 0 0 1-6 0V6a3 3 0 0 1 3-3z" /><path d="M19 11a7 7 0 0 1-14 0" /><path d="M12 18v3" /><path d="M8 21h8" /></symbol>
      <symbol id="i-voice" viewBox="0 0 24 24"><path d="M4 10v4M8 5v14M12 8v8M16 3v18M20 9v6" /></symbol>
      <symbol id="i-mic-off" viewBox="0 0 24 24"><path d="m3 3 18 18M9 9v3a3 3 0 0 0 5.1 2.1M9 4.5A3 3 0 0 1 15 6v4M5 11a7 7 0 0 0 12 5M19 11a7 7 0 0 1-.5 2.6M12 18v3M8 21h8" /></symbol>
      <symbol id="i-speaker" viewBox="0 0 24 24"><path d="m11 5-6 4H2v6h3l6 4zM15 8a6 6 0 0 1 0 8M18 5a10 10 0 0 1 0 14" /></symbol>
      <symbol id="i-speaker-off" viewBox="0 0 24 24"><path d="m11 5-6 4H2v6h3l6 4zM16 9l6 6M22 9l-6 6" /></symbol>
      <symbol id="i-close" viewBox="0 0 24 24"><path d="m6 6 12 12M18 6 6 18" /></symbol>
      <symbol id="i-ellipsis" viewBox="0 0 24 24"><circle cx="5" cy="12" r="2" /><circle cx="12" cy="12" r="2" /><circle cx="19" cy="12" r="2" /></symbol>
      <symbol id="i-gear" viewBox="0 0 24 24"><path d="M12 8a4 4 0 1 1 0 8 4 4 0 0 1 0-8z" /><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.2 2.2M16.9 16.9l2.2 2.2M19.1 4.9l-2.2 2.2M7.1 16.9l-2.2 2.2" /></symbol>
      <symbol id="i-search" viewBox="0 0 24 24"><circle cx="11" cy="11" r="6" /><path d="m20 20-4.35-4.35" /></symbol>
      <symbol id="i-pin" viewBox="0 0 24 24"><path d="m14 4 6 6" /><path d="M11 7l6 6" /><path d="m8 10 6 6" /><path d="M6 12l6 6" /><path d="m11 13-7 7" /></symbol>
      <symbol id="i-star" viewBox="0 0 24 24"><path d="m12 3 2.8 5.7 6.2.9-4.5 4.4 1.1 6.2L12 17.2 6.4 20.2l1.1-6.2L3 9.6l6.2-.9L12 3z" /></symbol>
      {/* Console v2 (spec A2.10, B14): views and graph controls, marks, memory
          kinds (i-k-*) and the workbench nav. The kit's KitGlyph draws the same
          paths under the same names without the i- prefix. */}
      <symbol id="i-graph" viewBox="0 0 24 24"><circle cx="6" cy="6" r="2.2" /><circle cx="18" cy="8" r="2.2" /><circle cx="10" cy="18" r="2.2" /><path d="M8.2 6.4 15.8 7.6M6.7 8.1l2.6 7.8M16.6 9.7l-5.2 6.6" /></symbol>
      <symbol id="i-lanes" viewBox="0 0 24 24"><path d="M3 6h4.25M10.75 6H21M3 12h10.25M16.75 12H21M3 18h2.25M8.75 18H21" /><circle cx="9" cy="6" r="1.75" /><circle cx="15" cy="12" r="1.75" /><circle cx="7" cy="18" r="1.75" /></symbol>
      <symbol id="i-clusters" viewBox="0 0 24 24"><circle cx="8.5" cy="9" r="4.5" /><circle cx="16" cy="15.5" r="4.5" /></symbol>
      <symbol id="i-tree" viewBox="0 0 24 24"><circle cx="6" cy="5" r="2" /><path d="M6 7v11h7M6 12h7" /><circle cx="15" cy="12" r="2" /><circle cx="15" cy="18" r="2" /></symbol>
      <symbol id="i-list" viewBox="0 0 24 24"><path d="M9 6h11M9 12h11M9 18h11" /><circle cx="4.5" cy="6" r="1" /><circle cx="4.5" cy="12" r="1" /><circle cx="4.5" cy="18" r="1" /></symbol>
      <symbol id="i-fit" viewBox="0 0 24 24"><path d="M4 9V5h4M20 9V5h-4M4 15v4h4M20 15v4h-4" /></symbol>
      <symbol id="i-zoom-in" viewBox="0 0 24 24"><circle cx="11" cy="11" r="6.5" /><path d="m20.5 20.5-4.9-4.9M11 8.5v5M8.5 11h5" /></symbol>
      <symbol id="i-zoom-out" viewBox="0 0 24 24"><circle cx="11" cy="11" r="6.5" /><path d="m20.5 20.5-4.9-4.9M8.5 11h5" /></symbol>
      <symbol id="i-minimap" viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="2" /><rect x="12" y="11" width="6" height="5" rx="1" /></symbol>
      <symbol id="i-filter" viewBox="0 0 24 24"><path d="M4 6h16M7 12h10M10 18h4" /></symbol>
      <symbol id="i-calendar" viewBox="0 0 24 24"><rect x="4" y="5" width="16" height="15" rx="2" /><path d="M4 10h16M9 3v4M15 3v4" /></symbol>
      <symbol id="i-memory" viewBox="0 0 24 24"><ellipse cx="12" cy="6" rx="7" ry="2.5" /><path d="M5 6v12c0 1.4 3.1 2.5 7 2.5s7-1.1 7-2.5V6M5 12c0 1.4 3.1 2.5 7 2.5s7-1.1 7-2.5" /></symbol>
      <symbol id="i-route" viewBox="0 0 24 24"><rect x="3" y="9" width="6" height="6" rx="1" /><path d="M9 12h6.5" /><circle cx="18" cy="12" r="2.5" /></symbol>
      <symbol id="i-flag" viewBox="0 0 24 24"><path d="M5 21V4M5 4h11l-2 4 2 4H5" /></symbol>
      <symbol id="i-link" viewBox="0 0 24 24"><path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7.1-7.1l-1.7 1.7M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7.1 7.1l1.7-1.7" /></symbol>
      <symbol id="i-arrow-right" viewBox="0 0 24 24"><path d="M5 12h14M13 6l6 6-6 6" /></symbol>
      <symbol id="i-expand" viewBox="0 0 24 24"><path d="M15 4h5v5M20 4l-6 6M9 20H4v-5M4 20l6-6" /></symbol>
      <symbol id="i-collapse" viewBox="0 0 24 24"><path d="M19 10h-5V5M14 10l6-6M5 14h5v5M10 14l-6 6" /></symbol>
      <symbol id="i-warning" viewBox="0 0 24 24"><path d="M12 4 21.5 20h-19z" /><path d="M12 10v4M12 17h.01" /></symbol>
      <symbol id="i-alert" viewBox="0 0 24 24"><path d="m12 3 9 9-9 9-9-9z" /><path d="M12 8.5V13M12 16h.01" /></symbol>
      <symbol id="i-person" viewBox="0 0 24 24"><circle cx="12" cy="8" r="4" /><path d="M4.5 20a7.5 7.5 0 0 1 15 0" /></symbol>
      <symbol id="i-minus" viewBox="0 0 24 24"><path d="M5 12h14" /></symbol>
      <symbol id="i-chat" viewBox="0 0 24 24"><path d="M4 5h16v11H9l-5 4z" /></symbol>
      <symbol id="i-grip" viewBox="0 0 24 24"><circle cx="9" cy="6" r="0.6" /><circle cx="15" cy="6" r="0.6" /><circle cx="9" cy="12" r="0.6" /><circle cx="15" cy="12" r="0.6" /><circle cx="9" cy="18" r="0.6" /><circle cx="15" cy="18" r="0.6" /></symbol>
      <symbol id="i-split-right" viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="2" /><path d="M12 5v14" /></symbol>
      <symbol id="i-split-down" viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="2" /><path d="M3 12h18" /></symbol>
      <symbol id="i-sun" viewBox="0 0 24 24"><circle cx="12" cy="12" r="4" /><path d="M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4" /></symbol>
      <symbol id="i-moon" viewBox="0 0 24 24"><path d="M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z" /></symbol>
      <symbol id="i-k-preference" viewBox="0 0 24 24"><path d="m12 3 2.8 5.7 6.2.9-4.5 4.4 1.1 6.2L12 17.2 6.4 20.2l1.1-6.2L3 9.6l6.2-.9L12 3z" /></symbol>
      <symbol id="i-k-fact" viewBox="0 0 24 24"><circle cx="12" cy="12" r="8" /><circle cx="12" cy="12" r="1.5" /></symbol>
      <symbol id="i-k-gotcha" viewBox="0 0 24 24"><path d="M12 4.5 20.5 19.5h-17z" /></symbol>
      <symbol id="i-k-procedure" viewBox="0 0 24 24"><path d="M4 6h8M8 12h8M12 18h8" /></symbol>
      <symbol id="i-k-relationship" viewBox="0 0 24 24"><circle cx="6" cy="12" r="3" /><circle cx="18" cy="12" r="3" /><path d="M9 12h6" /></symbol>
      <symbol id="i-k-open-loop" viewBox="0 0 24 24"><path d="M20 12a8 8 0 1 1-2.3-5.6" /></symbol>
      <symbol id="i-k-reference" viewBox="0 0 24 24"><path d="M7 4h10v16l-5-3.5L7 20z" /></symbol>
      <symbol id="i-topology" viewBox="0 0 24 24"><circle cx="12" cy="5" r="2" /><circle cx="5" cy="18" r="2" /><circle cx="19" cy="18" r="2" /><path d="M11 6.8 6 16.2M13 6.8l5 9.4M7 18h10" /></symbol>
      <symbol id="i-today" viewBox="0 0 24 24"><path d="M3 19h18M7 19a5 5 0 0 1 10 0M12 8v2.5M5.6 11.6l1.6 1.6M18.4 11.6l-1.6 1.6" /></symbol>
      <symbol id="i-decisions" viewBox="0 0 24 24"><path d="M6 3h13v18H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2ZM4 19a2 2 0 0 1 2-2h13M8 3v14m3-7 2 2 3-4" /></symbol>
      <symbol id="i-approvals" viewBox="0 0 24 24"><rect x="4" y="4" width="16" height="16" rx="3" /><path d="m8.5 12 2.5 2.5 4.5-5" /></symbol>
      <symbol id="i-roster" viewBox="0 0 24 24"><circle cx="8" cy="8.5" r="3" /><path d="M3 19a5 5 0 0 1 10 0M15.5 8h5M15.5 12h5M15.5 16h3.5" /></symbol>
      <symbol id="i-routing" viewBox="0 0 24 24"><path d="M3 12h6l4-5h7M13 17h7M9 12l4 5M17 4l3 3-3 3M17 14l3 3-3 3" /></symbol>
      <symbol id="i-logs" viewBox="0 0 24 24"><path d="M4 4v16M8 7h12M8 12h8M8 17h10" /></symbol>
      <symbol id="i-health" viewBox="0 0 24 24"><path d="M3 12h4l2-5 4 10 2-5h6" /></symbol>
      <symbol id="i-access" viewBox="0 0 24 24"><circle cx="8" cy="15" r="4" /><path d="m10.8 12.2 9.2-9.2M17 6l3 3M14.5 8.5l2 2" /></symbol>
      <symbol id="i-workgraph" viewBox="0 0 24 24"><rect x="3" y="4" width="6" height="5" rx="1" /><rect x="15" y="4" width="6" height="5" rx="1" /><rect x="9" y="15" width="6" height="5" rx="1" /><path d="M6 9v1.5a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2V9M12 12.5V15" /></symbol>
      <symbol id="i-workorders" viewBox="0 0 24 24"><rect x="4" y="5" width="16" height="15" rx="2" /><path d="M9 5V3h6v2M8 11h8M8 15h5" /></symbol>
      <symbol id="i-schedules" viewBox="0 0 24 24"><path d="M20 12a8 8 0 1 1-2.3-5.6M20 4v3h-3" /><path d="M12 8v4l2.5 1.5" /></symbol>
    </svg>
  );
}

/// A sprite icon. Decorative by default (hidden from assistive tech): the
/// owning button or text carries the meaning. Pass `label` only for an icon
/// that stands alone and means something by itself.
export function Icon({
  name,
  className,
  label,
}: {
  name: string;
  className?: string;
  label?: string;
}): React.JSX.Element {
  if (label) {
    return (
      <svg className={className} role="img" aria-label={label}>
        <use href={`#${name}`} />
      </svg>
    );
  }
  return (
    <svg className={className} aria-hidden="true" focusable="false">
      <use href={`#${name}`} />
    </svg>
  );
}
