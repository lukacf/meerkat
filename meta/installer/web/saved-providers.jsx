import React, { useRef, useState } from "react";
import { providerNames, savedProviders } from "./colony-session.mjs";

export function SavedProviders({ deployments }) {
  const [rows, setRows] = useState(null);
  const [review, setReview] = useState(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const pending = useRef(false);
  async function update(remove) {
    if (pending.current) return;
    pending.current = true;
    setBusy(true);
    setMessage("");
    try {
      const saved = await savedProviders(remove);
      setRows(saved);
      if (remove) setMessage(`Removed the saved ${providerNames[remove.provider]} key for this team.`);
    } catch (failure) {
      setRows(null);
      setMessage(failure.status === 403 ? "Reopen Forge from your local launcher to manage saved keys."
        : remove ? "Removal was not confirmed. Check saved keys again before trying to remove one."
          : "Could not check saved keys. Please try again.");
    } finally {
      pending.current = false;
      setBusy(false);
      setReview(null);
    }
  }

  return <section className="my-deployment-card">
    <h2>Saved model keys</h2>
    <p>Manage keys saved on this computer for colony designs, including earlier versions and teams you never deployed.</p>
    <div className="deployment-actions">
      <button type="button" className="setup-action" disabled={busy} onClick={() => update()}>
        {rows ? "Refresh saved keys" : "Check saved keys"}
      </button>
    </div>
    {busy && <p role="status">{review ? "Removing key…" : "Checking saved keys…"}</p>}
    {message && <p role={rows ? "status" : "alert"}>{message}</p>}
    {rows?.length === 0 && <p>No saved colony keys.</p>}
    {rows?.length > 0 && <ul>{rows.map(row => {
      const team = deployments.find(setup => setup.entries.some(entry => entry.colony?.sha256 === row.sha256));
      const name = providerNames[row.provider];
      return <li key={row.revision}>
        <strong>{name}{team && ` · ${team.name}`}</strong>
        <code>Team SHA-256 {row.sha256}</code>
        {review === row ? <>
          <p>Remove the saved {name} key for this team? This closes matching setup reviews.
            Running colonies keep their current key until stopped. Future launches lose access to this saved key.</p>
          <div className="deployment-actions">
            <button type="button" className="setup-action" disabled={busy} onClick={() => setReview(null)}>Keep key</button>
            <button type="button" className="setup-action" disabled={busy} onClick={() => update(row)}>Confirm removal</button>
          </div>
        </> : <div className="deployment-actions">
          <button type="button" className="setup-action" disabled={busy || !!review} onClick={() => {
            setMessage(""); setReview(row);
          }}>Remove saved key</button>
        </div>}
      </li>;
    })}</ul>}
  </section>;
}
