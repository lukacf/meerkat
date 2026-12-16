import React from "react";
import "./capability-requirements.css";

// Use only the visible blueprint. Guide checks and installed access can refer
// to a different design, even when the displayed member names match.
export function CapabilityRequirements({ plan, packageReason }) {
  const members = Object.entries(plan?.requirements || {});
  if (!members.length) return null;
  return (
    <section aria-label="Capability requirements" className="capability-requirements">
      <h3>Capability requirements</h3>
      <p>These declarations grant no access. The host must verify each operation and resource for the named member.</p>
      {packageReason && <p role="status">{packageReason}</p>}
      {[
        ["needs", "Required at startup"],
        ["may_request", "Optional requests for operator review"],
      ].map(([key, title]) => {
        const rows = members.flatMap(([member, requirements]) =>
          (requirements[key] || []).map((row) => (
            <li key={`${member}/${row.operation}/${row.resource}`}>
              <strong>{member}</strong>
              <dl>
                <div><dt>Operation</dt><dd>{row.operation}</dd></div>
                <div><dt>Resource</dt><dd>{row.resource}</dd></div>
                <div><dt>Expected effect</dt><dd>{row.effect}</dd></div>
                <div><dt>Purpose</dt><dd>{row.purpose}</dd></div>
              </dl>
            </li>
          )));
        return rows.length > 0 && (
          <section key={key} aria-label={title}>
            <h4>{title}</h4>
            <ul>{rows}</ul>
          </section>
        );
      })}
    </section>
  );
}
