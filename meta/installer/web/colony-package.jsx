import React, { useEffect, useRef, useState } from "react";
import { Action, Field, RegistryNpm } from "./colony-services-fields.jsx";
import { ColonyFinder, packageFinderAvailable, visibleJson } from "./colony-finder.jsx";
import {
  archiveHost, checkInstallation, checkNpmReview, checkPackageReview, checkPackageTools, checkSelectedPackage, packageError, validInstallation,
} from "./colony-package.mjs";

export function RegistryPackage({ item }) {
  return <>
    <p><bdi>{item.name}</bdi> · <bdi>{item.version}</bdi> · <code>{item.archive_url}</code></p>
    <p>Directory SHA-256 <code>{item.archive_sha256}</code></p>
  </>;
}

export function Software({ software }) {
  return <>
    <p><strong><bdi>{software.publisher}/{visibleJson(software.name)}</bdi> · <bdi>{visibleJson(software.version)}</bdi></strong>
      {software.raw_operation && <> · Operation <code>{software.raw_operation}</code></>}</p>
    <p>{software.archive_url === null ? "npm release" : "Publisher citation"} · <code>{software.source}</code></p>
    <p>{software.archive_url === null ? "MCPB archive built by this host" : <>Release URL · <code>{software.archive_url}</code></>}
      <br />Archive SHA-256 <code>{software.archive_sha256}</code></p>
    <p>Node {software.node_version} · <code>{visibleJson(software.entrypoint)}</code><br />Node SHA-256 <code>{software.node_sha256}</code></p>
    {software.schema_sha256 && <p>Input schema SHA-256 <code>{software.schema_sha256}</code></p>}
  </>;
}

export function LaunchWarning() {
  return <p><strong>Node runs this package without a sandbox.</strong> Its code can access the operating system
    user’s files and network. Calling the operation a read does not limit what the code can do.</p>;
}

const launchPhrase = "launch once to list tools";
const installPhrase = "install and allow launch";

function NpmInspection({ lead, selectionId, tool, run, setReview }) {
  const [confirm, setConfirm] = useState("");
  const host = "registry.npmjs.org";
  return <>
    <h4>Review npm download</h4>
    <RegistryNpm item={lead.npm} />
    <p>Verify this untrusted release independently. The destination host will send package names and versions
      to <code>{host}</code> to resolve and download the release and its dependencies.
      This may take up to two minutes and include up to 254 packages and 128 MiB of compressed data.</p>
    <p>The host checks for Node 22 or newer and builds an MCPB archive for review without running package code or install scripts.
      Launch, installation and member access each require separate approval.</p>
    <Field label={`Type ${host} to approve the npm download`} value={confirm} onChange={setConfirm}
      autoCapitalize="none" autoCorrect="off" />
    <Action disabled={confirm !== host} onClick={() => {
      setConfirm("");
      const command = { action: "preview_npm_listing", selection_id: selectionId, tool,
        npm_package_id: lead.npm_package_id, confirm };
      run(command, result => setReview({ preview: checkNpmReview(result, command, lead.npm) }));
    }}>Download and inspect npm package</Action>
  </>;
}

function NpmDetails({ npm }) {
  return <>
    <p>npm release · <code>{npm.package}@{npm.version}</code></p>
    <p>Dependency lock SHA-256 <code>{npm.lock_sha256}</code></p>
    <p>Check the package and all dependencies independently. The local importer name does not identify the npm publisher.</p>
    <details>
      <summary>Review npm packages and integrity values ({npm.packages.length})</summary>
      <pre>{visibleJson(JSON.stringify(npm.packages, null, 2))}</pre>
    </details>
  </>;
}

