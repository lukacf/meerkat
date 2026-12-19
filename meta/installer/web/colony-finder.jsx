import React, { useRef, useState } from "react";
import { Action, Field } from "./colony-services-fields.jsx";
import { endpointHost, matchesInputs, registryKeyword, scopeKey, suggestedRows } from "./colony-services.mjs";

const serviceFallback = "If the operation or its inputs are unclear, Finder may suggest a service and registry keywords.";
const modes = {
  keywords: {
    label: "Suggest registry keywords",
    notice: "The model suggests keywords without tools or web search. You decide whether to search the public registry.",
    send: "Send to model",
  },
  suggest: {
    label: "Suggest a service without web search",
    notice: "The model uses its existing knowledge. Suggestions may be outdated. " + serviceFallback,
    send: "Send to model",
  },
  web: {
    label: "Research with web search",
    notice: "Ask for a public MCP server address. The model can share your request with a search provider. Web search depends on your host and provider. Results may be outdated. Finder may suggest a service and registry keywords.",
    send: "Send and allow web search",
  },
  exa: {
    label: "Research with Exa",
    notice: "Connect sends your request to Exa for one search, then shares your request and unverified search excerpts with the model. Model web search is off.",
    send: "Send to Exa and model",
  },
};

function visible(value) {
  return typeof value === "string" && value.length > 0 && value.trim() === value && !/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u.test(value);
}

// Keep the host's number literals intact. JSON Unicode escapes use UTF-16
// code units, including two escapes for a supplementary format character.
export function visibleJson(text) {
  return text.replace(/[\p{Cf}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}\x7f-\x9f]/gu,
    character => character.split("").map(unit => "\\u" + unit.charCodeAt(0).toString(16).padStart(4, "0")).join(""));
}

function readTask(draft, listed) {
  const { url, operation, inspection, profile } = draft;
  if (!endpointHost(url) || draft.confirmed || draft.args?.length) return null;
  if (!inspection) {
    if (profile || operation || !Array.isArray(listed) || !listed.length || !listed.every(visible)) return null;
    return {
      label: "Help me choose an operation", mode: "select",
      command: { action: "finder_select", url },
      shared: { url, operations: listed },
      notice: "Finder shares the endpoint and untrusted operation names with the model.",
    };
  }
  const { definition_sha256, input_schema } = inspection;
  if (inspection.url !== url || inspection.operation !== operation || !visible(operation) ||
      typeof definition_sha256 !== "string" || !/^[a-f0-9]{64}$/.test(definition_sha256) || !input_schema ||
      typeof input_schema !== "object" || Array.isArray(input_schema)) return null;
  if (input_schema.maxProperties === 0 || (input_schema.additionalProperties === false &&
      !Object.keys(input_schema.properties ?? {}).length && !Object.keys(input_schema.patternProperties ?? {}).length))
    return null;
  return {
    label: "Help me draft arguments", mode: "draft",
    command: { action: "finder_draft", url, operation, definition_sha256 },
    shared: { operation, input_schema },
    notice: "Finder shares the operation and untrusted input schema with the model. Include the exact public values you want to use.",
  };
}

function checkRequest(request, fields) {
  const mismatch = new Error("The host returned a different Finder request. Check the model and public terms again.");
  if (!visible(request?.review_id)) throw mismatch;
  let actual = request;
  if (fields.mode === "draft") {
    const { input_schema_json, ...rest } = request;
    if (typeof input_schema_json !== "string" || Object.hasOwn(rest, "input_schema")) throw mismatch;
    // Compare with the inspected JS value but always display the original host JSON.
    try { rest.input_schema = JSON.parse(input_schema_json); }
    catch { throw mismatch; }
    actual = rest;
  }
  if (Object.keys(actual).length !== Object.keys(fields).length + 1 ||
      !Object.entries(fields).every(([key, value]) =>
        Object.hasOwn(actual, key) && JSON.stringify(actual[key]) === JSON.stringify(value))) throw mismatch;
  return request;
}

// Match the host's simple registry address format. Only the destination
// can check reachability and decide whether to allow a connection.
function hostedAddress(endpoint, source) {
  if (!visible(endpoint) || endpoint.length > 512) return false;
  const host = endpointHost(endpoint);
  if (!host || host.length > 253) return false;
  const url = new URL(endpoint);
  const labels = host.split(".");
  const suffix = labels.at(-1);
  return url.href === endpoint && url.href !== new URL(source).href && !url.port &&
    /^[A-Za-z0-9/_~.-]+$/.test(url.pathname) && labels.length >= 2 && /^[a-z]{2,}$/.test(suffix) &&
    !["localhost", "local", "internal", "invalid", "test", "example", "onion", "arpa", "home", "lan"].includes(suffix) &&
    labels.every(label => /^[a-z0-9-]{1,63}$/.test(label) && !label.startsWith("-") &&
      !label.endsWith("-") && !label.startsWith("xn--"));
}

