import React, { useState } from "react";
import { artifactIsCurrent } from "./artifact-current.mjs";
import { deploymentCanPrepare, deploymentInstalledSourceKind } from "./deployment-panel.mjs";
import { copyInstalledUseTask } from "./deployment-use.mjs";
import { captureGuideSelection } from "./guide-selection.mjs";
import { identities, PLANNING_LIMITS } from "./state.mjs";

// Installed use verifies the package and destination. The ordinary status receipt
// can omit source_verified and, for applications, the digest. Bind both host
// observations to this Guide before borrowing any saved design details.
export function ScheduledFlow({ state, receipt, metadata, use, build, blocked, selectionScope, selectionToken }) {
  if (blocked || !use?.consoleUrl || state.status !== "ready" || state.proposal || state.question ||
      state.operation?.status === "running" || state.service_preparation ||
      !artifactIsCurrent(receipt, state) || !artifactIsCurrent(metadata, state) ||
      receipt.source_verified === false || metadata.scope !== "verified-installed-source") return null;

  // Require the exact installed URL, including a non-privileged port. Never
  // attach a draft to a normalized alias, existing fragment or query string.
  const port = /^http:\/\/127\.0\.0\.1:([1-9]\d{3,4})\/console$/.exec(use.consoleUrl)?.[1];
  if (!port || Number(port) < 1024 || Number(port) > 65535 ||
      receipt.console_url !== use.consoleUrl || metadata.console_url !== use.consoleUrl) return null;

  const kind = deploymentInstalledSourceKind(receipt, state.id);
  if (!kind || !deploymentCanPrepare(build, state, kind)) return null;
  if (kind === "application" && (state.readiness?.context_ready !== true ||
      state.readiness.decision_blockers?.length !== 0 || build.build_id !== receipt.build_id ||
      build.source_digest !== metadata.source_digest || build.source_verified !== true ||
      use.interfaces.status !== "none")) return null;
  const plan = state.blueprint;
  const mob = plan?.project?.slug;
  if (typeof mob !== "string" || !/^[a-z][a-z0-9-]{1,39}$/.test(mob) ||
      plan.topology?.entrypoint !== use.entrypoint.identity || !Array.isArray(plan.flows) ||
      !Array.isArray(plan.agent_classes) || !plan.agent_classes.every(agent =>
        Number.isInteger(agent?.instances) && agent.instances >= 0 &&
        agent.instances <= PLANNING_LIMITS.maxInstancesPerClass)) return null;

  const roster = identities(plan);
  const names = new Map(roster.map(member => [member.id, member.name]));
  const eligible = new Set(plan.agent_classes.filter(agent =>
    agent.tools?.schedule === true && agent.tools.read_only !== true).map(agent => agent.id));
  const members = roster.filter(member => eligible.has(member.classId) && typeof member.name === "string" &&
    /^[a-z][a-z0-9_-]{0,39}:([a-z][a-z0-9_-]{0,19}|[1-9][0-9]*)$/.test(member.id));
  const flows = plan.flows.filter(flow => typeof flow?.id === "string" && /^[a-z][a-z0-9_-]{0,39}$/.test(flow.id) &&
    typeof flow.name === "string" && Array.isArray(flow.steps) && flow.steps.length &&
    flow.steps.every(step => typeof names.get(step?.agent) === "string"));
  if (!members.length || !flows.length || !names.has(use.entrypoint.identity)) return null;
  return <FlowRequest key={JSON.stringify([state.id, state.version, receipt.deployment_id,
    metadata.source_digest, receipt.package_sha256, use.consoleUrl])} mob={mob} members={members}
    consoleUrl={use.consoleUrl} names={names} flows={flows}
    capture={() => captureGuideSelection(selectionScope, state, selectionToken)} />;
}

const cadences = ["Every day", "Monday to Friday", "Every Monday", "Every Tuesday",
  "Every Wednesday", "Every Thursday", "Every Friday", "Every Saturday", "Every Sunday"];

