import React, { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  approvalCommand, approvalText, checkPreview, currentInstallation, endpointHost, hostedSource, matchesOptionalReads,
  matchesInputs, packageAllowed, prepareReads, publicResultLimit, registryKeyword, requiredArgumentRows, validRegistryLead,
  validRegistryPackage, reviewGroups, savedSourceSummary, scopeKey, suggestedRows,
  studioUsage, hasSavedSlack, slackAddress, slackCallback, slackChannelIds, slackEndpoint, slackOperation,
} from "./colony-services.mjs";
import { Action, CopyableText, Field, PublicSearchDetails, RegistryNpm } from "./colony-services-fields.jsx";
import { PackageRead, RegistryPackage } from "./colony-package.jsx";
import { AccountLookup } from "./colony-account-lookup.jsx";
import { ColonyFinder, emptyPublicEndpoint, finderAvailable, LiveFinder, packageFinderAvailable, visibleJson } from "./colony-finder.jsx";
import { validManualRead, validProposedRead, validReadHint, validReadLabel, validReadNames, validReadOperation } from "./colony-reviews.mjs";

function inspectedFields(draft, services) {
  if (draft.confirmed || draft.args?.length || draft.publicSearch || services.allow_public !== true ||
      services.interrupted || services.addition?.retry_sha256) return null;
  const { kind, inspection, operation, url, packageSchema } = draft;
  if (kind === "public" && endpointHost(url) && operation && inspection?.url === url &&
      inspection.operation === operation && typeof inspection.definition_sha256 === "string" &&
      /^[a-f0-9]{64}$/.test(inspection.definition_sha256)) {
    return requiredArgumentRows(inspection.input_schema, inspection.fields);
  }
  // The caller checks the current installation receipt. Only a fresh
  // installation keeps the reviewed schema, never a reselected receipt.
  if (kind === "installed" && draft.installed && packageSchema && draft.packageFields) {
    return requiredArgumentRows(JSON.parse(packageSchema), draft.packageFields);
  }
  return null;
}

export function Arguments({ rows = [], searching, required, change }) {
  const edit = (index, patch) => change(rows.map((row, i) => index === i ? { ...row, ...patch } : row));
  return <>
    <h4>Fixed public arguments</h4>
    <p>Members and models can see these values. Keep secrets, account details and private data out.
      Leave this empty if the operation needs no fixed arguments.</p>
    {required && <>
      <p>Copy the required names and types from the reviewed schema. You supply the values.</p>
      <Action onClick={() => change(required)}>Fill required fields</Action>
    </>}
    {rows.map(({ name, type, value }, index) => <div key={index} className="portable-daily-fields">
      <Field label="Name" value={name} maxLength={64} onChange={name => edit(index, { name })} />
      <Field label="Type" value={type} onChange={type => edit(index, { type, value: "" })}>
        <option value="identifier">Identifier</option>
        <option value="integer">Whole number</option>
        <option value="boolean">Boolean</option>
      </Field>
      <Field label="Value" value={value} onChange={value => edit(index, { value })}>
        {type === "boolean" && <>
          <option value="">Choose…</option><option>true</option><option>false</option>
        </>}
      </Field>
      <Action aria-label={`Remove argument ${index + 1}`} onClick={() => change(rows.filter((_, i) => i !== index))}>Remove</Action>
    </div>)}
    {rows.length < (searching ? 15 : 16) && <Action onClick={() => change([...rows, { name: "", type: "identifier", value: "" }])}>
      Add argument
    </Action>}
  </>;
}

export function ResultLimit({ value = 16, change }) {
  return <>
    <Field label="Result text limit per read" value={value} onChange={change}>
      <option value="16">16 KiB (default)</option>
      <option value="64">64 KiB</option>
    </Field>
    <p>The host truncates longer results. A larger limit can increase model costs.</p>
  </>;
}

export function ReadOnlyCheck({ resource, confirmed, change }) {
  return <p><label><input type="checkbox" checked={!!confirmed}
    onChange={event => change(event.target.checked)} />
    I verified that this operation is read-only and these arguments limit all results to <strong>{resource}</strong>.
  </label></p>;
}

export function PublicSearch({ search, change, full }) {
  if (full) return <p>Remove a fixed argument to make room for public search phrases.</p>;
  if (!search) return <Action onClick={() => change({ parameter: "", phrases: [""] })}>
    Add public search phrases
  </Action>;
  return <>
    <h4>Public search phrases</h4>
    <p>The agent can choose one approved phrase per read. The public service receives only one of these
      exact phrases as the search parameter, along with any fixed arguments. Never enter confidential data.</p>
    <Field label="Search parameter name" value={search.parameter} autoCapitalize="none" autoCorrect="off"
      onChange={parameter => change({ ...search, parameter })} />
    <p>Enter 1 to 8 distinct phrases, up to 120 characters each. Separate words with single spaces.
      Start each word with A–Z, a–z or 0–9. You can also use periods, underscores, plus signs and dashes within words.</p>
    <label className="field">
      <span>Exact phrases, one per line</span>
      <textarea autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false}
        rows={4} value={search.phrases.join("\n")}
        onChange={event => change({ ...search, phrases: event.target.value.split("\n") })} />
    </label>
    <Action onClick={() => change(undefined)}>Remove public search phrases</Action>
  </>;
}

function listingKey({ name, version, endpoint, website }) {
  return JSON.stringify([name, version, endpoint, website]);
}

function packageKey({ name, version, archive_url, archive_sha256 }) {
  return JSON.stringify([name, version, archive_url, archive_sha256]);
}

function registryKey(item) {
  if (item.package) return JSON.stringify([item.name, item.version, item.package, item.package_version]);
  return item.archive_url ? packageKey(item) : listingKey(item);
}

// Match IDs before filtering or deduplicating records. A missing or ambiguous
// association disables Finder for this search without hiding manual choices.
function packageIds(previous, ids, result) {
  const records = result.packages ?? [];
  const incoming = result.package_ids ?? [];
  if (!Array.isArray(ids) || ids.length !== previous.length ||
      !Array.isArray(incoming) || incoming.length !== records.length) return;
  const indexed = new Map(previous.map((item, i) => [packageKey(item), ids[i]]));
  for (const [i, item] of records.entries()) {
    if (!validRegistryPackage(item)) continue;
    const id = incoming[i];
    const key = packageKey(item);
    if (typeof id !== "string" || !/^[a-f0-9]{64}$/.test(id) || (indexed.has(key) && indexed.get(key) !== id)) return;
    indexed.set(key, id);
  }
  if (new Set(indexed.values()).size === indexed.size) return [...indexed.values()];
}

function RegistryListing({ item }) {
  return <>
    <p><bdi>{item.name}</bdi> · <bdi>{item.version}</bdi> · <code>{item.endpoint}</code></p>
    {item.website && <p>Website · <bdi>{item.website}</bdi></p>}
  </>;
}

