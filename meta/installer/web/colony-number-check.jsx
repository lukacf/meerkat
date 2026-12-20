import React, { useMemo, useState } from "react";
import { excerptNumbers, messageNumbers, readerNumbers, withValueTotal } from "./colony-numbers.mjs";

export function numberTable(report) {
  const [columns] = report.table;
  return report.structured && columns.length === 3 &&
    columns[0] === "ID" && columns[1] === "Original" && columns[2] === "Value";
}

function fromReader(inputs) {
  let source;
  for (const input of inputs) {
    const parsed = readerNumbers(input.text);
    if (!parsed) continue;
    if (source) return { error: "Multiple input steps supplied extracts. Paste the original messages to check this table." };
    source = { ...parsed, label: input.member + " · " + input.step };
  }
  return source;
}

function difference(actual, expected) {
  const [columns] = expected.table;
  for (let i = 1; i <= Math.min(actual.rows, expected.rows); i++) {
    const column = columns.findIndex((_, j) => actual.table[i][j] !== expected.table[i][j]);
    if (column >= 0) return "First difference at row " + i + " in " + columns[column] + ".";
  }
  return actual.rows === expected.rows ? "" : "Expected " + expected.rows + " rows and found " + actual.rows + ".";
}

export function NumberCheck({ report, inputs = [], direct = false, disabled, children }) {
  // An earlier step cannot verify the selected extract or replace it.
  const reader = useMemo(() => direct ? null : fromReader(inputs), [direct, inputs]);
  const [format, setFormat] = useState("lines");
  const [draft, setDraft] = useState("");
  const [checked, setChecked] = useState(null);
  const [rebuilt, setRebuilt] = useState(null);
  const evidence = checked ?? reader;
  const source = useMemo(() => report.totals.length && evidence?.report
    ? withValueTotal(evidence.report) : evidence, [report, evidence]);
  const pending = draft !== "" && !checked;
  const mismatch = source?.report && difference(report, source.report);
  const usingSource = !!mismatch && rebuilt === source;
  const blocked = pending || !!source?.error || (!!mismatch && !usingSource);
  function edit(value) {
    setDraft(value);
    setChecked(null);
    setRebuilt(null);
  }
  return <>
    <section aria-label="Check number table">
      <h5>Check numbers against messages</h5>
      <p>Each match gets a row with the full message. IDs stay as text. This check uses ASCII digits,
        an optional + or - and a decimal point between digits. Commas split numbers.
        Digits in dates, mentions, links and ranges count too, so 5-10 gives 5 and -10.
        Messages without numbers produce no rows.</p>
      {direct && <p>Forge used only this extract. Earlier steps were not checked. The reader may have omitted or changed
        messages. A Slack read can miss older messages and thread replies. Check against the originals.</p>}
      {!checked && reader?.label && <p>Comparing with {reader.label} from this run.
        That model’s extract can omit or change messages. Paste the original to check it independently.</p>}
      <label>Original message format
        <select disabled={disabled} value={format} onChange={event => { setFormat(event.target.value); edit(draft); }}>
          <option value="lines">One ID and message per line</option>
          <option value="json">JSON array for multiline messages</option>
        </select>
      </label>
      <label>Original messages
        <textarea value={draft} disabled={disabled} autoComplete="off" spellCheck={false} rows={3}
          onChange={event => edit(event.target.value)} />
      </label>
      <p>{format === "json" ? <>Paste an array of messages like <code>{String.raw`[{"id":"007","text":"Sale -3\nNext +2"}]`}</code>.</>
        : "Paste one ID, a tab and the message per line."} The check runs in this browser.</p>
      <button type="button" className="setup-action" disabled={disabled || !pending}
        onClick={() => setChecked(format === "json" ? messageNumbers(draft) : excerptNumbers(draft))}>Check pasted messages</button>
      {draft && <button type="button" className="setup-action" disabled={disabled}
        onClick={() => edit("")}>Clear messages</button>}
      {pending ? <p role="status">Check or clear the pasted messages before downloading.</p>
        : source?.error ? <p role="alert">{source.error}</p>
        : !source ? <p>{direct ? "No independent check yet." : "Unchecked member table."} Paste messages to verify the rows.</p>
        : mismatch ? <>
          <p role="alert">{direct ? "The extracted table" : "The member’s table"} differs from the {checked ? "pasted messages" : "reader’s extract"}. {mismatch}</p>
          <button type="button" className="setup-action" disabled={disabled}
            onClick={() => setRebuilt(usingSource ? null : source)}>
            {usingSource ? (direct ? "Show extracted table" : "Show member table") : "Review rebuilt table"}
          </button>
          {usingSource && <p role="status">Showing rows rebuilt from the {checked ? "pasted messages" : "reader’s extract"}.
            The member’s reply stays unchanged.</p>}
        </> : <p role="status">All rows match the {checked ? "pasted messages" : "reader’s extract"} in order.</p>}
    </section>
    {children(usingSource ? source.report : report, blocked, usingSource ? "rebuilt" : "member")}
  </>;
}
