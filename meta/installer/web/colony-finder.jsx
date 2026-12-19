import React, { useState } from "react";
import { Action, Field } from "./colony-services-fields.jsx";
import { endpointHost, scopeKey } from "./colony-services.mjs";

const modes = {
  keywords: {
    label: "Suggest registry keywords",
    notice: "The model suggests keywords without tools or web search. You decide whether to search the public registry.",
    send: "Send to model",
  },
  suggest: {
    label: "Suggest a service without web search",
    notice: "The model uses its existing knowledge. Suggestions may be outdated.",
    send: "Send to model",
  },
  web: {
    label: "Research with web search",
    notice: "The model can share your request with a search provider. Web search availability depends on your host and provider. Results may be outdated.",
    send: "Send and allow web search",
  },
  exa: {
    label: "Research with Exa",
    notice: "Connect sends your request to Exa for one search, then shares your request and unverified search excerpts with the model. Model web search is off.",
    send: "Send to Exa and model",
  },
};

function visible(value) {
  return typeof value === "string" && value.length > 0 && value.trim() === value && !/[\p{Cc}\p{Cf}]/u.test(value);
}

function checkResult(result, mode) {
  if (visible(result?.finder_error)) throw new Error(result.finder_error);
  if (mode === "keywords") {
    const terms = result?.keywords;
    if (Array.isArray(terms) && terms.length && terms.every(visible)) return { keywords: terms };
  } else {
    const lead = result?.lead;
    if (lead && [lead.provider, lead.operation, lead.rationale, lead.source].every(visible) &&
        endpointHost(lead.source) && lead.public_arguments && typeof lead.public_arguments === "object" &&
        !Array.isArray(lead.public_arguments)) return { lead };
  }
  throw new Error("No usable suggestion. Try another public description or choose a source below.");
}

function Suggestion({ keywords, lead, allowPublic }) {
  if (keywords) return <div role="status">
    <h4>Suggested keywords</h4>
    <ul>{keywords.map((term, i) => <li key={i}><bdi>{term}</bdi></li>)}</ul>
    <p>{allowPublic
      ? "To search, choose Public MCP service or registry below, open Find a public server and enter a keyword."
      : "Check the suggested terms with the service publisher."} No registry search has run.</p>
  </div>;
  return <div role="status">
    <h4>Unverified suggestion · <bdi>{lead.provider}</bdi></h4>
    <p><bdi>{lead.rationale}</bdi></p>
    <p>Suggested documentation · <code><bdi>{lead.source}</bdi></code></p>
    <p>Suggested operation · <code><bdi>{lead.operation}</bdi></code></p>
    <p>Suggested public arguments</p>
    <pre>{JSON.stringify(lead.public_arguments, null, 2)}</pre>
    <p>Verify the publisher, endpoint, operation and read scope independently before choosing a source below.
      The documentation address may differ from the service endpoint. No service has been configured.</p>
  </div>;
}

function FinderForm({ models, providers, allowPublic, run, finderId }) {
  const [model, setModel] = useState("");
  const [mode, setMode] = useState("");
  const [need, setNeed] = useState("");
  const [previewed, setReview] = useState(null);
  const review = previewed?.review_id === finderId ? previewed : null;
  const [result, setResult] = useState(null);
  const provider = providers[model];
  const route = modes[mode];
  const size = new TextEncoder().encode(need).length;
  const valid = models.includes(model) && Object.hasOwn(modes, mode) && visible(need) && size <= 256;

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
    run({ action: "finder_preview", model, mode, need }, response => {
      const request = response?.finder;
      if (!visible(request?.review_id) || request.model !== model || request.provider !== provider ||
          request.mode !== mode || request.need !== need)
        throw new Error("The host returned a different Finder request. Check the model and public terms again.");
      setReview(request);
    });
  }

  function send() {
    if (!review || !valid) return;
    setReview(null);
    run({ action: "finder_query", review_id: review.review_id, confirm: "find" },
      response => setResult(checkResult(response, mode)));
  }

  return <>
    <p>Describe the read in public terms. Keep team details, private names, account IDs and credentials out.
      Finder only suggests options. You review service access separately.</p>
    <Field label="Public request" value={need} onChange={edit(setNeed)}
      placeholder="Find a public train timetable for Switzerland" maxLength={256} />
    {need && !valid && (size > 256 || !visible(need)) &&
      <p role="alert">Use one line of up to 256 UTF-8 bytes without hidden characters or surrounding spaces.</p>}
    <Field label="Finder model" value={model} onChange={edit(setModel)}>
      <option value="">Choose a team model…</option>
      {models.map(id => <option key={id} value={id}>{providers[id]} · {id}</option>)}
    </Field>
    <Field label="Research method" value={mode} onChange={edit(setMode)}>
      <option value="">Choose a method…</option>
      {Object.entries(modes).map(([value, option]) => <option key={value} value={value}>{option.label}</option>)}
    </Field>
    {route && !review && <p>{route.notice}</p>}
    {review ? <section aria-label="Finder request review">
      <h4>Review the public request</h4>
      <p><bdi>{review.provider}</bdi> · <bdi>{review.model}</bdi> · {route.label}</p>
      <pre><bdi>{review.need}</bdi></pre>
      <p>{route.notice} Provider charges may apply.</p>
      <div className="portable-export-actions">
        <Action onClick={() => setReview(null)}>Cancel request</Action>
        <Action primary onClick={send}>{route.send}</Action>
      </div>
    </section> : <Action disabled={!valid} onClick={preview}>Review Finder request</Action>}
    {result && <Suggestion {...result} allowPublic={allowPublic} />}
  </>;
}

export function ColonyFinder({ services, run, finderId }) {
  const [open, setOpen] = useState(false);
  const { finder_models: models, finder_providers: providers, allow_public: allowPublic } = services;
  if (!Array.isArray(models) || !models.length || !providers ||
      !models.every(id => visible(id) && Object.hasOwn(providers, id) && visible(providers[id]))) return null;
  // The planner owns a single-use request. Never reuse it with a changed
  // destination model or read scope, or after closing Finder.
  const key = JSON.stringify([models.map(id => [id, providers[id]]), services.required.map(scopeKey),
    services.optional?.map(scopeKey)]);
  return <section className="portable-workflows" aria-label="Connect Finder">
    <Action aria-expanded={open} onClick={() => setOpen(!open)}>
      {open ? "Close Finder" : "Help me find a service"}
    </Action>
    {open && <FinderForm key={key} models={models} providers={providers} allowPublic={allowPublic} run={run} finderId={finderId} />}
  </section>;
}