export function Registry({ run, select, registry = {}, update, url, remaining, signIn = false, canFind = false, livePackageFinder, publicSearch, liveNpm = false,
  running = false, live = false, livePackages = false, liveSlack = false, canStop = false, packageSearch = false }) {
  const publicOnly = running && !canStop && !livePackages;
  const packagesOnly = running && !canStop && !live && !signIn;
  // A host without live account setup may offer Slack after a stop.
  // An occupied Slack slot stays occupied across restarts.
  const allowSlack = liveSlack || (canStop && !signIn);
  const { keyword = "", fromFinder, next, emptyPage } = registry;
  // A controls refresh can change availability while a page is open.
  const eligible = item => !item.endpoint || !slackAddress(item.endpoint) || (allowSlack && item.endpoint === slackEndpoint);
  const listings = running ? registry.listings?.filter(eligible) : registry.listings;
  const [searchNumber, setSearchNumber] = useState(0);
  const finder = running ? livePackageFinder : packageSearch && packageFinderAvailable(packageSearch.services);
  // The host refuses a registry revision that names different npm releases
  // across pages. Neither Finder nor manual setup can resolve this conflict.
  const npmListings = liveNpm ? listings?.filter(item => item.package) : [];
  const ambiguous = item => item.package && npmListings.some(other =>
    other !== item && other.name === item.name && other.version === item.version);
  // Running pages mix endpoints and packages. IDs index only the packages,
  // in the same order across pages and in the model disclosure.
  const archives = running ? listings?.filter(item => item.archive_url) : listings;
  const packages = running && finder && listings?.filter(item => !item.endpoint && !ambiguous(item));
  const ids = packages && new Map(archives.map((item, index) => [packageKey(item), registry.packageIds?.[index]]));
  const finderIds = packages && packages.map(item => (item.package ? registry.npmIds : ids)?.get(registryKey(item)));
  const exhausted = remaining === 0;
  const details = useRef(null);
  useEffect(() => {
    if (fromFinder) {
      details.current.open = true;
      details.current.querySelector("input").focus();
    }
  }, [fromFinder, keyword]);

  function choose(value, finderRequest) {
    if (value.package) {
      const npm_package_id = registry.npmIds?.get(registryKey(value));
      if (!liveNpm || !npm_package_id || ambiguous(value)) return;
      select({ npm: value, npm_package_id });
    } else select(value, finderRequest);
    details.current.open = false;
    details.current.querySelector("summary").focus();
  }

  function search(after) {
    const previous = after ? listings : [];
    if (finder) setSearchNumber(value => value + 1);
    run({ action: "registry", keyword, confirm: "search", ...(after && { after }) }, result => {
      if (result.registry_failed) throw new Error("The last public registry search failed.");
      // All kinds share one running request and its continuation. Stopped
      // setup searches within the source type the operator already chose.
      const results = running ? [
        ...(packagesOnly ? [] : result.listings.filter(eligible)),
        ...(publicOnly ? [] : result.packages ?? []),
        ...(liveNpm ? result.npm_packages ?? [] : []),
      ]
        : packageSearch ? (result.packages ?? []).filter(validRegistryPackage) : result.listings;
      const unique = new Map([...previous, ...results].map(item => [registryKey(item), item]));
      const token = result.next_after;
      const next = typeof token === "string" && /^[a-f0-9]{64}$/.test(token) && token !== after
        ? token : undefined;
      const npmIds = new Map(after ? registry.npmIds : []);
      if (liveNpm) result.npm_packages?.forEach((item, i) => npmIds.set(registryKey(item), result.npm_package_ids[i]));
      update({ keyword, finderRequest: registry.finderRequest, listings: [...unique.values()], next,
        ...(finder && { packageIds: packageIds(after ? archives : [], after ? registry.packageIds : [], result) }),
        ...(liveNpm && { npmIds }),
        emptyPage: unique.size === previous.length });
    });
  }

  return <details ref={details}>
    <summary>{packagesOnly && liveNpm ? "Find an MCPB or npm package" : packageSearch || packagesOnly ? "Find an MCPB package"
      : running && !publicOnly ? "Find a public server or package" + (live || livePackages || signIn ? "" : " before stopping")
      : signIn && !live ? "Find a service with sign-in" : "Find a public server"}</summary>
    {publicOnly ? !signIn && <p>Keeping a result does not contact the server. Only public reads without an account are available here.</p>
      : running && <p>Keeping a result does not contact a server, download a package or stop the colony.
        The host checks whether it can run Node MCPB packages during setup.</p>}
    {signIn && <p>The registry lists addresses. It does not verify sign-in support or your account.
      Choosing an address won’t contact the service or sign you in.</p>}
    <p>Send one public product keyword to the MCP Registry. Omit private names and credentials.</p>
    {running ? <p role="status">The colony shares a limit of 8 searches per 15 minutes. Each additional page uses one search.
      {Number.isInteger(remaining) && ` ${remaining} remaining.`} Refresh after 15 minutes to check the remaining searches.</p>
      : exhausted ? <p role="status">No public registry searches remain in this setup.
      You can still choose earlier results or enter {packageSearch ? "package details" : "a verified endpoint"} below.</p>
      : <p>Each search or additional page uses one of 8 public searches shared across service setup.
        {Number.isInteger(remaining) && ` ${remaining} remaining.`}</p>}
    <Field label="Public keyword" value={keyword} maxLength={80} onChange={term => update({ keyword: term })} />
    <Action disabled={exhausted || !registryKeyword(keyword)} onClick={() => search()}>
      Search public registry{keyword && ` for “${keyword}”`}
    </Action>
    {packageSearch && !!listings?.length && <>
      <p>Unverified releases. Choosing a package fills only the archive URL and directory digest.
        Verify the release independently before inspection.</p>
      {!packageSearch.clean && <p role="status">Clear your package details and choose the download option before copying a release.</p>}
      {finder && packageSearch.clean && registry.packageIds?.length > 0 &&
        <ColonyFinder key={searchNumber} services={packageSearch.services} run={run} finderReview={packageSearch.finderReview}
          packageSearch={{ tool: packageSearch.tool, listings, ids: registry.packageIds, finderRequest: registry.finderRequest }}
          change={choose} />}
    </>}
    {finderIds?.length > 0 && finderIds.every(Boolean) && new Set(finderIds).size === finderIds.length &&
      <LiveFinder key={searchNumber} finder={finder} packageSearch={{ listings: packages, ids: finderIds }}
        publicSearch={publicSearch} previousRequest={registry.finderRequest} change={item => choose(item)} />}
    {!packageSearch && !!listings?.length && <p>Unverified results. Check the publisher and {running && !publicOnly ? "each address or release" : "endpoint"} independently before connecting.</p>}
    {!running && !!listings?.length && url && <p>Clear the endpoint below before choosing a different address.</p>}
    {listings?.map(item => liveNpm && item.package ? <div key={registryKey(item)}>
      <strong>npm package</strong>
      <RegistryNpm item={item} />
      {ambiguous(item) ? <p role="alert">The registry lists conflicting npm releases for this revision. Choose another source.</p>
        : <Action onClick={() => choose(item)}>Keep npm package for setup</Action>}
    </div> : packageSearch || (running && item.archive_url) ? <div key={packageKey(item)}>
      {running && <strong>MCPB package</strong>}
      <RegistryPackage item={item} />
      {running ? <Action onClick={() => choose(item)}>Keep package for setup</Action>
        : <Action disabled={!packageSearch.clean} onClick={() => choose(item)}>Fill archive URL and directory digest</Action>}
    </div> : <div key={listingKey(item)}>
      {running && <strong>{slackAddress(item.endpoint) ? "Slack · Sign-in required" : "Public server"}</strong>}
      <RegistryListing item={item} />
      <Action disabled={running ? !validRegistryLead(item) : !!url || !endpointHost(item.endpoint)}
        onClick={() => choose(running ? item : item.endpoint)}>{running ? "Keep for setup" : "Use this address"}</Action>
    </div>)}
    {emptyPage && <p role="status">No new eligible {packageSearch || packagesOnly ? "packages" : running && !publicOnly ? "servers or packages" : "servers"} on this page.{!next && !exhausted && " Try another keyword."}</p>}
    {canFind && !url && emptyPage && !listings.length &&
      <p>For a public server address, try “Help me find a service” above and choose “Research with web search”.</p>}
    {next && <>
      {!exhausted && <p>Send “{keyword}” to the public registry again for the next page.</p>}
      <Action disabled={exhausted} onClick={() => search(next)}>Load more</Action>
    </>}
  </details>;
}

function LinkedSuggestion({ draft, change }) {
  const heading = useRef(null);
  const { finderLead: lead, inspection, operation, url } = draft;
  useEffect(() => { heading.current.focus(); }, [lead]);
  const rows = suggestedRows(lead.public_arguments);
  const matches = inspection && inspection.url === url && inspection.operation === operation &&
    operation === lead.operation && /^[a-f0-9]{64}$/.test(inspection.definition_sha256);
  return <section aria-label="Linked Finder suggestion">
    <h4 ref={heading} tabIndex={-1}>Finder suggestion · <bdi>{lead.provider}</bdi> · <code><bdi>{lead.operation}</bdi></code></h4>
    <p>Suggested documentation · <code><bdi>{lead.source}</bdi></code></p>
    {!inspection ? <p>Choose an endpoint independently and inspect the suggested operation to compare inputs.</p>
      : !matches ? <p>The inspected operation does not match this suggestion.</p>
      : !rows?.length ? <p>No arguments were suggested. Check whether this operation needs any.</p>
      : !matchesInputs(inspection.input_schema, lead.public_arguments)
        ? <p>Check the inspected inputs and enter the arguments manually.</p>
      : draft.args?.length || draft.publicSearch || draft.confirmed ? <p>Review the arguments below. Your entries will be kept.</p>
      : <>
        <p>Verify that <code>{url}</code> belongs to this provider and <code>{operation}</code> accepts these public arguments.
          The host checks the schema during service review.</p>
        <pre>{JSON.stringify(lead.public_arguments, null, 2)}</pre>
        <Action onClick={() => change({ args: rows, finderLead: null })}>I verified the endpoint and operation · Fill arguments</Action>
      </>}
    <Action onClick={() => change(draft.fromLink && !draft.registry && !url
      ? { kind: "", source: "", fromLink: false, finderLead: null }
      : { finderLead: null })}>Remove suggestion</Action>
  </section>;
}

