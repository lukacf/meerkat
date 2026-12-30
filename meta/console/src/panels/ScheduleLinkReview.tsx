import React from "react";
import { Button } from "../../../packages/console-components/src/panel-kit";
import { scheduleRequest, takeScheduleLink, type ScheduleLink } from "../lib/schedule-link";
import type { ConsoleAgent } from "../types";

export function ScheduleLinkReview({ baseUrl, recipient, openDraft }: {
  baseUrl: string;
  recipient: (link: ScheduleLink) => ConsoleAgent | null;
  openDraft: (agent: ConsoleAgent, text: string) => void;
}) {
  const [link, setLink] = React.useState<ReturnType<typeof takeScheduleLink>>(null);
  const dialog = React.useRef<HTMLDialogElement>(null);
  const title = React.useId();
  React.useEffect(() => {
    const incoming = takeScheduleLink(baseUrl, window);
    if (incoming) setLink(incoming);
  }, [baseUrl]);
  React.useLayoutEffect(() => {
    const node = dialog.current;
    if (!node) return;
    node.showModal();
    return () => node.close();
  }, [link]);

  if (!link) return null;
  const agent = link === "invalid" ? null : recipient(link);
  const text = link === "invalid" ? "" : scheduleRequest(link);
  const dismiss = () => setLink(null);
  return (
    <dialog ref={dialog} aria-labelledby={title} className="schedule-link" onCancel={dismiss}>
      <h2 id={title}>Review schedule request</h2>
      {link === "invalid" ? <p>This link is incomplete or unsupported. Return to the installer for a new request.</p> :
        !agent ? <p>This console cannot open the requested team member for messaging. Check the team, your access and any staged files before reopening the link.</p> : <>
          <p>This link proposes a message to <strong>{agent.label} ({link.member})</strong> on <strong>{link.mob}</strong>.
            Check that this is the right team and workflow. Recurring work can incur model costs.</p>
          <blockquote>{text}</blockquote>
          <p>Opening a new chat tab saves an editable draft. Nothing is sent until you choose Send.</p>
        </>}
      <div className="schedule-link__actions">
        <Button onClick={dismiss}>Dismiss</Button>
        {agent && <Button variant="primary" onClick={() => { dismiss(); openDraft(agent, text); }}>Edit in chat</Button>}
      </div>
    </dialog>
  );
}
