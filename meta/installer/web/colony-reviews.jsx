import React, { useEffect, useRef, useState } from "react";
import { fingerprint } from "./state.mjs";
import { SlackHistoryWorkbook, WorkbookExport } from "./colony-workbook.jsx";
import { ServiceWrites, WriteDecision, WriteResult } from "./colony-writes.jsx";
import { checkedWriteReview, recordedWrite, writeActions, writeReceipt } from "./colony-writes.mjs";
import { Studio, StudioReview } from "./colony-studio.jsx";
import { checkedStudioStatus, conflictingTrial, studioControls } from "./colony-studio.mjs";
import { endpointHost, fixedArguments, matchesInputs, publicResultLimit, publicSearchError, requiredArgumentRows, slackAddress,
  validRegistryLead, validRegistryNpm, validRegistryPackage } from "./colony-services.mjs";
import { LaunchWarning, PackageRead, RegistryPackage, Software } from "./colony-package.jsx";
import { Arguments, LiveAccount, PublicSearch, ReadNames, ReadOnlyCheck, Registry, ResultLimit, SlackRegistration } from "./colony-services.jsx";
import { finderAvailable, LiveFinder, visibleJson } from "./colony-finder.jsx";
import { Action, CopyableText, Field, PublicSearchDetails, RegistryNpm } from "./colony-services-fields.jsx";
import { accessOperations, accessRequestRead, accountOperations, accountPhases, buildSelection, canReadSlackHistory, canViewResults, checkedBuildReview, checkedControls, checkedSlackHistory,
  checkedInstallation, checkedPackageSelection, configuredRead, checkedPublicReads, checkedReview, checkedRevisionReview, checkedRunInputs, checkedRunResults, checkedRunStatus, runSource, sameRunWorkflow, dailyReview, grantWindows, liveAccounts, nextRunAt, publicationOptions,
  readConflict, replacementAvailable, replacementDraft, retirementSource, revisionCommand, runOnceReview, validInventoryId, validListedOperation,
  validManualRead, workflowInputDraft } from "./colony-reviews.mjs";

const actions = {
  grant: "Review 10-minute grant", revoke: "Review revocation", respawn: "Review member rebuild",
  account: "Review account status", login: "Review sign-in", logout: "Review sign-out",
  verify_inputs: "Review service input check",
  set_slack: "Review Slack secret setup", reload_slack: "Review Slack secret reload",
};
const decisions = {
  studio_start: "Approve and start studio", studio_stop: "Stop studio", studio_rollback: "Roll back game",
  studio_retire: "Retire game",
  add_account_read: "Add account read", add_public_read: "Add public read", add_installed_read: "Add installed read",
  retire_live_read: "Retire read",
  grant: "Grant access", revoke: "Revoke access", respawn: "Rebuild member",
  account: "Check account", login: "Sign in", logout: "Sign out",
  verify_inputs: "Check service inputs",
  slack_history: "Read history and threads",
  set_slack: "Set Slack secret", reload_slack: "Reload Slack secret",
  run_once: "Run once", revise_build: "Run revision once", daily: "Schedule daily run", unschedule: "Remove schedule", publish: "Save privately",
};

function GrantDetails({ grant }) {
  const expiry = new Date(grant.expires_at_ms).toISOString();
  return <>Active direct grant · <code>{grant.grant_id}</code> · Expires <time dateTime={expiry}>{expiry}</time></>;
}

const grantHours = { "1h": 1, "8h": 8, "24h": 24 };

function GrantNotice({ duration }) {
  return <p>The grant starts on approval{duration && <> and lasts <strong>{duration}</strong></>}, even if the tool becomes available later.
    Any turn by this member can use the read while the grant is active and the tool is available.
    The grant does not schedule work or renew automatically. Core confirms the grant and its expiry.</p>;
}

function InstalledReadNotice({ read }) {
  if (!read) return null;
  return <div>
    <p>Installed package · <code>{read.raw_operation}</code>. Each allowed call runs local code
      with your operating system account’s file and network access.</p>
    <p>Fixed public inputs</p>
    <pre>{JSON.stringify(read.public_arguments, null, 2)}</pre>
    <p>Installation receipt · <code>{read.receipt_sha256}</code></p>
  </div>;
}

function InstallationCheck({ row, disabled, perform, verified }) {
  return <div>
    <p>The host checks the approved installation without running the package or changing access.</p>
    <button type="button" className="setup-action" disabled={disabled}
      onClick={() => perform({ action: "check_installation", identity: row.identity, tool: row.tool }, row)}>
      Check installation
    </button>
    {verified === true && <p role="status">The approved files, runtime and fixed arguments matched at the time of this check.
      This check does not grant access or test the tool or service.</p>}
    {verified === false && <p role="alert">The host could not verify this installation.
      Check or restore the approved installation and runtime. You can still revoke existing grants.</p>}
    {verified === null && <p role="alert">Installation check unavailable. Try again.</p>}
  </div>;
}

function SlackHistoryAction({ row, disabled, review }) {
  if (!canReadSlackHistory(row)) return null;
  return <div>
    <p>Need older messages and replies for Excel? Review a separate, one-time read of
      {" "}<code>{row.public_arguments.channel_id}</code>. The host sends the messages to this browser only.</p>
    <button type="button" className="setup-action" disabled={disabled}
      onClick={() => review({ action: "review", operation: "slack_history", identity: row.identity, tool: row.tool })}>
      Review Slack history
    </button>
  </div>;
}

function ReadAccess({ row, disabled, review, windows, rowRef, unique, verified }) {
  const { identity, tool, operation, resource, purpose, server, complete, gated, active } = row;
  const operations = accessOperations(row);
  return <li ref={rowRef} tabIndex={-1} aria-label={`Service access for ${identity} · ${tool}`}>
    <strong>{identity}</strong> · {operation} on {resource}
    <p>Purpose · {purpose}</p>
    <p>Tool · <code>{tool}</code>{server && <> · Server <code>{server}</code></>}</p>
    {row.origin && <p>Service origin · <code>{row.origin}</code></p>}
    {row.public_read && <p>{publicResultLimit(row.public_read)}</p>}
    <InstalledReadNotice read={row.installed_read} />
    {unique && row.installed_read && <InstallationCheck row={row} disabled={disabled} perform={review} verified={verified} />}
    <PublicSearchDetails read={row.public_read} />
    <details>
      <summary>Exact read scope</summary>
      <pre>{JSON.stringify({ target: row.target, public_arguments: row.public_arguments,
        public_read: row.public_read }, null, 2)}</pre>
    </details>
    {!complete ? <p role="alert">The grant list is incomplete. Refresh before changing access.</p>
      : !gated ? <p>The host could not verify the access gate.</p>
      : !active.length && <p>No active direct grant.</p>}
    {active.map(grant => <div key={grant.grant_id}>
      <p><GrantDetails grant={grant} /></p>
      {operations.includes("revoke") &&
        <button type="button" className="setup-action" disabled={disabled}
          aria-label={`Review revocation of grant ${grant.grant_id} for ${identity} · ${tool}`}
          onClick={() => review({ action: "review", operation: "revoke", identity, tool, grant_id: grant.grant_id })}>
          {actions.revoke}
        </button>}
    </div>)}
    {row.live_account && <p>This service is configured for the next member build.
      {row.account_phase !== "authorized" && " Confirm sign-in before granting access."}
      {row.running_build && " Check the host’s grant receipt to see whether the member needs a rebuild."}</p>}
    {server && active.length === 1 && gated && complete &&
      <p>If access takes effect on the next build, wait until the member is idle before rebuilding.</p>}
    {operations.includes("account") && <p>Local account · <strong>{accountPhases[row.account_phase] ?? "Status unavailable"}</strong>
      {operations.includes("verify_inputs") ? " · Optionally check the saved operation and arguments before use."
        : !row.account_phase ? " · Review account status to check sign-in."
        : row.account_phase !== "authorized" && operations.includes("login") ? " · Choose Review sign-in before using this service." : ""}
    </p>}
    {operations.includes("set_slack") &&
      <p>Set the Slack app’s client secret before signing in. The host opens a separate protected browser window for entry.</p>}
    {server && !row.public_read && !operations.includes("login") && !operations.includes("set_slack") &&
      <p role="alert">The host could not confirm the Slack client setup. Choose Refresh to check again.</p>}
    {operations.includes("reload_slack") && <p>{row.slack_prompt
      ? "To replace the Slack client secret, enter the new value in the host’s separate browser window."
      : "Reloading replaces the Slack client secret from the approved private file on this computer."}</p>}
    {operations.includes("account") && row.account_phase !== "authorized" && operations.includes("grant") &&
      <p>The grant starts on approval, even if sign-in is still pending.</p>}
    <div className="portable-export-actions">
      {operations.filter(action => action !== "revoke").map(action => <button key={action} type="button" className="setup-action"
        disabled={disabled} onClick={() => review({ action: "review", operation: action, identity, tool })}>
        {actions[action]}</button>)}
    </div>
    {operations.includes("grant") && windows.length > 0 && <details>
      <summary>Longer grants for unattended work</summary>
      <GrantNotice />
      <div className="portable-export-actions">
        {windows.map(duration => <button key={duration} type="button" className="setup-action" disabled={disabled}
          onClick={() => review({ action: "review", operation: "grant", identity, tool, grant_window: duration })}>
          Review {grantHours[duration]}-hour grant</button>)}
      </div>
    </details>}
    {unique && <SlackHistoryAction row={row} disabled={disabled} review={review} />}
    {unique && server === null && row.can_retire === true && active.length > 0 &&
      <p>Revoke each active grant before reviewing retirement of this read.</p>}
    {unique && retirementSource(row) && <button type="button" className="setup-action" disabled={disabled}
      aria-label={`Review retirement for ${identity} · ${tool}`}
      onClick={() => review({ action: "retire_live_read", identity, tool })}>
      Review retirement
    </button>}
  </li>;
}

function RecentPublicReads({ tools, disabled, perform, observation, clear }) {
  const members = [...new Set(tools.map(row => row.identity))];
  const [identity, select] = useState(members[0]);
  const result = observation?.result;
  return <section aria-label="Recent public reads">
    <h4>Recent public reads</h4>
    <p>Check up to 8 successful reads from reviewed public MCP tools, newest first.
      The host matches receipts in the last 32 messages of the member’s current session.</p>
    <p>Receipts have no link to a specific workflow run and do not establish current access.
      The service may omit results even when the member receives all supplied text.</p>
    <div className="portable-daily-fields">
      <label>Member<select disabled={disabled} value={identity}
        onChange={event => { clear(); select(event.target.value); }}>
        {members.map(member => <option key={member}>{member}</option>)}
      </select></label>
      <button type="button" className="setup-action" disabled={disabled}
        onClick={() => perform({ action: "recent_public_reads", identity })}>Check recent reads</button>
    </div>
    {observation && !result && <p role="alert">Recent public reads are unavailable for {identity}. Try again.</p>}
    {result && <div role="status">
      {result.reads.length ? <>
        <p>Each count compares the text <strong>{identity}</strong> received with the text the service supplied.</p>
        <ul>{result.reads.map(({ tool, truncated, returned_bytes, total_bytes }, index) =>
          <li key={index}><code>{tool}</code> · <strong>{truncated ? "Partial text" : "All supplied text"}</strong>
            {" · "}{returned_bytes.toLocaleString("en-US")} of {total_bytes.toLocaleString("en-US")} UTF-8 bytes</li>)}</ul>
      </> : <p>No matching successful reads for {identity} in these messages.</p>}
      {result.more_reads && <p>More matching reads were found. Only the newest 8 are shown.</p>}
      {result.earlier_messages && <p>Earlier messages were outside this check.</p>}
    </div>}
  </section>;
}

