import React, { useState } from "react";
import { Action, Field } from "./colony-services-fields.jsx";
import { conflictingTrial, deliveryOutcomes, privateAddress, rollbackSelection, studioControls, studioStart } from "./colony-studio.mjs";

function NetworkNotice({ local }) {
  return <p>{local ? "Only this computer can reach the player."
    : "Use a trusted private network only. HTTP is unencrypted. Anyone who obtains the link can play and affect the results."}
    {" "}Keep the player link private.</p>;
}

function StartStudio({ disabled, perform }) {
  const [draft, setDraft] = useState({ local: true, address: "", port: "0", days: "1", releases: "8", sample: "20", lift: "10" });
  const field = key => ({ value: draft[key], onChange: value => setDraft(current => ({ ...current, [key]: value })) });
  const host = draft.local ? "127.0.0.1" : draft.address;
  const command = !draft.local && host === "127.0.0.1" ? null : studioStart({ ...draft, host });
  return <fieldset disabled={disabled}>
    <legend>Automatic publishing</legend>
    <p>Choose how long the colony may publish and how many new games or revisions it may release.
      You review each daily schedule separately.</p>
    <Field label="Player access" value={draft.local ? "local" : "lan"}
      onChange={value => setDraft(current => ({ ...current, local: value === "local" }))}>
      <option value="local">This computer only</option>
      <option value="lan">Trusted private network</option>
    </Field>
    <NetworkNotice local={draft.local} />
    <div className="portable-daily-fields">
      {!draft.local && <Field label="This computer’s private IPv4 address" placeholder="192.168.1.20"
        {...field("address")} maxLength={15} />}
      <Field label="Port (0 for automatic)" type="number" min={0} max={65535} {...field("port")} />
      <Field label="Days (1–31)" type="number" min={1} max={31} {...field("days")} />
      <Field label="Release limit (1–64)" type="number" min={1} max={64} {...field("releases")} />
    </div>
    {Number(draft.days) === 1 && <p>A one-day approval may expire before the next improvement run.
      Daily schedules continue to incur model costs until you remove them or stop the colony.</p>}
    <h4>Compare revisions</h4>
    <p>Each game launch counts as a visit. One replay within two minutes counts toward the replay rate.
      The host compares two versions after both reach the sample size and the replay window closes.</p>
    <div className="portable-daily-fields">
      <Field label="Visits per version (5–10,000)" type="number" min={5} max={10000} {...field("sample")} />
      <Field label="Minimum gain (percentage points)" type="number" min={0.01} max={100} step={0.01} {...field("lift")} />
    </div>
    {!command && <p role="alert">{!draft.local && (!privateAddress(host) || host === "127.0.0.1")
      ? "Use a private address starting with 10., 172.16–31 or 192.168."
      : "Check the limits. Use port 0 or 1024–65535 and a gain of 0.01–100 percentage points."}</p>}
    <Action disabled={disabled || !command} onClick={() => perform(command)}>Review studio access</Action>
  </fieldset>;
}

function Policy({ policy, url }) {
  const expiry = new Date(policy.expires_unix * 1000);
  return <>
    <p>Player address · <code>{url ? new URL(url).host : policy.listen}</code>{!url && policy.listen.endsWith(":0") && " (automatic port)"}</p>
    <NetworkNotice local={policy.listen.startsWith("127.0.0.1:")} />
    <p>Up to <strong>{policy.max_releases} releases</strong> until{" "}
      <time dateTime={expiry.toISOString()}>{expiry.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "long" })}</time>.</p>
    <p>Promote a revision only if its replay rate improves by at least <strong>{policy.min_lift_bps / 100} percentage points</strong>
      {" "}after {policy.sample_per_arm} visits per version and the two-minute replay window.</p>
  </>;
}

function PlayerLink({ url, disabled }) {
  const [message, setMessage] = useState("");
  async function copy() {
    try {
      await navigator.clipboard.writeText(url);
      setMessage("Private link copied.");
    } catch {
      setMessage("Use your browser’s Copy link action on Open private player.");
    }
  }
  return <>
    <div className="portable-export-actions">
      <a className="studio-player" href={url} target="_blank" rel="noopener noreferrer">Open private player</a>
      <Action disabled={disabled} onClick={copy}>Copy private link</Action>
    </div>
    {message && <p role="status">{message}</p>}
  </>;
}

function Metrics({ row }) {
  const rate = row.visits ? (100 * row.replays / row.visits).toFixed(1) + "%" : "No rate yet";
  return <>{row.visits} visits · {row.replays} replays · {rate}</>;
}

function Comparison({ trial }) {
  return <>
    <p>Control · <Metrics row={trial.control} /></p>
    <p>Candidate · <Metrics row={trial.candidate} /></p>
  </>;
}

