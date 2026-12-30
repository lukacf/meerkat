import { canonicalJson } from "./state.mjs";

const text = value => typeof value === "string" && value.trim().length > 0;
const digest = value => text(value) && /^[a-f0-9]{64}$/.test(value);
const gameId = value => text(value) && /^game-[a-f0-9]{16}$/.test(value);
const uuid = value => text(value) && /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/.test(value);
const exact = (row, ...keys) => row && typeof row === "object" && Object.keys(row).length === keys.length &&
  keys.every(key => Object.hasOwn(row, key));
const integer = (value, min, max) => Number.isSafeInteger(value) && value >= min && value <= max;

export function studioControls(row) {
  return row?.active === false && exact(row, "active") ||
    row?.active === true && exact(row, "active", "id") && uuid(row.id);
}

export function privateAddress(host) {
  if (host === "127.0.0.1") return true;
  if (typeof host !== "string") return false;
  const octets = host.split(".").map(Number);
  if (octets.length !== 4 || octets.join(".") !== host || !octets.every(n => integer(n, 0, 255))) return false;
  const [a, b] = octets;
  return a === 10 || a === 172 && b >= 16 && b <= 31 || a === 192 && b === 168;
}

function validLimits(row) {
  const [host, port] = String(row.listen).split(":");
  return privateAddress(host) && row.listen === host + ":" + Number(port) &&
    (port === "0" || integer(Number(port), 1024, 65535)) &&
    integer(row.max_releases, 1, 64) && integer(row.sample_per_arm, 5, 10000) && integer(row.min_lift_bps, 1, 10000);
}

export function studioStart({ host, port, days, releases, sample, lift }) {
  const command = { action: "studio_start", listen: host + ":" + port, days: Number(days),
    max_releases: Number(releases), sample_per_arm: Number(sample), min_lift_bps: Math.round(Number(lift) * 100) };
  return validLimits(command) && integer(command.days, 1, 31) && command.min_lift_bps / 100 === Number(lift)
    ? command : null;
}

function validPolicy(policy) {
  return exact(policy, "binding", "listen", "expires_unix", "max_releases", "sample_per_arm", "min_lift_bps") &&
    digest(policy.binding) && integer(policy.expires_unix, 1, 8640000000000) && validLimits(policy);
}

// Never navigate to a model-provided URL. Check the host's private player
// address against the approved interface and keep its bearer in the fragment.
function playerLink({ url, policy }) {
  if (!text(url)) return false;
  const match = /^http:\/\/([0-9.]+):([1-9][0-9]{3,4})\/#([0-9a-f-]+)$/.exec(url);
  return match && uuid(match[3]) && integer(Number(match[2]), 1024, 65535) &&
    (policy.listen === match[1] + ":0" || policy.listen === match[1] + ":" + match[2]);
}

function counts(row) {
  return digest(row?.content_sha256) && Number.isSafeInteger(row.visits) && row.visits >= 0 &&
    integer(row.replays, 0, row.visits);
}

function comparison(row) {
  return counts(row?.control) && counts(row.candidate) && row.control.content_sha256 !== row.candidate.content_sha256;
}

function catalog(row) {
  return Array.isArray(row?.games) && row.games.length <= 64 &&
    new Set(row.games.map(entry => entry?.game)).size === row.games.length &&
    row.games.every(game => gameId(game?.game) && text(game.title) && counts(game) &&
      (game.rollback_sha256 === null || digest(game.rollback_sha256)) &&
      (game.trial === null || (comparison(game.trial) && game.trial.control.content_sha256 === game.content_sha256))) &&
    Array.isArray(row.experiments) && row.experiments.length <= 32 && row.experiments.every(entry => gameId(entry?.game) && comparison(entry) &&
      ["promoted", "retained", "rolled_back"].includes(entry.outcome));
}