function PackageApproval({ review, run, edit, choose, list, live }) {
  const phrase = list ? launchPhrase : installPhrase;
  const [confirm, setConfirm] = useState("");
  const [pin, setPin] = useState("");
  const heading = useRef(null);
  useEffect(() => { heading.current.focus(); }, []);
  const { review_id, review_sha256 } = review;
  return <>
    <h4 tabIndex={-1} ref={heading}>{list ? "Review one launch" : "Review software"} for <code>{review.tool}</code></h4>
    <p>{review.npm ? "Host-built npm archive" : review.local_mirror ? "Local archive copy" : "Downloaded archive"} · License <bdi>{visibleJson(review.license)}</bdi></p>
    <Software software={review.software} />
    {review.npm && <NpmDetails npm={review.npm} />}
    <p>Untrusted package description</p>
    <pre>{visibleJson(JSON.stringify(review.description))}</pre>
    {review.npm ? <details>
      <summary>Files in this archive ({review.files.length})</summary>
      <pre>{visibleJson(JSON.stringify(review.files, null, 2))}</pre>
    </details> : <>
      <p>Files in this archive ({review.files.length})</p>
      <pre>{visibleJson(JSON.stringify(review.files, null, 2))}</pre>
    </>}
    {!list && <>
      <p>Public input schema</p>
      <pre>{visibleJson(review.input_schema_json)}</pre>
    </>}
    <p>Review SHA-256 <code>{review_sha256}</code></p>
    <LaunchWarning />
    {list ? <p>Only approve software you trust. The destination host will start this package once to list its tools
      and input schemas. Startup runs package code even though the host won’t call a tool.
      This approval does not install the package, allow future launches or grant member access.</p>
      : <p>Only approve software you trust. Installation allows future launches on this host. It does not launch
        the package now or grant member access. Discarding a service update leaves the installation in place.</p>}
    {list && review.npm
      ? <p>Approve within five minutes and before the colony’s shared 15-minute registry window resets.
          The host checks the entry again before launch. If it expires, close package setup, remove the package
          and repeat the search.</p>
      : (!live || review.npm) && <p>Approve within five minutes. Another setup request ends this review.</p>}
    {list && review.npm && <>
      <p>After checking the software, enter the archive SHA-256 above to pin this exact bundle.
        This digest identifies what the host built. It does not verify the publisher.</p>
      <Field label="Confirm host-built archive SHA-256" value={pin} onChange={setPin} maxLength={64}
        autoCapitalize="none" autoCorrect="off" />
      {pin && pin !== review.npm.archive_sha256 && <p role="alert">The pin must match the reviewed archive.</p>}
    </>}
    <Field label={`Type ${phrase} to approve this ${list ? "launch" : "installation"}`} value={confirm} onChange={setConfirm}
      autoCapitalize="none" autoCorrect="off" />
    <Action onClick={edit}>{review.npm ? "Back to npm download" : "Edit package details"}</Action>
    {list ? <Action primary disabled={confirm !== phrase || (!!review.npm && pin !== review.npm.archive_sha256)} onClick={() => run({
      action: review.npm ? "list_npm_package_tools" : "list_package_tools", review_id, review_sha256, confirm,
      ...(review.npm && { pin }),
    }, result => list(checkPackageTools(result, review)))}>Launch once to list tools</Action>
      : <Action primary disabled={confirm !== phrase} onClick={() => run({
        action: "install_package", review_id, review_sha256, confirm,
      }, result => choose(checkInstallation(result, review)))}>Install and allow launch</Action>}
  </>;
}