function Deliveries({ rows }) {
  if (!rows) return <p role="alert">Delivery history unavailable. Refresh the studio to check again.</p>;
  if (!rows.length) return <p>No recent studio deliveries.</p>;
  return <details>
    <summary>Recent deliveries · Latest {rows[0].flow} · {deliveryOutcomes[rows[0].outcome]}</summary>
    <p>Up to 16 scheduled runs, newest first.</p>
    <ul>{rows.map(row => <li key={row.run_id}>
      <strong>{row.flow} · {deliveryOutcomes[row.outcome]}</strong>
      {row.game && <> · <code>{row.game}</code></>}
      {row.outcome === "skipped" && <p>No game qualified for improvement.</p>}
      {row.outcome === "failed" && <p>Check the run and the studio’s release limit, available slots and approval.</p>}
      <p>Run ID · <code>{row.run_id}</code></p>
      {row.content_sha256 && <p>Build SHA-256 · <code>{row.content_sha256}</code></p>}
    </li>)}</ul>
  </details>;
}

function Games({ status, perform, disabled }) {
  const { games, experiments } = status;
  return <>
    <h4>{perform ? "Games" : "Games that will return"} · {games.length} of 64</h4>
    {!!games.length && <ul>{games.map(game => {
      const rollback = rollbackSelection(game);
      return <li key={game.game}>
        <strong>{game.title}</strong> · <code>{game.game}</code>
        <p>Live · <Metrics row={game} /></p>
        {game.trial && <><p><strong>Comparison in progress</strong></p><Comparison trial={game.trial} /></>}
        {perform && <div className="portable-export-actions">
          {rollback && <Action disabled={disabled}
            onClick={() => perform(rollback.command, { restore: rollback.restore, binding: status.policy.binding })}>
            {game.trial ? "Review ending trial" : "Review rollback"}
          </Action>}
          {!game.trial && <Action disabled={disabled}
            onClick={() => perform({ action: "studio_retire", game: game.game, current: game.content_sha256 },
              { binding: status.policy.binding })}>Review game retirement</Action>}
        </div>}
      </li>;
    })}</ul>}
    {!!experiments.length && <details>
      <summary>Recent comparisons · {experiments.length}</summary>
      <ul>{[...experiments].reverse().map((trial, index) => <li key={index}>
        <code>{trial.game}</code> · {deliveryOutcomes[trial.outcome]}
        <Comparison trial={trial} />
      </li>)}</ul>
    </details>}
  </>;
}

function PublishingChange() {
  return <p>Runs already in progress cannot publish games after this change.
    Future schedules continue.</p>;
}

export function StudioReview({ details }) {
  if (details.operation === "studio_stop") return <p>The player link and automatic publishing will stop.
    Saved games, analytics and daily schedules remain. Scheduled model calls can still incur charges.</p>;
  if (details.operation === "studio_retire") return <>
    <p>Remove <code>{details.game}</code> from the player and free one game slot. Aggregate history stays saved.
      Retirement does not restore any of the release budget.</p>
    <PublishingChange />
    <p>Current build · <code>{details.current}</code></p>
  </>;
  if (details.operation === "studio_rollback") return <>
    <p>Restore <code>{details.game}</code> to the version below.</p>
    <PublishingChange />
    <p>Remove · <code>{details.current}</code></p>
    <p>Restore · <code>{details.restore}</code></p>
  </>;
  const conflict = conflictingTrial(details);
  return <>
    {conflict && <p role="alert">An unfinished trial needs its original settings. Cancel and choose {conflict.sample_per_arm} visits per version
      and a minimum gain of {conflict.min_lift_bps / 100} percentage points.</p>}
    <Policy policy={details.policy} />
    <h4>What the colony may publish</h4>
    <p>Automatic publishing applies to existing schedules and any you approve during this period.
      Scheduled model calls may incur charges even after studio approval expires.</p>
    <ul>{details.publications.map(({ member, resource, purpose }, i) =>
      <li key={i}>{member} · build.publish on {resource} for {purpose}</li>)}</ul>
    <h4>Eligible daily schedules</h4>
    {details.schedules.length ? <ul>{details.schedules.map(row => <li key={row.id}>
      {row.flow} · {row.time} {row.timezone} · {row.current ? row.phase : "Outdated"}
    </li>)}</ul> : <p>None yet. Add daily schedules after approval to start automatic work.</p>}
    {!!details.preview.games.length && <p>The host reuses existing analytics and resumes open comparisons.</p>}
    <Games status={details.preview} />
  </>;
}

export function Studio({ studio, status, disabled, perform, hide }) {
  if (!studioControls(studio)) return null;
  return <section className="portable-workflows studio-controls" aria-label="Game studio">
    <h3>Game studio · {studio.active ? "Active" : "Stopped"}</h3>
    {studio.active ? <>
      <div className="portable-export-actions">
        <Action disabled={disabled} onClick={() => perform({ action: "studio_status" })}>
          {status ? "Refresh studio" : "Show player link and metrics"}
        </Action>
        {status && <Action disabled={disabled} onClick={hide}>Hide studio details</Action>}
        <Action disabled={disabled} onClick={() => perform({ action: "studio_stop" })}>Review studio stop</Action>
      </div>
      {status && <>
        <Policy policy={status.policy} url={status.url} />
        <PlayerLink url={status.url} disabled={disabled} />
        <p><strong>{status.releases} of {status.policy.max_releases} releases used</strong></p>
        <Deliveries rows={status.deliveries} />
        <Games status={status} disabled={disabled} perform={perform} />
      </>}
    </> : <StartStudio disabled={disabled} perform={perform} />}
  </section>;
}
