import React, { useCallback, useEffect, useRef, useState } from 'react';
import { SavedProviders } from "./saved-providers.jsx";
import { request } from './state.mjs';
import { guidePlan } from './evolving-plan-state.mjs';
import { BrowserColonySetup } from './colony-setup.jsx';
import { DeploymentPanel } from './deployment-panel.jsx';
import { deploymentSetups, readDeploymentSummaries, readDeploymentSummary } from './my-deployments.mjs';
import { SignInRecovery } from './sign-in-recovery.jsx';
import { isSignInRequired } from './sign-in-recovery.mjs';
import './my-deployments.css';

// Only skip the record chooser for one unambiguous local deployment.
// The key includes both the revision and the exact team digest.
function soleColony(entries) {
  return entries.length === 1 && entries[0].receiptKnown && entries[0].colony ? entries[0] : null;
}

function colonyReview(detail, entry) {
  const ownsSelection = detail.selectionScope.capture(detail.state);
  return ownsSelection && { title: entry.label, version: entry.colony.version, currentVersion: detail.state.version,
    file: { portable_team_sha256: entry.colony.sha256 }, ownsSelection };
}

export function MyDeployments({ onClose, onOpenSetup, returnFocusRef, signInRequired = false,
  onCheckSignIn, onSignInRequired, Icon, browserColony = false }) {
  const dialog = useRef(null), heading = useRef(null), lifetime = useRef(null);
  const returnTarget = useRef(returnFocusRef);
  returnTarget.current = returnFocusRef;
  const [revision, setRevision] = useState(0), [selected, setSelected] = useState(null);
  const [view, setView] = useState({ loading: true, setups: [], rows: {}, error: '' });
  const [detail, setDetail] = useState(null);
  const requestedColony = useRef(null);
  const [colony, setColony] = useState(null);
  const dismissColony = useCallback(() => setColony(null), []);
  const [authFailure, setAuthFailure] = useState(false);
  const authRequired = signInRequired || authFailure;
  // Retire action closures synchronously, before React unmounts their controls.
  const retire = () => { requestedColony.current = null; lifetime.current = null; setColony(null); };
  const close = () => { retire(); onClose(); };
  const choose = setup => {
    retire();
    requestedColony.current = soleColony(view.rows[setup.id])?.kind;
    setDetail(null);
    setSelected(setup);
  };
  const back = () => { retire(); setSelected(null); setDetail(null); setRevision(value => value + 1); };
  const requireSignIn = () => { retire(); setAuthFailure(true); onSignInRequired?.(); };
  async function checkSignIn() {
    const node = dialog.current;
    const confirmed = await onCheckSignIn?.() === true;
    if (!node?.isConnected || !node.open || dialog.current !== node) return false;
    if (confirmed) { setAuthFailure(false); setDetail(null); setRevision(value => value + 1); }
    return confirmed;
  }
  useEffect(() => {
    const node = dialog.current, previous = document.activeElement;
    node.showModal();
    return () => {
      retire(); node.close();
      const target = returnTarget.current?.current || previous;
      if (target?.isConnected) target.focus();
    };
  }, []);
  useEffect(() => { heading.current?.focus(); }, [selected?.id]);
  useEffect(() => {
    if (selected || authRequired) return;
    const controller = new AbortController();
    setView({ loading: true, setups: [], rows: {}, error: '' });
    (async () => {
      try {
        const setups = deploymentSetups(await request('/api/guide/list?include_all=true', { signal: controller.signal, timeoutMs: 30000 }));
        if (controller.signal.aborted) return;
        setView({ loading: true, setups, rows: {}, error: '' });
        await readDeploymentSummaries(setups, request, controller.signal, (setup, entries) => {
          setView(previous => ({ ...previous, rows: { ...previous.rows, [setup.id]: entries } }));
        }, browserColony);
        if (!controller.signal.aborted) setView(previous => ({ ...previous, loading: false }));
      } catch (failure) {
        if (!controller.signal.aborted && isSignInRequired(failure)) {
          controller.abort(); requireSignIn(); return;
        }
        if (!controller.signal.aborted) setView(previous => ({ ...previous, loading: false,
          error: 'Your deployments could not be listed. This does not mean they are absent. Retry to check again.' }));
      }
    })();
    return () => controller.abort();
  }, [revision, selected?.id, authRequired, browserColony]);
  useEffect(() => {
    if (!selected || authRequired) return;
    const controller = new AbortController(), owner = { id: selected.id };
    lifetime.current = owner;
    const current = () => lifetime.current === owner && !controller.signal.aborted;
    (async () => {
      try {
        const [state, entries] = await Promise.all([
          request(`/api/guide/${encodeURIComponent(selected.id)}`, { signal: controller.signal, timeoutMs: 30000 }),
          readDeploymentSummary(selected, request, controller.signal, browserColony),
        ]);
        if (!current()) return;
        if (state?.id !== owner.id || !Number.isSafeInteger(state.version) || state.version < 0)
          throw new Error('The saved setup identity could not be verified.');
        const selectionScope = { token: () => owner, capture: (guide, token) => {
          if (!current() || guide?.id !== owner.id || token !== undefined && token !== owner) return null;
          return current;
        } };
        const requested = requestedColony.current;
        requestedColony.current = null;
        const fresh = soleColony(entries);
        const checked = { state, selectionScope, entries };
        setDetail({ ...checked, changed: !!requested && fresh?.kind !== requested });
        if (requested && fresh?.kind === requested) setColony(colonyReview(checked, fresh));
      } catch (failure) {
        if (current() && isSignInRequired(failure)) {
          controller.abort(); requireSignIn(); return;
        }
        if (current()) setDetail({ error: 'This setup could not be verified. Return to the list and retry; no action was sent.' });
      }
    })();
    return () => { controller.abort(); if (lifetime.current === owner) retire(); };
  }, [selected?.id, revision, authRequired, browserColony]);

  const hasApplication = detail?.entries?.some(entry => entry.receiptKnown && !entry.colony);
  const shown = view.setups.filter(setup => view.rows[setup.id]?.length);
  return <dialog ref={dialog} className="my-deployments" aria-labelledby="my-deployments-title"
    onCancel={event => { event.preventDefault(); close(); }}>
    <header className="my-deployments-header">
      <div><span className="setup-eyebrow">YOUR WORKSPACE</span>
        <h1 id="my-deployments-title" tabIndex={-1} ref={heading}>{selected ? selected.name : 'My deployments'}</h1></div>
      <button type="button" className="setup-action" onClick={close}>Close</button>
    </header>
    {authRequired ? <SignInRecovery onCheck={checkSignIn} /> : selected ? <>
      <nav className="deployment-actions" aria-label="Deployment navigation">
        <button type="button" className="setup-action" onClick={back}>All my deployments</button>
        <button type="button" className="setup-action" disabled={!detail} onClick={() => {
          retire(); setDetail(null); setRevision(value => value + 1);
        }}>Refresh deployment records</button>
        <button type="button" className="setup-action" onClick={() => { retire(); onOpenSetup(selected.id); }}>Open setup conversation</button>
      </nav>
      {!detail && <p role="status">Reading this setup's deployment controls...</p>}
      {detail?.error && <p role="alert">{detail.error}</p>}
      {detail?.state && !detail.entries.length && <div className="my-deployments-empty" role="status">
        <h2>No saved deployments</h2><p>Forge has no saved deployment for this setup in your workspace. Return to its conversation to review the next step.</p>
      </div>}
      {detail?.changed && <p role="status">The deployment records changed. Check the current selection below before continuing.</p>}
      {detail?.entries?.some(entry => entry.receiptKnown === false) && <div role="status" className="deployment-warning">
        <strong>Some deployment records could not be checked</strong>
        <p>This does not establish whether an installation exists. Refresh the records to try again.</p>
        <ul>{detail.entries.filter(entry => entry.receiptKnown === false).map(entry => <li key={entry.kind}>{entry.label}: status unknown</li>)}</ul>
      </div>}
      {detail?.entries?.filter(entry => entry.colony).map(entry =>
        <article className="my-deployment-card" key={entry.kind}>
          <h2>{entry.label}</h2>
          <p><code>{entry.destination}</code></p>
          <button type="button" className="setup-action" onClick={() => {
            const review = colonyReview(detail, entry);
            if (review) setColony(review);
          }}>Manage colony</button>
        </article>)}
      {colony && colony.ownsSelection() && <BrowserColonySetup key={colony.plan ? 'setup' : 'management'}
        guideId={selected.id} version={colony.version} plan={colony.plan} review={colony} onDismiss={dismissColony}
        onRestart={checked => { if (colony.ownsSelection()) setColony({ ...colony, ...checked }); }}
        onOpenLatest={() => { if (colony.ownsSelection()) { retire(); onOpenSetup(selected.id); } }} />}
      {hasApplication && <p>Use the verified controls below. Stop keeps files and cloud resources. Cloud removal requires a separate data-loss confirmation.</p>}
      {detail?.state && hasApplication && <DeploymentPanel key={selected.id} state={detail.state}
        plan={guidePlan(detail.state) || { project: { name: selected.name } }} build={null}
        designBusy={detail.state.operation?.status === 'running'} pendingManual={false} Icon={Icon}
        selectionScope={detail.selectionScope} managementOnly />}
    </> : <>
      <p>Deployments recorded by Forge in your workspace, across all saved setups. This is not a search of your cloud projects or other users' deployments.</p>
      <div className="deployment-actions"><button type="button" className="setup-action" disabled={view.loading}
        onClick={() => setRevision(value => value + 1)}>Refresh deployments</button>
        {view.loading && <span role="status">Checking recorded deployments...</span>}</div>
      {view.error && <p role="alert">{view.error}</p>}
      {browserColony && <SavedProviders deployments={shown.map(({ id, name }) => ({ name, entries: view.rows[id] }))} />}
      {!view.loading && !view.error && !shown.length && <div className="my-deployments-empty">
        <h2>No saved deployments</h2><p>Forge has no saved deployments in your workspace. Your saved setups remain available in Your setups. Deployments created through Forge appear here.</p></div>}
      {shown.map(setup => <article className="my-deployment-card" key={setup.id}>
        <h2>{setup.name}</h2>
        <ul>{view.rows[setup.id].map(entry => <li key={entry.kind}>
          <strong>{entry.label}</strong><span className={entry.unknown ? 'deployment-warning' : 'my-deployment-status'}>{entry.status}</span>
          {entry.receiptKnown && <code>{entry.destination}</code>}{entry.removal && <p>{entry.removal}</p>}
        </li>)}</ul>
        <button type="button" className="setup-action primary" onClick={() => choose(setup)}>
          {soleColony(view.rows[setup.id]) ? 'Manage colony' : view.rows[setup.id].some(entry => entry.receiptKnown) ? 'Open and manage' : 'Check deployment records'}</button>
      </article>)}
      {shown.length > 0 && <p className="deployment-note">Forge checks the saved deployment records again before opening controls.</p>}
    </>}
  </dialog>;
}
