import { guideStartupDetail } from "./guide-startup.mjs";

// Only describe what a call is attempting. A returned tool result doesn't
// establish that a plan was valid, published or deployed.
const toolLabels = new Map([
  ["inspect_blueprint", "Reviewing your current design"],
  ["read_design_reference", "Reading the design guide"],
  ["read_setup_attachment", "Reading your attachment"],
  ["consult_setup_peer", "Consulting a setup specialist"],
  ["search_mcp_registry", "Looking for integrations"],
  ["inspect_mcp_capabilities", "Checking what an integration can do"],
  ["validate_blueprint", "Checking your team design"],
  ["propose_blueprint", "Checking a draft plan"],
  ["publish_guide_edit", "Checking changes to your plan"],
  ["publish_guide_step", "Checking the next reply"],
]);

export function guideWaitProgress({ startup, observation, activity, firstIdea }) {
  const tool = activity?.tool;
  const name = tool?.name.replaceAll("_", " ");
  const result = tool?.status === "success" ? " - completed" : tool?.status === "error" ? " - failed" : "";
  if (startup) {
    const label = {
      sign_in_required: "Sign in to resume live updates",
      failed: "Setup team startup needs a retry",
      retrying: "Retrying setup team startup",
      starting: guideStartupDetail(observation)?.title || "Setup team is starting",
      unavailable: "Setup team is unavailable",
      reconnecting: "Live updates interrupted. Reconnecting.",
    }[startup];
    return { label, detail: tool && startup !== "sign_in_required" ? `Last observed tool: ${name}${result}` : null };
  }
  // A pending card can outlive its active phase. Use the current Console
  // phase to decide whether to describe a tool as running.
  if (activity?.phase === "tool-executing") {
    return { label: tool?.status === "pending" ? toolLabels.get(tool.name) || `Using tool: ${name}` : "Using tools" };
  }
  if (activity?.phase === "generating") return { label: "Preparing a reply" };
  const label = firstIdea ? "Saved - your guide is working"
    : activity?.phase === "waiting" ? "Waiting for your guide’s reply" : "Guide request running";
  if (result) return { label, detail: `Last tool: ${name}${result}` };
  return { label, detail: firstIdea || activity?.phase ? null : "Your submitted answer is saved. You can keep writing." };
}

export function guideWaitBinding(state) {
  const operation = state?.operation;
  if (typeof state?.id !== "string" || !state.id || operation?.status !== "running" ||
      typeof operation.request_id !== "string" || !operation.request_id) return null;
  const startedAt = typeof operation.started_at === "string" ? operation.started_at : null;
  return {
    guideId: state.id,
    requestId: operation.request_id,
    startedAt,
    key: JSON.stringify([state.id, operation.request_id, startedAt]),
  };
}

export function guideWaitElapsed(startedAt, now) {
  const started = typeof startedAt === "string" && startedAt ? Date.parse(startedAt) : NaN;
  if (!Number.isFinite(started) || !Number.isFinite(now) || started > now) return null;
  const seconds = Math.floor((now - started) / 1000);
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ${seconds % 60}s`;
  return `${Math.floor(minutes / 60)}h ${minutes % 60}m`;
}
