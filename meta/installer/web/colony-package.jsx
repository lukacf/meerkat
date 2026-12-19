import React, { useEffect, useRef, useState } from "react";
import { Action, Field } from "./colony-services-fields.jsx";
import { visibleJson } from "./colony-finder.jsx";
import { archiveHost, checkInstallation, checkPackageReview, packageError, validInstallation } from "./colony-package.mjs";

function Software({ software }) {
  return <>
    <p><strong><bdi>{software.publisher}/{visibleJson(software.name)}</bdi> · <bdi>{visibleJson(software.version)}</bdi></strong>
      {" · "}Operation <code>{software.raw_operation}</code></p>
    <p>Publisher citation · <code>{software.source}</code></p>
    <p>Release URL · <code>{software.archive_url}</code><br />Archive SHA-256 <code>{software.archive_sha256}</code></p>
    <p>Node {software.node_version} · <code>{visibleJson(software.entrypoint)}</code><br />Node SHA-256 <code>{software.node_sha256}</code></p>
    <p>Input schema SHA-256 <code>{software.schema_sha256}</code></p>
  </>;
}

function LaunchWarning() {
  return <p><strong>Node runs this package without a sandbox.</strong> Its code can access the operating system
    user’s files and network. Calling the operation a read does not limit what the code can do.</p>;
}

const phrase = "install and allow launch";

function PackageApproval({ review, run, edit, choose }) {
  const [confirm, setConfirm] = useState("");
  const heading = useRef(null);
  useEffect(() => { heading.current.focus(); }, []);
  const { review_id, review_sha256 } = review;
  return <>
    <h4 tabIndex={-1} ref={heading}>Review software for <code>{review.tool}</code></h4>
    <p>{review.local_mirror ? "Local archive copy" : "Downloaded archive"} · License <bdi>{visibleJson(review.license)}</bdi></p>
    <Software software={review.software} />
    <p>Untrusted package description</p>
    <pre>{visibleJson(JSON.stringify(review.description))}</pre>
    <p>Files in this archive ({review.files.length})</p>
    <pre>{visibleJson(JSON.stringify(review.files, null, 2))}</pre>
    <p>Public input schema</p>
    <pre>{visibleJson(review.input_schema_json)}</pre>
    <p>Review SHA-256 <code>{review_sha256}</code></p>
    <LaunchWarning />
    <p>Only approve software you trust. Installation allows future launches on this host. It does not launch
      the package now or grant member access. Discarding a service update leaves the installation in place.</p>
    <p>Approve within five minutes. Another setup request ends this review.</p>
    <Field label={`Type ${phrase} to approve this installation`} value={confirm} onChange={setConfirm}
      autoCapitalize="none" autoCorrect="off" />
    <Action onClick={edit}>Edit package details</Action>
    <Action primary disabled={confirm !== phrase} onClick={() => run({
      action: "install_package", review_id, review_sha256, confirm,
    }, result => choose(checkInstallation(result, review)))}>Install and allow launch</Action>
  </>;
}

// Keep bytes in this control only. Changing the release, mode or source
// unmounts it. A failed or cleared local selection never requests a download.
function Inspection({ local, details, inspect }) {
  const [file, setFile] = useState(null);
  const [mirror, setMirror] = useState("");
  const [failure, setFailure] = useState("");
  const [confirm, setConfirm] = useState("");
  useEffect(() => {
    if (!file) return;
    if (!/\.mcpb$/i.test(file.name) || !file.size || file.size > 512 * 1024) {
      setFailure("Choose a nonempty .mcpb file up to 512 KiB.");
      return;
    }
    const reader = new window.FileReader();
    reader.onload = () => setMirror(reader.result.split(",")[1]);
    reader.onerror = () => setFailure("Could not read this copy. Select the file again.");
    reader.readAsDataURL(file);
    return () => reader.abort();
  }, [file]);
  const host = archiveHost(details.archive_url);
  const error = packageError(details);
  const complete = !error && (!local || !!mirror) && !!host && confirm === host;
  return <>
    {local ? <>
      <p>Select a public .mcpb file up to 512 KiB. Inspection sends its contents to the destination host.
        The HTTPS address records provenance only. There is no download in this mode.</p>
      <label className="field">
        <span>Local MCPB archive</span>
        <input type="file" accept=".mcpb" onChange={event => {
          setConfirm("");
          setFailure("");
          setMirror("");
          setFile(event.target.files[0] ?? null);
        }} />
      </label>
      {failure && <p role="alert">{failure}</p>}
    </> : <p>Inspection downloads the archive from the release URL on the destination host.</p>}
    <p>Before review, the host runs its selected Node executable to check the version.
      It does not execute the package during inspection.</p>
    {error && <p role="status">{error}</p>}
    {host && <Field label={`Type ${host} to confirm the ${local ? "provenance" : "download"} host`}
      value={confirm} onChange={setConfirm} autoCapitalize="none" autoCorrect="off" />}
    <Action disabled={!complete} onClick={() => {
      setConfirm("");
      inspect({ ...details, confirm, ...(local && { mirror_base64: mirror }) });
    }}>{local ? "Inspect local copy" : "Download and inspect package"}</Action>
  </>;
}

