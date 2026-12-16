import React from "react";
import { Button } from "../../../../packages/console-components/src/panel-kit/button";
import { copyTextToClipboard } from "../../../../packages/console-components/src/shared";
import { permissionGroups, type McpPermission } from "../../lib/personal-mcp";
import { Icon } from "../../icon";

// Keep a single clipboard receipt. A config copy immediately retires a
// token receipt, without retaining its secret in shared state.
const Receipt = React.createContext<readonly [string, (id: string) => void]>(["", () => {}]);

export function CopyStatus({ children }: { children: React.ReactNode }) {
  const receipt = React.useState("");
  return <Receipt.Provider value={receipt}>{children}</Receipt.Provider>;
}

function Copy({ value, label, secret, onDenied }: {
  value: string;
  label: string;
  secret?: boolean;
  onDenied?: () => void;
}) {
  const id = React.useId();
  const [last, notify] = React.useContext(Receipt);
  const [status, setState] = React.useState<"idle" | "copied" | "manual">("idle");
  const state = last === id ? status : "idle";
  React.useEffect(() => {
    if (state !== "copied") return;
    const timer = setTimeout(() => setState("idle"), 3000);
    return () => clearTimeout(timer);
  }, [state]);
  async function copy() {
    try {
      // The kit's fallback writes text to a temporary DOM node. Keep
      // secrets out of the DOM until the person explicitly reveals one.
      if (secret) await navigator.clipboard.writeText(value);
      else if (!await copyTextToClipboard(value)) throw new Error();
      notify(id);
      setState("copied");
    } catch {
      notify(id);
      setState("manual");
      onDenied?.();
    }
  }
  return (
    <div className="mcp-copy">
      <Button variant={secret ? "primary" : "default"} aria-label={label}
        icon={<Icon name={state === "copied" ? "i-check" : "i-copy"} />} onClick={() => void copy()}>
        {state === "copied" ? "Copied" : secret ? "Copy token" : "Copy"}
      </Button>
      <span role="status" className={state === "manual" ? "mcp-copy__manual" : "mcp-sr"}>
        {state === "manual" ? (secret ? "Copy manually. Reveal if hidden." : "Select and copy manually.") : state === "copied" ? "Copied to clipboard" : ""}
      </span>
    </div>
  );
}

function clientConfig(endpoint: string, client: "codex" | "vscode", area: string): string {
  const areas = area ? { "X-Meerkat-MCP-Areas": area } : {};
  if (client === "codex") {
    return [
      "[mcp_servers.meerkat]",
      "url = " + JSON.stringify(endpoint),
      'bearer_token_env_var = "MEERKAT_MCP_TOKEN"',
      ...(area ? ['http_headers = { "X-Meerkat-MCP-Areas" = ' + JSON.stringify(area) + ' }'] : []),
    ].join("\n");
  }
  return JSON.stringify({
    inputs: [{ id: "meerkat-token", type: "promptString", description: "Meerkat token", password: true }],
    servers: { meerkat: { type: "http", url: endpoint, headers: { ...areas, Authorization: "Bearer ${input:meerkat-token}" } } },
  }, null, 2);
}

type ConnectionProps = { endpoint: string; permissions?: readonly McpPermission[] };

function ClientSetup({ endpoint, permissions }: ConnectionProps) {
  const [client, setClient] = React.useState<"codex" | "vscode">("codex");
  const [area, setArea] = React.useState("");
  const config = clientConfig(endpoint, client, area);
  const groups = permissionGroups.filter(group => !permissions || permissions.includes(group.read) ||
    ("write" in group && permissions.includes(group.write)))
    .map(group => ({ title: group.title, area: group.read.replace(/_read$/, "") }));
  const pairs = [
    { title: "Agents + conversations", areas: ["agents", "conversations"] },
    { title: "WorkGraph + approvals", areas: ["workgraph", "approvals"] },
  ].filter(pair => pair.areas.every(key => groups.some(group => group.area === key)));
  return (
    <div className="mcp-stack mcp-setup">
      <div className="mcp-line">
        <div className="mcp-segment" role="group" aria-label="Client configuration">
          <Button size="sm" aria-pressed={client === "codex"} onClick={() => setClient("codex")}>Codex</Button>
          <Button size="sm" aria-pressed={client === "vscode"} onClick={() => setClient("vscode")}>VS Code</Button>
        </div>
        {groups.length > 1 && <label className="mcp-area">
          Show
          <select aria-label="Show tools" value={area} onChange={event => setArea(event.target.value)}>
            <option value="">All allowed tools</option>
            {pairs.length > 0 && <optgroup label="Common combinations">
              {pairs.map(pair => <option key={pair.title} value={pair.areas.join(",")}>{pair.title}</option>)}
            </optgroup>}
            <optgroup label="One area">
              {groups.map(group => <option key={group.area} value={group.area}>{group.title}</option>)}
            </optgroup>
          </select>
        </label>}
        <Copy key={client + area} value={config} label="Copy configuration" />
      </div>
      {area && <p>Filters tool discovery and calls for this client. The token keeps its original permissions.</p>}
      <pre tabIndex={0} aria-label="Client configuration example">{config}</pre>
      {client === "codex" ?
        <p>Add to <code>~/.codex/config.toml</code>. Set <code>MEERKAT_MCP_TOKEN</code> in Codex’s environment and restart Codex.</p> :
        <p>Use in <code>.vscode/mcp.json</code>. Enter the token at the password prompt.</p>}
      <p>For other clients, choose Streamable HTTP and send <code>Authorization: Bearer &lt;token&gt;</code>. Keep the token out of the URL.</p>
    </div>
  );
}

export function Connection({ endpoint, permissions, expanded = false }: ConnectionProps & { expanded?: boolean }) {
  return (
    <section className="mcp-connect mcp-stack" aria-label="Gateway connection">
      <div className="mcp-line">
        <h3>Endpoint</h3>
        <span className="mcp-note">Streamable HTTP</span>
      </div>
      <div className="mcp-value">
        <Icon name="i-link" />
        <code>{endpoint}</code>
        <Copy value={endpoint} label="Copy endpoint" />
      </div>
      <details open={expanded} className="mcp-details">
        <summary><Icon name="i-chevron" />Client setup</summary>
        <ClientSetup endpoint={endpoint} permissions={permissions} />
      </details>
    </section>
  );
}

export function Secret({ value }: { value: string }) {
  const [visible, setVisible] = React.useState(false);
  const [manual, setManual] = React.useState(false);
  const input = React.useRef<HTMLInputElement>(null);
  React.useLayoutEffect(() => {
    if (visible && manual) {
      input.current?.focus();
      input.current?.select();
    }
  }, [visible, manual]);
  return (
    <div className="mcp-value mcp-secret">
      {visible ? <input ref={input} value={value} aria-label="Personal MCP token" spellCheck={false} readOnly
        autoComplete="off" autoCapitalize="off" onFocus={event => event.currentTarget.select()} /> :
        <code aria-label="Hidden token">mcp_pat_••••••••••••</code>}
      <Button variant="ghost" aria-pressed={visible} onClick={() => setVisible(!visible)}>{visible ? "Hide" : "Reveal"}</Button>
      <Copy label="Copy token" secret value={value} onDenied={() => setManual(true)} />
    </div>
  );
}
