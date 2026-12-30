import React from "react";
import { Button, IconButton } from "../../../../packages/console-components/src/panel-kit/button";
import { Chip } from "../../../../packages/console-components/src/panel-kit/chip";
import { useModalDialog } from "../../../../packages/console-components/src/panel-kit/use-modal-dialog";
import { Icon } from "../../icon";
import {
  expirationFor, lifetimes, manageTokens, presetLabels, presetOf, presets, tokenError,
  type Created, type Inventory, type Lifetime, type McpAvailability, type McpPermission,
  type McpPreset, type McpToken, type McpTokenOwner,
} from "../../lib/personal-mcp";
import { AccessSummary, Permissions, ScopeNotes } from "./Permissions";
import { Connection, CopyStatus, Secret } from "./Connection";

type Draft = {
  name: string;
  lifetime: Lifetime;
  date: string;
  preset: McpPreset;
  permissions: readonly McpPermission[];
  replacing?: McpToken;
};
type Revoke = Pick<McpToken, "id" | "name">;
type Page =
  | { kind: "list"; message?: string }
  | { kind: "new" | "review"; draft: Draft }
  | { kind: "created"; grant: Created; name: string; permissions: readonly McpPermission[]; replacing?: McpToken }
  | { kind: "revoke"; token: Revoke };

function draftFor(token?: McpToken): Draft {
  const permissions = token?.permissions ?? presets.read;
  const seconds = token?.expires_at ? String(token.expires_at - token.created_at) : null;
  const duration = lifetimes.find(([id]) => id === seconds)?.[0];
  const replacing = token && (token.status === "active" || token.status === "restricted") &&
    (token.expires_at === null || token.expires_at > Date.now() / 1000) ? token : undefined;
  // Preserve a custom cutoff when rotating. An ended token gets a fresh,
  // short lifetime instead of pre-filling a date in the past.
  const cutoff = replacing?.expires_at && !duration ? new Date(replacing.expires_at * 1000) : null;
  const date = cutoff ? new Date(cutoff.getTime() - cutoff.getTimezoneOffset() * 60000)
    .toISOString().slice(0, cutoff.getSeconds() ? 19 : 16) : "";
  const lifetime = token?.expires_at === null ? "never" : duration ?? (date ? "custom" : "3600");
  return { name: token?.name ?? "", lifetime, date, permissions, preset: presetOf(permissions), replacing };
}

function repeatedNames(tokens: McpToken[]): Set<string> {
  const seen = new Set<string>();
  const repeated = new Set<string>();
  for (const { name } of tokens) {
    if (seen.has(name)) repeated.add(name);
    seen.add(name);
  }
  return repeated;
}

function when(seconds: number): string {
  return new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}

function expires(seconds: number | null, now: number): string {
  if (seconds === null) return "Never expires";
  return (seconds <= now ? "Expired " : "Expires ") + when(seconds);
}

const statuses = { active: "Active", expired: "Expired", revoked: "Revoked", restricted: "Restricted" };

