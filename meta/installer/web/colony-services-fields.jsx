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