function SetupNotice({ canPrepare }) {
  const lookup = React.useContext(RunningRegistry);
  if (lookup?.live || lookup?.livePackages || lookup?.accounts) return <p>
    {lookup.live && <>Inspect a public server and add a read without stopping the colony.
      {lookup.canSearch ? " You can approve exact search phrases alongside fixed arguments." : " Use fixed arguments."} </>}
    {lookup.livePackages && <>Add a fixed read from a Node MCPB package{lookup.liveNpm && " or an npm release"} without stopping the colony.
      Review the software separately from the read. </>}
    {lookup.accounts && <>Add a service with sign-in without stopping. Review the source before signing in. </>}
    Grant access separately under Service access.
    {canPrepare && " For other sources, review stopping the colony for setup."}</p>;
  return <p>Setup requires stopping the colony. Review the source and grant access separately.
    {canPrepare && " The next step opens the stop review only."}</p>;
}

function LiveReadNotice() {
  return <p>The colony keeps running and existing schedules stay unchanged. Adding this read grants no access.
    Review a separate grant under Service access before the member can use it.</p>;
}

function ListingDeadline() {
  return <p>The host checks the listing at review and confirmation. It expires five minutes after the host
    received the tool list, or sooner if the registry resets. Inspecting the tool does not restart the clock.</p>;
}

function LiveRead({ scope, definition, run, installed, canSearch, finder, previousRequest }) {
  const [search, setSearch] = useState();
  const [rows, setRows] = useState([]);
  const [limit, setLimit] = useState("16");
  const [confirmed, setConfirmed] = useState(false);
  const { inventory_id, url, operation, definition_sha256, input_schema, fields } = definition;
  const { identity, operation: readOperation, resource, purpose } = scope;
  const required = requiredArgumentRows(input_schema, fields);
  let args, error;
  try {
    const values = fixedArguments(rows);
    // Catch simple errors on host-projected schemas before consuming a review.
    // The host always checks the full schema.
    if (search) error = publicSearchError(search, values);
    if (!error && required) {
      const matches = search
        ? search.phrases.every(phrase => matchesInputs(input_schema, { ...values, [search.parameter]: phrase }))
        : matchesInputs(input_schema, values);
      if (!matches) error = "Check the required argument names, types and values.";
    }
    if (!error) args = JSON.stringify(values);
  }
  catch (failure) { error = failure.message; }
  function review() {
    setConfirmed(false);
    const fields = { member: identity, read_operation: readOperation, resource, purpose, arguments_json: args };
    if (installed) {
      run({ action: "add_installed_read", selection_id: definition.selection_id, ...fields,
        receipt_sha256: installed.receipt_sha256, raw_operation: installed.software.raw_operation }, installed);
    } else {
      run({ action: "add_public_read", inventory_id, url, operation, definition_sha256, ...fields, result_kib: limit,
        ...(search && { public_search: search }) });
    }
  }
  return <>
    <h4>{installed ? "Add an installed read" : "Add a public read"} without stopping</h4>
    <LiveReadNotice />
    {!installed && <ListingDeadline />}
    {finder && !search && <LiveFinder finder={finder} publicSearch={scope.public_search} previousRequest={previousRequest}
      draft={{ url, operation, inspection: definition, args: rows, confirmed }}
      change={({ args }) => { setRows(args); setConfirmed(false); }} />}
    <Arguments rows={rows} searching={!!search} required={!search && !rows.length && required}
      change={next => { setRows(next); setConfirmed(false); }} />
    {canSearch && <PublicSearch search={search} full={rows.length === 16}
      change={next => { setSearch(next); setConfirmed(false); }} />}
    {error && <p role="alert">{error}</p>}
    {!installed && <ResultLimit value={limit} change={next => { setLimit(next); setConfirmed(false); }} />}
    <ReadOnlyCheck resource={resource} confirmed={confirmed} change={setConfirmed} />
    <Action disabled={!confirmed || !args} onClick={review}>Review {installed ? "installed" : "public"} read for <bdi>{identity}</bdi></Action>
  </>;
}

// A preview belongs only to the open listing. Neither this definition nor
// the confirmation crosses a stop or a new inspection.
function PublicPreview({ url, scope, previousRequest }) {
  const { inventoryId, live, canSearch, run, finder } = React.useContext(RunningRegistry);
  const [permission, setPermission] = useState("");
  const [listing, setListing] = useState(null);
  const [operation, setOperation] = useState("");
  const [finderRequest, setFinderRequest] = useState();
  const [definition, setDefinition] = useState(null);
  const domain = endpointHost(url);
  if (!domain) return null;

  const confirm = `inspect ${domain}`;
  function discover() {
    setPermission("");
    setListing(null);
    setOperation("");
    setFinderRequest(undefined);
    setDefinition(null);
    run({ action: "discover", url, confirm }, reply => {
      const names = reply?.operations;
      if (reply?.url !== url || !validInventoryId(reply.inventory_id) ||
          !Array.isArray(names) || !names.length || names.length > 128 ||
          !names.every(validListedOperation) ||
          new Set(names).size !== names.length) throw new Error();
      setListing({ id: reply.inventory_id, operations: names });
    });
  }
  function inspect() {
    setListing(null);
    run({ action: "inspect", url, operation, inventory_id: listing.id }, reply => {
      if (reply?.url !== url || reply.operation !== operation || (live && reply.inventory_id !== listing.id) ||
          typeof reply.definition_sha256 !== "string" || !/^[a-f0-9]{64}$/.test(reply.definition_sha256) ||
          typeof reply.description !== "string" || !reply.input_schema ||
          typeof reply.input_schema !== "object" || Array.isArray(reply.input_schema)) throw new Error();
      setDefinition(reply);
    });
  }
  return <details aria-label="Preview public tools">
    <summary>{live ? "Inspect tools and add a public read" : "Check available tools before stopping"}</summary>
    <p>Verify the publisher and address independently. Connect will contact <code>{url}</code> without
      an account to list tools. No tool will run. The colony can make eight listing attempts per 15 minutes.</p>
    <Field label={`Type ${confirm} to allow this connection`} value={permission} onChange={setPermission} />
    <Action disabled={permission !== confirm} onClick={discover}>List tools at {domain}</Action>
    {listing && listing.id === inventoryId && <>
      <LiveFinder finder={finder} draft={{ url, operation, permission }} listed={listing.operations}
        publicSearch={scope.public_search} previousRequest={previousRequest}
        change={choice => { setOperation(choice.operation); setFinderRequest(choice.finderRequest); }} />
      <Field label="Operation reported by the server" value={operation}
        onChange={name => { setOperation(name); setFinderRequest(undefined); }}>
        <option value="">Choose an operation…</option>
        {listing.operations.map(name => <option key={name} value={name}>{name}</option>)}
      </Field>
      <Action disabled={!listing.operations.includes(operation)} onClick={inspect}>Preview tool definition</Action>
    </>}
    {definition && (!live || definition.inventory_id === inventoryId) && <>
      <p>Untrusted service description and inputs for <bdi>{operation}</bdi></p>
      <pre>{visibleJson(JSON.stringify({ description: definition.description, input_schema: definition.input_schema }, null, 2))}</pre>
      <p>Definition SHA-256 <code>{definition.definition_sha256}</code></p>
      {live ? <LiveRead scope={scope} definition={definition} run={run} canSearch={canSearch}
        finder={finder} previousRequest={finderRequest ?? previousRequest} /> :
        <p>Only the address carries over. After stopping, list the tools again and review the current definition before adding a read.</p>}
    </>}
  </details>;
}

// Surface only the destination's fixed runtime diagnostics. Registry and
// package errors may include untrusted details, including local paths.
const npmNodeErrors = new Set([
  "Check the destination Node executable. npm servers require Node 22 or newer.",
  "The npm package or a dependency requires a newer Node runtime on the destination host.",
]);
// Both errors come only from the host's registry check before launch.
// A lost reply or a consumed challenge cannot prove that code never ran.
const npmListingErrors = new Set([
  "Choose packages from a current registry search.",
  "Choose an exact npm release from a current registry search.",
]);
const contactLimit = "This colony has reached its limit of 8 public service contacts in 15 minutes.";
const RunningRegistry = React.createContext(null);

function registryCount(n) {
  return Number.isInteger(n) && n >= 0 && n <= 8;
}

function LivePackage({ selected, scope, lead, lookup }) {
  const [draft, setDraft] = useState({});
  const [review, setReview] = useState(null);
  function run(command, accept) {
    // A launch or installation approval is single use, including on failure.
    setReview(null);
    lookup.run(command, accept);
  }
  return <section aria-label="Running package setup">
    <h4>Package setup for <code>{selected.tool}</code></h4>
    <p>Member <bdi>{scope.identity}</bdi> · <bdi>{scope.operation}</bdi> on <bdi>{scope.resource}</bdi> · Purpose <bdi>{scope.purpose}</bdi></p>
    <p>The host allows five minutes for each step. Refreshing, starting another package setup or opening a different
      host review closes this setup. Any installation you approved stays on the host.</p>
    <PackageRead draft={draft} change={patch => setDraft(current => ({ ...current, ...patch }))}
      selectionId={selected.selection_id} scope={selected} services={{ allow_package_listing: true }}
      run={run} review={review} setReview={setReview} keptPackage={lead} />
    {draft.installed && <LiveRead scope={scope} run={lookup.run} installed={draft.installed}
      definition={{ selection_id: selected.selection_id, input_schema: JSON.parse(draft.packageSchema), fields: draft.packageFields }} />}
    <Action onClick={lookup.closePackage}>Close package setup</Action>
  </section>;
}

function RunningSource({ scope, disabled, lookup, lead, keep }) {
  const [search, setSearch] = useState({});
  const registry = search.scope === scope && search.version === lookup.version ? search.registry : undefined;
  const update = registry => setSearch({ scope, registry, version: lookup.version });
  // A scope may appear in multiple workflow results and in the plan. Only
  // the exact editor that started the active selection may use its receipt.
  const [selected, setSelected] = useState(null);
  const active = selected && selected === lookup.selected;
  function begin() {
    const { identity, operation, resource, purpose } = scope;
    lookup.run({ action: "begin_live_package", member: identity, read_operation: operation, resource, purpose }, setSelected);
  }
  return <fieldset disabled={disabled} className="colony-running-registry">
    {active ? <LivePackage key={selected.selection_id} selected={selected} scope={scope} lead={lead} lookup={lookup} /> : <>
      {lead?.npm ? <>
        <p>Kept for running setup · Unverified npm package</p>
        <RegistryNpm item={lead.npm} />
        <p>Keep the registry entry current through launch approval. The colony’s shared 15-minute search window
          can end before the five minutes allowed for each setup step.</p>
        <p>Removing the package or refreshing the colony clears this selection. It won’t carry over after stopping.</p>
        <Action onClick={() => keep(null)}>Remove package</Action>
      </> : lead?.archive_url ? <>
        <p>Kept for setup · Unverified MCPB package</p>
        <RegistryPackage item={lead} />
        <Action onClick={() => keep(null)}>Remove package</Action>
      </> : lead ? <>
        <p>Kept for setup · Unverified address for <bdi>{lead.name}</bdi> · <code>{lead.endpoint}</code></p>
        {slackAddress(lead.endpoint)
          ? <p>{lookup.accounts?.slack
            ? "Use Slack channel history below. Verify the built-in Slack address and register your app."
            : "Slack channel history requires a registered app. Review setup after stopping the colony."}</p>
          : lookup.preview && <PublicPreview key={lead.endpoint} url={lead.endpoint} scope={scope}
            previousRequest={registry?.finderRequest} />}
        <Action onClick={() => keep(null)}>Remove address</Action>
      </> : registryCount(lookup.remaining) && <>
        {/* Searches retain the Finder request. A manual edit drops it, so
            another suggestion can replace only a Finder-supplied keyword. */}
        {lookup.remaining > 0 && (!registry?.keyword || registry.finderRequest) &&
          <LiveFinder finder={lookup.finder} publicSearch={scope.public_search} change={update} />}
        <Registry running live={lookup.live} livePackages={lookup.livePackages} liveSlack={lookup.accounts?.slack}
          livePackageFinder={lookup.packageFinder} publicSearch={scope.public_search} liveNpm={lookup.liveNpm}
          signIn={!!lookup.accounts} canStop={lookup.canStop}
          registry={registry} update={update} select={keep} run={lookup.run} remaining={lookup.remaining} />
      </>}
      {lookup.accounts && !lead?.archive_url && !lead?.npm && <LiveAccount key={JSON.stringify([lookup.accounts, lead?.endpoint])}
        scope={scope} services={lookup.accounts} endpoint={lead?.endpoint} keyword={registry?.keyword} run={lookup.run} />}
      {lookup.livePackages && !lead?.endpoint && (!lead?.npm || lookup.liveNpm) && <>
        <p>Check this read with the host before package setup. This step won’t download, install or launch code.</p>
        <Action onClick={begin}>Set up a package without stopping</Action>
      </>}
    </>}
  </fieldset>;
}