function checkResult(result, mode, task) {
  const unusable = "No usable suggestion. Try another public description or choose a source below.";
  if (result && (Object.hasOwn(result, "connector") || Object.hasOwn(result, "hosted"))) {
    const hosted = Object.hasOwn(result, "hosted");
    const service = hosted ? result.hosted : result.connector;
    const terms = service?.keywords;
    if ((mode === "web" || (!hosted && mode === "suggest")) && Object.keys(result).length === 1 &&
        service && typeof service === "object" && !Array.isArray(service) && Object.keys(service).length === (hosted ? 5 : 4) &&
        [service.provider, service.source, service.rationale].every(visible) && endpointHost(service.source) &&
        (!hosted || hostedAddress(service.endpoint, service.source)) &&
        Array.isArray(terms) && terms.length >= 1 && terms.length <= 3 && new Set(terms).size === terms.length &&
        terms.every(term => registryKeyword(term) && term === term.toLowerCase())) return result;
    throw new Error(unusable);
  }
  if (visible(result?.finder_error)) throw new Error(result.finder_error);
  if (mode === "draft") {
    const values = result?.public_arguments;
    if (values && typeof values === "object" && !Array.isArray(values)) {
      const rows = suggestedRows(values);
      if (rows?.length && matchesInputs(task.shared.input_schema, values, { hostChecked: true })) return { values, rows };
    }
    throw new Error("No usable arguments for these inputs. Check the schema and enter the arguments manually.");
  }
  if (mode === "keywords") {
    const terms = result?.keywords;
    if (Array.isArray(terms) && terms.length && terms.every(visible)) return { keywords: terms };
  } else {
    const lead = result?.lead;
    if (mode === "select" && !task.shared.operations.includes(lead?.operation))
      throw new Error("Finder did not suggest a listed operation. Choose one manually.");
    if (lead && [lead.provider, lead.operation, lead.rationale, lead.source].every(visible) &&
        endpointHost(lead.source) && lead.public_arguments && typeof lead.public_arguments === "object" &&
        !Array.isArray(lead.public_arguments)) return { lead };
  }
  throw new Error(unusable);
}

export function emptyPublicEndpoint(draft = {}) {
  return (!draft.kind || draft.kind === "public") && !draft.profile && !draft.url &&
    !draft.operation && !draft.inspection && !draft.permission && !draft.confirmed &&
    !draft.args?.length && !draft.publicSearch && !draft.finderLead;
}

