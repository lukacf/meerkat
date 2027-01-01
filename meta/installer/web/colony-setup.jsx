import React, { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { providerNames } from "./colony-session.mjs";
import { request } from "./state.mjs";
import { PortableTeamReview } from "./capability-requirements.jsx";
import { ColonyServices } from "./colony-services.jsx";
import { RegistryPackage } from "./colony-package.jsx";
import { ColonyReviews } from "./colony-reviews.jsx";
import { stopActivity } from "./colony-reviews.mjs";
import { colonyRequest, checkColonyStatus, checkColonyProviders, openColonyConsole, reviewRestart } from "./colony-setup.mjs";
import { ForgeWelcomeOrientation } from "./first-experience.jsx";
import "./colony-setup.css";

export function LocalColonyReview({ title, sending, onDismiss, children, cancelSetup = false }) {
  const dialog = useRef(null);
  useLayoutEffect(() => {
    const element = dialog.current;
    element.showModal();
    return () => element.close();
  }, []);
  return <dialog className="local-colony-review" ref={dialog} aria-label="Set up this colony"
    onCancel={event => { event.stopPropagation(); event.preventDefault(); if (!sending) onDismiss(); }}>
    <header>
      <h2>{title}</h2>
      <button type="button" className="setup-action" disabled={sending} onClick={onDismiss}>
        {cancelSetup ? "Cancel setup" : "Close review"}
      </button>
    </header>
    {children}
  </dialog>;
}

function ProviderKey({ row, save, busy, entered, setEntered }) {
  const { provider, configured, editable, source } = row;
  const name = providerNames[provider];
  const input = useRef(null);
  const [remove, setRemove] = useState(false);
  const clear = () => { input.current.value = ""; setEntered(false); };
  return <section className="portable-workflows">
    <h4>{name}</h4>
    <p>{!configured ? "No key detected." : source === "saved" ? "Key saved for this team." : "Key provided by the host."}</p>
    {editable && (remove ? <>
      <p>Remove the saved {name} key for this team?</p>
      <div className="portable-export-actions">
        <button type="button" className="setup-action" disabled={busy} onClick={() => setRemove(false)}>Keep key</button>
        <button type="button" className="setup-action" disabled={busy} onClick={() => {
          setRemove(false);
          save({ provider, remove: true });
        }}>Confirm removal</button>
      </div>
    </> : <>
      <label className="field">
        <span>{name} API key</span>
        <input type="password" maxLength={4096} ref={input} disabled={busy} autoComplete="off" autoCorrect="off" spellCheck={false}
          onChange={event => setEntered(!!event.target.value.trim())} />
      </label>
      <div className="portable-export-actions">
        <button type="button" className="setup-action" disabled={busy || !entered} onClick={() => {
          const api_key = input.current.value;
          clear();
          save({ provider, api_key });
        }}>{source === "saved" ? "Replace key" : "Save key"}</button>
        {source === "saved" && <button type="button" className="setup-action" disabled={busy}
          onClick={() => { clear(); setRemove(true); }}>Remove key</button>}
      </div>
    </>)}
  </section>;
}

function ModelAccess({ view, save, busy, onReview }) {
  const [dirty, setDirty] = useState({});
  const unsaved = Object.values(dirty).some(Boolean);
  return <>
    <ForgeWelcomeOrientation colony phase="services" />
    <h3>Model access on this computer</h3>
    {view.hostConfigured ? <p>The local host supplies the team’s model configuration.</p> : <>
      <p>These settings are separate from your guide. Forge saves each key in a private file on this
        computer for this team definition. A saved key still needs to work with your provider.</p>
      {view.providers.map(row => <ProviderKey key={row.provider} row={row} save={save} busy={busy}
        entered={dirty[row.provider]} setEntered={entered => setDirty(prev => ({ ...prev, [row.provider]: entered }))} />)}
      {view.providers.some(row => !row.configured) &&
        <p>You can continue without adding a key. Some members may be unable to call their models.</p>}
    </>}
    {unsaved && <p role="status">Save or clear the entered key to continue.</p>}
    <button type="button" className="setup-action primary" disabled={busy || unsaved} onClick={onReview}>
      Review team and services
    </button>
  </>;
}

function DeployReview({ plan, file, status, setup, refresh, busy, onDeploy, requestedRead }) {
  const [authorized, setAuthorized] = useState(false);
  const { required, optional, saved_sources } = status.services;
  const hasServices = required.length > 0 || optional?.length > 0 || !!status.services.addition || status.services.extend_members?.length > 0 ||
    (saved_sources !== undefined && (!Array.isArray(saved_sources) || saved_sources.length > 0));
  const ready = status.services.ready === true && (!hasServices || authorized);
  return <>
    <ForgeWelcomeOrientation colony phase={ready ? "deploy" : "services"} />
    <PortableTeamReview plan={plan} validation={file} localSetup browser
      studioAvailable={status.services.allow_studio === true} />
    {hasServices
      ? <ColonyServices requestedRead={requestedRead} services={status.services} project={plan.project.slug}
          request={setup} refresh={refresh} busy={busy} onReady={setAuthorized} />
      : <p>This team does not request any service reads.</p>}
    <section className="colony-decision" aria-label="Startup approval">
      <h3>Deploy on this computer</h3>
      <p>Deploy starts this team in the background. It keeps running when you close Forge.
        Saved schedules can resume and model calls can incur charges.
        {hasServices && " Members can use approved startup reads from their first turn. Optional reads require a separate grant."}</p>
      {!ready && <p>Finish reviewing service access to continue.</p>}
      <button type="button" className="setup-action primary" disabled={!ready || busy} onClick={onDeploy}>
        Deploy
      </button>
    </section>
  </>;
}

function StopActivity({ controls }) {
  const activity = stopActivity(controls);
  if (!activity) return <p role="alert">Workflow activity and schedules are unavailable. Check the colony before stopping.</p>;
  const { pending, running, saved, outdated, next, known } = activity;
  return <section aria-label="Activity at last refresh">
    <h4>At the last refresh</h4>
    {known || pending > 0 || running > 0
      ? <p role={pending || running ? "alert" : undefined}>
          <strong>{known ? "Workflow runs" : "Visible workflow runs"} · {running} running · {pending} pending</strong>
          {(pending > 0 || running > 0) && " · Stopping may interrupt this work."}
        </p>
      : null}
    {!known && <p role="alert">The host could not confirm the full workflow count. Other work may be in progress.</p>}
    <p>Saved schedules · {saved}
      {outdated > 0 && <> · {outdated} for a different team definition</>}</p>
    {next && <p>Earliest reported run for this team · <bdi>{next.flow || "Unknown workflow"}</bdi>
      {" · "}<time dateTime={next.at}>{next.at}</time></p>}
    <p>New work can start after this check. Choose Keep running, cancel any open review and choose Refresh to check again.
      Check individual agent activity in Meta Console.</p>
  </section>;
}

function RunningColony({ instance, teamSha256, detail, control, busy, onConsole, onStop, canPrepare, revisionWarning,
  guideId, version, onNewRevision, returnRun, clearReturnRun }) {
  const [stop, setStop] = useState(null);
  const question = useRef(null);
  const reviewingStop = !!stop;
  useLayoutEffect(() => {
    if (reviewingStop) question.current?.focus();
  }, [reviewingStop]);
  // Ordinary stop remains available even after the Guide advances. The
  // separate stop_for_setup command already checks the saved team on the host.
  useEffect(() => {
    if (!stop?.checking) return;
    const controller = new AbortController();
    const { signal } = controller;
    request(`/api/guide/${encodeURIComponent(guideId)}`, { signal, cache: "no-store", timeoutMs: 5000 })
      .then(state => {
        if (signal.aborted) return;
        const valid = state?.id === guideId && Number.isSafeInteger(state.version) && state.version >= version;
        if (valid && state.version > version) onNewRevision(state.version);
        setStop({ unverified: !valid });
      }, () => {
        if (!signal.aborted) setStop({ unverified: true });
      });
    return () => controller.abort();
  }, [stop, guideId, version, onNewRevision]);
  return <>
    <ForgeWelcomeOrientation colony phase="console" />
    <section className="colony-decision">
      <h3 role="status">Your colony is running</h3>
      {typeof detail === "string" && <p role="alert">{detail}</p>}
      <p>Talk to your team and follow its work in Meta Console. Return to this saved plan in Forge
        to manage access, schedules or background operation.</p>
      <button type="button" className="setup-action primary" disabled={busy} onClick={onConsole}>
        Open in Meta Console
      </button>
    </section>
    <ColonyReviews deploymentId={instance} teamSha256={teamSha256} request={control} busy={busy || !!stop}
      returnRun={returnRun} clearReturnRun={clearReturnRun} onPrepareRead={canPrepare ? (read, source) => setStop({ read, source }) : undefined}
      renderBackground={controls => <Background controls={controls} stop={stop} setStop={setStop}
        question={question} busy={busy} onStop={onStop} revisionWarning={revisionWarning} />} />
  </>;
}

function StopRevision({ stop, warning }) {
  if (warning || stop.read) return warning || null;
  if (stop.checking) return <p role="status">Checking the saved setup revision…</p>;
  if (stop.unverified) return <p role="alert">Forge could not check the saved revision. If the setup changed,
    Forge may be unable to restart this colony. Check the latest setup before stopping.</p>;
  return <p>Changing the saved setup after this check can prevent Forge from restarting this revision.</p>;
}

function Background({ controls, stop, setStop, question, busy, onStop, revisionWarning }) {
  return (
    <section className="colony-decision">
      <h3>Background operation</h3>
      <p>Closing this window leaves the colony running on this computer.</p>
      {stop ? <>
        <div ref={question} tabIndex={-1} role="group" aria-label="Review colony stop">
          <p>Stop the running colony? Scheduled work cannot run while it is stopped.</p>
          <StopRevision stop={stop} warning={revisionWarning} />
          {controls?.studio?.active === true && <p role="alert">Stopping the colony ends studio approval and closes the player.
            After restarting, review studio access again before publishing.</p>}
          <StopActivity controls={controls} />
          {stop.read && <>
            <p>{stop.read.manual ? "Your new optional read"
              : stop.read.proposal ? "Untrusted proposal for a new optional read" : "Set up"}{" "}
              <strong>{stop.read.operation}</strong> on <strong>{stop.read.resource}</strong> for {stop.read.identity}
              {" "}· Purpose {stop.read.purpose}</p>
            {stop.read.manual || stop.read.proposal
              ? <p>After stopping, review the team and choose Copy to new read. The host checks the scope
                  before you choose a source. Adding the read requires a separate review for this deployment.</p>
              : <p>After stopping, review the team and choose Add optional services.</p>}
            {stop.read.registryLead?.archive_url && <>
              <p>Unverified MCPB package kept for setup. Nothing has been downloaded or installed.</p>
              <RegistryPackage item={stop.read.registryLead} />
            </>}
            {stop.read.registryLead?.endpoint && <p>Unverified address kept for setup · <code>{stop.read.registryLead.endpoint}</code>.
              Review the current tools after stopping. A preview gives this team no access.</p>}
            <p>{stop.read.manual ? "Your draft" : "The suggestion"} stays in this window. Nothing is sent to Finder or granted by stopping.</p>
            <p>If you add a service, replace the old daily schedules after deployment.</p>
          </>}
        </div>
        <div className="portable-export-actions">
          <button type="button" className="setup-action" disabled={busy} onClick={() => setStop(null)}>Keep running</button>
          <button type="button" className="setup-action" disabled={busy || !!stop.checking} onClick={() => onStop(stop.read, stop.source)}>Confirm stop</button>
        </div>
      </> : <button type="button" className="setup-action" disabled={busy} onClick={() => setStop({ checking: !revisionWarning })}>Stop colony</button>}
    </section>
  );
}

const statusPollMs = 1500;
const messages = {
  idle: "Ready to review this team.",
  failed: "The host could not start this colony.",
  stopped: "This colony is stopped.",
  unconfirmed: "The host did not confirm shutdown.",
  unavailable: "The host could not confirm this colony’s status.",
  starting: "Starting the colony in the background…",
  stopping: "Stopping the colony…",
};

// This component lives only for the selected, validated guide revision. Reserve
// one request at a time, including service edits, operator decisions and polls.
export function BrowserColonySetup({ guideId, version, plan, review, onDismiss, onRestart, onOpenLatest }) {
  const { file, ownsSelection } = review;
  const [currentVersion, setCurrentVersion] = useState(plan ? version : review.currentVersion);
  const historical = currentVersion !== version;
  // A Guide that advanced in another tab no longer owns this deployment's
  // provider settings. Observe its previous launch just like My deployments.
  const management = !plan || historical;
  const revisionWarning = historical && <p role="alert">
    <strong>Forge cannot restart revision {version}.</strong> The saved setup is now at revision {currentVersion}.
    Deploying the latest setup may start a different colony with separate state.
  </p>;
  // Keep the read draft local to this selected team. The host receives
  // the ordinary stop request and must confirm every subsequent decision.
  const [requestedRead, setRequestedRead] = useState(review.requestedRead);
  const [returnRun, setReturnRun] = useState(review.returnRun);
  const [status, setStatus] = useState(null);
  const [providers, setProviders] = useState(null);
  const [operation, setOperation] = useState(null);
  const busy = operation !== null;
  const [error, setError] = useState("");
  const active = useRef(false), pending = useRef(null);
  const startupChecks = useRef([]);
  const current = useCallback(() => active.current && ownsSelection(), [ownsSelection]);

  const transact = useCallback(async (body, providerEdit = false) => {
    if (!current() || pending.current) throw new Error("Check the current team before continuing.");
    const controller = new AbortController();
    pending.current = controller;
    setOperation(body?.action ?? "check");
    setError("");
    const send = async (command, modelAccess = false) => {
      const value = await colonyRequest(guideId, version, file, command, controller.signal, { providers: modelAccess, management });
      if (!current() || controller.signal.aborted) throw new Error("This review is no longer current.");
      return value;
    };
    try {
      const value = await send(body, providerEdit);
      if (providerEdit) {
        setProviders(checkColonyProviders(value, version, file));
        return;
      }
      if (body?.action === "control") return value;
      const next = checkColonyStatus(value, version, file, body?.command);
      if (body?.action === "setup" && (next.status !== "review" || body.review_id !== next.review_id))
        throw new Error("The startup review changed. Check the new review before continuing.");
      if (!management && body?.action !== "cancel" && ["idle", "failed", "stopped", "unconfirmed"].includes(next.status))
        setProviders(checkColonyProviders(await send(null, true), version, file));
      else setProviders(null);
      if (next.status === "running" || body?.action === "deploy" || next.setup_pending)
        setRequestedRead(undefined);
      // A status read starts a native process. Try once early after Deploy,
      // keeping the ordinary first check on its original deadline.
      if (body?.action === "deploy" && next.status === "starting") {
        const now = performance.now();
        startupChecks.current = [now + 250, now + statusPollMs];
      }
      // Keep the temporary account inventory in the requesting form only.
      setStatus(body?.command?.action === "lookup_account" ? { ...next, result: undefined } : next);
      return body?.action === "setup" ? next.result : next;
    } finally {
      if (pending.current === controller) {
        pending.current = null;
        if (current()) setOperation(null);
      }
    }
  }, [current, guideId, version, file, management]);

  const update = useCallback(async (body, providerEdit = false) => {
    if (!current() || pending.current) return;
    try {
      const next = await transact(body, providerEdit);
      if (current() && body?.action === "cancel" && next.status === "idle") onDismiss();
    } catch (failure) {
      if (!current() || failure.name === "AbortError") return;
      // A lost response is not a refusal. Only another observation can
      // restore controls. Never replay startup, stop or operator approval.
      setRequestedRead(undefined);
      setStatus(null);
      setError(providerEdit && failure.status !== 403 ? "The host could not confirm the provider change. Check the saved settings and close any open startup review for this team before trying again."
        : failure.status >= 400 && failure.status < 500 ? failure.message
        : "Forge could not confirm the host’s response. Check the colony status before trying again.");
    }
  }, [current, transact, onDismiss]);

  useEffect(() => {
    active.current = true;
    update();
    return () => {
      active.current = false;
      pending.current?.abort();
      pending.current = null;
    };
  }, [update]);

  const content = useRef(null);
  useLayoutEffect(() => {
    if (status || error) content.current.closest("dialog").scrollTop = 0;
  }, [status?.status, error]);
  const following = status?.status === "starting" || status?.status === "stopping";
  useEffect(() => {
    if (status?.status !== "starting") startupChecks.current = [];
    if (!following || busy) return;
    const due = startupChecks.current[0];
    const timer = setTimeout(() => {
      startupChecks.current.shift();
      update();
    }, due === undefined ? statusPollMs : Math.max(0, due - performance.now()));
    return () => clearTimeout(timer);
  }, [status, following, busy, update]);

  const reviewId = status?.review_id, instance = status?.instance;
  const setup = useCallback(command => transact({ action: "setup", review_id: reviewId, command }), [transact, reviewId]);
  const control = useCallback(async command => {
    try {
      return await transact({ action: "control", instance, command });
    } catch (failure) {
      // A failed refresh can mean the host disappeared or was replaced.
      // Observe the deployment again without replaying the failed command.
      if (command.action === "controls" && current() && failure.name !== "AbortError") await update();
      throw failure;
    }
  }, [transact, instance, current, update]);
  const restart = async () => {
    if (!current() || pending.current) return;
    const controller = new AbortController();
    pending.current = controller;
    setOperation("restart");
    setError("");
    try {
      const checked = await reviewRestart(guideId, version, file.portable_team_sha256, controller.signal);
      if (current() && !controller.signal.aborted) onRestart({ ...checked, requestedRead, returnRun });
    } catch (failure) {
      if (current() && failure.name !== "AbortError")
        setError("Forge could not verify this deployment against the saved team. Refresh the deployment records or open the latest setup.");
    } finally {
      if (pending.current === controller) {
        pending.current = null;
        if (current()) setOperation(null);
      }
    }
  };

  const openConsole = async () => {
    try {
      const handoff = await control({ action: "console" });
      if (current()) openColonyConsole(handoff);
    } catch (failure) {
      if (current()) setError(failure.status === 403 ? failure.message
        : "Forge could not open Meta Console. Check that this colony is still running.");
    }
  };
  const reviewing = status?.status === "review";
  return <LocalColonyReview title={plan ? plan.project.name : review.title} sending={busy} cancelSetup={reviewing}
    onDismiss={reviewing ? () => update({ action: "cancel", review_id: reviewId }) : onDismiss}>
    <div className="colony-setup" ref={content}>
      {error && <div role="alert">
        <p>{error}</p>
        <button type="button" className="setup-action" disabled={busy} onClick={() => update()}>Check status</button>
      </div>}
      {operation === "plan" && <p role="status">Preparing the host review…</p>}
      {operation === "deploy" && <p role="status">Sending your deployment approval…</p>}
      {reviewing ? <DeployReview key={reviewId} plan={plan} file={file} status={status}
        busy={busy} setup={setup} refresh={transact} requestedRead={requestedRead} onDeploy={() => update({ action: "deploy", review_id: reviewId })} />
        : status?.status === "running"
          ? <RunningColony key={instance} instance={instance} teamSha256={file.portable_team_sha256} detail={status.detail} control={control} busy={busy}
            guideId={guideId} version={version} onNewRevision={setCurrentVersion}
            onConsole={openConsole} canPrepare={!status.setup_pending && !historical} revisionWarning={revisionWarning}
            returnRun={returnRun} clearReturnRun={() => setReturnRun(null)} onStop={(read, source) => {
              setRequestedRead(read);
              setReturnRun(source);
              update({ action: read ? "stop_for_setup" : "stop", instance });
            }} />
          : status ? <>
            {status.status !== "idle" && <h3 role="status">{messages[status.status]}</h3>}
            {typeof status.detail === "string" && <p>{status.detail}</p>}
            {following ? <progress aria-label="Waiting for the host" />
              : ["unconfirmed", "unavailable"].includes(status.status)
                ? <button type="button" className="setup-action" disabled={busy} onClick={() => update()}>Check status</button> : null}
            {!following && status.status !== "unavailable" && (management
              ? <section className="colony-decision">
                  {historical ? revisionWarning : <>
                    <p>{status.setup_pending === true
                      ? "You have an unfinished setup review for this deployment."
                      : "Check this team’s model access and services before restarting it."} Only Deploy starts the colony.</p>
                    <button type="button" className="setup-action primary" disabled={busy} onClick={restart}>
                      {operation === "restart" ? "Verifying saved team…" : status.setup_pending === true
                        ? "Resume setup review" : "Review restart"}
                    </button>
                  </>}
                  {onOpenLatest && <button type="button" className="setup-action" disabled={busy} onClick={onOpenLatest}>Open latest setup</button>}
                </section>
              : providers && <ModelAccess view={providers} busy={busy} save={edit => update(edit, true)}
                  onReview={() => update({ action: "plan" })} />)}
          </> : busy && <p role="status">Checking this team with the local host…</p>}
    </div>
  </LocalColonyReview>;
}