function ReadSetup({ scope, disabled, onPrepareRead, kind = "setup", origin, repeated = false }) {
  const lookup = React.useContext(RunningRegistry);
  const { identity, operation, resource, purpose, public_search } = scope;
  const key = JSON.stringify([kind, origin, identity, operation, resource, purpose, public_search]);
  const lead = lookup?.kept.get(key)?.item;
  const proposed = kind === "proposal";
  const suggested = kind !== "setup";
  return <>
    <strong><bdi>{identity}</bdi></strong> · <bdi>{operation}</bdi> on <bdi>{resource}</bdi>
    <p>Purpose · <bdi>{purpose}</bdi></p>
    {suggested && public_search && <>
      <p>Suggested public search · Untrusted model text</p>
      <pre><bdi>{public_search}</bdi></pre>
      <p>Check for private details before sharing. {lookup?.finder || lookup?.packageFinder
        ? "Review the exact public request before sending it to Finder."
        : "Nothing has been sent to Finder."}</p>
    </>}
    {suggested && <SetupNotice canPrepare={!!onPrepareRead} />}
    {lookup && <RunningSource key={key} scope={scope} disabled={disabled} lookup={lookup}
      lead={lead} keep={item => lookup.keep(key, item, origin?.[0])} />}
    {onPrepareRead && <button type="button" className="setup-action" disabled={disabled}
      aria-label={proposed ? `Review stop for proposed read · ${identity} · ${origin[1]}` : undefined}
      onClick={() => onPrepareRead({ ...scope, ...(proposed && { proposal: true }), ...(lead && !lead.npm && { registryLead: lead }) })}>
      {proposed ? "Review stop for proposed read" : suggested ? "Review stop for suggested read" : "Review stop for setup"}
      {repeated && <> · <bdi>{identity}</bdi></>}
    </button>}
  </>;
}

function WorkflowRecipients({ steps }) {
  return <>
    <p>Every step receives all inputs. A step also receives the full output of its dependencies.</p>
    <ul>{steps.map(({ step, member, receives_outputs_from: from }) =>
      <li key={step}><strong>{step}</strong> · {member}{from.length > 0 && <> · Receives {from.join(", ")}</>}</li>)}</ul>
  </>;
}

// A grant can still be live after an account signs out. Show both
// observations independently, without making assumptions about the run.
function AccountReminders({ reads }) {
  const pending = reads.filter(row => row.server && row.account_phase !== "authorized");
  if (!pending.length) return null;
  return <div>
    <strong>If this workflow needs these services, check Service access</strong>
    <ul>{pending.map(row => {
      const operations = accessOperations(row);
      const next = operations.includes("set_slack") ? "set_slack"
        : row.account_phase && operations.includes("login") ? "login" : "account";
      return <li key={JSON.stringify([row.identity, row.tool])}>
        {row.identity} · <code>{row.tool}</code>{row.origin && <> · <code>{row.origin}</code></>}
        {" · "}{accountPhases[row.account_phase] ?? "Sign-in status unavailable"}
        {" · "}{operations.includes(next) ? actions[next] : "Refresh to check again"}
      </li>;
    })}</ul>
  </div>;
}

function WorkflowAccessNotice({ steps, reads, daily }) {
  if (!reads) return <p>Refresh to check optional service access for this workflow.</p>;
  const members = new Set(steps.map(step => step.member));
  const relevant = reads.filter(row => members.has(row.identity));
  if (!relevant.length) return null;
  const inactive = relevant.filter(row => accessOperations(row).includes("grant"));
  return <>
    <AccountReminders reads={relevant} />
    {daily ? <p>Scheduling does not renew service grants. Check access for each member before the run.</p>
      : inactive.length > 0 && <p>The host reports no active direct grant for {inactive.map(row =>
        row.identity + " · " + row.tool).join(", ")}. If this run needs one, check sign-in where required and
        choose <strong>Review 10-minute grant</strong> under Service access first.</p>}
  </>;
}

function WorkflowForm({ workflows, flows, reads, disabled, review, daily = false, studio, replacement, setReplacement, copied, setCopied }) {
  const [zones] = useState(() => daily ? [...new Set([Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC",
    "UTC", ...(replacement ? [replacement.timezone] : []), ...(Intl.supportedValuesOf?.("timeZone") ?? [])])] : []);
  const [manual, setManual] = useState({ flow: flows[0], format: "text", drafts: {}, timezone: zones[0], time: "" });
  // A replacement belongs to the running deployment. Keep the latest edits
  // across controls refreshes that temporarily unmount this form.
  const { flow, format, drafts, timezone, time } = replacement ?? copied ?? manual;
  const update = patch => (replacement ? setReplacement : copied ? setCopied : setManual)(current => ({ ...current, ...patch }));
  const inputs = drafts[format] ?? "";
  const heading = useRef(null);
  useEffect(() => { heading.current?.focus(); }, [replacement?.id, copied?.run_id]);
  const command = daily ? dailyReview({ flow, time, timezone, inputs, format }) : runOnceReview(flow, format, inputs);
  return <>
    {copied && <>
      <h4 ref={heading} tabIndex={-1}>New run from {copied.flow}</h4>
      <p>Inputs copied from <code>{copied.run_id}</code>. Check the values and recipients below.
        A new run repeats all steps and may repeat earlier effects. No access is copied.</p>
      <button type="button" className="setup-action" disabled={disabled} onClick={() => setCopied(null)}>
        Discard copied inputs
      </button>
    </>}
    {replacement && <>
      <h4 ref={heading} tabIndex={-1}>Replacement for {flow}</h4>
      <p>Check the previous time, time zone and inputs. Review and save this schedule to start future runs.</p>
      <button type="button" className="setup-action" disabled={disabled} onClick={() => setReplacement(null)}>
        Discard replacement
      </button>
    </>}
    {studio && !replacement && <>
      <p>Schedule prototype to create a new game. Schedule improve later to test a revision of the most visited game.
        The host needs a single leader with a visit in the past day and no active comparison.
        Leave the message blank to use the team’s instructions.</p>
      <div className="portable-export-actions">
        {["prototype", "improve"].filter(name => flows.includes(name)).map(name =>
          <Action key={name} disabled={disabled || Object.values(drafts).some(Boolean)}
            onClick={() => update({ flow: name, time: time || (name === "prototype" ? "09:00" : "17:00") })}>
            Set up daily {name}
          </Action>)}
      </div>
    </>}
    <div className="portable-daily-fields">
      <label>{daily ? "Workflow" : "Workflow to run"}<select disabled={disabled || !!replacement || !!copied} value={flow}
        onChange={event => update({ flow: event.target.value, drafts: {} })}>
        {flows.map(id => <option key={id}>{id}</option>)}
      </select></label>
      <label>{daily ? "Daily input format" : "Input format"}
        <select disabled={disabled} value={format} onChange={event => update({ format: event.target.value })}>
          <option value="text">Plain text</option>
          <option value="json">JSON object (advanced)</option>
        </select>
      </label>
      {daily && <>
        <label>Daily start time<input type="time" disabled={disabled} value={time}
          onChange={event => update({ time: event.target.value })} /></label>
        <label>Time zone<select disabled={disabled} value={timezone}
          onChange={event => update({ timezone: event.target.value })}>
          {zones.map(zone => <option key={zone}>{zone}</option>)}
        </select></label>
      </>}
    </div>
    <label className="deployment-use-field">
      {daily && "Daily run · "}{format === "text" ? "Message for all steps (optional)" : "JSON inputs for all steps (optional)"}
      <textarea rows={3} disabled={disabled} autoComplete="off" value={inputs} spellCheck={false}
        placeholder={format === "json" ? "{}" : "Leave blank to run without inputs"}
        onChange={event => update({ drafts: { ...drafts, [format]: event.target.value } })} />
    </label>
    <p>Keep secrets out of these inputs.{format === "json" && " Use unique keys and up to 16 KiB."}</p>
    <WorkflowRecipients steps={workflows[flow].steps} />
    <WorkflowAccessNotice steps={workflows[flow].steps} reads={reads} daily={daily} />
    {daily && <p>Each day the colony uses the same inputs. Runs can overlap and incur model costs.
      The colony must be running at the scheduled time.</p>}
    <button type="button" className="setup-action" disabled={disabled || !command}
      onClick={() => review(command, { format })}>{daily ? "Review daily schedule" : "Review one-time run"}</button>
  </>;
}

// Compare two host observations only. The browser clock cannot decide
// whether access is active, whether a tool is needed or whether a run can start.
function ScheduledReads({ row, workflows, reads }) {
  if (row.phase !== "active" || !row.current || !row.flow || !Object.hasOwn(workflows, row.flow)) return null;
  const members = new Set(workflows[row.flow].steps.map(step => step.member));
  const relevant = reads?.filter(read => members.has(read.identity));
  if (!relevant) return <p>Refresh to check optional reads for this schedule.</p>;
  if (!relevant.length) return null;
  const accounts = <AccountReminders reads={relevant} />;
  const due = nextRunAt(row);
  if (!due) return <>{accounts}<p>Next run time unavailable. Check optional reads under Service access.</p></>;
  const next = Date.parse(due);
  const warnings = relevant.flatMap(({ identity, tool, complete, gated, active }) => {
    const key = JSON.stringify([identity, tool]);
    const label = <>{identity} · <code>{tool}</code></>;
    if (!complete || !gated) return [<li key={key}>{label} · Grant status unavailable. Refresh to check again.</li>];
    if (!active.length) return [<li key={key}>{label} · No active direct grant reported.</li>];
    const last = active.reduce((expiry, grant) => Math.max(expiry, grant.expires_at_ms), 0);
    if (last > next) return [];
    const expiry = new Date(last).toISOString();
    return [<li key={key}>{label} · All listed direct grants expire by the next run.
      Latest expiry · <time dateTime={expiry}>{expiry}</time></li>];
  });
  if (!warnings.length) return accounts;
  return <div>
    {accounts}
    <strong>Check optional reads before the next run</strong>
    <ul>{warnings}</ul>
    <p>If the workflow needs these tools, review Service access close to run time.
      Scheduling does not renew grants.</p>
  </div>;
}

function ScheduleList({ schedules, workflows, reads, disabled, review }) {
  if (!schedules.length) return <p>No schedules saved.</p>;
  return <ul>{schedules.map(row => <li key={row.id}>
    <strong>{row.flow || "Unknown workflow"}</strong> · {row.phase}
    {row.time && row.timezone && <> · Daily at {row.time} ({row.timezone})</>}
    <p>Schedule ID · <code>{row.id}</code></p>
    {!row.current ? <p role="alert">This schedule does not match the running colony. Remove it before scheduling again.</p>
      : nextRunAt(row) && <p>Next run · <time dateTime={row.next_due_at_utc}>{row.next_due_at_utc}</time></p>}
    <ScheduledReads row={row} reads={reads} workflows={workflows} />
    <button type="button" className="setup-action" disabled={disabled}
      onClick={() => review({ action: "unschedule", id: row.id })}>Review removal</button>
  </li>)}</ul>;
}