function TokenRow({ token, sameName, now, busy, onRevoke, onReplace }: {
  token: McpToken;
  sameName: boolean;
  now: number;
  busy: boolean;
  onRevoke: (token: Revoke) => void;
  onReplace: (token: McpToken) => void;
}) {
  const ended = token.expires_at !== null && token.expires_at <= now;
  const status = token.status !== "revoked" && ended ? "expired" : token.status;
  const revocable = status === "active" || status === "restricted";
  const label = status === "revoked" && token.revoked_at ? "Revoked " + when(token.revoked_at) : expires(token.expires_at, now);
  return (
    <li>
      <details className="mcp-token mcp-details" onToggle={({ currentTarget }) => {
        // A summary at the bottom of the list can expand entirely below
        // the viewport. Keep keyboard focus on it and show the metadata.
        if (currentTarget.open) currentTarget.scrollIntoView?.({ block: "nearest" });
      }}>
        <summary>
          <Icon name="i-chevron" />
          <span className="mcp-token__info">
            <strong>{token.name}</strong>
            {sameName && <span className="mcp-note">ID <code>…{token.id.slice(-8)}</code></span>}
            <span className="mcp-note">{presetLabels[presetOf(token.permissions)]} · {label}</span>
          </span>
          <Chip tone={status === "active" ? "ok" : status === "restricted" ? "warn" : "neutral"} dot>{statuses[status]}</Chip>
        </summary>
        <div className="mcp-token__body mcp-stack">
          <dl className="mcp-meta">
            <dt>Created</dt><dd>{when(token.created_at)}</dd>
            <dt>Last used</dt><dd>{token.last_used_at ? when(token.last_used_at) : "No use recorded since startup"}</dd>
            <dt>Token ID</dt><dd><code>{token.id}</code></dd>
          </dl>
          <AccessSummary permissions={token.permissions} />
          {status === "restricted" ? <p className="mcp-caution">The gateway’s current identity policy blocks this token. Revoke it to prevent reuse.</p> : null}
          <div className="mcp-actions">
            {revocable ? <Button disabled={busy} variant="danger" onClick={() => onRevoke(token)}>Revoke</Button> : null}
            <Button disabled={busy} icon={<Icon name="i-swap" />} onClick={() => onReplace(token)}>
              {revocable ? "Rotate token" : "Create similar"}
            </Button>
          </div>
        </div>
      </details>
    </li>
  );
}

function LifetimeNote({ draft }: { draft: Draft }) {
  if (draft.lifetime === "never") {
    return <p className="mcp-caution">Anyone with this token can use it until you revoke it. Signing out won’t end access.</p>;
  }
  return <p className="mcp-note">Tokens stay valid after sign-out. Choose the shortest lifetime your client needs.</p>;
}

