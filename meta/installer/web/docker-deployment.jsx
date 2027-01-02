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

// A local file export, independent of any saved installation or cloud host.
export function DockerDeployment({ plan, disabled, download, Icon }) {
  const reason = nativeRequirement(plan);
  if (reason) return <p className="setup-manual-note">{reason} Use the native installation for this team.</p>;
  const server = preferDocker(plan);
  return <section className="setup-review-card" aria-label="Docker deployment">
    <strong>{server ? "Recommended for a new server" : "Run this team on a Docker host"}</strong>
    <p>Forge packages your agents, models, tools and connections for a reusable Linux image.
      Unzip on the destination and run <code>sh deploy.sh</code>. Enter private settings there.
      The download leaves existing installations unchanged.</p>
    <button type="button" className={server ? "setup-action primary" : "setup-action"}
      disabled={disabled} onClick={download}>Download Docker deployment <Icon name="download" size={16} /></button>
  </section>;
}
