import React from "react";
import { sha256 } from "@noble/hashes/sha2.js";
import { bytesToHex } from "@noble/hashes/utils.js";
import { Button } from "../../../../packages/console-components/src/panel-kit";
import { FileFailure, type FileVersion } from "../../lib/files";
import { MemberPicker, type Recipient, type Team } from "./Access";
import type { Api } from "./use-files";

function fingerprint(value: unknown) {
  return bytesToHex(sha256(new TextEncoder().encode(JSON.stringify(value))));
}

// Keep only an opaque key and a binding to this exact request across reloads.
// The gateway owns the outcome. No replay is initiated by mounting the view.
export function SendToAgent({ item, api, scope, ...team }: Team & { item: FileVersion; api: Api; scope: string }) {
  const key = `meta-file-send:v1:${encodeURIComponent(scope)}:${fingerprint(item.file)}`;
  const [recipient, select] = React.useState<Recipient>();
  const [message, setMessage] = React.useState("");
  const [pending, setPending] = React.useState(() => {
    try { return sessionStorage.getItem(key); } catch { return null; }
  });
  const [notice, setNotice] = React.useState("");
  const [finished, setFinished] = React.useState(false);
  const [sending, setSending] = React.useState(false);
  const active = React.useRef<AbortController>(null);
  React.useEffect(() => () => active.current?.abort(), [key]);
  const binding = recipient && fingerprint([item.file, recipient, message]);
  const matches = !pending || pending.split("/")[1] === binding;

  function clearAttempt(operation: string) {
    try {
      if (sessionStorage.getItem(key) === operation) sessionStorage.removeItem(key);
      setPending(null);
    } catch {
      setNotice("This tab could not clear the saved retry. Check the conversation before sending again.");
    }
  }

  async function send(event: React.FormEvent) {
    event.preventDefault();
    if (!recipient || !matches || active.current || finished) return;
    const operation = pending ?? `${crypto.randomUUID()}/${binding}`;
    // A second pane might have started or settled a handoff since mount.
    try {
      const stored = sessionStorage.getItem(key);
      if (stored !== pending) {
        setPending(stored);
        setNotice("The handoff changed in another pane. Check the conversation first.");
        return;
      }
      sessionStorage.setItem(key, operation);
    } catch {
      setNotice("This tab could not keep a retry key. Nothing was sent.");
      return;
    }
    const controller = new AbortController();
    active.current = controller;
    setSending(true);
    setNotice("");
    try {
      const receipt = await api.sendToAgent(item.file, recipient.member, recipient.principal,
        message, operation.split("/")[0], controller.signal);
      if (controller.signal.aborted) return;
      setFinished(true);
      setNotice(`Gateway status for ${receipt.identity} · ${receipt.status.replaceAll("_", " ")}`);
      clearAttempt(operation);
    } catch (error) {
      if (controller.signal.aborted) return;
      if (!pending && error instanceof FileFailure && [400, 403, 404, 409, 422].includes(error.httpStatus)) {
        setNotice(error.kind === "unsupported"
          ? "Handoff unavailable. Check that the agent can start with comms and shared_files enabled, and that the gateway supports durable sends."
          : "The gateway refused this handoff. Check the recipient and their access to this version.");
        clearAttempt(operation);
      } else {
        setPending(operation);
      }
    } finally {
      active.current = null;
      setSending(false);
    }
  }

  return (
    <section>
      <details className="files-share">
        <summary>Send to agent</summary>
        <p>The agent must already have read access. Sending this version leaves permissions unchanged.</p>
        {notice && <p role="status">{notice}</p>}
        {finished
          ? <Button onClick={() => { setFinished(false); setNotice(""); select(undefined); setMessage(""); }}>New handoff</Button>
          : <form onSubmit={send}>
              <fieldset disabled={sending}>
                <MemberPicker {...team} api={api} label="Recipient" onChange={select} />
                <label>Message (optional)
                  <textarea value={message} onChange={event => setMessage(event.target.value)} />
                </label>
              </fieldset>
              {pending && <>
                <p role="alert">Delivery unconfirmed. Check the conversation first. Retry with the same recipient and message to reuse the original request.</p>
                <Button onClick={() => { setNotice(""); clearAttempt(pending); }} disabled={sending}>Clear retry after checking</Button>
              </>}
              <Button type="submit" variant="primary" disabled={sending || !recipient || !matches}>
                {sending ? "Sending…" : pending ? "Retry handoff" : `Send version ${item.file.revision}`}
              </Button>
            </form>}
      </details>
    </section>
  );
}
