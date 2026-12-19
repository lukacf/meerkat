import React, { useState } from "react";
import { downloadWorkbook, reviewWorkbook, workbookSourceText } from "./colony-workbook.mjs";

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

export function WorkbookExport({ output, disabled, history }) {
  const [preview, setPreview] = useState(null);
  const [start, setStart] = useState(0);
  const [failed, setFailed] = useState(false);
  const { text, member, step } = output;
  function review() {
    const report = reviewWorkbook(text);
    setPreview({ text, report, source: history ? workbookSourceText(report) : null });
    setStart(0);
    setFailed(false);
  }
  function save() {
    try { downloadWorkbook(preview.report); setFailed(false); }
    catch { setFailed(true); }
  }
  if (preview?.text !== text) return <button type="button" className="setup-action" disabled={disabled}
    onClick={review}>Review Excel download</button>;
  const { report } = preview;
  const close = <button type="button" className="setup-action" onClick={() => setPreview(null)}>Close preview</button>;
  if (!report) return <div>
    <p role="status">This result cannot fit safely in a workbook. Copy the original or request a smaller table.</p>
    {close}
  </div>;
  const [headers, ...rows] = report.table;
  const end = Math.min(start + pageSize, rows.length);
  return <section className="portable-workflows" aria-label="Excel preview">
    <h4>report.xlsx · {member} · {step}</h4>
    <p>Review the member’s reply against your source. This download stays in your browser.
      No services are called and no access is granted.</p>
    {report.structured ? <p>{report.rows} data rows · {headers.length} columns
      {report.totals.length > 0 && " · Final row contains calculated totals"}</p> :
      <p>Text only. Each line goes into the Source column. To get separate columns and numeric cells,
        ask the member for a JSON object like <code>{'{"headers":["Day","Count"],"rows":[["Mon",12]],"sum_columns":["Count"]}'}</code>.</p>}
    {history && preview.source === null && report.structured && headers.includes("Source") &&
      <p>To compare with a public read, use one line of text per Source cell. If you include Heading,
        repeat the same single line of text in every row.</p>}
    {history && preview.source !== null && <SourceComparison source={preview.source} history={history} disabled={disabled} />}
    <div className="workbook-preview" tabIndex={0}>
      <table>
        <thead><tr>{headers.map(name => <th key={name} scope="col"><bdi>{name}</bdi></th>)}</tr></thead>
        <tbody>{rows.slice(start, end).map((row, i) => <tr key={i}>
          {row.map((value, j) => <td key={j} data-numeric={typeof value === "number"}>
            <bdi>{value === null ? "" : String(value)}</bdi></td>)}
        </tr>)}</tbody>
      </table>
    </div>
    <p>Rows {start + 1}–{end} of {rows.length}</p>
    <div className="portable-export-actions">
      {rows.length > pageSize && <>
        <button type="button" className="setup-action" disabled={!start} onClick={() => setStart(start - pageSize)}>Previous rows</button>
        <button type="button" className="setup-action" disabled={end === rows.length} onClick={() => setStart(end)}>Next rows</button>
      </>}
      <button type="button" className="setup-action primary" disabled={disabled} onClick={save}>Download Excel workbook</button>
      {close}
    </div>
    {failed && <p role="alert">The browser could not prepare this download.</p>}
  </section>;
}
