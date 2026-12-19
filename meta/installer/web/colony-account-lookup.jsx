import React, { useState } from "react";
import { Action, Field } from "./colony-services-fields.jsx";
import { endpointHost, slackAddress } from "./colony-services.mjs";

const problems = new Map([
  ["sign_in", "Sign-in was not confirmed. Check the account in the provider’s browser window before trying again."],
  ["verification", "Core could not verify the account. Check that the provider supports OpenID Connect user information."],
  ["listing", "The host could not confirm a usable tool list. Check the service and its supported operations."],
  ["unavailable", "Account discovery is unavailable. Check the endpoint and whether this service accepts new OAuth clients."],
]);

function exactKeys(value, keys) {
  return value && typeof value === "object" && !Array.isArray(value) &&
    Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key));
}

// A lookup may omit hints for any operation. Reject the entire response if
// any included hint is ambiguous or carries more than structural information.
function checkedInputs(inputs, operations) {
  if (!Array.isArray(inputs) || !inputs.length || inputs.length > operations.length) return;
  const available = new Set(operations);
  const byOperation = new Map();
  let total = 0;
  for (const input of inputs) {
    if (!exactKeys(input, ["operation", "fields"]) || !available.delete(input.operation)) return;
    const { fields } = input;
    if (!Array.isArray(fields) || !fields.length || fields.length > 16) return;
    total += fields.length;
    if (total > 128) return;
    const names = new Set();
    for (const field of fields) {
      if (!exactKeys(field, ["name", "type", "required"]) ||
          typeof field.name !== "string" || !/^[A-Za-z][A-Za-z0-9_-]{0,63}$/.test(field.name) ||
          names.has(field.name) || !["string", "integer", "boolean"].includes(field.type) ||
          typeof field.required !== "boolean") return;
      names.add(field.name);
    }
    byOperation.set(input.operation, fields);
  }
  return byOperation;
}

function checked(result, url) {
  if (result?.url === url) {
    const { account, operations, lookup_failed } = result;
    if (exactKeys(result, ["url", "lookup_failed"]) && problems.has(lookup_failed))
      return { problem: problems.get(lookup_failed) };
    const hasInputs = Object.hasOwn(result, "inputs");
    const keys = hasInputs ? ["url", "account", "operations", "inputs"] : ["url", "account", "operations"];
    if (exactKeys(result, keys) && typeof account === "string" && /^[!-~]{1,255}$/.test(account) &&
        Array.isArray(operations) && operations.length > 0 && operations.length <= 128 &&
        new Set(operations).size === operations.length &&
        operations.every(op => typeof op === "string" && /^[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,63}$/.test(op))) {
      const inputs = hasInputs ? checkedInputs(result.inputs, operations) : new Map();
      if (inputs) return { account, operations, inputs };
    }
  }
  return { problem: "The account lookup did not match this service. Check the endpoint before trying again." };
}

// Mounted for one source and endpoint only. Keep private account and operation
// choices out of the draft (and of Finder) until the operator copies a pair.
export function AccountLookup({ url, run, change }) {
  const [confirm, setConfirm] = useState("");
  const [result, setResult] = useState(null);
  const [selected, setSelected] = useState("");
  const [waiting, setWaiting] = useState(false);
  const domain = endpointHost(url);
  if (!domain || slackAddress(url)) return null;
  if (new URL(url).href !== url)
    return <p role="alert">Add a trailing slash to the root endpoint before signing in.</p>;
  if (domain.startsWith("[") || /^[0-9.]+$/.test(domain)) return null;
  const fields = result?.inputs?.get(selected);
  const required = fields?.filter(field => field.required) ?? [];
  const phrase = "sign in " + domain;
  async function lookup() {
    if (waiting || confirm !== phrase) return;
    setWaiting(true);
    setConfirm("");
    setSelected("");
    setResult(null);
    try {
      await run({ action: "lookup_account", url, confirm }, value => setResult(checked(value, url)));
    } finally {
      setWaiting(false);
    }
  }
  return <details>
    <summary>Find my account and list tools</summary>
    <p>Check <code>{url}</code> with the publisher first. The host will open your browser for a
      temporary sign-in and request tool names and available input hints. No tool runs and no member gets access.</p>
    <p>The provider may register an OAuth client and retain permissions you approve there.
      Check the requested scopes. You’ll sign in again for the saved service.</p>
    {result?.operations ? <>
      <p>Verified account subject ID · <code>{result.account}</code></p>
      <p>These names come from the service. Check what the operation does and which inputs it
        requires before choosing a read.</p>
      <Field label="Available operations" value={selected} onChange={setSelected}>
        <option value="">Choose a read-only operation…</option>
        {result.operations.map(op => <option key={op} value={op}>{op}</option>)}
      </Field>
      {fields && <>
        <h4>Input hints from the service</h4>
        <p>These hints may be incomplete. Check the fields and read scope with the provider.
          Use public identifiers for strings. Never enter secrets or private data.</p>
        <ul>{fields.map(field => <li key={field.name}>
          <code>{field.name}</code> · {field.type} · {field.required ? "required" : "optional"}
        </li>)}</ul>
        {required.length > 0 && <p>Copying required fields leaves their values blank for you to fill in.</p>}
      </>}
      <Action disabled={!result.operations.includes(selected)}
        onClick={() => change({ operation: selected, account: result.account })}>Fill account and operation</Action>
      {required.length > 0 && <Action onClick={() => change({
        operation: selected, account: result.account,
        args: required.map(({ name, type }) => ({ name, type: type === "string" ? "identifier" : type, value: "" })),
      })}>Fill account, operation and required fields</Action>}
      <Action onClick={() => setResult(null)}>Discard lookup</Action>
    </> : <>
      {result?.problem && <p role="alert">{result.problem}</p>}
      <Field label={"Type “" + phrase + "” to confirm"} value={confirm} onChange={setConfirm} />
      <Action disabled={waiting || confirm !== phrase} onClick={lookup}>Sign in and list tools</Action>
      {waiting && <p role="status">Waiting for the host. Complete sign-in in the provider’s window.</p>}
    </>}
  </details>;
}