function MemberServices({ identity, origin, controls, disabled, onPrepareRead, showAccess }) {
  // No machine-readable request. Offer only the host's own unambiguous
  // choices for this step, without matching words in the model's reply.
  const rows = controls.reads?.filter(row => row.identity === identity &&
    configuredRead(controls, identity, row.tool) === row) ?? [];
  const lookup = React.useContext(RunningRegistry);
  const canAdd = (onPrepareRead || lookup?.live || lookup?.livePackages || lookup?.accounts) && !!controls.missing_reads;
  if (!rows.length && !canAdd) return null;
  const planned = canAdd ? controls.missing_reads.filter(scope => scope.identity === identity) : [];
  return <details aria-label={`Services for ${identity}`}>
    <summary>{canAdd ? "Missing a service?" : "Check this member’s services"}</summary>
    {rows.length > 0 && <>
      <p>Already configured for <strong><bdi>{identity}</bdi></strong>. Check access without stopping the colony.</p>
      <ul>{rows.map(row => <li key={row.tool}>
        <bdi>{row.operation}</bdi> on <bdi>{row.resource}</bdi> for <bdi>{row.purpose}</bdi>
        {row.origin && <> · <code>{row.origin}</code></>}
        <div><button type="button" className="setup-action" disabled={disabled}
          onClick={() => showAccess(row)}>Show access for {row.tool}</button></div>
      </li>)}</ul>
    </>}
    {planned.length > 0 && <>
      <p>Optional reads awaiting setup for <strong><bdi>{identity}</bdi></strong></p>
      <SetupNotice canPrepare={!!onPrepareRead} />
      <ul>{planned.map(scope => <li key={JSON.stringify(scope)}>
        <ReadSetup origin={origin} scope={scope} disabled={disabled} onPrepareRead={onPrepareRead} />
      </li>)}</ul>
    </>}
    {canAdd && <ManualRead identity={identity} controls={controls} disabled={disabled} onPrepareRead={onPrepareRead} />}
  </details>;
}

function ManualRead({ identity, controls, disabled, onPrepareRead }) {
  const [names, setNames] = useState({ operation: "", resource: "", purpose: "" });
  const lookup = React.useContext(RunningRegistry);
  const [lead, keep] = useState(null);
  const draft = React.useMemo(() => ({ manual: true, identity, ...names }), [identity, names]);
  const conflict = readConflict(draft, controls.reads, controls.missing_reads);
  const valid = !conflict && validManualRead(draft);
  // The operator can edit this scope. Discard the selection even if they
  // later restore the old names. The draft itself lasts only while open.
  function change(next) {
    keep(null);
    setNames(next);
  }
  return <>
    <p>Add a new optional read for <strong><bdi>{identity}</bdi></strong> on this computer.
      The host must check the scope{lookup?.live || lookup?.livePackages || lookup?.accounts ? "" : " after stopping"}.</p>
    <fieldset disabled={disabled}>
      <ReadNames names={names} change={change} />
      {conflict && <p role="alert">{conflict}</p>}
      {valid && lookup && <RunningSource key={JSON.stringify(draft)} scope={draft} disabled={disabled}
        lookup={lookup} lead={lead} keep={keep} />}
      <SetupNotice canPrepare={!!onPrepareRead} />
      {onPrepareRead && <button type="button" className="setup-action" disabled={disabled || !valid}
        onClick={() => onPrepareRead(lookup && lead && !lead.npm ? { ...draft, registryLead: lead } : draft)}>Review stop for new read</button>}
    </fieldset>
  </>;
}

function ProposedRead({ runId, output, inputs, proposals, disabled, onPrepareRead }) {
  const scope = output.proposed_read;
  // The host attributes a proposal to the step that returned it. The request
  // line itself has no member name. Compare only checked direct inputs from
  // this run, never the model's prose or the optional public search phrase.
  const matches = inputs.filter(source => source.member !== output.member &&
    source.proposed_read?.operation === scope.operation && source.proposed_read.resource === scope.resource &&
    source.proposed_read.purpose === scope.purpose);
  return <section aria-label="Proposed service read" className="colony-proposed-read" tabIndex={-1} ref={node => {
    if (node) proposals.current.set(output, node);
    else proposals.current.delete(output);
  }}>
    <h4>Untrusted member proposal · New optional read</h4>
    {matches.length > 0 && <div className="colony-read-attribution" role="note">
      <strong>Check who needs access</strong>
      <p><bdi>{output.member}</bdi> received the same read request from an earlier step and may be quoting it.
        Check whether <bdi>{output.member}</bdi> needs its own access before setting up this read.</p>
      {matches.map(source => <button key={source.step} type="button" className="setup-action" disabled={disabled}
        onClick={() => proposals.current.get(source)?.focus()}>
        Show request from <bdi>{source.member}</bdi> · <bdi>{source.step}</bdi>
      </button>)}
    </div>}
    <p>This read is outside the team’s plan. Adding it would change only this deployment on this computer.
      The host must check the proposed scope.</p>
    <ReadSetup origin={[runId, output.step]} scope={scope} disabled={disabled} onPrepareRead={onPrepareRead}
      kind="proposal" repeated={matches.length > 0} />
  </section>;
}

function RunOutput({ runId, output, disabled, onPrepareRead, history, inputs, controls, showAccess, proposals, review }) {
  const access = accessRequestRead(controls, output.member, output.access_request);
  return <div>
    <h4>{output.step} · {output.member}</h4>
    {output.text.trim() ? <>
      <p>Untrusted model output</p>
      <CopyableText text={output.text} label="Copy result" />
      <WorkbookExport output={output} disabled={disabled} history={history} inputs={inputs} />
    </> : <p>No text returned for this step.</p>}
    {access && <section aria-label="Suggested service access">
      <h4>Untrusted member suggestion · Configured read</h4>
      <p><strong><bdi>{access.identity}</bdi></strong> · <code>{access.tool}</code> · <bdi>{access.operation}</bdi>
        {" on "}<bdi>{access.resource}</bdi> for <bdi>{access.purpose}</bdi></p>
      <p>This suggestion does not establish current access. Check the host’s service details before deciding.
        Showing access makes no changes.</p>
      <button type="button" className="setup-action" disabled={disabled}
        onClick={() => showAccess(access)}>Show service access</button>
      <SlackHistoryAction row={access} disabled={disabled} review={review} />
    </section>}
    {output.missing_read && <section aria-label="Suggested service read">
      <h4>Member suggestion · Unconfigured optional read</h4>
      <ReadSetup origin={[runId, output.step]} scope={output.missing_read} disabled={disabled} onPrepareRead={onPrepareRead} kind="missing" />
    </section>}
    {output.proposed_read && <ProposedRead runId={runId} output={output} inputs={inputs}
      proposals={proposals} disabled={disabled} onPrepareRead={onPrepareRead} />}
    {!output.access_request && !output.proposed_read && !output.missing_read &&
      <MemberServices identity={output.member} origin={[runId, output.step]} controls={controls} disabled={disabled} onPrepareRead={onPrepareRead}
        showAccess={showAccess} />}
  </div>;
}

function RunTime({ value }) {
  return <time dateTime={value}>{new Date(value).toLocaleString(undefined, { timeZoneName: "short" })}</time>;
}

function RecentRuns({ controls, disabled, perform, results, hide, found, clear, onPrepareRead, copy, showAccess }) {
  const [query, setQuery] = useState("");
  const proposals = useRef(new Map());
  const id = query.trim().toLowerCase();
  const valid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(id);
  if (!Object.keys(controls.workflows).length) return null;
  const { runs, runs_complete, public_read_tools } = controls;
  const history = public_read_tools?.length ? {
    members: [...new Set(public_read_tools.map(row => row.identity))],
    recent: identity => perform({ action: "public_read_fingerprints", identity }),
  } : null;
  function row(run) {
    const failed = run.steps.filter(step => step.status === "failed");
    const open = results?.run_id === run.run_id;
    const source = open && runSource(run, controls);
    return <li key={run.run_id}>
      <strong>{run.flow}</strong> · <strong>{run.status}</strong>
      <p>Created <RunTime value={run.created_at} />
        {run.completed_at && <> · Ended <RunTime value={run.completed_at} /></>}</p>
      {failed.map(({ step, member }) =>
        <p role="alert" key={step}>Failed step <strong>{step}</strong> · {member}</p>)}
      {run.status === "failed" && !failed.length && <p role="alert">No failed step was identified.</p>}
      <details>
        <summary>Steps and run ID</summary>
        <p>Run ID · <code>{run.run_id}</code></p>
        {run.steps.map(({ step, member, status }) =>
          <p key={step}><strong>{step}</strong> · {member} · {status ?? "Status unavailable"}</p>)}
      </details>
      {canViewResults(run)
        ? <button type="button" className="setup-action" disabled={disabled} aria-expanded={open}
            onClick={() => open ? hide() : perform({ action: "run_results", run_id: run.run_id })}>
            {open ? "Hide results" : "View results"}
          </button>
        : run.status === "completed" && <p>Step results are unavailable.</p>}
      {open && run.copy_inputs === false && <p>To revise a game again, choose a saved build under Private builds.</p>}
      {source && copy && <button type="button" className="setup-action" disabled={disabled}
        onClick={() => copy(source)}>Copy inputs to new run</button>}
      {open && results.outputs.map(output => {
        const step = controls.workflows[run.flow]?.steps.find(s => s.step === output.step && s.member === output.member);
        const inputs = results.outputs.filter(source => step?.receives_outputs_from.includes(source.step));
        return <RunOutput runId={run.run_id} key={JSON.stringify([run.run_id, output.step, output.member])} output={output}
          inputs={inputs} proposals={proposals} history={history} disabled={disabled} controls={controls} review={perform} showAccess={row => showAccess(row, source)}
          onPrepareRead={onPrepareRead && (scope => onPrepareRead(scope, source))} />;
      })}
    </li>;
  }
  return <section className="portable-workflows" aria-label="Recent workflow runs">
    <h3>Recent workflow runs</h3>
    <details>
      <summary>Find a run by ID</summary>
      <p>Paste the run ID from this team’s start receipt to check its status, including older runs.</p>
      <div className="portable-daily-fields">
        <label>Workflow run ID
          <input type="search" autoComplete="off" disabled={disabled} value={query}
            aria-invalid={Boolean(id) && !valid} onChange={event => {
              setQuery(event.target.value);
              if (found) clear();
            }} />
        </label>
        <button type="button" className="setup-action" disabled={disabled || !valid}
          onClick={() => perform({ action: "run_status", run_id: id })}>Find run</button>
      </div>
      {id && !valid && <p>Enter the full run ID, including hyphens.</p>}
    </details>
    {found ? <>
      <p role="status">Run ID · <code>{found.run_id}</code></p>
      <button type="button" className="setup-action" disabled={disabled}
        onClick={() => { setQuery(""); clear(); }}>Back to recent runs</button>
      <ul>{row(found)}</ul>
    </> : <>
      {!runs_complete && <p role="alert">{runs.length
        ? "Run history is incomplete. The host lists up to 12 recent runs."
        : "Run history is unavailable. Refresh to check again."}</p>}
      {!runs.length && runs_complete && <p>No runs recorded yet.</p>}
      {runs.length > 0 && <ul>{runs.slice(0, 3).map(row)}</ul>}
      {runs.length > 3 && <details>
        <summary>Earlier runs ({runs.length - 3})</summary>
        <ul>{runs.slice(3).map(row)}</ul>
      </details>}
    </>}
  </section>;
}

function BuildActions({ selection, disabled, perform }) {
  return <div className="portable-export-actions">
    <button type="button" className="setup-action" disabled={disabled}
      onClick={() => perform(buildSelection("delivery", selection))}>Check delivery</button>
    <button type="button" className="setup-action" disabled={disabled}
      onClick={() => perform(buildSelection("publish", selection), selection)}>Review private save</button>
  </div>;
}

