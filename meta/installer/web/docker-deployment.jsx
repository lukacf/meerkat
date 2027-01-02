import React from "react";

function nativeRequirement(plan) {
  return plan.knowledge?.mode === "local" ? "Local knowledge runs a separate Docker project."
    : plan.agent_classes?.some(agent => agent.model_auth === "managed_host") ? "A model needs its managed host."
    : plan.connections?.some(connection => connection.transport === "stdio") ? "A tool needs a local MCP command."
    : "";
}

export function preferDocker(plan) {
  return (plan.target === "linux" || plan.target === "gcp") && !nativeRequirement(plan);
}

export function DockerInstructions() {
  return <p>Use an existing Docker host. Forge packages your team for a reusable Linux image.
    Unzip on the host and run <code>sh deploy.sh</code>. Enter private settings there.
    Inside Docker, <code>localhost</code> refers to the container itself. Use addresses the container can reach for other services.
    The download leaves existing installations unchanged.</p>;
}

// A local file export, independent of any saved installation or cloud host.
export function DockerDeployment({ plan, disabled, download, Icon, compact = false, status }) {
  const reason = nativeRequirement(plan);
  if (reason) return <p className="setup-manual-note">{reason} Use the native installation for this team.</p>;
  const server = preferDocker(plan);
  return <section className={compact ? "setup-docker-export" : "setup-review-card"} aria-label="Docker deployment">
    {!compact && <>
      <strong>{server ? "Recommended for a new server" : "Run this team on a Docker host"}</strong>
      <DockerInstructions />
    </>}
    <button type="button" className={server ? "setup-action primary" : "setup-action"}
      disabled={disabled} onClick={download}>
      {status === "preparing" ? "Preparing Docker deployment…" : "Download Docker deployment"} <Icon name="download" size={16} />
    </button>
    {status === "started" && <small className="setup-download-success" role="status">
      <Icon name="check" size={13} /> Docker download started
    </small>}
  </section>;
}