const runId = /^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$/;
export const deliveryOutcomes = {
  running: "Running", skipped: "Skipped", failed: "Failed", delivered: "Game published", trial: "Trial started",
  promoted: "Candidate promoted", retained: "Control retained", rolled_back: "Rolled back", retired: "Game retired",
};

function delivery(row) {
  const optional = ["running", "failed", "skipped"].includes(row?.outcome);
  return exact(row, "run_id", "flow", "game", "content_sha256", "outcome") && text(row.run_id) && runId.test(row.run_id) &&
    ["prototype", "improve"].includes(row.flow) && text(row.outcome) && Object.hasOwn(deliveryOutcomes, row.outcome) &&
    (gameId(row.game) || optional && row.game === null) &&
    (digest(row.content_sha256) || optional && row.content_sha256 === null);
}

export function checkedStudioStatus(reply, studio) {
  if (!studio?.active || reply?.active !== true || reply.id !== studio.id || !uuid(reply.id) ||
      !validPolicy(reply.policy) || !playerLink(reply) || !integer(reply.releases, 0, reply.policy.max_releases) ||
      !catalog(reply)) throw new Error("Refresh to check the current studio.");
  // Unavailable history must not block a rollback or stop.
  const rows = reply.deliveries;
  const valid = Array.isArray(rows) && rows.length <= 16 && rows.every(delivery) &&
    new Set(rows.map(row => row.run_id)).size === rows.length;
  return { ...reply, deliveries: valid ? rows : null };
}

export function rollbackSelection(game) {
  const current = game.trial?.candidate.content_sha256 ?? game.content_sha256;
  const restore = game.trial ? game.content_sha256 : game.rollback_sha256;
  if (digest(restore) && restore !== current) return { command: { action: "studio_rollback", game: game.game, current }, restore };
}

export function matchesStudioReview(details, command, controls, selection) {
  const studio = controls?.studio;
  if (!studioControls(studio) || !digest(details?.deployment) || details.operation !== command.action) return false;
  if (command.action === "studio_start") {
    const policy = details.policy;
    if (studio.active || !exact(details, "operation", "deployment", "policy", "days", "preview", "schedules",
        "workflows", "publications") || !validPolicy(policy) || policy.binding !== details.deployment ||
        !integer(details.days, 1, 31) || details.days !== command.days ||
        !["listen", "max_releases", "sample_per_arm", "min_lift_bps"].every(key => command[key] === policy[key]) ||
        !exact(details.preview, "games", "experiments") || !catalog(details.preview) || !controls.publications?.length ||
        !details.preview.games.every(({ trial }) => !trial || integer(trial.sample_per_arm, 5, 10000) &&
          integer(trial.min_lift_bps, 1, 10000)) ||
        canonicalJson(details.workflows) !== canonicalJson(controls.workflows) ||
        canonicalJson(details.publications) !== canonicalJson(controls.publications)) return false;
    const schedules = controls.schedules.filter(row => row.current && ["prototype", "improve"].includes(row.flow))
      .map(({ next_due_at_utc, ...row }) => row).sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
    return canonicalJson(details.schedules) === canonicalJson(schedules);
  }
  if (!studio.active || details.id !== studio.id) return false;
  if (command.action === "studio_stop") return exact(details, "operation", "deployment", "id");
  if (details.deployment !== selection?.binding || details.game !== command.game || !gameId(command.game) ||
      details.current !== command.current || !digest(command.current)) return false;
  if (command.action === "studio_retire") return exact(details, "operation", "deployment", "id", "game", "current");
  return command.action === "studio_rollback" && exact(details, "operation", "deployment", "id", "game", "current", "restore") &&
    details.restore === selection.restore && digest(details.restore) && details.restore !== details.current;
}

// An existing trial must finish with its original sample and threshold.
export function conflictingTrial(details) {
  if (details.operation !== "studio_start") return null;
  return details.preview.games.find(({ trial }) => trial && (trial.sample_per_arm !== details.policy.sample_per_arm ||
    trial.min_lift_bps !== details.policy.min_lift_bps))?.trial;
}
