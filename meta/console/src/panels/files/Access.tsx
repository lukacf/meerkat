import React from "react";
import { Button } from "../../../../packages/console-components/src/panel-kit";
import { FileFailure, fileMessage, type FileGrant, type FileVersion, type Share } from "../../lib/files";
import type { ConsoleAgent } from "../../types";
import { ConfirmAction } from "../ConfirmAction";
import type { Api } from "./use-files";

export function identity(person: FileGrant["grantee"]) {
  return `${person.id} · ${person.kind.replaceAll("_", " ")} · ${person.qualification.trust_domain_id}`;
}

const rightNames = { read: "Read", derive: "Derive", reshare: "Reshare", deliver: "Deliver externally" };
export const permissions = (rights: FileGrant["rights"]) => rights.map(right => rightNames[right]).join(", ");

export type Team = { agents: ConsoleAgent[]; launchMob?: string | null };
export type Change = (operation: (signal: AbortSignal) => Promise<unknown>, receipt: string, deleted?: boolean) => void;

export type Recipient = { member: string; principal: FileGrant["grantee"] };

export function MemberPicker({ api, agents, launchMob, label, onChange }: Team & {
  api: Api; label: string; onChange: (recipient: Recipient | undefined) => void;
}) {
  const [member, setMember] = React.useState("");
  const [error, setError] = React.useState("");
  const [recipient, setRecipient] = React.useState<FileGrant["grantee"]>();
  const eligible = agents.filter(agent => agent.identity && agent.affordances?.can_send_message !== false &&
    (!agent.mob_id || agent.mob_id === launchMob));
  const current = eligible.some(agent => agent.identity === member) ? member : "";
  React.useEffect(() => {
    // A change can arrive between commit and the first passive effect.
    // Only clear a selection that has actually become ineligible.
    if (!member) return;
    if (!current) {
      onChange(undefined);
      setMember(value => value === member ? "" : value);
      return;
    }
    const request = new AbortController();
    api.member(current, request.signal).then(({ principal }) => {
      if (!request.signal.aborted) {
        onChange({ member: current, principal });
        setRecipient(principal);
      }
    }).catch(error => {
      if (request.signal.aborted) return;
      setError(error instanceof FileFailure && (error.httpStatus === 404 || error.httpStatus === 403)
        ? "Choose a current team member you can message."
        : fileMessage(error));
    });
    return () => request.abort();
  }, [api, current, member, onChange]);

  return <>
    <label>{label}
      <select required value={current} onChange={event => {
        setMember(event.target.value);
        onChange(undefined);
        setRecipient(undefined);
        setError("");
      }}>
        <option value="">Choose a member</option>
        {eligible.map(agent =>
          <option key={agent.identity} value={agent.identity}>{agent.label} · {agent.identity}</option>)}
      </select>
    </label>
    {current && !error && <div role="status">{recipient ? identity(recipient) : "Checking recipient…"}</div>}
    {error && <div role="alert">{error}</div>}
  </>;
}

function ShareForm({ api, item, agents, launchMob, change }: Team & { api: Api; item: FileVersion; change: Change }) {
  const help = React.useId();
  const [selected, select] = React.useState<Recipient>();
  const [rights, setRights] = React.useState<FileGrant["rights"]>([]);
  const [expiry, setExpiry] = React.useState("");
  const expires_at_ms = new Date(expiry).getTime();
  const allowed = selected && rights.length > 0 && rights.every(right => item.rights.includes(right));

  function share(event: React.FormEvent) {
    event.preventDefault();
    if (!allowed || !(expires_at_ms > Date.now())) return;
    const terms: Share = { grantee: selected.principal, rights, expires_at_ms };
    change(signal => api.share(item.file, terms, signal), "Version shared.");
  }
  return (
    <details className="files-share">
      <summary>Share this version</summary>
      <form onSubmit={share}>
        <MemberPicker api={api} agents={agents} launchMob={launchMob} label="Team member" onChange={select} />
        <fieldset aria-describedby={help}>
          <legend>Permissions</legend>
          {item.rights.map(right => (
            <label key={right}>
              <input type="checkbox" checked={rights.includes(right)} onChange={event => {
                setRights(event.target.checked ? [...rights, right] : rights.filter(r => r !== right));
              }} />
              {rightNames[right]}
            </label>
          ))}
        </fieldset>
        <div id={help}>
          <small>Read lets the agent open this version. Derive lets it create a result from a version it can read.</small>
          <small>Reshare lets the agent grant access to others. Deliver externally allows delivery to authorized recipients.</small>
          <small>Returning a result to the owner of its single source also requires Reshare and Deliver externally. Both permissions apply to this version too.</small>
        </div>
        <label>Expires at (local time)
          <input type="datetime-local" required value={expiry} onChange={event => setExpiry(event.target.value)} />
        </label>
        {expiry && !(expires_at_ms > Date.now()) && <p role="alert">Choose a future time.</p>}
        <Button type="submit" variant="primary" disabled={!allowed || !(expires_at_ms > Date.now())}>
          Share version {item.file.revision}
        </Button>
      </form>
    </details>
  );
}

export function Access({ api, item, grants, writable, change, ...team }: Team & {
  api: Api; item: FileVersion; grants?: FileGrant[]; writable: boolean; change: Change;
}) {
  const [confirm, setConfirm] = React.useState<string>();
  const selected = grants?.find(grant => grant.grant_id === confirm);
  return (
    <section>
      <h4>Access</h4>
      <p>Your permissions · {permissions(item.rights) || "None"}</p>
      {item.access_expires_at_ms != null && <p>Access expires {new Date(item.access_expires_at_ms).toLocaleString()}</p>}
      {grants?.length === 0 && <p>No active shares.</p>}
      {grants?.map(grant => (
        <div className="files-grant" key={grant.grant_id}>
          <div>
            <strong>{identity(grant.grantee)}</strong>
            <small>{permissions(grant.rights)}</small>
            {grant.scoped_order_id
              ? <small>Temporary access requires active, accepted work on order {grant.scoped_order_id}.
                  {" "}Ends by {new Date(grant.expires_at_ms).toLocaleString()}.</small>
              : <small>Direct share · Until {new Date(grant.expires_at_ms).toLocaleString()}</small>}
          </div>
          {writable && <Button size="sm" onClick={() => setConfirm(grant.grant_id)}>Revoke</Button>}
        </div>
      ))}
      {writable && selected && <ConfirmAction title="Revoke access" testId="files-revoke"
        description={`Withdraw this share of version ${item.file.revision} from ${identity(selected.grantee)}? Copies already delivered cannot be recalled.`}
        onCancel={() => setConfirm(undefined)} onConfirm={() => {
          setConfirm(undefined);
          change(signal => api.revoke(item.file, selected.grant_id, signal), "Share revoked.");
        }} />}
      {writable && item.rights.includes("reshare") && <ShareForm api={api} item={item} change={change} {...team} />}
    </section>
  );
}