function PackageOperations({ preview, tools, run, setReview, live }) {
  const [operation, setOperation] = useState("");
  const heading = useRef(null);
  useEffect(() => { heading.current.focus(); }, []);
  const { review_id, review_sha256, operations } = tools;
  const selected = operations.find(row => row.operation === operation);
  return <>
    <h4 tabIndex={-1} ref={heading}>Tools reported by the package for <code>{preview.tool}</code></h4>
    <Software software={preview.software} />
    <LaunchWarning />
    <p>Verify independently that the operation is read-only. Tool names, schemas and annotations are untrusted.
      Selecting an operation opens a separate installation review. It won’t run the tool or grant access.</p>
    {preview.npm && <p>Choose a read with up to 16 fixed public inputs. Each value must be an identifier, a boolean
      or a nonnegative safe integer. The host cannot bind reads requiring lists, nested objects or free text.</p>}
    <Field label="Operation reported by the package" value={operation} onChange={setOperation}>
      <option value="">Choose an operation…</option>
      {operations.map(row => <option key={row.operation} value={row.operation}>{row.operation}</option>)}
    </Field>
    {selected && <>
      <p>Reported input schema</p>
      <pre>{visibleJson(selected.input_schema_json)}</pre>
    </>}
    <p>Tool list SHA-256 <code>{review_sha256}</code></p>
    {(!live || preview.npm) && <p>Choose within five minutes. Another setup request ends this review.</p>}
    <Action primary disabled={!selected} onClick={() => run({
      action: "select_package_tool", review_id, review_sha256, operation,
    }, result => setReview(checkSelectedPackage(result, preview, tools, operation)))}>Review installation</Action>
    <Action onClick={() => setReview(null)}>{preview.npm ? "Back to npm download" : "Edit package details"}</Action>
  </>;
}