function PublicRead({ draft, change, inventory, discover, run, selectUrl, useSignIn, services, finderReview, switchToSlack }) {
  const { url, profile, operation, inspection } = draft;
  const endpoint = useRef(null);
  useEffect(() => {
    if (draft.fromFinderEndpoint) endpoint.current?.focus();
  }, [draft.fromFinderEndpoint]);
  const domain = endpointHost(url);
  const confirm = `inspect ${domain}`;
  const listed = inventory?.url === url && inventory?.operations;
  return <>
    {profile ? <p><code>{url}</code> · <strong>{operation}</strong>
      <br />Expected definition SHA-256 <code>{profile.definition_sha256}</code></p> : <>
      <Registry run={run} select={url => selectUrl(url, draft.registry?.finderRequest)} registry={draft.registry} url={url} remaining={services.registry_remaining}
        canFind={finderAvailable(services)}
        update={registry => change({ registry, confirmed: draft.confirmed })} />
      <Field ref={endpoint} label="Public HTTPS MCP endpoint" value={url} onChange={url => selectUrl(url)} maxLength={2048} />
    </>}
    {draft.fromFinderEndpoint && !inspection
      ? <p role="status">Unverified Finder address. Check it with the publisher before listing tools.</p>
      : <p>Verify the provider independently. Use an address without credentials, query or fragment.</p>}
    {switchToSlack || (domain && !inspection && <>
      {!profile && !operation && <>
        <p>Does this service require an account? Switch to sign-in setup to keep the address and clear
          any public suggestion. Check the publisher and sign-in requirements first.</p>
        <Action onClick={useSignIn}>Use this address with sign-in</Action>
      </>}
      <p>Connect will contact <code>{url}</code> without an account to list tools. It won’t run them.</p>
      <Field label={`Type ${confirm} to allow this connection`} value={draft.permission}
        onChange={permission => change({ permission })} />
      <Action disabled={draft.permission !== confirm} onClick={() => {
        change({ permission: "" });
        discover({ action: "discover", url, confirm });
      }}>
        List tools at {domain}
      </Action>
      {listed && <>{!listed.length || (profile && !listed.includes(operation))
        ? <p role="alert">No matching tools. Verify the endpoint or choose a different source.</p>
        : <>
          {!profile && <Field label="Operation reported by the server" value={operation}
            onChange={operation => change({ operation })}>
            <option value="">Choose an operation…</option>
            {listed.map(name => <option key={name} value={name}>{name}{draft.finderLead?.operation === name ? " · Finder match" : ""}</option>)}
          </Field>}
          <Action disabled={!listed.includes(operation)} onClick={() => run({ action: "inspect", url, operation }, result => {
            if (result.url !== url || result.operation !== operation ||
              (profile && result.definition_sha256 !== profile.definition_sha256))
              throw new Error("The tool definition does not match the selection. Choose a different source.");
            change({ inspection: result, permission: "" });
          })}>Review tool definition</Action>
        </>}
      </>}
    </>)}
    {inspection && <>
      <h4>{operation}</h4>
      <p>Untrusted provider description and input schema</p>
      <pre>{visibleJson(JSON.stringify({ description: inspection.description, audience: inspection.audience, input_schema: inspection.input_schema }, null, 2))}</pre>
      <p>Definition SHA-256 <code>{inspection.definition_sha256}</code></p>
      <Action onClick={() => change({ inspection: null, operation: profile?.operation, args: [],
        publicSearch: undefined, resultKib: 16 })}>Choose again</Action>
    </>}
    {!switchToSlack && !draft.publicSearch &&
      <ColonyFinder services={services} run={run} finderReview={finderReview} draft={draft} listed={listed} change={change} />}
    {draft.finderLead && <LinkedSuggestion draft={draft} change={change} />}
  </>;
}

export function SlackRegistration({ account, slack, children }) {
  return <>
    <p>Slack account · <code><bdi>{account}</bdi></code> · App <code>{slack.app_id}</code> · Client <code>{slack.client_id}</code></p>
    <p>Registered callback · <code>{slackCallback(slack.callback_port)}</code></p>
    {children}
    <SlackScope />
  </>;
}

function SlackScope() {
  return <p>Slack sign-in requests <code>channels:history</code>. Each member read requests one page of recent
    messages from one public channel. It may omit older messages and thread replies.</p>;
}

function SlackChannelLink({ draft, change }) {
  const [link, setLink] = useState(null);
  if (link === null) return <>
    <p>Only know the #channel name? Open Slack in your browser and select the public channel.
      Copy the address ending in <code>/client/T…/C…</code> to fill both workspace and channel IDs.</p>
    <Action onClick={() => setLink("")}>Use a Slack channel link</Action>
  </>;
  const ids = slackChannelIds(link);
  const fillWorkspace = ids?.workspace && !draft.workspace;
  const conflict = ids && ((draft.channel && draft.channel !== ids.channel) ||
    (ids.workspace && draft.workspace && ids.workspace !== draft.workspace));
  return <>
    <p>Paste the address of a public channel open in Slack. Forge checks it in this browser only.
      A channel link alone cannot verify access or visibility.</p>
    <label className="field">
      <span>Slack channel link</span>
      <textarea autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false}
        rows={2} placeholder="https://app.slack.com/client/T123/C789"
        value={link} onChange={event => setLink(event.target.value)} />
    </label>
    {link && !ids && <p role="alert">Use the exact channel address ending in /client/T…/C… on app.slack.com
      or /archives/C… on your workspace’s slack.com domain. Remove message paths and extra parameters.</p>}
    {ids && <>
      <p role="status">Channel <code>{ids.channel}</code> · {ids.workspace
        ? <>Workspace <code>{ids.workspace}</code></>
        : <>This link has no workspace ID. Find the T… ID after <code>/client/</code> in the Slack browser address.</>}</p>
      {conflict ? <p role="alert">This link differs from your entries. Check the workspace and channel
        and clear any conflicting field before copying.</p> :
        <Action onClick={() => {
          change({ channel: ids.channel, ...(fillWorkspace && { workspace: ids.workspace }) });
          setLink(null);
        }}>{fillWorkspace ? "Fill channel and workspace IDs" : "Fill channel ID"}</Action>}
    </>}
    <Action onClick={() => setLink(null)}>Discard link</Action>
  </>;
}

function SlackPrompt() {
  return <p>Before the first sign-in, approve <strong>Set Slack secret</strong>. The destination opens a
    separate protected window for the client secret. Never paste it here. Sign-in and member grants are separate.</p>;
}

function SlackAppSetup({ callback }) {
  const manifest = callback && JSON.stringify({
    display_information: { name: "Meerkat Channel Reader" },
    oauth_config: { redirect_urls: [callback], scopes: { user: ["channels:history"] } },
  }, null, 2);
  return <details>
    <summary>Set up a new internal Slack app</summary>
    <p>The app can request access to public channel history beyond your chosen channel.
      Connect limits this read to the channel you review below.</p>
    {manifest ? <>
      <p>Check the callback and user scope. Copy this manifest for a new app only.
        If you change the port, update the redirect URL in Slack too.</p>
      <CopyableText key={callback} text={manifest} label="Copy Slack app manifest" />
      <ol>
        <li>Open <a href="https://api.slack.com/apps" target="_blank" rel="noopener noreferrer">Slack app settings</a>.
          Create a new app, choose <strong>Paste a manifest</strong> and select the intended workspace.
          Review the settings in Slack before creating the app.</li>
        <li>Under <strong>Agents</strong>, enable the Slack Model Context Protocol (MCP) Server.</li>
        <li>Check the redirect URL and user scope under <strong>OAuth &amp; Permissions</strong>.
          From <strong>Basic Information</strong>, copy only the app ID and client ID into this form.
          Keep the client secret out of Forge.</li>
      </ol>
    </> : <p>Enter a valid callback port above to prepare the manifest. For example, use 3118 if available.</p>}
  </details>;
}