function Editor({ draft, onChange }: { draft: Draft; onChange: (draft: Draft) => void }) {
  return (
    <div className="mcp-section">
      <div className="mcp-stack">
        <div className="mcp-fields">
          <label>Token name
            <input data-mcp-first required placeholder="e.g. Work laptop" maxLength={80}
              autoComplete="off" value={draft.name} onChange={event => onChange({ ...draft, name: event.target.value })} />
          </label>
          <label>Expiration
            <select value={draft.lifetime} onChange={event => onChange({ ...draft, lifetime: event.target.value as Lifetime })}>
              {lifetimes.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
            </select>
          </label>
        </div>
        {draft.name.includes("mcp_pat_") && <span role="alert" className="mcp-error">Use a label, never a token.</span>}
        {draft.lifetime === "custom" ? <label className="mcp-local">Expires at (local time)
          <input type="datetime-local" value={draft.date} step={draft.date.length > 16 ? 1 : 60} required
            onChange={event => onChange({ ...draft, date: event.target.value })} />
          {draft.date && !expirationFor(draft.lifetime, draft.date) ?
            <span className="mcp-error">Choose a future time within 366 days.</span> : null}
        </label> : null}
        <LifetimeNote draft={draft} />
      </div>
      <Permissions preset={draft.preset} permissions={draft.permissions}
        onChange={(preset, permissions) => onChange({ ...draft, preset, permissions })} />
    </div>
  );
}

function Review({ draft, user }: { draft: Draft; user: string }) {
  const expiry = expirationFor(draft.lifetime, draft.date);
  return (
    <div className="mcp-section">
      <div className="mcp-stack">
        <h3>{draft.name.trim()}</h3>
        <dl className="mcp-meta">
          <dt>Acts as</dt><dd>{user}</dd>
          <dt>Lifetime</dt><dd>{expiry?.kind === "at" ? when(expiry.epoch_seconds) : lifetimes.find(([id]) => id === draft.lifetime)?.[1]}</dd>
          <dt>Access</dt><dd>{presetLabels[presetOf(draft.permissions)]} · {draft.permissions.length} {draft.permissions.length === 1 ? "permission" : "permissions"}</dd>
        </dl>
        <AccessSummary permissions={draft.permissions} />
      </div>
      <div className="mcp-stack">
        <LifetimeNote draft={draft} />
        <ScopeNotes permissions={draft.permissions} />
        {!expiry && <p className="mcp-error" role="alert">This date has passed. Go back and choose a future date.</p>}
        <p>Every call uses your current permissions. Only give this token to a client you trust.</p>
      </div>
    </div>
  );
}

function availabilityNotice(availability: McpAvailability | undefined, secure: boolean): string | null {
  if (!secure) return "Open Console on this gateway over HTTPS or localhost to manage personal tokens.";
  if (availability === "disabled") return "MCP is off on this gateway. Ask the host to enable console_mcp and restart the gateway.";
  if (availability === "unknown") return "Could not check the gateway’s capabilities. Reconnect or reload Console to try again.";
  if (availability !== "scoped") return "This gateway does not offer personal tokens to this account. Use a personal sign-in on a writable Console with MCP enabled.";
  return null;
}

type Props = {
  owner: McpTokenOwner;
  endpoint: URL | null;
  user: string;
  onClose: () => void;
};

export function McpAccessDialog({ owner, endpoint, user, onClose }: Props) {
  const titleId = React.useId();
  const close = React.useRef<HTMLButtonElement>(null);
  const dialog = useModalDialog(close);
  const body = React.useRef<HTMLDivElement>(null);
  const [inventory, setInventory] = React.useState<Inventory>();
  const [error, setError] = React.useState("");
  const [busy, setBusy] = React.useState(false);
  const [now, setNow] = React.useState(() => Date.now() / 1000);
  const [page, setPage] = React.useState<Page>({ kind: "list" });
  const request = React.useRef<AbortController | null>(null);
  const notice = availabilityNotice(owner.availability, !!endpoint);

  async function run<T>(send: (url: URL, controller: AbortController) => Promise<T>, apply: (result: T) => void, changing: boolean) {
    if (!endpoint || notice || request.current) return;
    const controller = new AbortController();
    request.current = controller;
    setBusy(true);
    setError("");
    try {
      const result = await send(endpoint, controller);
      if (request.current === controller) {
        setNow(Date.now() / 1000);
        apply(result);
      }
    } catch (reason) {
      if (request.current === controller) {
        // A refresh can fail because the browser now belongs to a
        // different account. Drop the old owner's inventory immediately.
        if (!changing) setInventory(undefined);
        setError(tokenError(reason, changing));
      }
    } finally {
      if (request.current === controller) {
        request.current = null;
        setBusy(false);
      }
    }
  }

  function refresh() {
    void run((url, controller) => manageTokens(url, owner.callerScope, { action: "list" }, controller), setInventory, false);
  }

  // The dialog is keyed by gateway and caller. A switch forgets a newly
  // issued secret and discards any outstanding response.
  React.useEffect(() => {
    if (page.kind === "list") refresh();
    return () => {
      request.current?.abort();
      request.current = null;
    };
  }, [page.kind]);

  // A list of long-lived credentials needs no polling. Wake up at the
  // next deadline, including an absolute expiration being reviewed.
  const deadlines = page.kind === "list" && inventory
    ? [inventory.legacy_expires_at, ...inventory.tokens.map(token => token.expires_at)]
    : page.kind === "created" ? [page.grant.expires_at]
    : (page.kind === "new" || page.kind === "review") && page.draft.lifetime === "custom"
      ? [Date.parse(page.draft.date) / 1000] : [];
  const next = Math.min(...deadlines.filter((at): at is number => at !== null && at > now));
  React.useEffect(() => {
    if (!Number.isFinite(next)) return;
    const tick = () => setNow(Date.now() / 1000);
    const timer = setTimeout(tick, Math.min(2147483647, Math.max(1, next * 1000 - Date.now())));
    document.addEventListener("visibilitychange", tick);
    return () => {
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [next, now]);

  const expired = page.kind === "created" && page.grant.expires_at !== null && page.grant.expires_at <= now;
  React.useLayoutEffect(() => {
    if (body.current) body.current.scrollTop = 0;
    (body.current?.querySelector<HTMLElement>("[data-mcp-first]") ?? dialog.current?.querySelector<HTMLElement>("h2"))?.focus({ preventScroll: true });
  }, [page.kind, dialog]);

  function go(next: Page) {
    if (request.current) return;
    setError("");
    setNow(Date.now() / 1000);
    if (next.kind === "list") setInventory(undefined);
    setPage(next);
  }
  function showTokens(message?: string) {
    if (request.current) return;
    go({ kind: "list", message });
  }
  function create(draft: Draft) {
    const expiration = expirationFor(draft.lifetime, draft.date);
    if (!expiration) {
      setError("Choose a future expiration date within 366 days.");
      return;
    }
    const name = draft.name.trim();
    void run((url, controller) => manageTokens(url, owner.callerScope, {
      action: "create", name, permissions: draft.permissions, expiration,
    }, controller), grant => setPage({ kind: "created", name, grant, permissions: draft.permissions, replacing: draft.replacing }), true);
  }
  function revoke(token: Revoke) {
    void run((url, controller) => manageTokens(url, owner.callerScope,
      token.id ? { action: "revoke_named", id: token.id } : { action: "revoke" }, controller), () => {
      // Refresh authoritative timestamps and include a newly rotated token.
      setInventory(undefined);
      setPage({ kind: "list", message: "Token revoked." });
    }, true);
  }
  const editing = page.kind === "new" || page.kind === "review" ? page.draft : undefined;
  const valid = editing && !!editing.name.trim() && !editing.name.includes("mcp_pat_") &&
    editing.permissions.length > 0 && !!expirationFor(editing.lifetime, editing.date);
  const title = page.kind === "list" ? "MCP access" :
    page.kind === "new" ? (page.draft.replacing ? "Rotate token" : "New personal token") :
    page.kind === "review" ? "Review access" : page.kind === "created" ? "Token created" : "Revoke token?";
  const legacy = inventory?.legacy_expires_at;
  const duplicates = React.useMemo(() => repeatedNames(inventory?.tokens ?? []), [inventory]);
  const edit = (draft: Draft) => go({ kind: "new", draft });
  const askRevoke = (token: Revoke) => go({ kind: "revoke", token });

  return (
    <dialog ref={dialog} className="mcp-access" aria-labelledby={titleId}
      onCancel={event => { event.preventDefault(); onClose(); }}
      onKeyDown={event => {
        event.stopPropagation();
        if (event.key === "Escape" && !event.nativeEvent.isComposing) { event.preventDefault(); onClose(); }
      }}>
      <div className="mcp-heading">
        <span className="mcp-heading__sign"><Icon name={page.kind === "created" ? "i-check" : "i-terminal"} /></span>
        <div>
          <h2 id={titleId} tabIndex={-1}>{title}</h2>
          <p>{page.kind === "list" ? user : "Personal MCP access"}</p>
        </div>
        <IconButton ref={close} label="Close MCP access" glyph="close" onClick={onClose} />
      </div>
      <div className="mcp-body" ref={body}>
        <CopyStatus>
        {notice ? <p className="mcp-caution">{notice}</p> : page.kind === "list" ? (
          <div className="mcp-section">
            {endpoint && <Connection endpoint={endpoint.href} />}
            <section className="mcp-stack" aria-label="Personal tokens">
              <div className="mcp-line">
                <h3>Personal tokens</h3>
                <div className="mcp-actions">
                  <IconButton glyph="refresh" label="Refresh tokens" disabled={busy} onClick={refresh} />
                  <Button variant="primary" icon={<Icon name="i-plus" />} disabled={busy || !inventory}
                    onClick={() => edit(draftFor())}>New token</Button>
                </div>
              </div>
              {page.message && <p role="status">{page.message}</p>}
              {busy && <p role="status">Loading tokens…</p>}
              {inventory && <>
                {!inventory.durable && <p className="mcp-caution">This gateway keeps tokens in memory. All tokens stop working on restart.</p>}
                {legacy && legacy > now ? (
                  <div className="mcp-line mcp-legacy">
                    <div><strong>Legacy token</strong><p>Send and read · {expires(legacy, now)} or at sign-out</p></div>
                    <Button disabled={busy} onClick={() => askRevoke({ name: "Legacy token", id: "" })}>Revoke</Button>
                  </div>
                ) : null}
                {inventory.tokens.length ? (
                  <ul className="mcp-tokens">{inventory.tokens.map(token => (
                    <TokenRow key={token.id} token={token} sameName={duplicates.has(token.name)} now={now} busy={busy}
                      onReplace={old => edit(draftFor(old))} onRevoke={askRevoke} />
                  ))}</ul>
                ) : !legacy || legacy <= now ? (
                  <div className="mcp-empty">
                    <Icon name="i-shield" />
                    <strong>No personal tokens yet</strong>
                    <p>Create a token for each client so you can revoke them separately.</p>
                  </div>
                ) : null}
              </>}
            </section>
          </div>
        ) : page.kind === "new" || page.kind === "review" ? (
          <>
            {page.draft.replacing && <p className="mcp-caution">Switch your client to the new token, then revoke the old one. Creating a replacement leaves the old token unchanged.</p>}
            {inventory && !inventory.durable && <p className="mcp-caution">This token will stop working when the gateway restarts.</p>}
            {page.kind === "new" ? <Editor draft={page.draft} onChange={edit} /> : <Review draft={page.draft} user={user} />}
          </>
        ) : page.kind === "created" ? (
          <div className="mcp-section">
            <div className="mcp-stack">
              <h3>{page.name}</h3>
              <p>{expires(page.grant.expires_at, now)} · ID <code>{page.grant.id}</code></p>
              {expired ? <p className="mcp-caution">This token expired. Create a new token to connect.</p> : <>
                <Secret value={page.grant.token} />
                <p className="mcp-caution">Save this token securely before copying the setup. You won’t see it again.</p>
              </>}
              {page.replacing && <p>Once the client connects, revoke the old token <code>{page.replacing.id}</code>.</p>}
            </div>
            {endpoint && <Connection endpoint={endpoint.href} permissions={page.permissions} expanded />}
          </div>
        ) : page.kind === "revoke" ? (
          <div className="mcp-stack">
            <h3>{page.token.name}</h3>
            {page.token.id && <code>{page.token.id}</code>}
            <p>Clients using this token will lose access immediately. Scheduled messages and work already submitted will continue.</p>
          </div>
        ) : null}
        </CopyStatus>
      </div>
      {error && <div className="mcp-error" role="alert">{error}
        {page.kind === "list" ? <Button size="sm" onClick={refresh}>Retry</Button> :
          <Button size="sm" onClick={() => showTokens()}>Check tokens</Button>}
      </div>}
      {!notice && page.kind !== "list" && (
        <div className="mcp-footer">
          {page.kind === "new" ? <>
            <Button onClick={() => go({ kind: "list" })}>Cancel</Button>
            <Button variant="primary" disabled={!valid} onClick={() => go({ kind: "review", draft: page.draft })}>Review access</Button>
          </> : page.kind === "review" ? <>
            <Button disabled={busy} onClick={() => edit(page.draft)}>Back</Button>
            <Button variant="primary" disabled={busy || !valid || !!error} onClick={() => create(page.draft)}>{busy ? "Creating…" : "Create token"}</Button>
          </> : page.kind === "revoke" ? <>
            <Button disabled={busy} onClick={() => go({ kind: "list" })}>Cancel</Button>
            <Button variant="danger" disabled={busy} onClick={() => revoke(page.token)}>{busy ? "Revoking…" : "Revoke token"}</Button>
          </> : page.kind === "created" ? <>
            {page.replacing && <Button onClick={() => askRevoke(page.replacing!)}>Revoke old token</Button>}
            <Button variant="primary" onClick={() => showTokens()}>Done</Button>
          </> : null}
        </div>
      )}
    </dialog>
  );
}