// Keep bytes in this control only. Changing the release, mode or source
// unmounts it. A failed or cleared local selection never requests a download.
function Inspection({ local, listing, details, inspect }) {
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
  const error = packageError(details, listing);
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

export function PackageRead({ draft, change, stale, services, scope, run, review, setReview, Registry, finderReview, keptPackage, selectionId }) {
  const [details, setDetails] = useState({});
  const [local, setLocal] = useState(false);
  const [manual, setManual] = useState(false);
  const canList = services.allow_package_listing === true;
  const listing = canList && !manual;
  const clean = !local && !Object.values(details).some(Boolean);
  function fill({ archive_url, archive_sha256 }, finderRequest) {
    if (!clean) return;
    setDetails({ archive_url, archive_sha256 });
    change({ finderRequest });
  }
  const { operation, input_schema_json, ...release } = details;
  const { tool } = scope;
  const choose = installed => change({ installed, packageSchema: review?.input_schema_json, packageFields: review?.fields, args: [] });
  if (stale) return <>
    <p role="alert">The host’s installation for <code>{tool}</code> changed or is no longer available.
      Choose the package again and review its arguments before continuing.</p>
    <Action onClick={() => choose(null)}>Choose another package</Action>
  </>;
  if (draft.installed) return <>
    <h4>Installed package · <code>{tool}</code></h4>
    <Software software={draft.installed.software} />
    <p>Receipt SHA-256 <code>{draft.installed.receipt_sha256}</code></p>
    <LaunchWarning />
    <p>Installation allows future launches. Grant member access separately {selectionId ? "under Service access" : "after deployment"}.</p>
    {draft.packageSchema && <details>
      <summary>Reviewed input schema</summary><pre>{visibleJson(draft.packageSchema)}</pre>
    </details>}
    {!selectionId && <Action onClick={() => choose(null)}>Choose another package</Action>}
    {packageFinderAvailable(services) && draft.packageSchema && draft.installed.tool === tool &&
      <ColonyFinder services={services} run={run} finderReview={finderReview} draft={draft} change={change} />}
  </>;
  if (review?.tools) return <PackageOperations preview={review.preview} tools={review.tools}
    run={run} setReview={setReview} live={!!selectionId} />;
  if (review?.preview) return <PackageApproval key={review.preview.review_id} review={review.preview} run={run} live={!!selectionId}
    edit={() => setReview(null)} list={tools => setReview({ preview: review.preview, tools })} />;
  if (review) return <PackageApproval key={review.review_id} review={review} run={run} live={!!selectionId}
    edit={() => setReview(null)} choose={choose} />;
  if (selectionId && keptPackage?.npm) return <NpmInspection lead={keptPackage} selectionId={selectionId}
    tool={tool} run={run} setReview={setReview} />;
  const choices = Array.isArray(services.installed) ? services.installed.filter(item => validInstallation(item, tool)) : [];
  const field = (key, label, maxLength) => <Field label={label} maxLength={maxLength} value={details[key]}
    onChange={value => {
      if (draft.finderRequest && (key === "archive_url" || key === "archive_sha256")) change({ finderRequest: undefined });
      setDetails({ ...details, [key]: value });
    }} autoCapitalize="none" autoCorrect="off" />;
  return <>
    {choices.map(item => <section key={item.receipt_sha256}>
      <h4>Already installed for <code>{tool}</code></h4>
      <Software software={item.software} />
      <p>Receipt SHA-256 <code>{item.receipt_sha256}</code></p>
      <LaunchWarning />
      <Action onClick={() => choose(item)}>Use installed package</Action>
    </section>)}
    {services.package_node_missing === true
      ? <p>The host couldn’t find Node.js. Only an existing installation can be selected.</p>
      : (services.addition?.pending || services.addition?.retry_sha256)
      ? <p>Only an existing installation can be selected during a pending service update.</p> : <>
        <h4>Inspect a Node MCPB package</h4>
        <p>Choose a self-contained package for one read without an account, extra launch arguments or settings.
          Use public details only. Verify the publisher, license and operation independently.</p>
        {keptPackage && <div>
          <p><strong>{selectionId ? "Unverified package from the registry" : "Unverified package kept before stopping"}</strong></p>
          <RegistryPackage item={keptPackage} />
          {clean ? <Action onClick={() => fill(keptPackage)}>Fill archive URL and directory digest</Action>
            : (details.archive_url !== keptPackage.archive_url || details.archive_sha256 !== keptPackage.archive_sha256) &&
              <p>Clear your package details and choose the download option before copying this release.</p>}
        </div>}
        {!selectionId && <Registry packageSearch={{ services, tool, finderReview, clean }} run={run} registry={draft.registry}
          remaining={services.registry_remaining} update={registry => change({ registry })}
          select={(item, finderRequest = draft.registry?.finderRequest) => fill(item, finderRequest)} />}
        {field("archive_url", "HTTPS release archive URL", 2048)}
        {field("archive_sha256", "Directory or release SHA-256")}
        <p>Get a second copy of the SHA-256 from a trusted, independent source. Do not copy the directory value.</p>
        {field("pin", "Independent SHA-256 pin")}
        {field("publisher", "Publisher ID", 128)}
        {field("license", "License", 512)}
        {field("source", "HTTPS publisher citation", 2048)}
        {canList && <Field label="Operation setup" value={listing ? "list" : "manual"} onChange={mode => setManual(mode === "manual")}>
          <option value="list">List tools after a separate launch approval</option>
          <option value="manual">Enter the operation and schema manually</option>
        </Field>}
        {listing ? <p>Inspect the package first. You can then review one unsandboxed launch on the destination host
          to find operations and their input schemas.</p> : <>
          <Field label="Raw read operation" maxLength={128} value={operation} autoCapitalize="none" autoCorrect="off"
            onChange={operation => setDetails({ ...details, operation })} />
          <label className="field">
            <span>Public input schema JSON</span>
            <textarea rows={5} autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false}
              value={input_schema_json ?? ""} onChange={event => setDetails({ ...details, input_schema_json: event.target.value })} />
          </label>
        </>}
        <Field label="Archive source" value={local ? "local" : "download"} onChange={value => setLocal(value === "local")}>
          <option value="download">Download from the release URL</option>
          <option value="local">Use a local copy</option>
        </Field>
        <Inspection key={JSON.stringify([local, listing, details.archive_url, details.source])}
          local={local} listing={listing} details={listing ? release : details} inspect={input => {
            const command = { action: listing ? "preview_package_listing" : "inspect_package", tool,
              ...(selectionId && { selection_id: selectionId }), ...input };
            run(command, result => {
              const preview = checkPackageReview(result, command);
              setReview(listing ? { preview } : preview);
            });
          }} />
      </>}
  </>;
}