function SlackRead({ draft, change, optional, scope, live }) {
  const callback = slackCallback(draft.callback_port);
  return <>
    <h4>Registered Slack app</h4>
    <p>Use a workspace’s internal app or an eligible Marketplace app with Slack MCP enabled. Follow <a href="https://docs.slack.dev/ai/slack-mcp-server/connect-to-harnesses/"
      target="_blank" rel="noopener noreferrer">Slack’s registration instructions</a>.
      Use a workspace user with exactly the <code>channels:history</code> user scope. Bot accounts and
      enterprise-wide installs are unsupported. You can configure one Slack read per destination.</p>
    <Field label="Registered callback port" inputMode="numeric" value={draft.callback_port}
      placeholder="3118" onChange={callback_port => change({ callback_port })} />
    <p>Register this exact callback URL in Slack{" "}
      <code>{callback ?? "http://127.0.0.1:PORT/mcp/oauth/callback"}</code></p>
    <SlackAppSetup callback={callback} />
    <Field label="Slack app ID" value={draft.app_id} placeholder="A123" onChange={app_id => change({ app_id })} />
    <Field label="Slack client ID" value={draft.client_id} placeholder="123.456" onChange={client_id => change({ client_id })} />
    <SlackChannelLink draft={draft} change={change} />
    <Field label="Slack workspace ID" value={draft.workspace} placeholder="T123"
      autoCapitalize="none" autoCorrect="off" onChange={workspace => change({ workspace })} />
    <p>Open your profile in that workspace. Choose <strong>More → Copy member ID</strong>
      and paste the ID starting with U or W below.</p>
    <Field label="Your Slack member ID" value={draft.memberId} placeholder="U456"
      autoCapitalize="none" autoCorrect="off" onChange={memberId => change({ memberId })} />
    {!live && <Field label="Slack client secret setup" value={draft.browser_prompt ? "browser" : "file"}
      onChange={value => change({ browser_prompt: value === "browser" ? true : undefined, secret_file: undefined })}>
      <option value="browser">Protected browser window</option>
      <option value="file">Private file on the host</option>
    </Field>}
    {draft.browser_prompt ? <>
      <p>Choose the channel and message limit first. Review and approve the source before entering a secret.</p>
      {optional
        ? <p>{live ? "After approval" : "After deployment"}, open Service access and choose <strong>Review Slack secret setup</strong>.</p>
        : <p>After approval, set the secret and sign in before choosing <strong>Deploy</strong>.</p>}
      <SlackPrompt />
    </> : <>
      <p>Supply the client secret in a private file on the host with permissions 0600 in a 0700 folder.
        Never paste a secret or token here. The host reads the file when needed for sign-in or reload.</p>
      <Field label="Absolute path to the client secret file" value={draft.secret_file} autoCapitalize="none"
        autoCorrect="off" onChange={secret_file => change({ secret_file })} />
    </>}
    <h4>Public channel history</h4>
    <p><code>{slackEndpoint}</code> · <code>{slackOperation}</code></p>
    <SlackScope />
    {(optional || live) && <p>For Excel, a signed-in account and an active member grant may also offer
      a separate, one-time host review of channel history and threads under Service access.</p>}
    <p>Members and models can see the channel ID and message limit.
      {" "}{live ? "Sign in and grant access separately." : optional ? "Sign in and grant access separately after deployment." : "Sign in separately after approval."}</p>
    <Field label="Public Slack channel ID" value={draft.channel} placeholder="C123"
      onChange={channel => change({ channel })} />
    <Field label="Message limit (1–100)" inputMode="numeric" value={draft.limit} placeholder="20"
      onChange={limit => change({ limit })} />
    <p><label><input type="checkbox" checked={!!draft.confirmed}
      onChange={event => change({ confirmed: event.target.checked })} />
      I verified the app, account and callback URL. This public channel read matches <strong>{scope.resource}</strong>.
    </label></p>
  </>;
}

function slackDraft() {
  return { source: "slack", kind: "slack", browser_prompt: true };
}

function Source({ scope, services, draft, replace, optional, selected, registryLead, live = false, ...actions }) {
  const { kind, hosted } = draft;
  const keptPackage = registryLead?.archive_url && packageAllowed(services, optional) ? registryLead : undefined;
  const stalePackage = draft.installed && !currentInstallation(services, scope.tool, draft.installed);
  const savedSlack = live ? !services.slack : hasSavedSlack(services);
  const lookupUrl = hosted ? draft.endpoint : draft.url;
  const allowLookup = (live || services.allow_public === true) && !services.interrupted && !services.addition?.retry_sha256 &&
    !draft.operation && !draft.account && !draft.args?.length && !draft.confirmed;
  const change = patch => replace({ ...draft, confirmed: false, ...patch });
  const selectPublicUrl = (url, finderRequest) => replace({ kind: "public", source: "public", url, finderRequest,
    registry: draft.registry && { ...draft.registry, finderRequest: undefined }, finderLead: draft.finderLead });
  // Field names and values belong to the chosen operation and account.
  const hasPair = draft.account && draft.operation;
  const editPair = patch => change(hasPair ? { ...patch, args: [] } : patch);
  const choose = source => {
    const [type, index] = source.split(":");
    if (type === "hosted") replace({ source, kind: type, ...services.hosted[index] });
    else if (type === "slack") replace(slackDraft());
    else if (type === "profile") {
      const profile = services.profiles[index];
      replace({ source, kind: "public", profile, url: profile.endpoint, operation: profile.operation });
    } else replace({ source, kind: type });
  };
  const switchToSlack = (kind === "oauth" || kind === "public") && slackAddress(draft.url) &&
    (savedSlack ? <p>This destination already has its one Slack read.</p> : <>
      <p>Slack requires a registered app. Switching clears these entries and opens a blank Slack form.</p>
      <Action onClick={() => choose("slack")}>Switch to Slack channel history</Action>
    </>);
  return <section className="portable-workflows" aria-label={`${scope.member} · ${scope.resource}`}>
    <h4>{selected && <><mark>Selected read</mark>{" "}</>}{scope.member} · {scope.resource}</h4>
    <p>{scope.operation} · {scope.purpose}</p>
    {keptPackage && !kind && <div>
      <p><strong>Unverified package kept before stopping</strong></p>
      <RegistryPackage item={keptPackage} />
      <Action onClick={() => choose("installed")}>Review kept package</Action>
    </div>}
    {registryLead?.endpoint && <div>
      <p><strong>Unverified registry lead</strong> · You chose this address before stopping the colony.
        Check the publisher and endpoint independently before connecting.</p>
      <RegistryListing item={registryLead} />
      {emptyPublicEndpoint(draft)
        ? <Action onClick={() => selectPublicUrl(registryLead.endpoint)}>Use this address</Action>
        : draft.url !== registryLead.endpoint && <p>Clear the current source or endpoint first to use this address.</p>}
    </div>}
    <Field label="Source" value={draft.source} onChange={choose}>
      <option value="">{optional && !live && !services.addition?.extension ? "Leave unconfigured" : "Choose a source…"}</option>
      {!optional && !live && studioUsage(services, scope) && <option value="studio">Game studio usage</option>}
      {services.hosted?.map(({ hosted: { identity, strategy } }, i) =>
        <option key={i} value={`hosted:${i}`}>{identity.publisher}/{identity.name} {identity.version} · {strategy}</option>)}
      <option value="oauth">MCP service with sign-in</option>
      <option value="slack" disabled={savedSlack}>Slack channel history{savedSlack && " (already configured)"}</option>
      {services.allow_public && services.profiles?.map(({ endpoint, operation }, i) =>
        <option key={i} value={`profile:${i}`}>{operation} · {endpoint}</option>)}
      {services.allow_public && <option value="public">Public MCP service or registry</option>}
      {packageAllowed(services, optional) && <option value="installed">Local Node MCPB package</option>}
      {!live && <option value="text">Fixed excerpt</option>}
      {!optional && services.allow_report && <option value="report">Local JSON report</option>}
    </Field>
    {kind === "installed" && packageAllowed(services, optional) && <PackageRead draft={draft} change={change} keptPackage={keptPackage}
      stale={stalePackage} services={services} scope={scope} run={actions.run} Registry={Registry} finderReview={actions.finderReview}
      review={actions.packageReview} setReview={actions.setPackageReview} />}
    {kind === "text" && <>
      <p>This text keeps line breaks, tabs and spaces. It never refreshes. The member and its model
        can read the full excerpt when they have access. Omit secrets.</p>
      <label className="field">
        <span>Fixed excerpt</span>
        <textarea rows={6} autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false}
          value={draft.text ?? ""} onChange={event => change({ text: event.target.value })} />
      </label>
    </>}
    {!optional && !live && kind && kind !== "studio" && studioUsage(services, scope) &&
      <p role="alert">Choose Game studio usage to enable automatic publishing after deployment.
        Approving a different source here can require a new project to change it.</p>}
    {kind === "studio" && <p>The producer and its model can read the host’s aggregate game visits,
      replays, experiment results and the selected game’s source from a report up to seven days old. You approve publishing
      and the player link separately after deployment.</p>}
    {kind === "report" && <>
      <p>Every fresh version is readable. Choose a trusted private JSON file up to 64 KiB with permissions
        0600 in your own private directory with permissions 0700.</p>
      <Field label="Absolute path on the host" value={draft.path} onChange={path => change({ path })} />
      <Field label="Maximum age in seconds (1–604800)" inputMode="numeric" value={draft.age} onChange={age => change({ age })} />
    </>}
    {kind === "public" && <PublicRead {...actions} draft={draft} change={change} services={services} switchToSlack={switchToSlack}
      useSignIn={() => replace({ kind: "oauth", source: "oauth", url: draft.url })}
      selectUrl={selectPublicUrl} />}
    {kind === "slack" && <SlackRead draft={draft} change={change} optional={optional} scope={scope} live={live} />}
    {(kind === "oauth" || kind === "hosted") && <>
      {hosted ? <p>Endpoint · <code>{draft.endpoint}</code><br />Library SHA-256 <code>{hosted.library_digest}</code></p> : <>
        {services.allow_public && !draft.operation && !draft.account && !draft.args?.length && !draft.confirmed &&
          <Registry signIn run={actions.run} registry={draft.registry} url={draft.url} remaining={services.registry_remaining}
            update={registry => change({ registry })} select={url => change({ url })} />}
        <p>Use a verified address without credentials, query or fragment. General sign-in requires a provider
          that can verify your OpenID Connect (OIDC) subject ID (<code>sub</code>). Finder and registry
          suggestions identify possible endpoints only. Check compatibility with the provider.</p>
        {(draft.account || draft.operation || draft.args?.length > 0) &&
          <p>Changing the address clears the account, operation and arguments.</p>}
        <Field label="HTTPS MCP endpoint" value={draft.url} maxLength={2048}
          onChange={url => replace({ source: "oauth", kind: "oauth", registry: draft.registry, url })} />
      </>}
      {switchToSlack || <>
        {allowLookup && <AccountLookup key={JSON.stringify([draft.source, lookupUrl, hosted])}
          url={lookupUrl} run={actions.run} change={change} />}
        {hasPair && draft.args?.length > 0 &&
          <p>Changing the operation or account clears the arguments below.</p>}
        <Field label="Read-only operation on the server" value={draft.operation} onChange={operation => editPair({ operation })} />
        <p>{optional && !live ? "Sign in after deployment." : "Sign in after approval."} Never enter a password or token here.</p>
        <Field label="Verified account subject ID" value={draft.account} onChange={account => editPair({ account })} />
      </>}
    </>}
    {!switchToSlack && !stalePackage && (kind === "oauth" || kind === "hosted" || draft.inspection || draft.installed) && <>
      <Arguments rows={draft.args} searching={!!draft.publicSearch} required={inspectedFields(draft, services)}
        change={args => change({ args })} />
      {kind === "public" && <>
        <PublicSearch search={draft.publicSearch} full={draft.args?.length === 16}
          change={publicSearch => change({ publicSearch })} />
        <ResultLimit value={draft.resultKib} change={value => change({ resultKib: Number(value) })} />
      </>}
      <ReadOnlyCheck resource={scope.resource} confirmed={draft.confirmed} change={confirmed => change({ confirmed })} />
    </>}
  </section>;
}

