import React, { createContext, useContext, useEffect, useId, useMemo, useRef, useState } from "react";
import { makeOrbitalIllustration } from "./forge-orbital-illustration.mjs";
import { canonicalJson } from "./state.mjs";

const OrbitalIllustration = makeOrbitalIllustration(React);
const IllustrationMotion = createContext(null);

// This notice describes saved proposal content, never animation generation or rendering.
export function useForgeProposalNotice({ guideId, proposal, displayedProposal, active, current, narrow, panel }) {
  const publication = useMemo(() => proposal ? canonicalJson(proposal) : null, [proposal]);
  const displayedPublication = useMemo(() => displayedProposal === proposal ? publication
    : displayedProposal ? canonicalJson(displayedProposal) : null, [displayedProposal, proposal, publication]);
  const observed = useRef(null);
  const [, redraw] = useState(0);
  useEffect(() => {
    if (!active || !current || !guideId) return;
    const previous = observed.current;
    // A selected saved setup starts with its own baseline, not another setup's unread state.
    const visible = (!narrow || panel === "plan") && displayedPublication === publication;
    const seen = previous?.guideId !== guideId || !publication || visible
      ? publication : previous.seen;
    if (previous?.guideId === guideId && previous.publication === publication && previous.seen === seen) return;
    observed.current = { guideId, publication, seen };
    redraw(value => value + 1);
  }, [active, current, guideId, publication, displayedPublication, narrow, panel]);
  return !!(active && current && narrow && publication &&
    observed.current?.guideId === guideId && observed.current.publication === publication &&
    observed.current.seen !== publication);
}

export function ForgeIllustrationMotionProvider({ children }) {
  const [paused, setPaused] = useState(false);
  return <IllustrationMotion.Provider value={{ paused, toggle: () => setPaused(value => !value) }}>{children}</IllustrationMotion.Provider>;
}

function useIllustrationMotion() {
  const shared = useContext(IllustrationMotion);
  const [paused, setPaused] = useState(false);
  return shared || { paused, toggle: () => setPaused(value => !value) };
}

function MotionButton({ paused, toggle }) {
  return <button type="button" className="forge-motion-toggle" aria-pressed={paused} onClick={toggle}>
    {paused ? "Resume motion" : "Pause motion"}
  </button>;
}

// Presentation only: an opening is never a substitute for saved guide context.
export function hasForgeOpeningContext(state, plan, { pending = false } = {}) {
  return !!state && !plan && !pending && state.status === "question" &&
    !!state.question && !state.question.options?.length &&
    !(state.messages || []).some(message => message.role === "user") &&
    !(state.answers || []).length && !(state.completed_stages || []).length &&
    !Object.values(state.brief?.facts || {}).some(fact => fact?.summary?.trim()) &&
    ![state.brief?.requirements, state.feature_gaps, state.warnings].some(items => items?.length);
}

export function isForgeOpening(state, plan, { pending = false, busy = false, loading = false } = {}) {
  return hasForgeOpeningContext(state, plan, { pending }) && !busy && !loading && !state.operation;
}

export function ForgeWelcomeIntro({ colony = false }) {
  const previewId = useId(), preview = useRef(null), previewButton = useRef(null), heading = useRef(null);
  const motion = useIllustrationMotion();
  return <div className="setup-welcome-intro">
    <div className="forge-welcome-mobile-art">
      <button ref={previewButton} type="button" className="forge-welcome-preview-button"
        aria-label="Explore the Forge illustration" aria-haspopup="dialog" aria-controls={previewId}
        onClick={() => preview.current?.showModal()}>
        <span aria-hidden="true"><OrbitalIllustration mini still={motion.paused} /></span><span>View</span>
      </button>
      <div className="forge-welcome-mobile-caption"><ForgeWelcomeOrientation colony={colony} /><span>Start with what you need.</span></div>
    </div>
    <span className="forge-welcome-purpose"><i aria-hidden="true" />YOUR FORGE GUIDE</span>
    <h1 ref={heading} tabIndex={-1}>What would you like to get done?</h1>
    <p>Start with a task you often do. Forge will help you design a team of AI agents, one question at a time.</p>
    <dialog ref={preview} id={previewId} className="forge-welcome-dialog"
      aria-label="Explore the Forge illustration"
      onClose={() => {
        const intro = heading.current?.closest(".setup-conversation");
        const review = intro?.querySelector(".forge-starting-context__sentence");
        const question = intro?.querySelector(".forge-starting-conversation[data-open='true'] h3");
        const target = previewButton.current?.getClientRects().length ? previewButton.current
          : question?.getClientRects().length ? question : review?.getClientRects().length ? review : heading.current;
        target?.focus({ preventScroll: true });
      }}
      onClick={event => { if (event.target === event.currentTarget) preview.current?.close(); }}>
      <div className="forge-welcome-dialog-header"><span>MEERKAT BASICS</span>
        <button type="button" aria-label="Close illustration" onClick={() => preview.current?.close()}>Close <span aria-hidden="true">&#215;</span></button>
      </div>
      <ForgeWelcomePortrait />
    </dialog>
  </div>;
}

export function ForgeWelcomeNext({ needsConnection = false, choicesOnly = false }) {
  return <div id="setup-after-send" className="forge-welcome-next" aria-label={needsConnection ? "What happens next" : "What happens after you send"}>
    <p>{needsConnection ? "First, connect your guide to an AI model. You may need your provider’s API key. Your idea stays in draft."
      : choicesOnly ? "Your two answers stay here until you send."
      : "Send shares your idea and attached files with the guide."}</p>
  </div>;
}