function Suggestion({ keywords: terms, lead, connector, hosted, services, drafts, transfer, finderRequest }) {
  const service = lead ?? connector ?? hosted;
  const keywords = connector?.keywords ?? hosted?.keywords ?? terms;
  const { allow_public: allowPublic, required, optional = [] } = services;
  const reads = [...required, ...optional];
  const [target, setTarget] = useState(reads.length === 1 ? scopeKey(reads[0]) : "");
  const draft = drafts[target] ?? {};
  // An empty sign-in form can accept a public keyword, never a suggested operation or inputs.
  const signInSearch = keywords && draft.kind === "oauth" && !draft.operation && !draft.account &&
    !draft.args?.length && !draft.confirmed;
  const blocked = draft.kind && draft.kind !== "public" && !signInSearch ? "Clear the existing source first or choose another read."
    : keywords && (draft.profile || draft.url || draft.registry?.keyword) ? "Clear the existing source or search term first."
    : lead && draft.finderLead ? "A suggestion is already linked. Remove it below before linking another."
    : lead && (draft.args?.length || draft.publicSearch || draft.confirmed) ? "This read already has arguments or confirmation. Review it below."
    : "";
  const canTransfer = target && !blocked;
  const canCopy = target && emptyPublicEndpoint(draft);
  const copied = hosted && draft.fromFinderEndpoint && draft.url === hosted.endpoint;
  return <div>
    {service && <>
      <h4>Unverified suggestion · <bdi>{service.provider}</bdi></h4>
      <p><bdi>{service.rationale}</bdi></p>
      <p>Suggested documentation · <code><bdi>{service.source}</bdi></code></p>
    </>}
    {lead ? <>
      <p>Suggested operation · <code><bdi>{lead.operation}</bdi></code></p>
      <p>Suggested public arguments</p>
      <pre>{JSON.stringify(lead.public_arguments, null, 2)}</pre>
      <p>Verify the publisher, endpoint, operation and read scope independently. The documentation address
        may differ from the service endpoint. Linking only saves a suggestion in this form.</p>
    </> : <>
      {connector && <p>Finder suggested a service only. Verify the publisher, endpoint, operation and inputs independently.</p>}
      {hosted && <p>Unverified public server · <code><bdi>{hosted.endpoint}</bdi></code></p>}
    </>}
    {allowPublic && <>
      <Field label="Team read" value={target} onChange={setTarget}>
        <option value="">Choose a read…</option>
        {reads.map((scope, i) => <option key={scopeKey(scope)} value={scopeKey(scope)}>
          {i < required.length ? "Required" : "Optional"} · {scope.member} · {scope.resource} · {scope.operation} · {scope.purpose} · {scope.tool}
        </option>)}
      </Field>
      {hosted && <>
        <p>Copying won’t connect. Verify the address with the publisher before you allow Connect to list tools.</p>
        <Action disabled={!canCopy} onClick={() => transfer(target, { url: hosted.endpoint, fromFinderEndpoint: true, finderRequest })}>
          Copy public server address
        </Action>
        {target && !canCopy && <p role="status">{copied ? "Address copied. Review it below."
          : "Choose a read with an empty public endpoint."}</p>}
      </>}
      {lead && blocked && <p role="status">{blocked}</p>}
    </>}
    {keywords && <>
      <h4>{hosted ? "Or search the registry" : "Suggested keywords"}</h4>
      <p>{!service ? "Review a keyword below before sending it to the public registry."
        : allowPublic ? "Choose a keyword to copy it into the search form. You decide whether to search the public registry."
        : "Public registry search is unavailable for this setup."}</p>
      {allowPublic && blocked && !copied && <p role="status">{blocked}</p>}
    </>}
    {keywords && <ul>{keywords.map((term, i) => <li key={i}>
      {allowPublic && registryKeyword(term)
        ? <Action disabled={!canTransfer} onClick={() => transfer(target, { registry: { keyword: term, fromFinder: true,
            finderRequest: signInSearch ? undefined : finderRequest } })}>
          Review search for “{term}”
        </Action>
        : <bdi>{term}</bdi>}
    </li>)}</ul>}
    {lead && allowPublic && (suggestedRows(lead.public_arguments) !== null
      ? <Action disabled={!canTransfer} onClick={() => transfer(target, { finderLead: lead })}>Link suggestion to read</Action>
      : <p>No fixed public arguments to suggest. Review the server’s inputs manually.</p>)}
  </div>;
}

function ReadSuggestion({ lead, values, rows, change, finderRequest }) {
  if (lead) return <section aria-label="Suggested operation">
    <h4>Unverified operation · <code><bdi>{lead.operation}</bdi></code></h4>
    <p><bdi>{lead.rationale}</bdi></p>
    <p>Suggested documentation · <bdi>{lead.provider}</bdi> · <code><bdi>{lead.source}</bdi></code></p>
    <p>Check the publisher and read scope independently. Copying the name leaves the definition for you to review.</p>
    <Action onClick={() => change({ operation: lead.operation, finderRequest })}>Copy operation name</Action>
  </section>;
  return <section aria-label="Suggested arguments">
    <h4>Unverified public arguments</h4>
    <pre>{JSON.stringify(values, null, 2)}</pre>
    <p>Check each value and the scope of the read. You can edit these arguments before service review.</p>
    <Action onClick={() => change({ args: rows })}>Fill public arguments</Action>
  </section>;
}