// Reuse the stopped host’s binding format without carrying over setup
// privileges, search suggestions or any private sign-in state.
export function LiveAccount({ scope, services, run, endpoint, keyword }) {
  const { identity: member, operation, resource, purpose } = scope;
  const read = { member, operation, resource, purpose };
  const panel = useRef(null);
  // A registry entry can select the built-in form, never provide any of
  // its registration, workspace, channel or account fields.
  const keptSlack = services.slack && endpoint === slackEndpoint;
  const [draft, replace] = useState(() => {
    if (keptSlack) return slackDraft();
    if (endpoint && !slackAddress(endpoint)) return { kind: "oauth", source: "oauth", url: endpoint };
    return {};
  });
  function openSlack() {
    replace(slackDraft());
    panel.current.open = true;
    panel.current.querySelector("summary").focus();
  }
  let binding, error;
  if (draft.confirmed) {
    try {
      [binding] = prepareReads({ ...services, required: [], optional: [read] }, [draft]).bindings;
    } catch (failure) { error = failure.message; }
  }
  return <>
    {services.slack && !endpoint && !draft.source && keyword?.toLowerCase() === "slack" &&
      <Action onClick={openSlack}>Use built-in Slack channel history</Action>}
    <details ref={panel} open={keptSlack || undefined} aria-label="Account service setup">
      <summary>Add a service with sign-in without stopping</summary>
      <p>Review the source first. Then sign in and grant access separately under Service access.
        An existing member may need a rebuild before it can use the service.</p>
      <Source live optional scope={read} services={services} draft={draft} replace={replace} run={run} />
      {error && <p role="alert">{error}</p>}
      <Action disabled={!binding} onClick={() => {
        replace({ ...draft, confirmed: false });
        run({ action: "add_account_read", member, read_operation: operation, resource, purpose,
          binding_json: JSON.stringify(binding) });
      }}>Review account read for <bdi>{member}</bdi></Action>
    </details>
  </>;
}

function Review({ prepared, services, edit, run }) {
  const [confirm, setConfirm] = useState("");
  const { review, destination_sha256 } = prepared;
  const { local_read_v1: extension } = review;
  const source = extension ? review.source : review;
  const { project } = source;
  const adding = prepared.epoch != null;
  const confirmation = approvalText(prepared);
  const { required, optional } = reviewGroups(source);
  const omitted = (services.optional ?? []).filter(scope => !optional.some(row => row.tool === scope.tool));
  const heading = useRef(null);
  useEffect(() => { heading.current.focus(); }, []);
  return <section aria-label="Service access review">
    <h4 ref={heading} tabIndex={-1}>{adding ? "Review additional services" : "Review service access"} · {project}</h4>
    {adding ? <>
      <p>Apply these sources to the stopped team at revision <code>{prepared.epoch}</code>.
        The team stays stopped. You decide when to deploy and grant access.</p>
      <p role="alert">Existing daily schedules cannot run on the updated team.
        After deployment, remove the old schedules and review each one again.</p>
    </> : <p>Approval saves these choices on this computer for future starts, even if you cancel deployment.
      Check each account, operation and resource now. Replacing an approved source requires a separate project.</p>}
    {required.length > 0 && <>
      <h4>Available at startup</h4>
      <p>These members and their models can read the results from the first turn throughout deployment without another approval.</p>
      <ReviewedSources rows={required} services={services} />
    </>}
    {optional.length > 0 && <>
      {extension ? <>
        <h4>New local read and source</h4>
        <p>This changes only this deployment. Startup access stays the same.
          Grant this read separately after deployment.</p>
      </> : <>
        <h4>Optional sources</h4>
        <p>These reads stay off until you grant access separately after deployment.</p>
      </>}
      <ReviewedSources rows={optional} services={services} />
    </>}
    {omitted.length > 0 && <p>Left unconfigured · {omitted.map(row => row.member + " / " + row.resource).join(", ")}</p>}
    <details><summary>{adding ? "Complete service update" : "Complete destination file"}</summary>
      <pre>{JSON.stringify(review, null, 2)}</pre>
    </details>
    <p>{adding ? "Update" : "Destination"} SHA-256 <code>{destination_sha256}</code></p>
    <Field label={`Type ${confirmation} to approve this service setup`} value={confirm} onChange={setConfirm} />
    <div className="portable-export-actions">
      <Action onClick={() => { setConfirm(""); edit(); }}>Edit sources</Action>
      <Action primary disabled={confirm !== confirmation} onClick={() => run(approvalCommand(prepared, confirm))}>
        {adding ? "Apply additional services" : "Approve service setup"}
      </Action>
    </div>
  </section>;
}

function ReviewedSources({ rows, services }) {
  return rows.map(row => <div className="portable-workflows" key={row.tool}>
    <strong>{row.member} · {row.resource}</strong>
    <p>{row.operation} · {row.purpose} · Tool <code>{row.tool}</code></p>
    {row.data && <><p>Fixed excerpt</p><pre>{row.data.text}</pre></>}
    {studioUsage(services, row) && row.path === services.studio_report_path &&
      <p>Game studio usage · The producer and its model can read aggregate play counts and the selected game’s source.
        This approval covers the read only.</p>}
    {row.path && <p>Live report · <code>{row.path}</code> · Maximum age {row.max_age_seconds} seconds</p>}
    {row.receipt_sha256 && <>
      <p>Installed Node MCPB package · <code>{row.raw_operation}</code></p>
      <p>Receipt SHA-256 <code>{row.receipt_sha256}</code></p>
      <p>Fixed public arguments</p><pre>{JSON.stringify(row.public_arguments, null, 2)}</pre>
    </>}
    {row.server && <>
      <p>{row.server} · {row.url ?? hostedSource(services, row.hosted).endpoint} · {row.raw_operation}</p>
      {row.slack ? <SlackRegistration account={row.account} slack={row.slack}>
        {row.slack.browser_prompt ? <SlackPrompt /> :
          <p>Private client secret file on the host · <code><bdi>{row.slack.secret_file}</bdi></code></p>}
      </SlackRegistration> : <p>{row.account ? <>Account subject · <code>{row.account}</code></> : "No account"}</p>}
      {row.public_definition_sha256 && <>
        <p>{publicResultLimit(row)}</p>
        <p>Definition SHA-256 <code>{row.public_definition_sha256}</code></p>
      </>}
      <p>Fixed public arguments</p><pre>{JSON.stringify(row.public_arguments, null, 2)}</pre>
      <PublicSearchDetails read={row} />
    </>}
  </div>);
}