function BuildLookup({ choices, disabled, perform }) {
  const [runId, setRunId] = useState("");
  const [choice, select] = useState(0);
  return <details>
    <summary>Find a build by run ID</summary>
    <div className="portable-daily-fields">
      <label>Workflow and producer<select value={choice} disabled={disabled}
        onChange={event => select(Number(event.target.value))}>
        {choices.map(({ flow, step, member, resource, purpose }, index) => <option value={index} key={index}>
          {flow} · {step} · {member} · {resource} for {purpose}
        </option>)}
      </select></label>
      <label>Workflow run ID<input autoComplete="off" spellCheck={false} value={runId} disabled={disabled}
        onChange={event => setRunId(event.target.value)} /></label>
    </div>
    <BuildActions selection={{ ...choices[choice], run_id: runId.trim() }}
      disabled={disabled || !runId.trim()} perform={perform} />
  </details>;
}

function RevisionNotice() {
  return <>
    <p>Every step receives the complete private HTML source and your feedback.
      This runs the workflow once and can incur model costs. Saving a new build requires separate approval.</p>
    <p>The workflow needs instructions to use <code>private_revision</code>.
      Otherwise it may ignore the source or require fresh data.</p>
  </>;
}

function RevisionForm({ build, disabled, perform }) {
  const [feedback, setFeedback] = useState(null);
  const field = useRef(null);
  const open = feedback !== null;
  useEffect(() => { if (open) field.current?.focus(); }, [open]);
  if (!open) return <button type="button" className="setup-action" disabled={disabled}
    onClick={() => setFeedback("")}>Revise build</button>;
  const command = revisionCommand(build, feedback);
  const discardRevision = () => setFeedback(null);
  return <>
    <p>If you already saved this build, choose <strong>Check delivery</strong> to verify the file.
      Otherwise choose <strong>Review private save</strong>. When you review a revision, the host
      checks the saved file and shows you the source before you decide.</p>
    <RevisionNotice />
    <label className="deployment-use-field">Revision feedback
      <textarea aria-label="Revision feedback" ref={field} rows={4} autoComplete="off" spellCheck={false}
        disabled={disabled} value={feedback} onChange={event => setFeedback(event.target.value)} />
    </label>
    <p role={feedback && !command ? "alert" : undefined}>Describe your changes in up to 4096 UTF-8 bytes. Keep secrets out.</p>
    <div className="portable-export-actions">
      <button type="button" className="setup-action" disabled={disabled} onClick={discardRevision}>Discard feedback</button>
      <button type="button" className="setup-action" disabled={disabled || !command}
        onClick={() => perform(command, { discardRevision })}>Review revision</button>
    </div>
  </>;
}

function PrivateBuilds({ controls, disabled, perform }) {
  if (!controls.publications?.length) return null;
  const choices = publicationOptions(controls);
  return <section className="portable-workflows" aria-label="Private builds">
    <h3>Private builds</h3>
    <p>Review the original HTML and another member’s feedback from a completed workflow.
      Saving creates a private local file. Each private save needs your approval.</p>
    {studioControls(controls.studio) && <p>Studio publishing has its own approval. Scheduled games can be live
      even if you never save a private copy.</p>}
    {!controls.builds_complete && <p role="alert">Some builds could not be listed.
      {choices.length > 0 && " You can look up a specific run below."}</p>}
    {controls.builds.length ? <ul>{controls.builds.map(row => <li key={JSON.stringify([
      buildSelection("publish", row), row.flow, row.completed_at, row.content_sha256,
      controls.workflows[row.flow].definition_digest,
    ])}>
      <strong>{row.resource}</strong> for {row.purpose} · {row.member}
      <p>{row.flow} · {row.step} · <time dateTime={row.completed_at}>{row.completed_at}</time></p>
      <p>Run ID · <code>{row.run_id}</code></p>
      <details><summary>Build SHA-256</summary><code>{row.content_sha256}</code></details>
      <BuildActions selection={row} disabled={disabled} perform={perform} />
      {controls.revise_build === true && choices.some(choice => choice.flow === row.flow && choice.step === row.step &&
        choice.member === row.member && choice.resource === row.resource && choice.purpose === row.purpose) &&
        <RevisionForm build={row} disabled={disabled} perform={perform} />}
    </li>)}</ul> : <p>No eligible builds listed.</p>}
    {choices.length > 0 && <BuildLookup key={JSON.stringify(choices)} choices={choices}
      disabled={disabled} perform={perform} />}
  </section>;
}

// These are untrusted member outputs. Keep both the document and every
// response as React text, without HTML previews, links or Markdown.
function BuildReview({ details }) {
  const { html, workflow, request, ...metadata } = details;
  const { responses, ...record } = workflow;
  return <>
    <p><strong>{request.member}</strong> · {request.resource} for {request.purpose}</p>
    <p>{workflow.flow_id} · {workflow.step} · Run ID <code>{workflow.run_id}</code></p>
    <p>Private destination · <code>{details.local_file}</code></p>
    <p>Build SHA-256 · <code>{details.content_sha256}</code></p>
    {responses.map(reply => <div key={reply.step}>
      <h4>Response from {reply.member} · {reply.step}</h4>
      <pre tabIndex={0}>{reply.output}</pre>
    </div>)}
    <h4>Complete HTML source</h4>
    <pre tabIndex={0}>{html}</pre>
    <details>
      <summary>Host verification details</summary>
      <pre tabIndex={0}>{JSON.stringify({ ...metadata, request, workflow: record }, null, 2)}</pre>
    </details>
  </>;
}

function RevisionInputs({ details }) {
  const { effective_params_json, ...metadata } = details;
  const { private_revision: revision } = JSON.parse(effective_params_json);
  return <>
    <RevisionNotice />
    <p><strong>{revision.member}</strong> · {revision.resource} for {revision.purpose}</p>
    <p>{revision.step} · Run ID <code>{revision.run_id}</code></p>
    <p>Build SHA-256 · <code>{revision.content_sha256}</code></p>
    <p>Record SHA-256 · <code>{details.record_sha256}</code></p>
    <h4>Revision feedback</h4>
    <pre tabIndex={0}>{revision.feedback}</pre>
    <h4>Complete HTML source</h4>
    <pre tabIndex={0}>{revision.source_html}</pre>
    <details>
      <summary>Host verification details</summary>
      <pre tabIndex={0}>{JSON.stringify(metadata, null, 2)}</pre>
    </details>
  </>;
}

function WorkflowInputs({ details, messageText }) {
  const { params_json: original, effective_params_json: effective } = details;
  if (original !== effective) return <>
    <h4>Inputs you entered</h4>
    <pre tabIndex={0}>{original}</pre>
    <h4>Inputs the host will send</h4>
    <pre tabIndex={0}>{effective}</pre>
    <p>Check the values before starting. Numbers can round. To preserve long IDs, quote them as strings.</p>
  </>;
  return original === "{}" ? <p>No inputs.</p> : <>
    <h4>{messageText === undefined ? "JSON inputs shared with every step" : "Plain text sent to every step in the text field"}</h4>
    <pre tabIndex={0}>{messageText ?? original}</pre>
  </>;
}

function slackSecretReview(pending) {
  return pending.operation === "set_slack" || pending.operation === "reload_slack";
}

function LiveReadReview({ details }) {
  return <>
    <p><strong><bdi>{details.member}</bdi></strong> · <bdi>{details.read_operation}</bdi> on <bdi>{details.resource}</bdi>
      {" for "}<bdi>{details.purpose}</bdi></p>
    <p>Host tool · <code>{details.tool}</code></p>
    {details.operation === "retire_live_read" ? <>
      <p>This permanently retires the tool name. It still counts toward this member’s limit of 16 additions.
        Existing schedules continue.</p>
      <p>For a replacement, check Optional reads awaiting setup or return to workflow results.
        Review the new source and grant access separately.</p>
      {details.source.receipt_sha256 && <p>The installed package stays on disk.</p>}
      <PublicSearchDetails read={details.source} />
      <p>Source to retire</p>
      <pre tabIndex={0}>{JSON.stringify(details.source, null, 2)}</pre>
    </> : <AdditionDetails details={details} />}
  </>;
}

function AdditionDetails({ details }) {
  return <>
    {details.operation === "add_account_read" ? <>
      <p>Server · <code>{details.server}</code> · <code>{details.raw_operation}</code> at <code>{details.url}</code></p>
      {details.slack ? <SlackRegistration account={details.account} slack={details.slack}>
        <p>This uses the destination’s only Slack read. After approval, choose Review Slack secret setup under Service access.
          Enter the secret only in the host’s protected window.</p>
      </SlackRegistration> : <p>Account · <code><bdi>{details.account}</bdi></code></p>}
      {details.hosted && <p>Library SHA-256 · <code>{details.hosted.library_digest}</code></p>}
      <p>Sign in separately. The member may need a rebuild after the grant.</p>
      <p>Fixed public arguments</p>
    </> : details.operation === "add_installed_read" ? <>
      <Software software={details.software} />
      <p>Installation receipt · <code>{details.receipt_sha256}</code></p>
      <LaunchWarning />
      <p>Fixed public arguments</p>
    </> : <>
      <p>Public operation · <code>{details.raw_operation}</code> at <code>{details.url}</code><br />
        Definition SHA-256 · <code>{details.definition_sha256}</code></p>
      <p>Fixed public arguments · Result text limit {details.result_kib} KiB per read</p>
    </>}
    <pre tabIndex={0}>{details.arguments_json}</pre>
    <PublicSearchDetails read={details} />
    <LiveReadNotice />
  </>;
}

