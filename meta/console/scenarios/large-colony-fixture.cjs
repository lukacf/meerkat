// A colony of 100 persistent agents plus a burst of 420 short-lived
// workers. A selected worker can be outside the initial history budget.
function largeColonyAgents(now) {
  return Array.from({ length: 520 }, (_, i) => {
    const identity = "operator-" + (i + 1);
    const worker = i >= 100;
    return {
      identity, member_id: identity, agent_id: identity, kind: "identity", state: "active",
      label: (worker ? "Transfer worker " : "Quality reviewer ") + (i + 1),
      role: worker ? "helper" : "reviewer",
      group: worker ? "Workers" : "Team " + (i % 6 + 1),
      labels: worker ? { spawned_by: "operator-" + (i % 20 + 1) } : {},
      wired_to: ["operator-" + ((worker ? i % 20 : (i + 1) % 100) + 1), "operator-" + ((i + 6) % 100 + 1)],
      last_activity_ms: now - 1000 - i * 10,
      response_phase: i % 4 === 0 ? "tool-executing" : null,
      addressable: true, affordances: { can_send_message: true },
    };
  });
}

// A fixed meter used to show a partial ring or hide the last helpers
// behind the edge of a cell in a medium-width workspace.
async function checkGlanceMeter(page, id, selector) {
  const size = page.viewportSize();
  await page.setViewportSize({ width: 1380, height: 940 });
  await page.waitForFunction(({ id, selector }) => {
    const tile = document.querySelector('[data-testid="' + id + '"]');
    const chart = tile?.querySelector(selector);
    const clip = chart?.closest(".cc-figure__meter")?.getBoundingClientRect();
    const box = chart?.getBoundingClientRect();
    if (!clip || !box || !box.width) return false;
    return box.right <= clip.right + 1 && box.left >= clip.left - 1
      && box.right <= tile.getBoundingClientRect().right + 1;
  }, { id, selector });
  await page.setViewportSize(size);
}

module.exports = { largeColonyAgents, checkGlanceMeter };