export function ForgeWelcomeOrientation({ phase = "idea", colony = false }) {
  if (colony) return <ol className="forge-welcome-orientation colony-journey" aria-label="Colony setup steps">
    {[["idea", "Describe"], ["shape", "Refine"], ["services", "Connect services"], ["deploy", "Deploy"], ["console", "Meta Console"]]
      .map(([step, label]) => <li key={step} aria-current={phase === step ? "step" : undefined}>{label}</li>)}
  </ol>;
  return <ol className="forge-welcome-orientation" aria-label="From idea to your own agent team">
    <li aria-current={phase === "idea" ? "step" : undefined}>Idea</li>
    <li aria-current={phase === "shape" ? "step" : undefined}>Shape</li>
    <li aria-current={phase === "build" ? "step" : undefined}>Build &amp; run</li>
  </ol>;
}

// An ambient illustration, deliberately independent of proposal identities.
export function ForgeWelcomePortrait({ draft = "", caption = "Preview illustration. Your proposal appears as we talk." }) {
  const motion = useIllustrationMotion();
  const hasIdea = typeof draft === "string" && !!draft.trim();
  const energy = hasIdea ? 0.7 + Math.min(draft.trim().length / 240, 1) * 0.25 : 0.7;
  return <section className="forge-welcome-portrait" aria-label="Illustration of a system taking shape">
    <span className="forge-portrait-eyebrow">MEERKAT BASICS</span>
    <div className="forge-portrait-art"><OrbitalIllustration energy={energy} still={motion.paused} /></div>
    <div className="forge-portrait-caption"><h2>What’s a colony?</h2>
      <p>A Meerkat colony is a team of AI agents that can keep working between conversations. One might collect updates while another writes your morning briefing.</p>
      <small>{caption}</small>
      <MotionButton {...motion} />
    </div>
  </section>;
}

// Reading a worked example is entirely local. Keep the reader's place even
// when the guide finishes a turn while the dialog is open.
const lessons = [
  {
    id: "idea", title: "What can I ask for?",
    body: "Start with a job you do regularly. Tell Forge who needs the result, when they need it and what you want to check yourself.",
    example: "Every morning, collect the team’s updates and draft a briefing for me. Let me review it before anyone else sees it.",
  },
  {
    id: "shape", title: "How does a colony work?",
    body: "An agent is an AI teammate with a job, instructions and tools. A colony is a team of these agents. Ask Forge to change their roles or decide who can talk to whom.",
    example: "One agent collects updates. A writer turns them into a briefing. A reviewer flags missing sources and sends the draft back to you.",
  },
  {
    id: "services", title: "What can agents access?",
    body: "Connect helps agents find tools for services they need. Review the software and the access it requests separately. Use the sign-in controls for credentials. Keep passwords and keys out of chat.",
    example: "The collector needs to read updates. Check whether it also asks to post messages. The writer may only need the notes the collector shares.",
  },
  {
    id: "deploy", title: "When does work start?",
    body: "Saving a plan doesn’t start your team. Before deploying, check where it will run and which actions need approval. Once your local team is running, you can set a daily schedule if the host supports it.",
    example: "Set the briefing for 9 am and check the time zone. For a private draft, leave out the tool that publishes it.",
  },
  {
    id: "console", title: "How do I stay involved?",
    body: "Meta Console is where you follow a running colony. You can talk to agents, inspect their activity and review actions held for your approval in Needs you.",
    example: "If a briefing misses a project, ask the collector which sources it checked. Use the timeline to see what happened.",
  },
];

export function ForgeLearningGuide({ phase }) {
  const dialog = useRef(null), trigger = useRef(null), headingId = useId();
  const [open, setOpen] = useState(false);
  const [topic, setTopic] = useState(null);
  // Native close events are queued. Clear the open state synchronously so
  // an immediate keyboard reopen cannot be lost behind an older close.
  function dismiss() {
    dialog.current.close();
    setOpen(false);
    trigger.current?.focus({ preventScroll: true });
  }
  const panelId = id => `${headingId}-${id}`;
  useEffect(() => {
    if (open) dialog.current.showModal();
  }, [open]);
  return <>
    <button type="button" ref={trigger} className="forge-learn" aria-label="Learn how Meerkat works"
      aria-haspopup="dialog" onClick={() => {
        setTopic(phase);
        setOpen(true);
      }}>
      <svg aria-hidden="true" width="17" height="17" viewBox="0 0 20 20" fill="none"
        stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round">
        <path d="M10 5Q6 2 1.5 4v12q4.5-2 8.5 1 4-3 8.5-1V4Q14 2 10 5v12" />
      </svg>Learn
    </button>
    {open && <dialog ref={dialog} className="forge-lessons" aria-labelledby={headingId}
      onCancel={event => { event.preventDefault(); dismiss(); }}>
      <div className="forge-lessons__heading">
        <h2 id={headingId}>How Meerkat works</h2>
        <button type="button" onClick={dismiss}>Close</button>
      </div>
      {lessons.map(({id, title, body, example}) => <section key={id}>
        <h3><button type="button" aria-expanded={id === topic} aria-controls={panelId(id)}
          onClick={() => setTopic(topic === id ? null : id)}>{title}
          <span aria-hidden="true">{topic === id ? "−" : "+"}</span></button></h3>
        <div id={panelId(id)} hidden={topic !== id}>
          <p>{body}</p>
          <p className="forge-lessons__example"><b>Example · Morning briefing</b>{example}</p>
        </div>
      </section>)}
    </dialog>}
  </>;
}