function FlowRequest({ mob, members, names, flows, consoleUrl, capture }) {
  const [flowId, setFlow] = useState(flows[0].id);
  const [memberId, setMember] = useState(members[0].id);
  const [cadence, setCadence] = useState(cadences[0]);
  const [time, setTime] = useState("");
  const [zones] = useState(() => [...new Set([Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC",
    "UTC", ...(Intl.supportedValuesOf?.("timeZone") ?? [])])]);
  const [zone, setZone] = useState(zones[0]);
  const flow = flows.find(item => item.id === flowId);
  const member = members.find(item => item.id === memberId);
  if (!flow || !member) return null;
  const valid = cadences.includes(cadence) && zones.includes(zone) &&
    /^([01]\d|2[0-3]):[0-5]\d$/.test(time);
  return <details className="deployment-use-job-help deployment-use-schedule">
    <summary>Schedule a recurring workflow</summary>
    <p className="deployment-use-help">Choose a workflow, a member with scheduling tools and a time. You’ll review the request before sending it in Console.</p>
    <div className="deployment-use-schedule-options">
      <label>Workflow<select value={flow.id} onChange={event => setFlow(event.target.value)}>
        {flows.map(item => <option key={item.id} value={item.id}>{item.name} ({item.id})</option>)}
      </select></label>
      <label>Send to<select value={member.id} onChange={event => setMember(event.target.value)}>
        {members.map(item => <option key={item.id} value={item.id}>{item.name} ({item.id})</option>)}
      </select></label>
    </div>
    <p className="deployment-use-help">{typeof flow.description === "string" && flow.description}{" "}
      This workflow uses {[...new Set(flow.steps.map(step => step.agent))].map(id => names.get(id)).join(", ")}.</p>
    <div className="deployment-use-schedule-options">
      <label>Repeat<select value={cadence} onChange={event => setCadence(event.target.value)}>
        {cadences.map(value => <option key={value}>{value}</option>)}
      </select></label>
      <label>Start time<input type="time" value={time} onChange={event => setTime(event.target.value)} /></label>
      <label>Time zone<select value={zone} onChange={event => setZone(event.target.value)}>
        {zones.map(value => <option key={value}>{value}</option>)}
      </select></label>
    </div>
    {valid && <ReviewRequest key={JSON.stringify([flow.id, member.id, cadence, time, zone])}
      mob={mob} flow={flow.id} member={member} cadence={cadence} time={time} zone={zone}
      consoleUrl={consoleUrl} capture={capture} />}
  </details>;
}

function ReviewRequest({ mob, flow, member, cadence, time, zone, consoleUrl, capture }) {
  const [confirmed, setConfirmed] = useState(false);
  const [status, setStatus] = useState("");
  const timing = `${cadence} at ${time} (${zone})`;
  const draftUrl = consoleUrl + "#meerkat-schedule=" + encodeURIComponent(JSON.stringify({
    version: 1, mob, member: member.id, flow, cadence, time, zone,
  }));
  function guardReview(event) {
    if (!capture()) event.preventDefault();
  }
  const request = `As ${member.id}, schedule the installed flow ${flow} in mob ${mob}. ${timing}, starting with the next occurrence. ` +
    "Skip overlaps, catch up only within five minutes and mark a missing target as misfired. " +
    "Check the flow and ask me for any missing inputs before scheduling. Keep existing approval requirements. " +
    "Use the native scheduler. Check existing schedules and their owners first. If one matches, report it without creating another. " +
    "If there is a conflict or an uncertain result, stop and check with me. " +
    "Read back the schedule ID, owner, target, timing, policies and next run. Report workflow results separately.";
  async function copy() {
    const current = capture();
    if (!current || !confirmed || status === "copying") return;
    setStatus("copying");
    const result = await copyInstalledUseTask(request, value => globalThis.navigator.clipboard.writeText(value),
      () => request, current, true);
    if (result && current()) setStatus(result);
  }
  return <>
    <label className="deployment-use-acknowledgement">
      <input type="checkbox" checked={confirmed} disabled={status === "copying"}
        onChange={event => { setConfirmed(event.target.checked); setStatus(""); }} />
      <span>I confirm this timing for <strong>{flow}</strong>. {timing}. Skip overlapping runs and catch up only within five minutes. Mark a missing workflow as missed. Each run may incur model costs.</span>
    </label>
    {confirmed && <>
      <a className="setup-action primary" href={draftUrl} target="_blank" rel="noopener noreferrer"
        onClick={guardReview} onAuxClick={guardReview} onContextMenu={guardReview}>Review in Console</a>
      <p className="deployment-use-help">Review the request for <strong>{member.name}</strong> in a new tab. If asked to sign in, do so and reopen this link. Choose <strong>Edit in chat</strong> to open an unsent draft, then choose Send in Console when ready. Check the saved schedule and the first result separately.</p>
      <label className="deployment-use-field">Request for {member.name} ({member.id})
        <textarea readOnly rows={6} value={request} onFocus={event => event.target.select()} />
      </label>
      <div className="deployment-use-copy">
        <button className="setup-action" type="button" disabled={status === "copying"} onClick={copy}>
          {status === "copying" ? "Copying…" : "Copy schedule request"}</button>
        {status && status !== "copying" && <span role="status">{status === "copied" ? "Request copied." : "Select the request and copy it manually."}</span>}
      </div>
      <p className="deployment-use-help">If your Console doesn’t open the draft, copy the request and select <strong>{member.name}</strong> (<code>{member.id}</code>) in Console. Paste, review and send.</p>
    </>}
  </>;
}