function Decision({ pending, disabled, decide, replacement }) {
  const heading = useRef(null);
  const studio = pending.operation.startsWith("studio_");
  useEffect(() => {
    heading.current.focus();
    if (studio) heading.current.scrollIntoView?.({ block: "start" });
  }, [studio]);
  const revision = pending.operation === "revise_build";
  const workflow = revision || pending.operation === "run_once" || pending.operation === "daily";
  const slackPage = workflow && pending.details.slack_page;
  const history = pending.operation === "slack_history" && pending.details.history;
  const phase = accountOperations.includes(pending.operation) && pending.details.read.account_phase;
  const redundant = pending.operation === "login" && phase === "authorized" ? "Already signed in"
    : pending.operation === "logout" && phase === "authorization_required" ? "Already signed out" : null;
  const signInAgain = pending.operation === "login" && phase === "reauth_required";
  const hours = pending.operation === "grant" && grantHours[pending.details.grant_window];
  const duration = hours && `${hours} ${hours === 1 ? "hour" : "hours"}`;
  const confirmLabel = duration ? `Grant access for ${duration}` : signInAgain ? "Sign in again" : decisions[pending.operation];
  return <section className="portable-workflows" aria-label="Host review">
    <h4 ref={heading} tabIndex={-1} className={studio ? "studio-heading" : undefined}>
      {studio ? decisions[pending.operation] : redundant ?? pending.summary}
    </h4>
    {studio && <><p>{pending.summary}</p><StudioReview details={pending.details} /></>}
    {pending.operation === "daily" && pending.details.studio && <p>While studio approval is active, this schedule can
      publish games or start comparisons automatically. Stopping the studio leaves this schedule in place.</p>}
    {["add_public_read", "add_installed_read", "add_account_read", "retire_live_read"].includes(pending.operation) &&
      <LiveReadReview details={pending.details} />}
    {redundant ? <p>Member grants stay unchanged.</p>
      : phase && <p>Local account · <strong>{accountPhases[phase]}</strong></p>}
    {slackSecretReview(pending) && <p>{pending.details.read.slack_prompt
      ? "Enter the Slack app’s client secret only in the host’s separate browser window. Never paste it into Forge."
      : "Check the new client secret in the approved private file before continuing."}</p>}
    {pending.details.read && <>
      <p><strong>{pending.details.read.identity}</strong> · {pending.details.read.operation}
        {" on "}{pending.details.read.resource} for {pending.details.read.purpose}</p>
      <p>Tool · <code>{pending.details.read.tool}</code>
        {pending.details.read.server && <> · Server <code>{pending.details.read.server}</code></>}</p>
      {pending.details.read.origin && <p>Service origin · <code>{pending.details.read.origin}</code></p>}
      {pending.details.read.public_read && <p>{publicResultLimit(pending.details.read.public_read)}</p>}
      <InstalledReadNotice read={pending.details.read.installed_read} />
      <PublicSearchDetails read={pending.details.read.public_read} />
    </>}
    {pending.operation === "verify_inputs" && <p>The host will list tools on <code>{pending.details.read.server}</code> with
      your signed-in account to check the saved operation and arguments. It won’t run the operation or grant access.
      A match does not guarantee the tool will be available later.</p>}
    {history && <>
      <p>Read available history and thread replies from public channel <code>{history.channel_id}</code> once
        with the signed-in Slack account. The member’s own read stays limited to one page.</p>
      <p>The host calls <code>slack_read_channel</code> and <code>slack_read_thread</code> using parent message
        timestamps from this channel. Up to {history.limit} messages per page, {history.max_requests} requests,
        {" "}{history.max_messages} messages and {history.max_bytes / 1024} KiB in total. If coverage is incomplete,
        Forge won’t offer a workbook.</p>
      <p>The original messages go to this browser for local Excel review. No model receives them.
        This fresh read can differ from a previous run. It does not extend the grant or schedule anything.</p>
      <p><GrantDetails grant={pending.details.read.active[0]} /></p>
    </>}
    {pending.operation === "grant" && <GrantNotice duration={duration ?? "10 minutes"} />}
    {pending.operation === "revoke" && <>
      <p><GrantDetails grant={pending.details.read.active.find(grant => grant.grant_id === pending.details.grant_id)} /></p>
      <p>This revokes only the selected grant. Other grants may still allow this read.</p>
    </>}
    {pending.details.flow && <p><strong>{pending.details.flow}</strong>
      {pending.details.time && <> · {pending.details.time} ({pending.details.timezone})</>}</p>}
    {pending.draft && <>
      <h4>Saved daily inputs</h4>
      <CopyableText text={pending.draft.params_json} label="Copy inputs" />
      {replacement ? <p>Finish or discard the draft for {replacement.flow} before preparing another replacement.
        You can cancel removal to return to your draft.</p> :
        <p>Both removal options stop future runs. Preparing a replacement copies these inputs and the previous
          time into a draft in this tab. Review and save it separately. Access grants stay unchanged.</p>}
    </>}
    {workflow ? <>
      <WorkflowRecipients steps={pending.details.steps} />
      {slackPage && <p>If <strong>{slackPage.member}</strong> reads Slack, each read requests one page
        of up to {slackPage.limit} recent {slackPage.limit === 1 ? "message" : "messages"}.
        Older messages and thread replies may be missing.
        {pending.operation === "daily" && " A daily run can miss messages or repeat ones from an earlier run."}</p>}
      {revision ? <RevisionInputs details={pending.details} />
        : <WorkflowInputs details={pending.details} messageText={pending.messageText} />}
    </> : pending.details.params_json && <><p>Inputs shared with every step</p><pre>{pending.details.params_json}</pre></>}
    {pending.operation === "add_public_read" ? <ListingDeadline />
      : pending.operation === "add_installed_read" ? <p>Confirm within five minutes of installation.
        Preparing this review does not extend the host’s deadline.</p>
      : !redundant && <p>This review expires after five minutes.</p>}
    {pending.operation === "publish" ? <BuildReview details={pending.details} /> : !revision && <details open={!workflow && !studio}>
      <summary>{pending.operation === "daily" ? "Full schedule from the host" : "Full host review"}</summary>
      <pre tabIndex={0}>{pending.operation === "daily" ? pending.details.spec_json : JSON.stringify(pending.details, null, 2)}</pre>
    </details>}
    <div className="portable-export-actions">
      <button type="button" className="setup-action" disabled={disabled} onClick={() => decide("cancel")}>
        {redundant ? "Back to controls" : pending.operation === "publish" ? "Reject build" : "Cancel"}
      </button>
      {!redundant && !conflictingTrial(pending.details) && <button type="button" className="setup-action primary" disabled={disabled}
        aria-label={pending.operation === "revoke" ? `Revoke access for grant ${pending.details.grant_id}` : undefined}
        onClick={() => decide("confirm")}>{confirmLabel}</button>}
      {pending.draft && !replacement && <button type="button" className="setup-action" disabled={disabled}
        onClick={() => decide("confirm", true)}>Remove and prepare replacement</button>}
    </div>
  </section>;
}

export function ColonyReviews({ deploymentId, teamSha256, request, busy, onPrepareRead, renderBackground, returnRun, clearReturnRun }) {
  return <RunningControls key={JSON.stringify([deploymentId, teamSha256])}
    teamSha256={teamSha256} request={request} busy={busy} onPrepareRead={onPrepareRead} renderBackground={renderBackground}
    previous={returnRun} clearReturnRun={clearReturnRun} />;
}

const packageSteps = {
  begin_live_package: "Checking the read with the host…",
  preview_npm_listing: "Downloading the npm release and its dependencies for review…",
  list_npm_package_tools: "Launching the reviewed npm package once to list tools…",
  preview_package_listing: "Inspecting the package before launch review…",
  inspect_package: "Inspecting the package before installation review…",
  list_package_tools: "Launching the package once to list tools…",
  select_package_tool: "Checking the selected package operation…",
  install_package: "Installing the reviewed package…",
};

