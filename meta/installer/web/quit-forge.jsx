import React, { useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { changesPending, watchChanges } from "./state.mjs";
import { quitForge } from "./colony-session.mjs";

export function QuitButton({ ref, busy, onClick }) {
  const writing = useSyncExternalStore(watchChanges, changesPending, () => false);
  return <button ref={ref} type="button" className="quit-forge" disabled={writing || busy} onClick={onClick}>
    Quit Forge
  </button>;
}

export function QuitDialog({ busy, returnFocusRef, onDismiss, onQuit }) {
  const dialog = useRef(null), submitted = useRef(false);
  const writing = useSyncExternalStore(watchChanges, changesPending, () => false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  useLayoutEffect(() => {
    const element = dialog.current;
    element.showModal();
    return () => element.close();
  }, []);

  function dismiss() {
    if (submitted.current) return;
    dialog.current.close();
    onDismiss();
    returnFocusRef.current?.focus();
  }

  async function confirm() {
    if (busy || changesPending() || submitted.current) return;
    submitted.current = true;
    setPending(true);
    setError("");
    try {
      await quitForge();
    } catch (failure) {
      submitted.current = false;
      setPending(false);
      setError(failure.status === 403 ? "Reopen Forge from your local launcher to quit."
        : "Forge could not confirm shutdown. Check whether it is still running before trying again.");
      return;
    }
    onQuit();
  }

  return <dialog ref={dialog} className="local-colony-review quit-confirmation" aria-labelledby="quit-heading"
    onCancel={event => { event.preventDefault(); dismiss(); }}>
    <header><h2 id="quit-heading">Quit Forge?</h2></header>
    <p>Quitting shuts down the local Forge server and may interrupt unfinished setup.</p>
    <p>Deployed colonies keep running in the background, including their schedules.
      To stop a colony, use My deployments.</p>
    {error && <p role="alert">{error}</p>}
    <div className="portable-export-actions">
      <button type="button" className="setup-action" disabled={pending} onClick={dismiss}>Keep Forge open</button>
      <button type="button" className="setup-action primary" disabled={pending || busy || writing} onClick={confirm}>
        {pending ? "Quitting…" : "Confirm quit"}
      </button>
    </div>
  </dialog>;
}

export function ForgeStopped() {
  return <main className="setup-shell forge-stopped">
    <section role="status">
      <img src="/assets/meerkat-transparent.png" width="40" alt="" />
      <h1>Forge session ended</h1>
      <p>You can close this tab. Deployed colonies keep running in the background.</p>
      <p>Reopen Forge from your local launcher to manage them in My deployments.</p>
    </section>
  </main>;
}
