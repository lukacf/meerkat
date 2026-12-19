import React from "react";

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

export function PublicSearchDetails({ read }) {
  const search = read?.public_search;
  if (!search) return null;
  return <>
    <p>On each read, the agent can choose one of these exact phrases. Only these phrases can be sent
      as <code>{search.parameter}</code> to <code>{read.url}</code>. Keep confidential data out.</p>
    <ol>{search.phrases.map(phrase => <li key={phrase}><code>{phrase}</code></li>)}</ol>
  </>;
}
