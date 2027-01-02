import React from "react";

export function preferDocker(plan, availability) {
  return (plan.target === "linux" || plan.target === "gcp") &&
    availability?.available === true && !availability.docker_unavailable;
}

export function DockerInstructions() {
  return <p>Use an existing Docker host. Forge packages your team for a reusable Linux image.
    Unzip on the host and run <code>sh deploy.sh</code>. Enter private settings there.
    Inside Docker, <code>localhost</code> refers to the container itself. Use addresses the container can reach for other services.
    The download leaves existing installations unchanged.</p>;
}

// A local file export, independent of any saved installation or cloud host.
export function DockerDeployment({ plan, availability, disabled, download, Icon, compact = false, status }) {
  if (availability?.docker_unavailable)
    return <p className="setup-manual-note" role="status">{availability.docker_unavailable}</p>;
  const server = preferDocker(plan, availability);
  return <section className={compact ? "setup-docker-export" : "setup-review-card"} aria-label="Docker deployment">
    {!compact && <>
      <strong>{server ? "Recommended for a new server" : availability ? "Run this team on a Docker host"
        : "Forge checks Docker compatibility before download"}</strong>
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
