import React, { useState } from "react";

export function Field({ label, value, onChange, children, ...props }) {
  const Control = children ? "select" : "input";
  return <label className="field">
    <span>{label}</span>
    <Control autoComplete="off" spellCheck={false} value={value ?? ""}
      onChange={event => onChange(event.target.value)} {...props}>{children || null}</Control>
  </label>;
}

export function Action({ primary, ...props }) {
  return <button type="button" className={primary ? "setup-action primary" : "setup-action"} {...props} />;
}

export function RegistryNpm({ item }) {
  return <>
    <p>MCP Registry · <bdi>{item.name}</bdi> · <bdi>{item.version}</bdi></p>
    <p>npm release · <code>{item.package}@{item.package_version}</code></p>
  </>;
}

export function CopyableText({ text, label }) {
  const [notice, setNotice] = useState("");
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setNotice("Copied.");
    } catch {
      setNotice("Select the text above to copy it manually.");
    }
  }
  return <>
    <pre tabIndex={0}>{text}</pre>
    <button type="button" className="setup-action" onClick={copy}>{label}</button>
    {notice && <p role="status">{notice}</p>}
  </>;
}

export function PublicSearchDetails({ read }) {
  const search = read?.public_search;
  if (!search) return null;
  return <>
    <p>On each read, the agent can choose one of these exact phrases. Only these phrases can be sent
      as <code>{search.parameter}</code> to <code>{read.url}</code>. Keep confidential data out.</p>
    <ol>{search.phrases.map(phrase => <li key={phrase}><code>{phrase}</code></li>)}</ol>
  </>;
}
