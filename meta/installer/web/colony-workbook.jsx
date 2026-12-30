import React, { useState } from "react";
import { downloadWorkbook, reviewPipeTable, reviewWorkbook, workbookSourceText } from "./colony-workbook.mjs";
import { messageNumbers, readerNumbers } from "./colony-numbers.mjs";
import { NumberCheck, numberTable } from "./colony-number-check.jsx";

const pageSize = 10;

function SourceComparison({ source, history, disabled }) {
  const [member, select] = useState(history.members.length === 1 ? history.members[0] : "");
  const [checking, setChecking] = useState(false);
  const [message, setMessage] = useState("");
  async function compare() {
    setMessage("");
    setChecking(true);
    try {
      const receipts = await history.recent(member);
      if (!receipts) throw new Error();
      const complete = receipts.reads.filter(row => row.text_sha256);
      const windowNote = receipts.more_reads || receipts.earlier_messages ? " Earlier history was outside this check." : "";
      if (!complete.length) {
        setMessage("No complete public read with a text fingerprint is available in these receipts." + windowNote);
        return;
      }
      const bytes = new TextEncoder().encode(source);
      const digest = await crypto.subtle.digest("SHA-256", bytes);
      const hex = Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("");
      const matches = complete.filter(row => row.returned_bytes === bytes.length && row.text_sha256 === hex);
      const result = matches.length
        ? "Exact source text match for " + member + " · " + [...new Set(matches.map(row => row.tool))].join(", ")
        : "No exact match among the available complete public reads for " + member;
      setMessage(result + ". Compared " + complete.length + " of " + receipts.reads.length + " recent reads." + windowNote);
    } catch {
      setMessage("Source comparison unavailable. Check the member’s recent public reads and try again.");
    } finally {
      setChecking(false);
    }
  }
  return <section aria-label="Compare workbook source">
    <h5>Check the original lines</h5>
    <p>Compare Source and any repeated Heading with up to eight recent public reads in a member’s current session.
      The local host returns fingerprints. Your table stays in this browser. No new service call is made.</p>
    <label>Member who read the source<select value={member} disabled={disabled || checking}
      onChange={event => { select(event.target.value); setMessage(""); }}>
      {history.members.length > 1 && <option value="">Choose a member…</option>}
      {history.members.map(id => <option key={id}>{id}</option>)}
    </select></label>
    <button type="button" className="setup-action" disabled={disabled || checking || !member}
      onClick={compare}>Compare source lines</button>
    {message && <p role="status">{message}</p>}
    <p>A match checks the copied lines only. The read may belong to a different run.
      Verify the other columns, calculations and source coverage separately.</p>
  </section>;
}

export function WorkbookExport({ output, disabled, history, inputs }) {
  const [preview, setPreview] = useState(null);
  const { text, member, step } = output;
  function review() {
    const report = reviewWorkbook(text);
    const extract = report?.structured ? null : readerNumbers(text, { direct: true });
    const columns = report?.structured || extract ? null : reviewPipeTable(text);
    setPreview({ text, report, inputs, extract, columns, source: history ? workbookSourceText(report) : null });
  }
  if (preview?.text !== text) return <button type="button" className="setup-action" disabled={disabled}
    onClick={review}>Review Excel download</button>;
  const { report, extract, columns } = preview;
  const choose = (columns || extract?.report) && !preview.format;
  const direct = preview.format === "numbers";
  const table = direct ? extract.report : preview.format === "columns" ? columns : report;
  const close = <button type="button" className="setup-action" onClick={() => setPreview(null)}>Close preview</button>;
  if (!report && !columns && !extract?.report) return <div>
    {extract?.error && <p role="alert">{extract.error}</p>}
    <p role="status">This result cannot fit safely in a workbook. Copy the original or request a smaller table.</p>
    {close}
  </div>;
  return <section className="portable-workflows" aria-label="Excel preview">
    <h4>report.xlsx · {member} · {step}</h4>
    <p>Review the member’s reply against your source. This download stays in your browser.
      No services are called and no access is granted.</p>
    {extract?.error && <p role="alert">Cannot build a number table. {extract.error}</p>}
    {choose && <>
      {columns ? <p>Review this Markdown table as separate columns or keep the original lines.
        Column view removes surrounding spaces and the separator line.
        {columns.numeric.length ? <> Numeric columns · <bdi>{columns.numeric.join(", ")}</bdi>. Check identifiers before downloading.</>
          : " All cells stay as text."}</p> :
      <p>Forge found {extract.report.rows} {extract.report.rows === 1 ? "number" : "numbers"} in this extract.
        Review one row per number with the full message and its ID.</p>}
      <div className="portable-export-actions">
        <button type="button" className="setup-action primary" disabled={disabled}
          onClick={() => setPreview({ ...preview, format: columns ? "columns" : "numbers" })}>
          {columns ? "Review table columns" : "Review number table"}
        </button>
        {report ? <button type="button" className="setup-action" disabled={disabled}
          onClick={() => setPreview({ ...preview, format: "text" })}>Review reply as text</button> :
          <p>The raw reply is too large for a text workbook.</p>}
        {close}
      </div>
    </>}
    {history && preview.source === null && report?.structured && report.table[0].includes("Source") &&
      <p>To compare with a public read, use one line of text per Source cell. If you include Heading,
        repeat the same single line of text in every row.</p>}
    {history && preview.source !== null && <SourceComparison source={preview.source} history={history} disabled={disabled} />}
    {!choose && (numberTable(table) ? <NumberCheck report={table} direct={direct}
      inputs={preview.inputs} disabled={disabled}>
      {(selected, blocked, origin) => <WorkbookTable key={origin} report={selected} disabled={disabled || blocked} close={close} />}
    </NumberCheck> : <WorkbookTable report={table} disabled={disabled} close={close} rawExtract={!!extract || !!columns} />)}
  </section>;
}

