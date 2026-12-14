import React from "react";
import { CONSOLE_REST_PATHS } from "../lib/contract";
import { Button } from "../../../packages/console-components/src/panel-kit/button";

export interface McpTokenOwner {
  baseUrl: string;
  callerScope: string;
}
type Action = "issue" | "revoke" | "status";
type Grant = { expires_at: number | null; token?: string };

/** Credentials stay out of the generic RPC history, error messages, browser
 * storage and the URL. Closing the identity popover forgets the only copy. */
export function PersonalMcpToken({ baseUrl, callerScope }: McpTokenOwner): React.JSX.Element | null {
  const [grant, setGrant] = React.useState<Grant>();
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState(false);
  const pending = React.useRef<AbortController | null>(null);
  React.useEffect(() => () => pending.current?.abort(), []);
  React.useEffect(() => {
    if (!grant?.expires_at) return;
    const timer = setTimeout(() => setGrant({ expires_at: null }), Math.max(0, grant.expires_at * 1000 - Date.now()));
    return () => clearTimeout(timer);
  }, [grant]);
  const endpoint = new URL(baseUrl + CONSOLE_REST_PATHS.mcp, window.location.href);
  if (endpoint.origin !== window.location.origin || endpoint.username || endpoint.password ||
      endpoint.search || endpoint.hash || !callerScope ||
      (endpoint.protocol !== "https:" && !["localhost", "127.0.0.1", "[::1]"].includes(endpoint.hostname))) return null;

  async function manage(action: Action): Promise<void> {
    if (pending.current) return;
    const controller = new AbortController();
    pending.current = controller;
    const timeout = setTimeout(() => controller.abort(), 15000);
    setBusy(true);
    setError(false);
    setGrant(undefined);
    try {
      const response = await fetch(new URL(baseUrl + CONSOLE_REST_PATHS.mcpToken, window.location.href).href, {
        method: "POST", mode: "same-origin", credentials: "same-origin",
        redirect: "error", cache: "no-store", signal: controller.signal,
        headers: { "content-type": "application/json", "x-meerkat-console": "personal-mcp" },
        body: JSON.stringify({ action, expected_caller_scope: callerScope }),
      });
      if (!response.ok) throw new Error();
      const value: Grant = await response.json();
      if (value.expires_at !== null && !Number.isSafeInteger(value.expires_at)) throw new Error();
      if (action === "issue" && (!value.expires_at || !value.token?.match(/^mcp_pat_[a-zA-Z0-9_-]{43}$/))) throw new Error();
      if (!controller.signal.aborted) {
        setGrant({ expires_at: value.expires_at, ...(action === "issue" ? { token: value.token } : {}) });
      }
    } catch {
      setError(true);
    } finally {
      clearTimeout(timeout);
      pending.current = null;
      setBusy(false);
    }
  }

  return (
    <section className="meta-topbar__mcp" aria-label="Personal MCP access">
      {grant ? <>
        <strong>Personal MCP token</strong>
        <span>Connect to <code>{endpoint.href}</code> with a bearer token. The client can list agents, read timelines and send messages as you.</span>
        {grant.expires_at ? <span>Expires by {new Date(grant.expires_at * 1000).toLocaleTimeString()} or when you sign out.</span>
          : <span>Valid for up to one hour, while signed in.</span>}
        {grant.token ? <>
          <label>Copy now. Closing hides this token.
            <input aria-label="Personal MCP token" autoFocus autoComplete="off" spellCheck={false} readOnly value={grant.token} onFocus={(event) => event.currentTarget.select()} />
          </label>
          <Button size="sm" onClick={() => setGrant({ expires_at: grant.expires_at })}>Hide token</Button>
        </> : null}
        {grant.expires_at ?
          <Button size="sm" onClick={() => void manage("revoke")}>Revoke token</Button> :
          <Button size="sm" onClick={() => void manage("issue")}>Generate token</Button>}
      </> : <>
        {error ? <span role="alert">Could not confirm token status. Check again before using the token.</span> : null}
        <Button size="sm" disabled={busy} onClick={() => void manage("status")}>{busy ? "Checking…" : "Personal MCP token"}</Button>
      </>}
    </section>
  );
}
