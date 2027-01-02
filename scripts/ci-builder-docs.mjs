// Builder's push-only cargo check does not read these Meta and Connect guides.
// This proof applies only to that check, never to tests, releases or readers
// of docs/. The workflow runs the copy already on main before the push.
import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";

const green = (item) => item.status === "completed" && item.conclusion === "success";

function builderDocument(path) {
  return path === "connect/BUILDING.md" ||
    path === "docs/connect/_source.json" ||
    path === "docs/meta/_source.json" ||
    path === "meta/docs/forge/guide.css" ||
    path === "docs/meta/forge/guide.css" ||
    /^(?:docs\/(?:meta|connect)|meta\/docs|connect\/docs\/site)\/(?:[\w-]+\/)*[\w-]+\.mdx$/.test(path);
}

// Only an explicitly skipped compile is a reason to keep walking.
// Missing, mismatched or unsuccessful evidence keeps today's build.
function compileResult(run, { jobs, total_count }) {
  if (jobs.length !== total_count) return null;
  let compiled = true;
  for (const product of ["core", "meta", "connect"]) {
    const rows = jobs.filter((job) => job.name === `Compile (${product})`);
    const [job] = rows;
    if (rows.length !== 1 || !green(job) || job.head_sha !== run.head_sha ||
        job.run_id !== run.id || job.run_attempt !== run.run_attempt) return null;
    const steps = job.steps.filter((step) => step.name === "Compile the product");
    if (steps.length !== 1 || steps[0].status !== "completed") return null;
    if (steps[0].conclusion === "skipped") compiled = false;
    else if (!green(steps[0])) return null;
  }
  return compiled ? "built" : "reused";
}

async function publicApi(path) {
  const response = await fetch(`https://api.github.com/repos/${path}`, {
    signal: AbortSignal.timeout(5000), redirect: "error",
  });
  if (!response.ok) throw new Error(`GitHub returned ${response.status}`);
  return response.json();
}

export async function builderBase({ repository, head, cwd, api = publicApi }) {
  const git = (...args) => execFileSync("git", args, { cwd, encoding: "utf8" });
  const history = git("rev-list", "--first-parent", "-16", "HEAD").trim().split("\n");
  if (history[0] !== head) return null;
  const docsOnly = (base, tip) => {
    const diff = git("diff", "--raw", "--no-renames", "--no-abbrev", "-z", base, tip, "--");
    const fields = diff.split("\0");
    if (fields.pop() !== "" || !fields.length || fields.length % 2) return false;
    for (let i = 0; i < fields.length; i += 2) {
      if (!/^:100644 100644 [a-f0-9]{40} [a-f0-9]{40} M$/.test(fields[i]) ||
          !builderDocument(fields[i + 1])) return false;
    }
    return true;
  };

  // A later successful run may itself have reused a compile. Walk back
  // through those and through pushes superseded while waiting to start.
  let runs;
  let budget = 4;
  for (let i = 1; i < history.length; i++) {
    const base = history[i];
    if (!docsOnly(base, history[i - 1])) return null;
    runs ??= (await api(`${repository}/actions/workflows/builder-check.yml/runs?branch=main&event=push&status=success&per_page=30`)).workflow_runs;
    const run = runs.find((row) => row.head_sha === base);
    if (!run) continue;
    if (run.path !== ".github/workflows/builder-check.yml" || run.repository.full_name !== repository ||
        run.name !== "Builder check" || run.head_branch !== "main" || run.event !== "push" || !green(run) ||
        !Number.isSafeInteger(run.id) || run.id <= 0 || !Number.isSafeInteger(run.run_attempt) || run.run_attempt <= 0 ||
        budget-- <= 0) return null;
    const jobs = await api(`${repository}/actions/runs/${run.id}/attempts/${run.run_attempt}/jobs?per_page=100`);
    const result = compileResult(run, jobs);
    if (result === null) return null;
    if (result === "built") return docsOnly(base, head) ? run : null;
  }
  return null;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const run = await builderBase({ repository: process.env.GITHUB_REPOSITORY, head: process.env.GITHUB_SHA });
    if (run) console.log(`${run.head_sha} ${run.id} ${run.run_attempt}`);
  } catch (error) {
    console.error("Builder reuse unavailable:", error.message);
    process.exitCode = 1;
  }
}
