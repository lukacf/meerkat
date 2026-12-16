import React from "react";
import { requirementGroups } from "./capability-requirements.mjs";
import "./capability-requirements.css";

// Use only the visible blueprint. Guide checks and installed access can refer
// to a different design, even when the displayed member names match.
export function CapabilityRequirements({ plan, packageReason, editor }) {
  const members = Object.entries(plan?.requirements || {});
  if (!members.length && !editor) return null;
  return (
    <section aria-label="Capability requirements" className="capability-requirements">
      <div className="requirement-heading">
        <h3>Capability requirements</h3>
        {editor && <button className="button secondary" onClick={() => editor.edit()}>Add read requirement</button>}
      </div>
      <p>These declarations grant no access. The host must verify each operation and resource for the named member.</p>
      {editor && !members.length && <p>Choose what a member must read at startup or may ask an operator to review later.</p>}
      {packageReason && <p role="status">{packageReason}</p>}
      {requirementGroups.map(([group, title]) => {
        const rows = members.flatMap(([member, requirements]) =>
          (requirements[group] || []).map((row) => (
            <li key={`${member}/${row.operation}/${row.resource}`}>
              <div className="requirement-heading">
                <strong>{member}</strong>
                {editor && (row.effect === "read" ? (
                  <div className="button-row">
                    <button className="button secondary" aria-label={`Edit ${row.operation} on ${row.resource} for ${member}`}
                      onClick={() => editor.edit({ member, group, row })}>Edit</button>
                    <button className="button danger" aria-label={`Remove ${row.operation} on ${row.resource} for ${member}`}
                      onClick={() => editor.remove({ member, group, row })}>Remove</button>
                  </div>
                ) : <small>Only read requirements can be edited here.</small>)}
              </div>
              <dl>
                <div><dt>Operation</dt><dd>{row.operation}</dd></div>
                <div><dt>Resource</dt><dd>{row.resource}</dd></div>
                <div><dt>Expected effect</dt><dd>{row.effect}</dd></div>
                <div><dt>Purpose</dt><dd>{row.purpose}</dd></div>
              </dl>
            </li>
          )));
        return rows.length > 0 && (
          <section key={group} aria-label={title}>
            <h4>{title}</h4>
            <ul>{rows}</ul>
          </section>
        );
      })}
      {editor && members.length > 0 && (
        <div className="requirement-heading requirement-review">
          <p>Review the team to save eligible read-only plans as JSON. Deployment ZIPs cannot resolve these requirements.</p>
          <button className="button primary" disabled={editor.validating} onClick={editor.review}>Review team</button>
        </div>
      )}
    </section>
  );
}