const sourceKinds = {
  installed: "Installed Node MCPB package", excerpt: "Fixed excerpt", report: "Local JSON report", account: "Service with sign-in", public: "Public service",
};

function SavedGroup({ title, rows, compact }) {
  if (!rows.length) return null;
  return <details open={!compact}>
    <summary>{title} ({rows.length})</summary>
    <ul>{rows.map(row => <li key={scopeKey(row)}>
      <strong>{row.member}</strong> · {row.operation} on <strong>{row.resource}</strong> · Purpose {row.purpose}
      {row.kind && <small>{sourceKinds[row.kind]}
        {row.kind === "installed" && <> · <code>{row.raw_operation}</code> · Receipt SHA-256 <code>{row.receipt_sha256}</code></>}
        {row.origin && <> · <code>{row.origin}</code></>}
        {row.kind === "public" && <> · {publicResultLimit(row)}</>}
        {row.public_search_count && <> · {row.public_search_count} approved search {row.public_search_count === 1 ? "phrase" : "phrases"}</>}
        {row.kind === "report" && <> · Maximum age {row.max_age_seconds} seconds</>}
        {" · "}Tool <code>{row.tool}</code>
      </small>}
    </li>)}</ul>
  </details>;
}

function SavedSources({ summary, localReads = [] }) {
  const { required, optional, skipped } = summary;
  const total = required.length + optional.length + skipped.length;
  if (!total) return <p>This team has no saved service sources.</p>;
  const compact = total > 6;
  return <section className="portable-reads" aria-label="Saved service sources">
    <h4>Saved sources</h4>
    <SavedGroup title="Available at startup" rows={required} compact={compact} />
    {optional.length > 0 && <p>Saving an optional source grants no access. Earlier grants may still be active.
      Check access after deployment before granting a read.</p>}
    <SavedGroup title="Optional sources" rows={optional} compact={compact} />
    {localReads.length > 0 && <details>
      <summary>Reads added on this computer ({localReads.length})</summary>
      <p>These optional reads belong to this deployment. The portable team and startup access are unchanged.</p>
      <ul>{localReads.map(row => <li key={row.sha256}>
        {row.member} · {row.operation} on {row.resource} · Purpose {row.purpose}
        <small>Update SHA-256 <code>{row.sha256}</code></small>
      </li>)}</ul>
    </details>}
    <SavedGroup title="Skipped optional reads" rows={skipped} compact={compact} />
  </section>;
}

const phases = {
  authorized: "Signed in",
  reauth_required: "Sign in again",
  authorization_required: "Sign-in required",
  unknown: "Account status unknown",
};

// Legacy file registrations can sign in immediately. A browser registration
// needs the host to confirm installation before the sign-in control appears.
function slackSecretStep(scope) {
  if (!scope) return;
  const { slack_prompt, can_set_slack, can_reload_slack } = scope;
  const flags = [slack_prompt, can_set_slack, can_reload_slack];
  if (flags.some(value => value !== undefined && typeof value !== "boolean")) return "unknown";
  if (!flags.some(Boolean)) return;
  if (scope.origin !== "https://mcp.slack.com") return "unknown";
  if (can_set_slack) return slack_prompt && !can_reload_slack ? "set" : "unknown";
  if (can_reload_slack) return slack_prompt ? "reload_browser" : "reload_file";
  return "unknown";
}

function ServiceInputCheck({ server, origin, run }) {
  const [confirm, setConfirm] = useState("");
  const phrase = `check ${server}`;
  return <>
    <p>For this optional check, the host contacts <code>{origin}</code> with your account to list tools
      and check the saved inputs. It won’t run a tool, grant access or start the colony.
      The host checks again when you deploy.</p>
    <Field label={`Type ${phrase} to check service inputs`} value={confirm} onChange={setConfirm}
      autoCapitalize="none" autoCorrect="off" />
    <Action disabled={confirm !== phrase} onClick={() => {
      setConfirm("");
      run({ action: "account", server, command: "verify_inputs", confirm });
    }}>Check service inputs</Action>
  </>;
}

function Account({ server, services, run, step }) {
  const [confirm, setConfirm] = useState("");
  const phase = services.accounts[server];
  const scope = services.account_targets?.[server];
  const canReload = step === "reload_browser" || step === "reload_file";
  const canSignIn = step !== "set" && step !== "unknown";
  const canSignOut = phase !== "authorization_required";
  let label = `Type ${server} to sign in or out`;
  if (step === "set") label = `Type set ${server} to set the Slack secret` + (canSignOut ? `, or ${server} to sign out` : "");
  else if (step === "unknown") label = `Type ${server} to sign out`;
  else if (canReload) label += `, or reload ${server} to replace the secret`;
  const send = command => {
    setConfirm("");
    run({ action: "account", server, command, confirm: command === "status" ? server : confirm });
  };
  return <section className="portable-workflows" aria-label={server}>
    <h4>{server} · {phases[phase] || phases.unknown}</h4>
    {scope && <p><code>{scope.origin}</code> · {scope.member} · {scope.resource} · {scope.operation} · {scope.purpose}</p>}
    {step === "unknown" && <p role="alert">Check the account again. The host could not confirm the Slack client setup.</p>}
    {step === "set" && <SlackPrompt />}
    {canReload && <p>{step === "reload_browser"
      ? "Reload Slack secret opens a separate protected window for the replacement."
      : "Update the approved private file before reloading the Slack secret."}
      {" "}Reloading replaces only the saved client secret. Sign-in and member grants stay unchanged.</p>}
    {(step !== "unknown" || canSignOut) && <Field label={label} value={confirm} onChange={setConfirm} />}
    <div className="portable-export-actions">
      <Action onClick={() => send("status")}>Check account</Action>
      {step === "set" && <Action primary disabled={confirm !== `set ${server}`} onClick={() => send("set_slack")}>Set Slack secret</Action>}
      {canReload && <Action disabled={confirm !== `reload ${server}`} onClick={() => send("reload_slack")}>Reload Slack secret</Action>}
      {canSignIn && phase !== "authorized" && <Action primary disabled={confirm !== server} onClick={() => send("login")}>Sign in</Action>}
      {canSignOut && <Action disabled={confirm !== server} onClick={() => send("logout")}>Sign out</Action>}
    </div>
    {phase === "authorized" && canSignIn && scope?.origin &&
      <ServiceInputCheck key={scope.origin} server={server} origin={scope.origin} run={run} />}
  </section>;
}

export function ReadNames({ names, change }) {
  const { operation, resource, purpose } = names;
  return <>
    <p>Use public names without secrets. Name the read here, then choose the service and its operation
      after the host checks these names.</p>
    <Field label="Operation" placeholder="documents.read" value={operation} onChange={operation => change({ ...names, operation })} />
    {operation && !validReadOperation(operation) && <p role="alert">Use a dotted operation such as documents.read, up to 192 characters.</p>}
    <Field label="Resource" placeholder="learn-docs" value={resource} onChange={resource => change({ ...names, resource })} />
    {resource && !validReadLabel(resource) && <p role="alert">Use a resource such as learn-docs, up to 80 characters.</p>}
    <Field label="Purpose" placeholder="fact-check" value={purpose} onChange={purpose => change({ ...names, purpose })} />
    {purpose && !validReadLabel(purpose) && <p role="alert">Use a purpose such as fact-check, up to 80 characters.</p>}
  </>;
}

