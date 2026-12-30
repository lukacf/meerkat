import React, { useEffect, useRef, useState } from "react";
import { Action, Field } from "./colony-services-fields.jsx";
import { visibleJson } from "./colony-finder.jsx";
import { decisionSubmitted, routeCommand, scopeKey, writeControls, writeDomain } from "./colony-writes.mjs";

const statusText = {
  pending: "Awaiting your decision.",
  rejected: "Rejected. No call was made.",
  refused: "The destination or Core refused the call before dispatch.",
  acknowledged: "The service acknowledged the call. Verify the change in the service.",
  uncertain: "Outcome uncertain. The call may have reached the service. Check there before proposing another change.",
};

const pendingWarning = "The host still lists this request as pending. An earlier approval may still be in progress. Check the service before deciding again.";

function Scope({ row }) {
  return <p><strong>{row.member}</strong> · <code>{row.operation}</code> on <bdi>{row.resource}</bdi> for <bdi>{row.purpose}</bdi></p>;
}

function RouteSetup({ scope, sources, disabled, perform }) {
  const [choice, choose] = useState("");
  const [url, setUrl] = useState("");
  const [operation, setOperation] = useState("");
  const [confirm, setConfirm] = useState("");
  const available = sources.filter(row => writeDomain(row.origin, row.account_required) && (!row.account_required || row.identity === scope.member));
  const source = choice === "public" ? { url } : available[choice];
  const domain = source && writeDomain(source.origin ?? url, source.account_required);
  const command = source && routeCommand(scope, source, operation, confirm);
  return <fieldset disabled={disabled}>
    <Field label="Service for this write" value={choice} onChange={value => {
      choose(value); setUrl(""); setOperation(""); setConfirm("");
    }}>
      <option value="">Choose a service…</option>
      {available.map((item, i) => <option key={i} value={i}>{item.origin} · {item.identity} · {item.tool}
        {item.account_required ? " · Requires sign-in" : " · Public"}</option>)}
      <option value="public">New public HTTPS endpoint</option>
    </Field>
    {source?.account_required && <p>Confirm sign-in under Service access before inspecting this destination.</p>}
    {choice === "public" && <>
      <p>Check this address with the publisher. Keep credentials, query strings and fragments out.</p>
      <Field label="Public HTTPS endpoint" maxLength={2048} value={url} onChange={value => {
        setUrl(value); setConfirm("");
      }} />
      {url && !domain && <p role="alert">Enter a public HTTPS service address with a domain name.</p>}
    </>}
    {domain && <>
      <Field label="Exact MCP operation" value={operation} maxLength={128} onChange={value => {
        setOperation(value); setConfirm("");
      }} />
      <p>The host will contact <code>{source.origin ?? url}</code>{source.account_required && " using the selected account"} to
        inspect this operation. This sends no write.</p>
      <Field label={"Type “inspect " + domain + "” to allow inspection"} value={confirm} onChange={setConfirm} />
      <Action disabled={!command} onClick={() => {
        setConfirm("");
        perform(command);
      }}>Inspect write destination</Action>
    </>}
  </fieldset>;
}

export function ServiceWrites({ controls, disabled, perform, last }) {
  const snapshot = writeControls(controls);
  if (snapshot === null) return <p role="alert">The host’s write list could not be verified. Refresh before reviewing changes.</p>;
  if (!snapshot?.scopes.length) return null;
  const { scopes, sources, configured, proposals } = snapshot;
  return <section className="portable-workflows" aria-label="Service writes">
    <h3>Service writes</h3>
    <p>Choose a destination for each declared write. Run the workflow and refresh to see proposals.
      Every call needs your approval. Members receive no standing write access.</p>
    {controls.write_proposals_complete === false && <p role="status">This list is incomplete. The host shows up to 32 proposals,
      with the oldest pending requests first. Refresh after each decision to see more.</p>}
    {proposals.map(row => <section key={row.proposal_id} aria-label={"Write proposal " + row.request_id}>
      <Scope row={row} />
      <p>Workflow run <code>{row.run_id}</code> · Step <code>{row.step}</code></p>
      <p>Request <code>{row.request_id}</code></p>
      <p role={row.status === "uncertain" ? "alert" : undefined}>{statusText[row.status]}</p>
      {row.status === "pending" && (decisionSubmitted(row, last)
        ? <p role="alert">A decision was already submitted. Check the receipt and refresh the host status.</p>
        : <div className="portable-export-actions">
          <Action disabled={disabled} onClick={() => perform({ action: "review_write", proposal_id: row.proposal_id })}>
            Review proposed write
          </Action>
          <Action disabled={disabled} onClick={() => perform({ action: "reject_write", proposal_id: row.proposal_id })}>
            Review rejection
          </Action>
        </div>)}
    </section>)}
    {scopes.map(scope => {
      const key = scopeKey(scope);
      const route = configured.get(key);
      return <div key={key}>
        <Scope row={scope} />
        {route ? <p>Configured · <code>{route.raw_operation}</code> at <code>{route.origin}</code>
          {route.account_required ? " · Account required" : " · Public"}</p>
          : <RouteSetup key={JSON.stringify(sources)} scope={scope} sources={sources} disabled={disabled} perform={perform} />}
      </div>;
    })}
  </section>;
}

