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
          <p>Review the team to save eligible plans as JSON. Deployment ZIPs cannot resolve these requirements.
            {plan.flows?.length > 0 && " Use plain workflow prompts without double braces. Forge adds the inputs and prior outputs."}</p>
          <button className="button primary" disabled={editor.validating} onClick={editor.review}>Review team</button>
        </div>
      )}
    </section>
  );
}

export function MemberReads({ plan, proposal = false, onDefer, disabled, needsConnection }) {
  const members = Object.entries(plan.requirements || {});
  if (!members.some(([, requirements]) => requirementGroups.some(([group]) =>
    requirements[group]?.some(row => row.effect === "read")))) return null;
  return <section className="portable-reads" aria-label="Requested reads">
    {proposal && <p>Check when each member gets access. Ask the Guide to change the plan if the timing is wrong.</p>}
    {requirementGroups.map(([group, title]) => {
      const rows = members.flatMap(([member, requirements]) =>
        (requirements[group] || []).filter(row => row.effect === "read").map(row => (
          <li key={JSON.stringify([member, row.operation, row.resource])}>
            <strong>{member}</strong> {group === "needs" ? "needs to read" : "may ask to read"} <strong>{row.resource}</strong>
            <small>{row.operation} · {row.purpose}</small>
            {onDefer && group === "needs" && row.role === "service_connector" &&
              <button type="button" className="setup-action" disabled={disabled}
                aria-label={needsConnection ? `Connect guide to change timing for ${row.operation} on ${row.resource} for ${member}`
                  : `Ask Guide to make ${row.operation} on ${row.resource} optional for ${member}`}
                onClick={() => onDefer(member, row)}>
                {needsConnection ? "Connect guide to change timing" : "Ask Guide to make optional"}
              </button>}
          </li>
        )));
      return rows.length > 0 && <div key={group}>
        <h3>{title}</h3>
        {proposal && <p>{group === "needs"
          ? "Once approved, these reads are available from startup without a separate grant."
          : "You can skip these reads. Each configured read needs a separate grant after deployment."}</p>}
        <ul>{rows}</ul>
      </div>;
    })}
  </section>;
}

function BuildPublications({ requests, flows, studioAvailable }) {
  return <section className="portable-publications" aria-label="Build publication requests">
    <h3>Build publication requests</h3>
    <ul>
      {requests.map(row => (
        <li key={JSON.stringify([row.member, row.resource])}>
          <strong>{row.member}</strong> may ask to publish an HTML build for <strong>{row.resource}</strong>
          <small>{row.operation} · {row.effect} · Purpose <strong>{row.purpose}</strong></small>
        </li>
      ))}
    </ul>
    <p>A person must review and approve each exact HTML build on the destination before it can go into the
      local release directory. Chat messages and file downloads cannot publish a build.</p>
    {studioAvailable && <p>For automatic releases to the local game studio, select <strong>Game studio usage</strong>
      {" "}as the producer’s startup read. Its model can see play counts and the selected game’s source.
      After deployment, review studio access and daily schedules separately. During an approved period,
      scheduled prototypes and revisions can go live for players after independent source review without another prompt.</p>}
    {flows?.length > 0 && <p>After a workflow finishes, use <code>/flows</code> to find the producer’s step.
      Check <code>/status RUN_ID STEP_ID</code> for a proposal that another member reviewed.
      Choose its number from <code>/releases</code>.
      Use <code>/publish NUMBER RUN_ID STEP_ID</code> with the producer’s step to inspect the original HTML
      and the other member’s response. You decide whether to save that exact file.</p>}
  </section>;
}

