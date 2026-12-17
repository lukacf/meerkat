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
          <p>Review the team to save eligible read-only plans as JSON. Deployment ZIPs cannot resolve these requirements.
            {plan.flows?.length > 0 && " Use plain workflow prompts without double braces. Forge adds the inputs and prior outputs."}</p>
          <button className="button primary" disabled={editor.validating} onClick={editor.review}>Review team</button>
        </div>
      )}
    </section>
  );
}

function WorkflowSharing({ plan }) {
  if (!plan.flows?.length) return null;
  return <section className="portable-workflows" aria-label="Workflow data sharing">
    <h3>Workflow data sharing</h3>
    <p>Saving this file starts no workflow. Activation parameters are the inputs supplied when someone
      starts a workflow. Step outputs can reveal information another member cannot read directly.</p>
    {plan.flows.map(flow => {
      const steps = new Map(flow.steps.map(step => [step.id, step]));
      return <div key={flow.id}>
        <h4>{flow.name} <code>{flow.id}</code></h4>
        {flow.description && <p>{flow.description}</p>}
        <ul>
          {flow.steps.map(step => <li key={step.id}>
            <p>For step <code>{step.id}</code>, <strong>{step.agent}</strong> receives all activation parameters.</p>
            {step.depends_on?.map(id => {
              const sender = steps.get(id).agent;
              return <p key={id}>{sender === step.agent
                ? <><strong>{sender}</strong> also receives its own full output from step <code>{id}</code>.</>
                : <><strong>{sender}</strong> shares the full output of step <code>{id}</code> with <strong>{step.agent}</strong>.</>}</p>;
            })}
            <details><summary>Step instructions</summary><p>{step.prompt}</p></details>
          </li>)}
        </ul>
      </div>;
    })}
  </section>;
}

export function PortableTeamReview({ plan, validation, children }) {
  const requirements = Object.values(plan.requirements || {});
  const needs = requirements.some(row => row.needs?.length);
  const optional = requirements.some(row => row.may_request?.length);
  return (
    <section aria-label="Portable team definition" className="portable-team-review">
      <div className="subheading">
        <h2>Read-only team definition</h2>
      </div>
      <p>Take this team to a compatible host. The JSON contains no installer and grants no access.</p>
      <p>A person must review the complete file before deployment. Record the approved digest separately
        and verify the received file against it.</p>
      <p>SHA-256 <code style={{ overflowWrap: "anywhere" }}>{validation.portable_team_sha256}</code></p>
      <WorkflowSharing plan={plan} />
      {requirements.length > 0 && (
        <details>
          <summary>Prepare the destination host</summary>
          <p>Give the operator the reviewed team file. Keep account settings and data on the destination.</p>
          {needs && (
            <p>Configure every startup read before launch. Check exactly what each member can read.
              These tools are available from the first turn without a separate operator grant.</p>
          )}
          {optional && (
            <>
              <p>The Connect operator can start the team with optional reads still missing.
                In a read-only Meta team, a member asks for an optional read in a reply.
                Match the member, operation, resource and purpose before granting access.
                Saying “approved” in chat leaves the tool closed.</p>
              <p>At the local operator prompt, use <code>/reads</code> to check the current tools.
                For a missing read, use <code>/prepare-read NEW_FILE</code> and review the target.
                Applying the file briefly restarts the idle team. Keep the file and digest for restarts.
                Check <code>/reads</code> again before granting access separately.</p>
            </>
          )}
        </details>
      )}
      <details>
        <summary>Inspect {plan.project.slug}.team.json</summary>
        <pre style={{ maxHeight: "24rem", overflow: "auto", whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{validation.portable_team}</pre>
      </details>
      {children}
    </section>
  );
}