function NewRead({ members, initial, cancel, choose }) {
  const [member, setMember] = useState(initial?.identity ?? "");
  const [names, setNames] = useState({ operation: initial?.operation ?? "", resource: initial?.resource ?? "",
    purpose: initial?.purpose ?? "" });
  const complete = members.includes(member) && validReadNames(names);
  return <section className="portable-workflows" aria-label="Add a read">
    <h3>Add a read</h3>
    <p>This adds an optional read only to this deployment on this computer. The portable team and startup access
      stay the same. You’ll review a source here and grant access separately after deployment.</p>
    <p>If you apply the update, replace existing daily schedules after deployment.</p>
    {initial?.proposal && <p>Copied from an untrusted member proposal. Check or edit each field before choosing a source.</p>}
    {initial?.manual ? <p>Member · <strong><bdi>{member}</bdi></strong></p> : <Field label="Member" value={member} onChange={setMember}>
      <option value="">Choose a member…</option>
      {members.map(id => <option key={id} value={id}>{id}</option>)}
    </Field>}
    <ReadNames names={names} change={setNames} />
    <div className="portable-export-actions">
      <Action onClick={cancel}>Cancel new read</Action>
      <Action primary disabled={!complete} onClick={() => choose({ member, ...names })}>
        Choose a source
      </Action>
    </div>
  </section>;
}

// A new revision or local scope invalidates drafts and confirmations,
// even when the host discards and replaces a read at the same revision.
export function ColonyServices(props) {
  const { epoch, extension, retry_sha256 } = props.services.addition ?? {};
  // A catalog change retires any draft or review referencing its old pins and addresses.
  const key = JSON.stringify([epoch, extension && scopeKey(extension), extension?.server, retry_sha256,
    props.services.allow_studio, props.services.studio_report_path,
    props.services.hosted, props.services.allow_packages, props.services.allow_package_listing === true]);
  // An explicit choice can carry a search suggestion across the host's
  // transition into source setup. Drafts and approvals never cross it.
  const [chosenProposal, setChosenProposal] = useState(null);
  return <ServiceEditor key={key} {...props} chosenProposal={chosenProposal} setChosenProposal={setChosenProposal} />;
}

function sameRead(hint, row) {
  return row.member === hint.identity && row.operation === hint.operation &&
    row.resource === hint.resource && row.purpose === hint.purpose;
}

function newReadKey(hint, services, addition, registryLead) {
  // Older hosts and teams without unresolved slots can have no addition
  // object. Only carry a draft across a verifiable host epoch.
  const epoch = addition === null ? services.extend_epoch : addition?.epoch;
  if (typeof epoch !== "string" || !/^[1-9][0-9]*$/.test(epoch) ||
      addition?.retry_sha256 || services.interrupted ||
      (!validProposedRead(hint) && !validManualRead(hint)) || !services.extend_members?.includes(hint.identity)) return null;
  // A change of purpose cannot create another read for an existing target.
  if ([...services.required, ...(services.optional ?? []), ...(services.live_reads ?? [])].some(row => row.member === hint.identity &&
      row.operation === hint.operation && row.resource === hint.resource)) return null;
  return JSON.stringify([epoch, hint.manual, hint.identity, hint.operation, hint.resource, hint.purpose, hint.public_search,
    registryLead && registryKey(registryLead)]);
}

// The stopped host can allocate a different tool. Match the declared read
// against the current missing slots before showing any member-provided text.
function requestedScope(hint, optional, addition) {
  if (!addition || addition.extension || addition.pending || addition.retry_sha256 || !validReadHint(hint)) return;
  const matches = row => sameRead(hint, row);
  const declared = optional.filter(matches);
  const missing = addition.missing.filter(matches);
  if (declared.length === 1 && missing.length === 1 && [declared[0], missing[0]].every(row =>
    !Object.hasOwn(row, "operator_reviewed") || row.operator_reviewed === true)) return missing[0];
}