// A fresh host read has its own preview. Do not send it through the
// editable comparison or the member reply's text fallback.
export function SlackHistoryWorkbook({ history, disabled, onClose }) {
  const [preview, setPreview] = useState(false);
  const { messages, channel_id, identity, tool, requests, complete, problem } = history;
  const extract = React.useMemo(() => complete ?
    messageNumbers(JSON.stringify(messages.map(({ id, text }) => ({ id, text })))) : null, [complete, messages]);
  const replies = messages.filter(row => row.thread_ts).length;
  const close = <button type="button" className="setup-action" disabled={disabled} onClick={onClose}>Close Slack history</button>;
  return <section className="portable-workflows" aria-label="Slack history for Excel">
    <h4>Slack history for Excel · <code>{channel_id}</code></h4>
    <p>{identity} · <code>{tool}</code> · {requests} Slack {requests === 1 ? "request" : "requests"}</p>
    {!complete ? <p role="alert">Incomplete Slack history. {problem} No workbook is available.</p> : <>
      <p role="status">The host finished reading the available channel history and threads.
        {" "}{messages.length} {messages.length === 1 ? "message" : "messages"} including {replies} thread {replies === 1 ? "reply" : "replies"}.</p>
      <p>This fresh read can differ from earlier workflow results. Slack may omit deleted or inaccessible content.
        Closing this preview discards the messages from Forge.</p>
      <details>
        <summary>Original messages</summary>
        <pre tabIndex={0}>{JSON.stringify(messages, null, 2)}</pre>
      </details>
      {extract.error ? <p role="alert">Cannot build a number table. {extract.error}</p> : <>
        <p>Forge calculated {extract.report.rows} {extract.report.rows === 1 ? "row" : "rows"} locally.
          Each row keeps the message timestamp as its ID, the full text and one signed decimal.
          Repeated numbers count, as do digits in dates, mentions and links. Commas split numbers,
          so 1,000 gives 1 and 0, and 5-10 gives 5 and -10. Messages without numbers have no rows.</p>
        {preview ? <WorkbookTable report={extract.report} disabled={disabled} close={close} /> :
          <button type="button" className="setup-action primary" disabled={disabled}
            onClick={() => setPreview(true)}>Review number table</button>}
      </>}
    </>}
    {!preview && close}
  </section>;
}

function WorkbookTable({ report, disabled, close, rawExtract }) {
  const [start, setStart] = useState(0);
  const [failed, setFailed] = useState(false);
  function save() {
    try { downloadWorkbook(report); setFailed(false); }
    catch { setFailed(true); }
  }
  const [headers, ...rows] = report.table;
  const end = Math.min(start + pageSize, rows.length);
  return <>
    {report.structured ? <p>{report.rows} {report.rows === 1 ? "data row" : "data rows"} · {headers.length} {headers.length === 1 ? "column" : "columns"}
      {report.totals.length > 0 && " · Final row contains calculated totals"}</p> :
      rawExtract ? <p>Text only. Each line of the original reply goes into the Source column.</p> :
      <p>Text only. Each line goes into the Source column. To get separate columns and numeric cells,
        ask the member for a JSON object like <code>{'{"headers":["Day","Count"],"rows":[["Mon",12]],"sum_columns":["Count"]}'}</code>.</p>}
    <div className="workbook-preview" tabIndex={0}>
      <table>
        <thead><tr>{headers.map(name => <th key={name} scope="col"><bdi>{name}</bdi></th>)}</tr></thead>
        <tbody>{rows.slice(start, end).map((row, i) => <tr key={i}>
          {row.map((value, j) => <td key={j} data-numeric={typeof value === "number"}>
            <bdi>{value === null ? "" : String(value)}</bdi></td>)}
        </tr>)}</tbody>
      </table>
    </div>
    <p>{end === start + 1 ? `Row ${end}` : `Rows ${start + 1}–${end}`} of {rows.length}</p>
    <div className="portable-export-actions">
      {rows.length > pageSize && <>
        <button type="button" className="setup-action" disabled={!start} onClick={() => setStart(start - pageSize)}>Previous rows</button>
        <button type="button" className="setup-action" disabled={end === rows.length} onClick={() => setStart(end)}>Next rows</button>
      </>}
      <button type="button" className="setup-action primary" disabled={disabled} onClick={save}>Download Excel workbook</button>
      {close}
    </div>
    {failed && <p role="alert">The browser could not prepare this download.</p>}
  </>;
}
