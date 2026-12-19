import { deploymentInstalledSourceKind, deploymentPhase } from './deployment-panel.mjs';
import { remoteReceiptOwned, remoteObservationAvailable, remotePhase } from './remote-deployment.mjs';
import { gcpCloudOwned } from './gcp-guided.mjs';
import { isSignInRequired } from './sign-in-recovery.mjs';
import { colonyFetch } from './colony-session.mjs';

const UUID = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;
const LOCAL_STATES = new Set(['queued', 'installing', 'checking', 'starting', 'running', 'stopping', 'stopped', 'failed', 'interrupted']);
const sources = ['deployment', 'remote-deployment', 'gcp-deployment'];
const absentMessages = ['No local deployment has been started for this setup.',
  'No remote installation is selected for this setup.', null];
const labels = ['Forge host', 'Remote application', 'Cloud computer'];

export function deploymentSetups(value) {
  if (!Array.isArray(value?.setups)) throw new Error('Your saved setups could not be read.');
  const seen = new Set();
  return value.setups.map(setup => {
    if (!UUID.test(setup?.id || '') || seen.has(setup.id)) throw new Error('The saved setup list could not be verified.');
    seen.add(setup.id);
    return { id: setup.id, name: typeof setup.name === 'string' && setup.name.trim() ? setup.name : 'Untitled setup' };
  });
}

// A transient projection of the existing receipts. No inventory, action intent,
// credentials, or runtime authority is created or persisted by this reader.
export async function readDeploymentSummary(setup, send, signal, browserColony = false) {
  const reads = sources.map(source => send(
    `/api/guide/${encodeURIComponent(setup.id)}/${source}`, { signal, timeoutMs: 30000 }));
  if (browserColony) reads.push(colonyFetch(setup.id, { signal }));
  const results = await Promise.allSettled(reads);
  const auth = results.find(result => result.status === 'rejected' && isSignInRequired(result.reason));
  if (auth) throw auth.reason;
  return results.flatMap((result, index) => {
    if (index === sources.length) {
      const rows = result.value?.deployments;
      const seen = new Set();
      if (!Array.isArray(rows) || !rows.every(row => {
        if (!Number.isSafeInteger(row?.version) || row.version <= 0 ||
            typeof row.sha256 !== 'string' || !/^[a-f0-9]{64}$/.test(row.sha256)) return false;
        const key = `${row.version}-${row.sha256}`;
        if (seen.has(key)) return false;
        seen.add(key);
        return true;
      })) return [{ kind: 'colony', label: 'Local colonies', unknown: true, receiptKnown: false,
        status: result.reason?.status === 403 ? result.reason.message : 'Status unknown' }];
      return rows.map(({ version, sha256 }) => ({ kind: `colony-${version}-${sha256}`, colony: { version, sha256 },
        label: `Local colony · Revision ${version}`, destination: `Team SHA-256 ${sha256}`, receiptKnown: true,
        status: 'Open to check the current status on this computer' }));
    }
    const unknown = () => [{ kind: sources[index], label: labels[index], status: 'Status unknown',
      destination: 'No destination could be verified', unknown: true, receiptKnown: false }];
    if (result.status !== 'fulfilled') {
      // Only the endpoint's exact missing-selection response establishes absence.
      if (absentMessages[index] && result.reason?.status === 404 && result.reason.message === absentMessages[index]) return [];
      return unknown();
    }
    const receipt = result.value;
    if (receipt === null) return [];
    if (index === 0) {
      if (!deploymentInstalledSourceKind(receipt, setup.id) || !LOCAL_STATES.has(receipt.status) ||
          ![undefined, null, 'local'].includes(receipt.target) || typeof receipt.destination !== 'string') return unknown();
      return [{ kind: sources[index], label: labels[index], receiptKnown: true, destination: receipt.destination,
        status: deploymentPhase(receipt), removal: 'Forge has no generic uninstall for this folder. Stop keeps its files and history.' }];
    }
    if (index === 1) {
      if (!remoteReceiptOwned(receipt, setup)) return unknown();
      return [{ kind: sources[index], label: labels[index], receiptKnown: true, destination: `${receipt.endpoint.host}: ${receipt.destination}`,
        status: remoteObservationAvailable(receipt) ? remotePhase(receipt) : 'Status unknown',
        unknown: !remoteObservationAvailable(receipt), removal: receipt.target === 'gcp'
          ? 'Stopping the application keeps the cloud computer and its charges. Use the recorded cloud removal controls separately.'
          : 'Forge has no generic remote uninstall. Stop keeps the application files and history.' }];
    }
    if (!gcpCloudOwned(receipt, setup.id)) return unknown();
    return [{ kind: sources[index], label: labels[index], receiptKnown: true,
      destination: `${receipt.destination.project} / ${receipt.destination.zone} / ${receipt.destination.instance}`,
      status: ({ provisioning: 'Cloud preparation in progress', 'resume-required': 'Cloud setup needs attention',
        blocked: 'Cloud setup blocked', 'vm-ready': 'Cloud computer prepared - application status is separate',
        removing: 'Removal in progress - resources may remain', 'removal-required': 'Removal incomplete - resources may remain',
        removed: 'Original cloud resources confirmed removed' })[receipt.status],
      removal: 'Remove cloud computer reviews the recorded VM, boot disk and access rule, with a data-loss confirmation.' }];
  });
}

// Bound receipt reads across setups and retire queued work when the view closes.
export async function readDeploymentSummaries(setups, send, signal, publish, browserColony = false) {
  let next = 0;
  await Promise.all(Array.from({ length: Math.min(3, setups.length) }, async () => {
    while (!signal.aborted && next < setups.length) {
      const setup = setups[next++];
      const entries = await readDeploymentSummary(setup, send, signal, browserColony);
      if (!signal.aborted) publish(setup, entries);
    }
  }));
}