function RunningControls({ teamSha256, request, busy, onPrepareRead, renderBackground, previous, clearReturnRun }) {
  const [copied, setCopied] = useState(null);
  const [controls, setControls] = useState(null);
  const [studioStatus, setStudioStatus] = useState(null);
  // Refresh closes the results. Keep only chosen listings in this deployment,
  // keyed to the same validated read and (for suggestions) run and step.
  const [kept, setKept] = useState(() => new Map());
  const [registryVersion, setRegistryVersion] = useState(0);
  // A new list retires the previous list and any inspected definition.
  const [inventoryId, setInventoryId] = useState(null);
  const [finderReview, setFinderReview] = useState(null);
  const [packageSelection, setPackageSelection] = useState(null);
  function keep(key, item, runId) {
    setKept(current => {
      const next = new Map(current);
      if (item) next.set(key, { item, runId });
      else next.delete(key);
      return next;
    });
  }
  function hideResults() {
    setKept(current => new Map([...current].filter(([, row]) => !row.runId)));
    setResults(null);
  }
  const [pending, setPending] = useState(null);
  const [lastWrite, setLastWrite] = useState(null);
  const [replacement, setReplacement] = useState(null);
  const [found, setFound] = useState(null);
  const [results, setResults] = useState(null);
  // An access review closes the results, including runs found by ID. Keep
  // only the workflow reference. Copying still requires a fresh host read.
  const [accessRun, setAccessRun] = useState(null);
  const original = accessRun ?? previous;
  const [observation, setObservation] = useState(null);
  const [slackHistory, setSlackHistory] = useState(null);
  const [installation, setInstallation] = useState(null);
  const [progress, setProgress] = useState("");
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const panel = useRef(null);
  const accessRows = useRef(new Map());
  const feedback = useRef(null);
  useEffect(() => { if (error || !replacement?.id) feedback.current?.focus(); }, [message, error, replacement?.id]);
  const started = useRef(false);
  const locked = useRef(false);
  const disabled = busy || Boolean(progress);
  const editingDisabled = disabled || Boolean(pending);
  const workflows = controls ? Object.keys(controls.workflows) : [];
  const flows = workflows.filter(flow => !controls.schedules.some(row => row.flow === flow));
  const workflowKey = ids => JSON.stringify(ids.map(id => [id, controls.workflows[id].definition_digest]));

  function copy({ run_id, flow, definition_digest, steps }) {
    perform({ action: "run_inputs", run_id, flow, definition_digest }, { run_id, flow, definition_digest, steps });
  }

  async function perform(command, selection) {
    const { action } = command;
    const decision = action === "confirm" || action === "cancel";
    const writing = writeActions.includes(action);
    const writeDecision = decision && writeActions.includes(pending?.operation);
    const dispatch = action === "confirm" && pending?.operation === "review_write";
    let receivedDecision = false;
    const draft = action === "confirm" && selection?.prepareReplacement ? pending?.draft : null;
    if (busy || locked.current || (pending && !decision)) return;
    const studio = action.startsWith("studio_");
    if (studio && !studioControls(controls?.studio)) return;
    const finding = action.startsWith("finder_");
    const asking = action === "finder_query";
    const findingPackage = action === "finder_packages" || (asking && finderReview?.mode === "packages");
    if (finding) {
      const route = findingPackage ? packageFinder : finder;
      if (!route) return;
      if (asking) {
        if (!finderReview || command.review_id !== finderReview.review_id || command.confirm !== "find") return;
      } else {
        if (!route.models.includes(command.model)) return;
        if (findingPackage) {
          const ids = command.package_ids;
          if (Object.keys(command).length !== 4 || typeof command.need !== "string" ||
              !Array.isArray(ids) || !ids.length || ids.length > 16 || new Set(ids).size !== ids.length ||
              !ids.every(id => typeof id === "string" && /^[0-9a-f]{64}$/.test(id))) return;
        } else if (action === "finder_preview") {
          if (command.mode !== "keywords") return;
        } else if (!["finder_select", "finder_draft"].includes(action) ||
            !inventoryId || command.inventory_id !== inventoryId) return;
      }
    }
    const packageStep = Object.hasOwn(packageSteps, action);
    const addingInstalled = action === "add_installed_read";
    const addingAccount = action === "add_account_read";
    const lookupAccount = action === "lookup_account";
    const addingRead = action === "add_public_read" || addingInstalled || addingAccount;
    if ((addingAccount || lookupAccount) && controls?.live_account_reads !== true) return;
    if (action === "add_public_read" && (controls?.live_public_reads !== true ||
        controls.preview_public !== true || command.inventory_id !== inventoryId ||
        (command.public_search && controls.live_public_search !== true))) return;
    if ((packageStep || addingInstalled) && controls?.live_installed_reads !== true) return;
    if ((action === "preview_npm_listing" || action === "list_npm_package_tools") && (!liveNpm || !packageSelection)) return;
    if ((addingInstalled || action === "inspect_package" || action === "preview_package_listing" || action === "preview_npm_listing") &&
        (!packageSelection || command.selection_id !== packageSelection.selection_id)) return;
    locked.current = true;
    // Only an explicit request can expose the private player link. Drop it
    // before any subsequent command, including a failed refresh or rollback.
    setStudioStatus(null);
    // The editor also retains this exact object. A new host command, even
    // a failed query, must not leave a previous Send button available.
    setFinderReview(null);
    // A comparison is scoped to the open preview. Preserve its run (including
    // a run found by ID) and return only the validated receipt projection.
    const comparing = action === "public_read_fingerprints";
    const checkingInstallation = action === "check_installation";
    const previewing = action === "discover" || action === "inspect";
    if (action === "controls" || action === "retire_live_read") setInventoryId(null);
    if (writing || studio || ["controls", "begin_live_package", "review", "add_public_read", "add_account_read", "retire_live_read", "run_once", "daily", "unschedule",
      "publish", "revise_build", "confirm", "cancel"].includes(action)) setPackageSelection(null);
    // Leave the live editor mounted until a matching host offer arrives.
    // A rejected argument can be corrected against the same inspection.
    if (!finding && !comparing && !checkingInstallation && !previewing && !lookupAccount && !packageStep && !addingRead && action !== "registry") {
      if (!["controls", "run_results", "run_status"].includes(action)) setKept(new Map());
      if (action === "run_results") {
        setKept(current => new Map([...current].filter(([, row]) => !row.runId || row.runId === command.run_id)));
      } else setFound(null);
      setResults(null);
    }
    setObservation(null);
    setSlackHistory(null);
    setInstallation(null);
    setError("");
    setMessage("");
    try {
      if (action === "studio_status") {
        setProgress("Checking the player and game metrics…");
        const reply = await request(command);
        if (panel.current) setStudioStatus(checkedStudioStatus(reply, controls.studio));
        return;
      }
      if (finding) {
        setProgress(asking ? "Asking the selected model…" : "Checking the public Finder request…");
        const reply = await request(command);
        if (!panel.current) return;
        if (asking) selection(reply);
        else {
          if (!validInventoryId(reply?.finder?.review_id)) throw new Error();
          // Even identical host replies belong to distinct editor requests.
          const question = { ...reply.finder };
          selection({ ...reply, finder: question });
          setFinderReview(question);
        }
        return;
      }
      if (lookupAccount) {
        setProgress("Complete temporary sign-in in the provider’s browser window…");
        const result = await request(command);
        if (panel.current) selection(result);
        return;
      }
      if (packageStep) {
        setProgress(packageSteps[action]);
        const result = await request(command);
        if (!panel.current) return;
        if ((action === "preview_npm_listing" || action === "list_npm_package_tools") && npmListingErrors.has(result?.error)) {
          setError("The host could not confirm the registry entry before launch. It may have expired or changed. Choose Close package setup, then Remove package and repeat the registry search.");
          return;
        }
        if (action === "preview_npm_listing" && npmNodeErrors.has(result?.error))
          throw new Error(result.error);
        if (action === "begin_live_package") {
          const selected = checkedPackageSelection(result, command);
          setPackageSelection(selected);
          selection(selected);
        } else selection(result);
        return;
      }
      if (checkingInstallation) {
        if (!selection?.installed_read || configuredRead(controls, command.identity, command.tool) !== selection) return;
        setProgress("Checking the installation with the host…");
        const reply = await request(command);
        if (panel.current) setInstallation({ row: selection, verified: checkedInstallation(reply, selection) });
        return;
      }
      if (previewing) {
        if (controls?.preview_public !== true) return;
        setInventoryId(null);
        setProgress(action === "discover" ? "Listing public tools…" : "Checking the selected definition…");
        const reply = await request(command);
        if (!panel.current) return;
        if (reply?.error === contactLimit) throw new Error(contactLimit);
        selection(reply);
        if (action === "discover" || controls.live_public_reads === true) setInventoryId(reply.inventory_id);
        return;
      }
      if (action === "registry") {
        setProgress("Searching the public MCP Registry…");
        const reply = await request(command);
        if (!panel.current) return;
        if (!registryCount(reply?.registry_remaining)) throw new Error();
        setControls(current => ({ ...current, registry_remaining: reply.registry_remaining }));
        if (reply.registry_failed === true) {
          setError("The registry search failed. Check the keyword before trying again.");
          return;
        }
        if (!Array.isArray(reply.listings) || reply.listings.length > 20 || !reply.listings.every(validRegistryLead)
            || (reply.packages !== undefined && (!Array.isArray(reply.packages) || reply.packages.length > 20 ||
              !reply.packages.every(validRegistryPackage)))
            || (reply.next_after !== undefined && (typeof reply.next_after !== "string" || !/^[0-9a-f]{64}$/.test(reply.next_after)))) throw new Error();
        if (liveNpm && (reply.npm_packages !== undefined || reply.npm_package_ids !== undefined)) {
          const { npm_packages: releases, npm_package_ids: ids } = reply;
          if (!Array.isArray(releases) || releases.length > 20 || !releases.every(validRegistryNpm) ||
              !Array.isArray(ids) || releases.length !== ids.length) throw new Error();
          // An npm ID authorizes a particular download after confirmation.
          // Verify it before making that release available even without Finder.
          const expected = await Promise.all(releases.map(fingerprint));
          if (!panel.current) return;
          if (expected.some((id, i) => id !== ids[i])) throw new Error();
        }
        selection(reply);
        return;
      }
      if (comparing || action === "recent_public_reads") {
        setProgress("Checking recent public reads…");
        const reply = await request(command);
        if (panel.current) {
          const result = checkedPublicReads(reply, command.identity, controls.public_read_tools);
          if (comparing) return result;
          setObservation({ result });
        }
        return;
      }
      if (action === "run_inputs") {
        setProgress("Checking the previous run with the host…");
        const reply = await request(command);
        if (panel.current) setCopied(checkedRunInputs(reply, selection, controls));
        return;
      }
      if (action === "run_status") {
        setProgress("Checking workflow run…");
        const reply = await request(command);
        if (panel.current) setFound(checkedRunStatus(reply, command.run_id, controls));
        return;
      }
      if (action === "run_results") {
        const run = found ?? controls.runs.find(row => row.run_id === command.run_id);
        if (run?.run_id !== command.run_id || !canViewResults(run)) {
          throw new Error("Refresh to check this run before viewing results.");
        }
        setProgress("Loading workflow results…");
        const reply = await request(command);
        if (panel.current) setResults(checkedRunResults(reply, run, controls));
        return;
      }
      if (action === "delivery") {
        setProgress("Checking the private file…");
        const receipt = await request(command);
        if (typeof receipt?.message !== "string" || !receipt.message.trim()) {
          throw new Error("The host could not verify this file.");
        }
        setMessage(`Run ${command.run_id} · ${command.step} · ${receipt.message}`);
        return;
      }
      if (decision) {
        if (action === "confirm" && pending.operation === "run_once") {
          setCopied(null);
          setAccessRun(null);
          clearReturnRun?.();
        }
        // Consume the review before submitting it, even if the reply is lost.
        setPending(null);
        // A private save can precede a revision. Keep the disabled forms
        // mounted through the refresh. Their deployment and build keys
        // discard feedback if the source changes or disappears.
        if (action === "confirm" && pending.operation === "revise_build") pending.discardRevision();
        else if (action === "confirm" && pending.operation !== "publish") setControls(null);
        if (dispatch) setProgress("Awaiting the host’s decision and service response. Do not repeat the write.");
        else if (action === "confirm" && slackSecretReview(pending) && pending.details.read.slack_prompt)
          setProgress("Complete Slack secret entry in the host’s separate browser window. Waiting for the host…");
        else if (action === "confirm" && pending.operation === "login")
          setProgress("Complete sign-in in your browser. Waiting for the host…");
        else if (action === "confirm" && pending.operation === "verify_inputs")
          setProgress("Checking service inputs with the host…");
        else if (action === "confirm" && pending.operation === "slack_history")
          setProgress("Reading Slack history and thread replies…");
        else setProgress("Sending your decision…");
        const result = await request(command);
        if (!panel.current) return;
        if (action === "confirm" && pending.operation === "slack_history") {
          const history = checkedSlackHistory(result, pending);
          if (!history) throw new Error();
          setSlackHistory(history);
          return;
        }
        if (typeof result?.message !== "string" || !result.message.trim()) {
          throw new Error("The host did not return a receipt.");
        }
        if (dispatch || (action === "confirm" && pending.operation === "reject_write")) {
          const receipt = writeReceipt(result, pending.details);
          if (!receipt) throw new Error();
          setLastWrite(receipt);
        }
        // Controls stay unmounted until a matching calendar returns. A
        // failed refresh after a confirmed removal can be retried safely.
        if (draft) {
          const { params_json, ...source } = draft;
          setReplacement({ ...source, ...workflowInputDraft(params_json) });
        }
        if (action === "confirm" && pending.operation === "daily") setReplacement(null);
        receivedDecision = true;
        if (!writeDecision) setMessage(result.message);
        else if (action === "cancel") setMessage("Review canceled.");
        else if (pending.operation === "add_write_route") setMessage("Write destination saved. No write was sent.");
      } else if (action !== "controls") {
        setProgress("Preparing the host review…");
        const offer = await request(command);
        if (action === "daily" && replacement && offer?.details && offer.details.deployment !== replacement.deployment) {
          setReplacement(null);
          throw new Error("The deployment changed. Refresh before reviewing this schedule again.");
        }
        const review = writing ? checkedWriteReview(offer, command, controls)
          : action === "publish" ? await checkedBuildReview(offer, selection, controls, teamSha256)
          : action === "revise_build" ? await checkedRevisionReview(offer, command, controls)
          : checkedReview(offer, command, controls, studio ? selection : addingInstalled ? { selected: packageSelection, installed: selection } : undefined);
        if (addingRead) {
          setPackageSelection(null);
          setInventoryId(null);
          setKept(new Map());
          setFound(null);
          setResults(null);
        }
        // Only decode text that this form encoded and the host echoed exactly.
        // Advanced JSON stays verbatim, including integers outside JS precision.
        const messageText = (action === "run_once" || action === "daily") && selection.format === "text"
          ? JSON.parse(review.details.params_json).text : undefined;
        setPending({ ...review, operation: action === "review" ? command.operation : action, messageText,
          discardRevision: action === "revise_build" ? selection.discardRevision : undefined,
          draft: action === "unschedule" ? replacementDraft(review.details, controls) : null });
        return;
      }
      setProgress("Checking colony controls…");
      const next = checkedControls(await request({ action: "controls" }));
      if (!panel.current) return;
      const candidate = draft ?? replacement;
      if (candidate && !(action === "confirm" && pending.operation === "daily") &&
          !replacementAvailable(candidate, next)) {
        setReplacement(null);
        setError("The calendar or workflow changed. Check the current schedules before creating a replacement.");
      }
      if (copied && !sameRunWorkflow(copied, next)) {
        setCopied(null);
        setError("The workflow changed. Check the current recipients before starting a new run.");
      }
      if (!registryCount(next.registry_remaining)) setKept(new Map());
      else {
        // Another window may have filled the only slot since this selection.
        const slackTaken = next.live_account_reads === true && next.live_slack_available !== true;
        setKept(current => new Map([...current].filter(([, { item }]) =>
          !item.npm && !(slackTaken && item.endpoint && slackAddress(item.endpoint)))));
      }
      setRegistryVersion(version => version + 1);
      setLastWrite(last => recordedWrite(next, last));
      setControls(next);
    } catch (failure) {
      if (writing || writeDecision) {
        setControls(null);
        if (dispatch && !receivedDecision) {
          setLastWrite({ request_id: pending.details.request_id, digest: pending.details.proposal_id, status: "unverified" });
        }
        setError(receivedDecision ? "Decision received. Refresh to check the current list of writes."
          : dispatch ? "No verified receipt. Refresh to check this request before taking any further action."
          : writeDecision ? "The host did not confirm this decision. Refresh to check the current status."
          : "Could not verify the write review. Check the service, sign-in and proposal, then refresh. Nothing was approved.");
        return;
      }
      if (studio) {
        setError(action === "studio_status"
          ? "Could not verify the player link and metrics. Refresh colony controls to check whether the studio is active."
          : "Could not verify this studio review. Refresh colony controls and check the current settings. Nothing was confirmed.");
        return;
      }
      if (finding) {
        if (findingPackage) {
          setError(asking
            ? "Finder returned no usable package suggestion. Review a fresh request or choose a package manually."
            : "Could not verify the Finder request. Check the model and public request. If the packages expired, search the registry again.");
          return;
        }
        setError(asking
          ? "Finder returned no usable suggestion. If the listing expired, list the tools again. Review a fresh request or continue manually."
          : "Could not verify the Finder request. Check the model and public request. If the listing expired, list the tools again.");
        return;
      }
      if (packageStep) {
        if (action === "preview_npm_listing" && npmNodeErrors.has(failure?.message)) {
          setError(failure.message);
          return;
        }
        setError(action === "begin_live_package"
          ? "Could not verify this package selection. Check the member and read, then refresh the colony."
          : action === "install_package" ? "Could not verify installation. The package may have been installed. Review it again before adding a read."
          : action === "preview_npm_listing" ? "Could not verify this npm release and its dependencies. Check the release or repeat the registry search before approving another download."
          : action === "list_package_tools" || action === "list_npm_package_tools" ? "Could not verify the tool list. The package may have run. Inspect it again before approving another launch."
          : "Could not verify the package review. Check the release, independent pin and operation. If the selection expired, close package setup and start again.");
        return;
      }
      if (checkingInstallation) {
        if (panel.current) setInstallation({ row: selection, verified: null });
        return;
      }
      if (previewing) {
        setError(failure?.message === contactLimit
          ? "This colony has made eight listing attempts. Wait up to 15 minutes before trying again. A new search cannot reset the limit."
          : "Could not verify the public preview. Check the address and list the tools again. If the listing expired, repeat the registry search.");
        return;
      }
      if (action === "registry") {
        setKept(new Map());
        setControls(current => current && { ...current, registry_remaining: undefined });
        setError("The host could not confirm the public search. Refresh to check available searches.");
        return;
      }
      if (comparing || action === "recent_public_reads") {
        // Never display unverified response details, including error bodies.
        if (panel.current && !comparing) setObservation({ result: null });
        return;
      }
      if (action === "run_inputs") {
        setError("Could not verify the previous inputs for this workflow. Check the run or enter new inputs.");
        return;
      }
      if (action === "revise_build") {
        setError("The host could not verify this revision. Check that the listed build is saved privately and refresh before trying again. Nothing was confirmed.");
        return;
      }
      if (lookupAccount || addingAccount) {
        setError(lookupAccount
          ? "Could not verify the temporary account lookup. Check the endpoint before signing in again."
          : "Could not verify the account review. Check the read, account and fixed arguments. Nothing was confirmed.");
        return;
      }
      if (addingRead) {
        setError(addingInstalled
          ? "Could not verify the host review. Check the installed read and fixed arguments. If the selection expired, close package setup and start again. Nothing was confirmed."
          : "Could not verify the host review. Check the read, fixed arguments and any search phrases. If the listing expired, list and inspect the tool again. Nothing was confirmed.");
        return;
      }
      const detail = pending?.operation === "revise_build"
        ? "The host could not confirm the revision status."
        : failure?.code === "read_timeout"
        ? "The colony host took too long to respond." : failure?.message || "The colony host is unavailable.";
      if (decision || action === "controls") {
        setKept(new Map());
        setControls(null);
      }
      const liveGrant = command.operation === "grant" && configuredRead(controls, command.identity, command.tool)?.live_account;
      if (pending?.operation === "slack_history" || command.operation === "slack_history") {
        setControls(null);
        setError(action === "confirm"
          ? "Slack history could not be verified. The read may have started. No workbook is available. Refresh before reviewing another read."
          : "The host could not verify this Slack history review. Refresh to check the account and grant.");
      } else if (action === "retire_live_read") {
        setControls(current => current && { ...current, reads: null, missing_reads: undefined });
        setError("Could not verify retirement. Choose Refresh to check the read and its grants. Nothing was confirmed.");
      } else if (action === "review" && (liveGrant || command.operation === "revoke" || accountOperations.includes(command.operation))) {
        // The host may have observed a different account or grant list.
        // Keep the calendar available while the operator refreshes access.
        setControls(current => current && { ...current, reads: null, missing_reads: undefined });
        setError(command.operation === "revoke"
          ? `${detail} Choose Refresh to check the current grants before changing access.`
          : `${detail} Choose Refresh to check the current account before trying again.`);
      } else if (action === "confirm" && pending.operation === "login") {
        setError(receivedDecision
          ? "The account status could not be refreshed. Choose Refresh to check it again."
          : `${detail} Sign-in may have finished. Choose Refresh to check the account before signing in again.`);
      } else if (action === "confirm" && pending.operation === "publish") {
        const { run_id, step } = pending.details.workflow;
        setError(`${detail} Refresh and choose Check delivery for run ${run_id} · ${step} before trying again.`);
      } else if (action === "confirm" && (pending.operation === "run_once" || pending.operation === "revise_build")) {
        setError(`${detail} Refresh and check Recent workflow runs for ${pending.details.flow}. The history may be incomplete or include scheduled runs. If duplicate work matters, do not start another run until you can verify what happened.`);
      } else {
        setError(decision ? detail + " Refresh to check the current state before trying again." : detail);
      }
    } finally {
      setProgress("");
      locked.current = false;
    }
  }

  useEffect(() => {
    if (busy) {
      if (!locked.current) {
        setFinderReview(null);
        setStudioStatus(null);
      }
      setObservation(null);
      setInstallation(null);
    }
    if (busy || started.current) return;
    started.current = true;
    perform({ action: "controls" });
  }, [busy]);

  const hasStudio = studioControls(controls?.studio);
  const heading = workflows.length ? "Workflows, schedules and access" : "Schedules and access";
  const dailySchedules = controls && (
      <section className="portable-workflows" aria-label="Daily schedules">
        <h3>Daily schedules</h3>
        <ScheduleList schedules={controls.schedules} reads={controls.reads} workflows={controls.workflows}
          disabled={editingDisabled} review={perform} />
        {flows.length
          ? <WorkflowForm daily studio={hasStudio} key={replacement?.id ?? workflowKey(flows)} replacement={replacement}
            setReplacement={setReplacement}
            workflows={controls.workflows} reads={controls.reads} flows={flows} disabled={editingDisabled} review={perform} />
          : <p>{workflows.length
            ? "Remove an existing schedule before changing its time."
            : "This colony has no workflows to schedule."}</p>}
      </section>
  );
  const reviews = <section ref={panel} className="portable-team-review" aria-label={heading}>
    <div className="requirement-heading">
      <h3>{heading}</h3>
      {!pending && <button type="button" disabled={disabled} className="setup-action"
        onClick={() => perform({ action: "controls" })}>Refresh</button>}
    </div>
    {progress && <p role="status">{progress}</p>}
    {message && <p ref={error ? null : feedback} tabIndex={-1} role="status">{message}</p>}
    {error && <p ref={feedback} tabIndex={-1} role="alert">{error}</p>}
    {slackHistory && <SlackHistoryWorkbook history={slackHistory} disabled={disabled} onClose={() => perform({ action: "controls" })} />}
    {lastWrite && !pending && <WriteResult receipt={lastWrite} />}
    {pending && (writeActions.includes(pending.operation)
      ? <WriteDecision details={pending.details} disabled={disabled} last={lastWrite}
        decide={action => perform({ action, review_id: pending.review_id })} />
      : <Decision pending={pending} disabled={disabled} replacement={replacement}
      decide={(action, prepareReplacement) => perform({ action, review_id: pending.review_id }, { prepareReplacement })} />)}
    {controls && <div hidden={Boolean(pending)}>
      {hasStudio && <>
        <Studio key={controls.studio.id ?? "stopped"} studio={controls.studio} status={studioStatus}
          disabled={editingDisabled} perform={perform} hide={() => setStudioStatus(null)} />
        {dailySchedules}
      </>}
      {workflows.length > 0 && <section className="portable-workflows" aria-label="Run a workflow once">
        <h3>Run a workflow once</h3>
        <p>Start one run now. Existing schedules stay unchanged. Model calls can incur charges.</p>
        {hasStudio && <p>One-time runs are for review. Only daily schedules can publish to the player and choose a game to improve.</p>}
        {original && !copied && !results && <div>
          <h4>{accessRun ? "After service access" : "After service setup"} · {original.flow}</h4>
          <p>The original run <code>{original.run_id}</code> has ended. Check the member’s access before starting a new run.</p>
          {sameRunWorkflow(original, controls)
            ? <button type="button" className="setup-action" disabled={editingDisabled}
                onClick={() => copy(original)}>Copy inputs to new run</button>
            : <p>The workflow changed. Enter new inputs and review the recipients.</p>}
          <button type="button" className="setup-action" disabled={editingDisabled}
            onClick={() => accessRun ? setAccessRun(null) : clearReturnRun?.()}>Dismiss previous run</button>
        </div>}
        <WorkflowForm key={workflowKey(workflows)} flows={workflows} copied={copied} setCopied={setCopied}
          workflows={controls.workflows} reads={controls.reads} disabled={editingDisabled} review={perform} />
      </section>}
      <RecentRuns controls={controls} disabled={editingDisabled} copy={copied ? null : copy} perform={perform} onPrepareRead={onPrepareRead}
        found={found} clear={() => { setFound(null); hideResults(); }}
        results={results} hide={hideResults} showAccess={(row, source) => {
          const entry = accessRows.current.get(row);
          if (entry) {
            // A new access review supersedes the setup reminder, even
            // when this run does not permit its inputs to be copied.
            clearReturnRun?.();
            setAccessRun(source);
            entry.focus();
          }
        }} />
      <ServiceWrites controls={controls} disabled={editingDisabled} perform={perform} last={lastWrite} />
      <section className="portable-workflows" aria-label="Service access">
        <h3>Service access</h3>
        {controls.reads === null ? <p>Choose Refresh to reload service access.</p> : controls.reads.length ? <>
          <p>Review access for each member. Signing in to a service and granting a read are separate decisions.</p>
          <ul>{controls.reads.map((row, index) => <ReadAccess key={JSON.stringify([row.identity, row.tool, index])}
            rowRef={node => {
              if (node) accessRows.current.set(row, node);
              else accessRows.current.delete(row);
            }}
            unique={configuredRead(controls, row.identity, row.tool) === row}
            verified={installation?.row === row ? installation.verified : undefined}
            row={row} windows={grantWindows(controls)} disabled={editingDisabled} review={perform} />)}</ul>
        </> : <p>No optional reads configured.</p>}
        {controls.public_read_tools === null &&
          <p role="alert">The host could not verify the public tools for read history. Refresh to check again.</p>}
        {controls.public_read_tools?.length > 0 &&
          <RecentPublicReads key={JSON.stringify(controls.public_read_tools)} tools={controls.public_read_tools}
            disabled={editingDisabled} perform={perform} observation={observation} clear={() => setObservation(null)} />}
        {controls.missing_reads === null &&
          <p role="alert">The host could not verify which optional reads need setup. Refresh to check again.</p>}
      </section>
      {controls.missing_reads?.length > 0 && <section className="portable-workflows" aria-label="Optional reads awaiting setup">
        <h3>Optional reads awaiting setup</h3>
        <SetupNotice canPrepare={!!onPrepareRead} />
        <ul>{controls.missing_reads.map(scope => <li key={JSON.stringify(scope)}>
          <ReadSetup scope={scope} disabled={editingDisabled} onPrepareRead={onPrepareRead} />
        </li>)}</ul>
      </section>}
      {!hasStudio && dailySchedules}
      <PrivateBuilds controls={controls} disabled={editingDisabled} perform={perform} />
    </div>}
  </section>;
  // Use the same observation in the stop review. Opening it must not
  // refresh the controls, dismiss the result or submit a service request.
  // Manual package selection does not require a directory search or the
  // ability to stop this revision. Each live source has its own host flag.
  const live = controls?.preview_public === true && controls.live_public_reads === true;
  const livePackages = controls?.live_installed_reads === true;
  const liveNpm = livePackages && controls.live_npm_packages === true;
  const route = controls && finderAvailable(controls) && {
    models: controls.finder_models, providers: controls.finder_providers, inventoryId, run: perform, finderReview,
  };
  const finder = live && route;
  const packageFinder = livePackages && controls.live_package_finder === true && route;
  const accounts = liveAccounts(controls);
  const registry = accounts || livePackages || ((onPrepareRead || live) && registryCount(controls?.registry_remaining))
    ? { accounts, remaining: controls.registry_remaining, preview: controls.preview_public === true,
      live, livePackages, liveNpm, canSearch: controls.live_public_search === true, canStop: !!onPrepareRead,
      inventoryId, run: perform, kept, keep, finder, packageFinder, version: registryVersion,
      selected: packageSelection, closePackage: () => setPackageSelection(null) } : null;
  return <RunningRegistry.Provider value={registry}>
    {reviews}{renderBackground?.(controls)}
  </RunningRegistry.Provider>;
}
