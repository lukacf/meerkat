import React from "react";
import { Button } from "../../../../packages/console-components/src/panel-kit/button";
import { type McpPermission, type McpPreset, permissionGroups, presetLabels, presets } from "../../lib/personal-mcp";

function words(permissions: readonly McpPermission[]) {
  const reads: string[] = [];
  const actions: string[] = [];
  for (const group of permissionGroups) {
    if (permissions.includes(group.read)) reads.push(group.title);
    if ("write" in group && permissions.includes(group.write)) actions.push(group.write === "messages_send" ? "Send messages and stop turns" : group.act);
  }
  return { reads, actions };
}

export function AccessSummary({ permissions }: { permissions: readonly McpPermission[] }) {
  const { reads, actions } = words(permissions);
  return (
    <dl className="mcp-meta">
      {reads.length ? <><dt>Read</dt><dd>{reads.join(", ")}</dd></> : null}
      <dt>Actions</dt><dd>{actions.length ? actions.join(", ") : "None"}</dd>
    </dl>
  );
}

export function ScopeNotes({ permissions }: { permissions: readonly McpPermission[] }) {
  const has = (id: McpPermission) => permissions.includes(id);
  return (
    <>
      {has("approvals_decide") ? <p className="mcp-caution">This client can approve or reject requests as you, answer questions and acknowledge alerts.
        {has("workgraph_read") && " It can confirm goal completion."}
        {has("memory_read") && " It can release or remove quarantined memory."}</p> : null}
      {!has("approvals_read") && (has("approvals_decide") || has("memory_read")) ?
        <p className="mcp-note">Add Read approvals to {has("memory_read")
          ? "see quarantined memories and other requests."
          : "find requests and see the evidence needed to decide them."}</p> : null}
      {has("schedules_write") && !has("messages_send") ?
        <p className="mcp-caution">Add Send and stop to create, edit or resume schedules. This selection allows pausing and deleting them.</p> : null}
      {has("agents_manage") && !has("messages_send") ?
        <p className="mcp-note">Starting a new agent with a message also needs Send and stop.</p> : null}
      {has("agents_manage") && !has("topology_write") ?
        <p className="mcp-note">Connecting agents during creation or editing also needs Change links.</p> : null}
    </>
  );
}

export function Permissions({ preset, permissions, onChange }: {
  preset: McpPreset;
  permissions: readonly McpPermission[];
  onChange: (choice: McpPreset, permissions: readonly McpPermission[]) => void;
}) {
  function check(scope: McpPermission, label: string, name: string) {
    const checked = permissions.includes(scope);
    return (
      <label className="mcp-check">
        <input type="checkbox" checked={checked} aria-label={label === name ? label : label + ", " + name}
          onChange={() => onChange("custom", checked ? permissions.filter(p => p !== scope) : [...permissions, scope])} />
        {label}
      </label>
    );
  }
  return (
    <section className="mcp-stack" aria-label="Permissions">
      <div className="mcp-line">
        <h3>Permissions</h3>
        <span className="mcp-note" aria-live="polite">{permissions.length} selected</span>
      </div>
      <div className="mcp-segment mcp-presets" role="group" aria-label="Permission preset">
        {(Object.keys(presetLabels) as McpPreset[]).map(key =>
          <Button key={key} aria-pressed={preset === key}
            onClick={() => onChange(key, key === "custom" ? permissions : presets[key])}>
            {presetLabels[key]}
          </Button>)}
      </div>
      {preset === "custom" ? (
        <div className="mcp-grid">
          <div className="mcp-grid__head"><span>Area</span><span>Read</span><span>Actions</span></div>
          {permissionGroups.map(group =>
            <div className="mcp-grid__row" key={group.title}>
              <strong>{group.title}</strong>
              {check(group.read, group.see, "Read " + group.title.toLowerCase())}
              {"write" in group ? check(group.write, group.act, group.act) : <span aria-hidden="true">—</span>}
            </div>)}
        </div>
      ) : <AccessSummary permissions={permissions} />}
      <ScopeNotes permissions={permissions} />
      <p className="mcp-note">Your current Console permissions still apply. Tokens can’t change access rules or create other tokens.</p>
    </section>
  );
}