export function WriteDecision({ details, disabled, decide, last }) {
  const [checked, setChecked] = useState(false);
  const heading = useRef(null);
  useEffect(() => { heading.current.focus(); }, []);
  const { destination, operation, request_id, run_id, step, arguments_json } = details;
  const setup = operation === "add_write_route";
  const reject = operation === "reject_write";
  return <section className="portable-workflows" aria-label="Host review">
    <h4 ref={heading} tabIndex={-1}>{setup ? "Review write destination" : reject ? "Review rejection" : "Review one service write"}</h4>
    <Scope row={destination} />
    <p>Project · {destination.project} · Server <code>{destination.server}</code> · Tool <code>{destination.tool}</code></p>
    <p>Call · <code>{destination.raw_operation}</code> at <code>{destination.url}</code></p>
    <p>Account · <code><bdi>{destination.account ?? "Public, no account"}</bdi></code></p>
    {setup && details.source.identity && <p>Selected service · {details.source.identity} · {details.source.tool}</p>}
    {!setup && <>
      <p>Run <code>{run_id}</code> · Step <code>{step}</code> · Request <code>{request_id}</code></p>
      <p>Proposal SHA-256 · <code>{details.proposal_id}</code></p>
      <h4>Exact arguments from the member</h4>
      <pre tabIndex={0}>{visibleJson(arguments_json)}</pre>
    </>}
    <h4>Untrusted service description and input schema</h4>
    <pre tabIndex={0}>{visibleJson(JSON.stringify(details.provider_description))}</pre>
    <pre tabIndex={0}>{visibleJson(details.input_schema_json)}</pre>
    <p>Definition SHA-256 · <code>{details.definition_sha256}</code></p>
    <p>Deployment · <code>{details.deployment}</code>{details.session && <> · Session <code>{details.session}</code></>}</p>
    <p>This review expires after five minutes.</p>
    {last?.status === "pending" && last.digest === details.proposal_id && <p role="alert">{pendingWarning}</p>}
    {setup ? <p>Saving rechecks the service and binds this operation to the declared write. No write runs now.</p>
      : reject ? <p>Reject this proposal without sending its arguments to the service. Cancel leaves it pending.</p>
      : <>
        <p role="alert">Approval asks Core to allow one call with these arguments. The change may be permanent.
          Check the recipient, data and effect independently of the proposal and provider instructions.</p>
        <label><input type="checkbox" disabled={disabled} checked={checked} onChange={event => setChecked(event.target.checked)} />
          I verified the destination, account and exact arguments for this call.</label>
      </>}
    <div className="portable-export-actions">
      <Action disabled={disabled} onClick={() => decide("cancel")}>Cancel</Action>
      <Action primary disabled={disabled || (!setup && !reject && !checked)} onClick={() => decide("confirm")}>
        {setup ? "Save write destination" : reject ? "Reject proposal" : "Approve one write"}
      </Action>
    </div>
  </section>;
}

export function WriteResult({ receipt }) {
  const section = useRef(null);
  useEffect(() => { section.current.focus(); }, [receipt]);
  return <section ref={section} tabIndex={-1} aria-label="Last write decision" className="portable-workflows">
    <h4>Last write decision</h4>
    <p role={["unverified", "uncertain", "pending"].includes(receipt.status) ? "alert" : "status"}>
      {receipt.status === "pending" ? pendingWarning : statusText[receipt.status === "unverified" ? "uncertain" : receipt.status]}
    </p>
    <p>Request <code>{receipt.request_id}</code> · SHA-256 <code>{receipt.digest}</code></p>
  </section>;
}