export function PackageRead({ draft, change, services, scope, run, review, setReview, Registry }) {
  const [details, setDetails] = useState({});
  const [local, setLocal] = useState(false);
  const { tool } = scope;
  const choose = installed => change({ installed, packageSchema: review?.input_schema_json, args: [] });
  if (draft.installed) return <>
    <h4>Installed package · <code>{tool}</code></h4>
    <Software software={draft.installed.software} />
    <p>Receipt SHA-256 <code>{draft.installed.receipt_sha256}</code></p>
    <LaunchWarning />
    <p>Installation allows future launches. Grant member access separately after deployment.</p>
    {draft.packageSchema && <details>
      <summary>Reviewed input schema</summary><pre>{visibleJson(draft.packageSchema)}</pre>
    </details>}
    <Action onClick={() => choose(null)}>Choose another package</Action>
  </>;
  if (review) return <PackageApproval review={review} run={run} edit={() => setReview(null)} choose={choose} />;
  const choices = Array.isArray(services.installed) ? services.installed.filter(item => validInstallation(item, tool)) : [];
  const field = (key, label, maxLength) => <Field label={label} maxLength={maxLength} value={details[key]}
    onChange={value => setDetails({ ...details, [key]: value })} autoCapitalize="none" autoCorrect="off" />;
  return <>
    {choices.map(item => <section key={item.receipt_sha256}>
      <h4>Already installed for <code>{tool}</code></h4>
      <Software software={item.software} />
      <p>Receipt SHA-256 <code>{item.receipt_sha256}</code></p>
      <LaunchWarning />
      <Action onClick={() => choose(item)}>Use installed package</Action>
    </section>)}
    {(services.addition.pending || services.addition.retry_sha256)
      ? <p>Only an existing installation can be selected during a pending service update.</p> : <>
        <h4>Inspect a Node MCPB package</h4>
        <p>Choose a self-contained package for one read without an account, extra launch arguments or settings.
          Use public details only. Verify the publisher, license and operation independently.</p>
        <Registry packageSearch run={run} registry={draft.registry} remaining={services.registry_remaining}
          update={registry => change({ registry })} select={({ archive_url, archive_sha256 }) =>
            setDetails({ archive_url, archive_sha256 })} />
        {field("archive_url", "HTTPS release archive URL", 2048)}
        {field("archive_sha256", "Directory or release SHA-256")}
        <p>Get a second copy of the SHA-256 from a trusted, independent source. Do not copy the directory value.</p>
        {field("pin", "Independent SHA-256 pin")}
        {field("publisher", "Publisher ID", 128)}
        {field("license", "License", 512)}
        {field("source", "HTTPS publisher citation", 2048)}
        {field("operation", "Raw read operation", 128)}
        <label className="field">
          <span>Public input schema JSON</span>
          <textarea rows={5} autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false}
            value={details.input_schema_json ?? ""} onChange={event => setDetails({ ...details, input_schema_json: event.target.value })} />
        </label>
        <Field label="Archive source" value={local ? "local" : "download"} onChange={value => setLocal(value === "local")}>
          <option value="download">Download from the release URL</option>
          <option value="local">Use a local copy</option>
        </Field>
        <Inspection key={JSON.stringify([local, details.archive_url, details.source])}
          local={local} details={details} inspect={input => {
            const command = { action: "inspect_package", tool, ...input };
            run(command, result => setReview(checkPackageReview(result, command)));
          }} />
      </>}
  </>;
}