function WorkflowSharing({ plan, localSetup, browser }) {
  if (!plan.flows?.length) return null;
  return <section className="portable-workflows" aria-label="Workflow data sharing">
    <h3>Workflow data sharing</h3>
    <p>{!localSetup && "Saving this file starts no workflow. "}Each step sees everything you enter when starting a run.
      A result can include data the next member cannot read directly.</p>
    {plan.flows.map(flow => {
      const steps = new Map(flow.steps.map(step => [step.id, step]));
      return <div key={flow.id}>
        <h4>{flow.name} <code>{flow.id}</code></h4>
        {flow.description && <p>{flow.description}</p>}
        <ul>
          {flow.steps.map(step => <li key={step.id}>
            <p>For step <code>{step.id}</code>, <strong>{step.agent}</strong> receives all run inputs.</p>
            {step.depends_on?.map(id => {
              const sender = steps.get(id).agent;
              return <p key={id}>{sender === step.agent
                ? <><strong>{sender}</strong> also receives its own full output from step <code>{id}</code>.</>
                : <><strong>{sender}</strong> shares the full output of step <code>{id}</code> with <strong>{step.agent}</strong>.</>}</p>;
            })}
            <details><summary>Step instructions</summary><p>{step.prompt}</p></details>
          </li>)}
        </ul>
        {!browser && <details>
          <summary>Run {flow.name} {localSetup ? "in the terminal" : "on the example host"}</summary>
          <p>After startup, enter <code>/run {flow.id}</code> for one run with empty inputs.
            Use <code>/status RUN_ID</code> with the ID it returns to check the result.</p>
        </details>}
      </div>;
    })}
  </section>;
}

function PublicReadReview() {
  return <p>If the terminal offers <code>public</code>, no sign-in is needed. Verify the HTTPS endpoint
    and read-only operation, then review the tool definition and fixed arguments before approving.</p>;
}

const finderDisclosure = new Map([
  ["model", "Only the model receives them. Web search is off."],
  ["core", "The model receives them and may use the provider’s web search."],
  ["exa", "Connect sends them to Exa for one search, then sends the terms and excerpts to the model."],
]);

function LocalReadSetup({ needs, optional, finder }) {
  const disclosure = finderDisclosure.get(finder);
  return <>
    {needs && <p>For each required read, {disclosure
      ? <>type <code>/find</code> in the terminal for suggestions.</>
      : <>enter a tool name for a fixed excerpt or <code>/http</code> for a live service.</>}
      {" "}Once approved, members can read from their first turn. Their models can see the results.</p>}
    {optional && <p>After startup, use <code>/reads</code> to list optional reads. {disclosure
      ? <>Type <code>/connect N</code> with the number shown for a missing read.</>
      : <>Use <code>/prepare-read NEW_FILE</code> to set up a missing read.</>}
      {" "}Optional reads stay off until you grant access separately.</p>}
    {disclosure && <p>Confirm only public terms in the terminal. {disclosure}</p>}
    <PublicReadReview />
  </>;
}