function ServiceEditor({ services, project, request, refresh, busy, onReady, requestedRead: handoff, chosenProposal, setChosenProposal }) {
  const [drafts, setDrafts] = useState({});
  const [inventory, setInventory] = useState(null);
  const [packageReview, setPackageReview] = useState(null);
  const [prepared, setPrepared] = useState(null);
  // A verified preview temporarily hides the copied proposal. Remember its
  // key with this editor's drafts so changing the extension retires both.
  const [reviewedProposal, setReviewedProposal] = useState(null);
  const [finderReview, setFinderReview] = useState(null);
  const [editing, setEditing] = useState(!!services.addition?.pending);
  const [creating, setCreating] = useState(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [checking, setChecking] = useState(false);
  const [uncertain, setUncertain] = useState(false);
  const [needsRefresh, setNeedsRefresh] = useState(false);
  const alert = useRef(null);
  const { authorized, destination_sha256, interrupted, additions_sha256 = [] } = services;
  const saved = savedSourceSummary(services);
  const valid = saved !== null && matchesOptionalReads(services);
  const addition = valid && services.addition;
  const extension = addition?.extension;
  // Only the browser carries a directory result. Keep it separate from the
  // member's wire scope and Finder text, even on a copied proposal.
  const { registryLead, ...requestedRead } = handoff ?? {};
  const lead = services.allow_public === true && (validRegistryLead(registryLead) ||
    (services.allow_packages === true && services.package_node_missing !== true && validRegistryPackage(registryLead)))
    ? registryLead : undefined;
  const proposalKey = valid && newReadKey(requestedRead, services, addition, lead);
  const newRead = !addition?.pending && proposalKey;
  const copied = newRead && creating === newRead;
  const selected = extension
    ? newRead && (chosenProposal ?? reviewedProposal) === newRead && sameRead(requestedRead, extension) && extension
    : authorized === true && !interrupted && requestedScope(requestedRead, services.optional ?? [], addition);
  useLayoutEffect(() => {
    if (creating && creating !== "manual" && !copied) setCreating(null);
    if (chosenProposal && !copied && !(extension && selected)) setChosenProposal(null);
    if (reviewedProposal && reviewedProposal !== proposalKey) setReviewedProposal(null);
  }, [creating, copied, chosenProposal, extension, selected, setChosenProposal, reviewedProposal, proposalKey]);
  const adding = !!(authorized && addition && (extension || editing || addition.pending || addition.retry_sha256));
  const choices = adding ? { ...services, required: [], optional: extension ? [extension] : addition.missing } : services;
  const { required, optional = [] } = choices;
  const skip = !required.length && !optional.some(row => drafts[scopeKey(row)]?.kind);
  const accounts = valid && authorized ? services.servers.map(server =>
    ({ server, step: slackSecretStep(services.account_targets?.[server]) })) : [];
  const ready = valid && authorized === true && services.ready === true && !creating && !adding && !uncertain && !needsRefresh && !checking &&
    accounts.every(({ step }) => step !== "set" && step !== "unknown");
  useLayoutEffect(() => { onReady(ready); }, [ready, onReady]);
  useEffect(() => { if (error) alert.current?.focus(); }, [error]);

  function clearSources() {
    setChosenProposal(null);
    setReviewedProposal(null);
    setPrepared(null);
    setInventory(null);
    setDrafts({});
    setEditing(false);
  }

  async function checkSetup() {
    if (busy || checking) return;
    setChecking(true);
    try {
      // Observe this revision through the normal status check. Never repeat
      // the command or infer approval from a lost reply.
      await refresh();
      setNeedsRefresh(false);
      setError("");
    } catch (failure) {
      setError(failure.status === 403 ? failure.message : "Forge could not verify this setup. Check again before continuing.");
    } finally {
      setChecking(false);
    }
  }

  async function run(command, accept) {
    if (busy || checking || needsRefresh) return;
    setError("");
    setNotice("");
    setChecking(true);
    // The host only retains an inspection or Finder question for the next action.
    setPackageReview(null);
    setFinderReview(null);
    if (["inspect", "discover"].includes(command.action)) setInventory(null);
    let received = false;
    try {
      const result = await request(command);
      received = true;
      accept?.(result);
      if (["finder_preview", "finder_select", "finder_draft", "finder_packages", "finder_installed_draft"].includes(command.action))
        setFinderReview(result?.finder);
      if (command.action === "authorize" || command.action === "skip") clearSources();
      if (command.action === "account") {
        if (command.command !== "verify_inputs") setUncertain(false);
        setNotice(result?.message ?? "");
      }
    } catch (failure) {
      // The host clears the previous account phase before checking. A lost
      // reply leaves the displayed phase stale until we check the account.
      if (command.action === "account") setUncertain(true);
      if (command.action === "authorize") setPrepared(null);
      // A host refusal or a local preview validation error leaves the form
      // editable. An interrupted exchange may already have changed the host.
      if (!received && refresh && !(failure.status >= 400 && failure.status < 500)) {
        setNeedsRefresh(true);
        // A discarded slot can reopen in the same editor and host epoch.
        if (command.action === "skip") clearSources();
        else setPrepared(null);
        setError("Forge could not confirm the host’s response. Check setup status before continuing.");
        return;
      }
      setError(failure.message || "The host could not confirm this action. Check the setup again.");
    } finally {
      setChecking(false);
    }
  }

  function prepare() {
    try {
      if (skip && !interrupted && !adding) return run({ action: "skip" });
      const draftsInOrder = [...required, ...optional].map(scope => drafts[scopeKey(scope)] ?? {});
      const command = prepareReads(choices, draftsInOrder);
      run(command, result => {
        setPrepared(checkPreview(result, choices, command.bindings, project));
        if (extension && selected) {
          setReviewedProposal(newRead);
          setChosenProposal(null);
        }
      });
    } catch (failure) { setError(failure.message); }
  }

  // Package inspection requires the stopped host to release its pending
  // proposal. Discarding the update would also remove the new read.
  const releaseProposal = adding && addition.pending && !addition.retry_sha256 && services.allow_packages === true;
  function editSources() {
    if (releaseProposal) return run({ action: "edit_addition" }, () => setPrepared(null));
    setPrepared(null);
    setError("");
  }

  function startRead(mode) {
    setCreating(mode);
    setChosenProposal(null);
    setNotice("");
    setError("");
  }

  function source(scope, optional) {
    const key = scopeKey(scope);
    return <Source key={key} scope={scope} services={choices} optional={optional} finderReview={finderReview}
      selected={scope === selected} registryLead={scope === selected ? lead : undefined}
      draft={drafts[key] ?? {}} run={run} inventory={inventory?.key === key ? inventory : null}
      packageReview={packageReview?.key === key ? packageReview.review : null}
      setPackageReview={review => setPackageReview(review && { key, review })}
      discover={command => run(command, result => setInventory({ ...result, key }))}
      replace={draft => {
        setError("");
        if (packageReview?.key === key) setPackageReview(null);
        if (inventory?.key === key && (drafts[key]?.source !== draft.source || drafts[key]?.url !== draft.url))
          setInventory(null);
        setDrafts(current => ({ ...current, [key]: draft }));
      }} />;
  }

  if (saved === null) return <p role="alert">Forge could not verify the saved sources against this team’s reads.
    Deployment is paused. Cancel setup and reopen the saved plan to check the host again.</p>;
  if (!valid) return <p role="alert">The proposed services don’t match this team’s optional reads.
    Cancel setup and reopen the current saved plan.</p>;
  return <section className="colony-services" aria-label="Service setup">
    <fieldset disabled={busy || checking || needsRefresh}>
      {(!authorized || adding) && !prepared && <>
        {adding && addition.retry_sha256 && <p role="alert">A service update was interrupted.
          Re-enter the same sources and approve them again to recover update SHA-256 <code>{addition.retry_sha256}</code>.</p>}
        {adding && addition.pending && !Object.keys(drafts).length && !addition.retry_sha256 &&
          <p role="status">An earlier review is pending. Enter the sources again or discard the update.</p>}
        {releaseProposal && <Action onClick={editSources}>Edit sources</Action>}
        {interrupted && <p role="alert">The last setup stopped before the host saved its selection.
          Re-enter and approve the same choices to continue.</p>}
        {(required.length > 0 || optional.length > 0) &&
          <ColonyFinder services={choices} run={run} finderReview={finderReview} drafts={drafts}
            requestedRead={selected && services.allow_public === true ? requestedRead : undefined}
            transfer={(key, suggestion) => {
              setError("");
              setDrafts(current => {
                if (suggestion.kind === "installed") {
                  if (current[key]?.kind || !packageFinderAvailable(choices) ||
                      !optional.some(row => scopeKey(row) === key)) return current;
                  return { ...current, [key]: suggestion };
                }
                if (suggestion.url && !emptyPublicEndpoint(current[key])) return current;
                const draft = current[key]?.kind ? current[key] : {
                  kind: "public", source: "public", fromLink: !!suggestion.finderLead,
                };
                return { ...current, [key]: { ...draft, ...suggestion } };
              });
            }} />}
        {required.length > 0 && <>
          <h3>Required services</h3>
          <p>Choose one source for each startup read. You’ll review the exact settings before approving access.</p>
          {required.map(scope => source(scope, false))}
        </>}
        {optional.length > 0 && <>
          {extension ? <>
            <h3>Source for the new local read</h3>
            <p>Choose a source to review with this read. You can grant access separately after deployment.</p>
          </> : <>
            <h3>{adding ? "Additional optional services" : "Optional services"}</h3>
            <p>Choose sources for reads you may grant later. Each needs a separate approval after deployment.
              You can add skipped sources while the colony is stopped.</p>
          </>}
          {adding && services.package_node_missing === true && optional.every(scope => !drafts[scopeKey(scope)]?.source) &&
            <p>New local MCPB packages need Node.js. The host couldn’t find it. Choose another source,
              or choose Quit Forge, install a trusted Node.js runtime and reinstall the Forge shortcut.
              Launch the updated shortcut to use the new runtime.</p>}
          {optional.map(scope => source(scope, true))}
        </>}
        <Action primary disabled={skip && (interrupted || adding)} onClick={prepare}>
          {adding ? "Review additional services" : skip && !interrupted ? "Continue without optional sources" : "Review service access"}
        </Action>
      </>}
      {(!authorized || adding) && prepared &&
        <Review prepared={prepared} services={choices} edit={editSources} run={run} />}
      {adding && !addition.retry_sha256 &&
        <Action onClick={() => run({ action: "skip" })}>Discard service update</Action>}
      {authorized && !adding && creating && <NewRead members={services.extend_members ?? []}
        initial={copied ? requestedRead : undefined} cancel={() => startRead(null)}
        choose={scope => run({ action: "extend_read", ...scope }, () =>
          setChosenProposal(copied && (requestedRead.proposal || lead) && sameRead(requestedRead, scope) ? newRead : null))} />}
      {authorized && !adding && !creating && <>
        <h3>Service setup</h3>
        {destination_sha256 && <p>Approved destination SHA-256 <code>{destination_sha256}</code></p>}
        {additions_sha256.map(hash => <p key={hash}>Approved update SHA-256 <code>{hash}</code></p>)}
        {!saved && !destination_sha256 && !additions_sha256.length && <p>No optional sources configured.</p>}
        {saved ? <SavedSources summary={saved} localReads={services.local_reads} /> : optional.length > 0 && (destination_sha256 || additions_sha256.length > 0) &&
          <p>After deployment, sign in to optional services as needed and review a separate grant for each read.</p>}
        {addition?.missing.length > 0 && <>
          {!saved && <p>{addition.missing.length} optional {addition.missing.length === 1 ? "read has" : "reads have"} no source yet.</p>}
          {selected && <p><strong>Selected read</strong> · <bdi>{selected.member}</bdi> · <bdi>{selected.operation}</bdi>
            {" on "}<bdi>{selected.resource}</bdi> for <bdi>{selected.purpose}</bdi></p>}
          <Action onClick={() => { setEditing(true); setNotice(""); setError(""); }}>Add optional services</Action>
        </>}
        {newRead && <section className="portable-workflows" aria-label={requestedRead.manual ? "Your new read" : "Proposed new read"}>
          <h4>{requestedRead.manual ? "Your draft from the previous run" : "Untrusted member proposal"}</h4>
          <p><bdi>{requestedRead.identity}</bdi> · <bdi>{requestedRead.operation}</bdi>
            {" on "}<bdi>{requestedRead.resource}</bdi> for <bdi>{requestedRead.purpose}</bdi></p>
          <p>Copy these fields to check or edit them. You’ll review the source and grant access separately.</p>
          <Action onClick={() => startRead(newRead)}>Copy to new read</Action>
        </section>}
        {services.extend_members?.length > 0 &&
          <Action onClick={() => startRead("manual")}>Add a read</Action>}
        {services.servers.length > 0 && <>
          <p>The host handles sign-in. Follow the provider’s prompts in your browser.</p>
          <p>Wrong account or operation? Cancel setup and ask the Guide to copy the plan
            with a new project ID. You can then review fresh sources. The original project keeps its data.</p>
        </>}
        {accounts.map(({ server, step }) =>
          <Account key={JSON.stringify([server, step])} server={server} step={step} services={services} run={run} />)}
        {ready && <p role="status">{newRead
          ? <>Deploy now to keep the existing setup without adding {requestedRead.manual ? "your read" : "the proposed read"}.</>
          : <>Ready to deploy. The host checks required operations during startup.
            {!!(optional.length || services.live_reads?.length) && " Review optional access after deployment."}</>}</p>}
        {uncertain && <p>Check the account again before deploying.</p>}
      </>}
    </fieldset>
    {checking && <p role="status">Waiting for the host…</p>}
    {notice && <p role="status">{notice}</p>}
    {error && <p ref={alert} role="alert" tabIndex={-1}>{error}</p>}
    {needsRefresh && <Action disabled={busy || checking} onClick={checkSetup}>Check setup status</Action>}
  </section>;
}
