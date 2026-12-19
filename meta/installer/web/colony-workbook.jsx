import React, { useState } from "react";
import { downloadWorkbook, reviewWorkbook } from "./colony-workbook.mjs";

const pageSize = 10;

export function WorkbookExport({ output, disabled }) {
  const [preview, setPreview] = useState(null);
  const [start, setStart] = useState(0);
  const [failed, setFailed] = useState(false);
  const { text, member, step } = output;
  function review() {
    setPreview({ text, report: reviewWorkbook(text) });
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