export function PortableTeamReview({ plan, validation, localSetup = false, localFinder, browser = false, studioAvailable = false, children }) {
  const team = React.useMemo(() => JSON.parse(validation.portable_team), [validation.portable_team]);
  const { project } = team.requirements;
  const requests = (team.requirements.may_request ?? []).filter(row => row.effect === "write");
  const publications = requests.filter(row => row.operation === "build.publish");
  const writes = requests.filter(row => row.operation !== "build.publish");
  const requirements = Object.values(plan.requirements || {});
  const needs = requirements.some(entry => entry.needs?.some(row => row.effect === "read"));
  const optional = requirements.some(entry => entry.may_request?.some(row => row.effect === "read"));
  return (
    <section aria-label="Portable team definition" className="portable-team-review">
      {localSetup ? <>
        {browser ? <p>Review the members and their instructions before starting this team on your computer.
          Custom applications are separate.</p> : <p>You can run this team on your computer. Custom apps are separate.
          Check the full instructions here or in the terminal before approving startup.</p>}
        <ul aria-label="Colony members" className="local-colony-members">
          {team.roster.map(member => <li key={member.identity}>
            <strong>{member.display_name || member.identity}</strong>
            {member.identity === team.entrypoint && <span> · Start here</span>}
            <code>{member.identity}</code>
            {member.labels?.role && <p>{member.labels.role}</p>}
          </li>)}
        </ul>
        {browser && <>
          {team.edges?.length > 0 && <details>
            <summary>Who can message whom</summary>
            <ul>{team.edges.map(({ a, b }) => <li key={JSON.stringify([a, b])}>{a} ↔ {b}</li>)}</ul>
          </details>}
          <details>
            <summary>Member instructions and model settings</summary>
            <pre>{team.definition_toml}</pre>
          </details>
        </>}
        {!browser && (needs || optional) && <LocalReadSetup needs={needs} optional={optional} finder={localFinder} />}
      </> : <>
        <div className="subheading">
          <h2>{writes.length ? "Team with reviewed service writes" : publications.length ? "Read-only team with publication requests" : "Read-only team definition"}</h2>
        </div>
        <p>Check what each member needs and what they share. The JSON contains no installer and grants no access.</p>
      </>}
      {(needs || optional) && <MemberReads plan={plan} />}
      {writes.length > 0 && <section className="portable-workflows" aria-label="Service write requests">
        <h3>Service write requests</h3>
        <ul>{writes.map(row => <li key={JSON.stringify([row.member, row.operation, row.resource])}>
          <strong>{row.member}</strong> may propose <code>{row.operation}</code> on <strong>{row.resource}</strong>
          {" for "}{row.purpose}.
        </li>)}</ul>
        <p>Members can propose changes in workflow results. They receive no write tool. After deployment,
          set up the service in Forge and review the destination and exact arguments for each change.
          Each approval permits one call. Schedules cannot approve calls.</p>
      </section>}
      {publications.length > 0 && <BuildPublications requests={publications} flows={browser ? null : plan.flows}
        studioAvailable={browser && studioAvailable} />}
      <WorkflowSharing plan={plan} localSetup={localSetup} browser={browser} />
      {!localSetup && requirements.length > 0 && (
        <details>
          <summary>Prepare the destination host</summary>
          <p>Give the operator the reviewed team file. Keep account settings and data on the destination.</p>
          {needs && (
            <p>Configure every startup read before launch. Check exactly what each member can read.
              These tools are available from the first turn without a separate operator grant.
              In the Connect example host, run <code>--check --draft-startup NEW_FILE</code>.
              For each read, enter a tool name and a fixed excerpt, or type <code>/http</code> to
              choose a live service. Review the destination file. For services that require an account,
              sign in on that host with <code>--startup-login SERVER</code>. The model can see the
              data its member reads. Fixed excerpts never refresh.</p>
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
          {(needs || optional) && <PublicReadReview />}
        </details>
      )}
      <details>
        <summary>Inspect {plan.project.slug}.team.json</summary>
        {localSetup && <p>{browser ? "Team SHA-256" : "Check the SHA-256 shown in the terminal against this value."}
          <code className="portable-team-pin">{validation.portable_team_sha256}</code></p>}
        <pre style={{ maxHeight: "24rem", overflow: "auto", whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{validation.portable_team}</pre>
      </details>
      {!localSetup && <>
        <p>A person must review the complete file before deployment. Keep this SHA-256 separately to verify the file on the host.</p>
        <code className="portable-team-pin">{validation.portable_team_sha256}</code>
      </>}
      {children}
      {!localSetup && <>
        <p>After reviewing and saving the file, run <code>meerkat-colony open FILE</code> on a trusted destination
          with the colony host built from source. See “Start a local colony from source” in the Forge README.
          Replace <code>FILE</code> with the saved path. Paste the line below
          at the operator prompt.{publications.length > 0 && " Opening the team grants no permission to publish."}</p>
        <label className="portable-team-handoff">
          Project and SHA-256
          <input type="text" readOnly spellCheck={false} value={`${project} ${validation.portable_team_sha256}`}
            onFocus={event => event.currentTarget.select()} onClick={event => event.currentTarget.select()} />
        </label>
      </>}
      {!browser && plan.flows?.length > 0 && <details>
        <summary>Run once or every day</summary>
        <p>At the destination operator prompt, use <code>/flows</code> to check the steps.
          Choose a workflow and replace the example time and time zone before confirming a daily run.</p>
        {plan.flows.map(flow => <p key={flow.id}>
          <strong>{flow.name}</strong><br />
          <code>/run {flow.id}</code><br />
          <code>/daily 09:00 UTC {flow.id}</code>
        </p>)}
        <p>Keep the operator running. Late starts may be skipped and runs can overlap.
          Check <code>/schedules</code> or stop future runs with <code>/unschedule ID</code>.
          {publications.length > 0 && " A scheduled run cannot approve a release."}</p>
      </details>}
    </section>
  );
}