function FinderForm({ models, providers, run, finderId, task, change, publicSearch, previousRequest, ...destination }) {
  const [model, setModel] = useState("");
  const [mode, setMode] = useState(task?.mode ?? "");
  const [need, setNeed] = useState("");
  const requestField = useRef(null);
  const [previewed, setReview] = useState(null);
  const review = previewed?.review_id === finderId ? previewed : null;
  const [result, setResult] = useState(null);
  const provider = providers[model];
  const route = task ?? modes[mode];
  const size = new TextEncoder().encode(need).length;
  const valid = models.includes(model) && (!!task || Object.hasOwn(modes, mode)) && visible(need) && size <= 256;

  function edit(setValue) {
    return value => {
      setReview(null);
      setResult(null);
      setValue(value);
    };
  }

  function preview() {
    if (!valid) return;
    setResult(null);
    const command = task?.command ?? { action: "finder_preview", mode };
    run({ ...command, model, need }, response => {
      const expected = { model, provider, mode, need, ...task?.shared };
      if (mode === "draft") expected.definition_sha256 = command.definition_sha256;
      setReview(checkRequest(response?.finder, expected));
    });
  }

  function send() {
    if (!review || !valid) return;
    setReview(null);
    run({ action: "finder_query", review_id: review.review_id, confirm: "find" },
      response => setResult({ ...checkResult(response, mode, task), finderRequest: review.need }));
  }

  const offered = task ? previousRequest : publicSearch;
  return <>
    <p>Describe the read in public terms. Keep team details, private names, account IDs and credentials out.
      Finder only suggests options. You review service access separately.</p>
    {!need && offered && <>
      <p>{task ? "Previous public request for this read" : "Unverified member suggestion. Check for private details before sending."}</p>
      <pre><bdi>{offered}</bdi></pre>
      <Action onClick={() => {
        edit(setNeed)(offered);
        requestField.current.focus();
      }}>{task ? "Reuse public request" : "Copy to public request"}</Action>
    </>}
    <Field ref={requestField} label="Public request" value={need} onChange={edit(setNeed)}
      placeholder={mode === "draft" ? "Station ZRH, next 5 departures" : "Find a public train timetable for Switzerland"} maxLength={256} />
    {need && !valid && (size > 256 || !visible(need)) &&
      <p role="alert">Use one line of up to 256 UTF-8 bytes without hidden characters or surrounding spaces.</p>}
    <Field label="Finder model" value={model} onChange={edit(setModel)}>
      <option value="">Choose a team model…</option>
      {models.map(id => <option key={id} value={id}>{providers[id]} · {id}</option>)}
    </Field>
    {!task && <Field label="Research method" value={mode} onChange={edit(setMode)}>
      <option value="">Choose a method…</option>
      {Object.entries(modes).map(([value, option]) => <option key={value} value={value}>{option.label}</option>)}
    </Field>}
    {task && <p>Web search is off. Finder adds no account, team or conversation details to your public request.</p>}
    {route && !review && <p>{route.notice}</p>}
    {review ? <section aria-label="Finder request review">
      <h4>Review the public request</h4>
      <p><bdi>{review.provider}</bdi> · <bdi>{review.model}</bdi> · {route.label}</p>
      <pre><bdi>{review.need}</bdi></pre>
      {task && <>
        <p>Untrusted server data sent with your request</p>
        {mode === "draft" ? <>
          <p>Operation · <code><bdi>{review.operation}</bdi></code></p>
          <pre>{visibleJson(review.input_schema_json)}</pre>
          <p>Host verification only · Definition SHA-256 <code>{review.definition_sha256}</code></p>
        </> : <pre>{visibleJson(JSON.stringify(task.shared, null, 2))}</pre>}
      </>}
      <p>{route.notice} Provider charges may apply.</p>
      <div className="portable-export-actions">
        <Action onClick={() => setReview(null)}>Cancel request</Action>
        <Action primary onClick={send}>{route.send ?? "Send to model"}</Action>
      </div>
    </section> : <Action disabled={!valid} onClick={preview}>Review Finder request</Action>}
    {result && (task ? <ReadSuggestion {...result} change={change} /> : <Suggestion {...result} {...destination} />)}
  </>;
}

export function finderAvailable(services) {
  const { finder_models: models, finder_providers: providers } = services;
  return !services.interrupted && !services.addition?.retry_sha256 &&
    Array.isArray(models) && models.length > 0 && !!providers &&
    models.every(id => visible(id) && Object.hasOwn(providers, id) && visible(providers[id]));
}

export function ColonyFinder({ services, run, finderId, drafts, transfer, draft, listed, change, requestedRead }) {
  const { finder_models: models, finder_providers: providers } = services;
  if (!finderAvailable(services)) return null;
  const task = draft && readTask(draft, listed);
  if (draft && (!services.allow_public || !task)) return null;
  // The planner owns a single-use request. Never reuse it with a changed
  // destination model or read scope, or after closing Finder.
  const key = JSON.stringify([models.map(id => [id, providers[id]]), services.required.map(scopeKey),
    services.optional?.map(scopeKey), task, draft?.permission, draft?.registry?.keyword, !!draft?.finderLead,
    requestedRead]);
  return <FinderPanel key={key} task={task} models={models} providers={providers} services={services}
    publicSearch={requestedRead?.public_search} previousRequest={draft?.finderRequest}
    change={change} run={run} finderId={finderId} drafts={drafts} transfer={transfer} />;
}

function FinderPanel(props) {
  const [open, setOpen] = useState(false);
  const { task } = props;
  return <section className="portable-workflows" aria-label={task?.label ?? "Connect Finder"}>
    <Action aria-expanded={open} onClick={() => setOpen(!open)}>
      {open ? "Close Finder" : task?.label ?? "Help me find a service"}
    </Action>
    {open && <FinderForm {...props} />}
  </section>;
}
