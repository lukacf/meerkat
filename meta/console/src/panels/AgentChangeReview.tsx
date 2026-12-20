import React from "react";
import { KitGlyph, StatusPill, humanizeEnum } from "../../../packages/console-components/src/panel-kit";
import { toolUnitTitle, type ToolOverrides, type ToolTitles } from "../lib/agent-tools";
import {
  planWords, reachWords, refusalSentence, runModeWords,
  type AgentRecord,
} from "../lib/identity-changes";
import type { IdentityChangesApi, IdentityPlanResult } from "../lib/use-identity-changes";

/** A review describes a validated request at one record revision. Nothing
 * here is evidence of the settings a running session is using. */
export interface ReviewedEdit {
  request: Record<string, unknown>;
  tools: ToolOverrides | null;
  titleOf: ToolTitles;
}

function Change({ field, label, hint, children }: {
  field: string;
  label: string;
  hint?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="identity-review__change" data-testid={`identity-review-${field}`}>
      <dt>{label}</dt>
      <dd>{children}</dd>
      {hint && <dd className="identity-form__hint">{hint}</dd>}
    </div>
  );
}

function Values({ before, after }: { before: string; after: string }) {
  return (
    <div className="identity-review__values">
      <span><span className="cc-visually-hidden">Saved </span>{before || "None"}</span>
      <span aria-hidden="true">→</span>
      <strong><span className="cc-visually-hidden">Requested </span>{after || "None"}</strong>
    </div>
  );
}

function familyChoice(families: ToolOverrides["families"], id: string): string {
  if (!Object.hasOwn(families, id) || families[id] === "inherit") return "Use profile";
  if (families[id] === "enable") return "Enable";
  if (families[id] === "disable") return "Disable";
  return families[id];
}

function ToolChanges({ record, tools, titleOf }: {
  record: AgentRecord; tools: ToolOverrides; titleOf: ToolTitles;
}) {
  if (record.toolOverrides.state === "unreadable") return null;
  const before = record.toolOverrides.overrides;
  const families = new Set([...Object.keys(before.families), ...Object.keys(tools.families)]);
  const changed = [...families].filter((id) =>
    Object.hasOwn(before.families, id) !== Object.hasOwn(tools.families, id)
    || before.families[id] !== tools.families[id]);
  const added = (tools.tools ?? []).filter((id) => !before.tools?.includes(id));
  const removed = (before.tools ?? []).filter((id) => !tools.tools?.includes(id));
  return (
    <Change field="tools" label="Tools" hint="This agent may pick up new tools on its next run. Host permissions still apply. Check availability in Details.">
      <ul>
        {changed.map((id) => (
          <li key={id}>
            {toolUnitTitle({ kind: "family", id })}
            <Values before={familyChoice(before.families, id)} after={familyChoice(tools.families, id)} />
          </li>
        ))}
        {added.map((id) => <li key={`add:${id}`}>Request {titleOf(id)}</li>)}
        {removed.map((id) => <li key={`reset:${id}`}>Use profile settings for {titleOf(id)}</li>)}
      </ul>
    </Change>
  );
}

function PolicyPreview({ plan, request }: {
  plan: IdentityChangesApi["plan"]; request: ReviewedEdit["request"];
}) {
  const [preview, setPreview] = React.useState<IdentityPlanResult | null>(null);
  const planRef = React.useRef(plan);
  planRef.current = plan;
  React.useEffect(() => {
    let current = true;
    setPreview(null);
    void planRef.current("update", request).then(
      (answer) => { if (current) setPreview(answer); },
      () => { if (current) setPreview({ kind: "unknown" }); },
    );
    return () => { current = false; };
  }, [request]);
  const words = preview?.kind === "plan" ? planWords(preview.plan) : null;
  return (
    <div className="identity-form__plan" role="status" data-testid="identity-update-plan">
      {!preview ? "Checking host rules…" : preview.kind === "refused" ? (
        <>
          <StatusPill tone="crit" variant="quiet">Not allowed</StatusPill>
          {refusalSentence(preview.refusal)}
        </>
      ) : words ? (
        <>
          <StatusPill tone={words.tone} variant="quiet">{words.label}</StatusPill>
          {words.line}
        </>
      ) : "Preview unavailable. The host checks your changes when you save."}
    </div>
  );
}

export function AgentChangeReview({ record, review, plan, destinationModel }: {
  destinationModel?: string;
  record: AgentRecord;
  review: ReviewedEdit;
  plan: IdentityChangesApi["plan"];
}) {
  const heading = React.useRef<HTMLHeadingElement>(null);
  React.useLayoutEffect(() => {
    heading.current?.focus({ preventScroll: true });
    heading.current?.scrollIntoView?.({ block: "start" });
  }, []);
  // Read from the request builder so omitted fields, trimmed names and
  // empty instruction sections are represented exactly as sent.
  const { request, tools, titleOf } = review;
  const set = request.set as Record<string, unknown>;
  const labels = Object.entries((set.labels ?? {}) as Record<string, string>);
  const removed = (set.labels_remove ?? []) as string[];
  const connect = (request.peers_add ?? []) as string[];
  const disconnect = (request.peers_remove ?? []) as string[];
  const instructions = set.instructions as string[] | undefined;
  const inherited = record.profileModel ?? (!record.modelOverride ? record.model : undefined);
  const profileModel = inherited ? `Profile default (${inherited})` : "Profile default";
  const changesRuntime = set.profile !== undefined || set.runtime_mode_override !== undefined;
  return (
    <section className="identity-review" aria-label="Review changes" data-testid="identity-review-summary">
      <h3 ref={heading} tabIndex={-1}>Review changes</h3>
      <PolicyPreview plan={plan} request={request} />
      <p className="identity-review__continuity">
        <KitGlyph name="clock" />
        <span>{changesRuntime
          ? "Changing the profile or run mode can affect ongoing work. Check the agent’s status after saving."
          : "This edit requests no restart or resume. Check the session and open work in Details after saving."}</span>
      </p>
      <dl>
        {typeof set.profile === "string" ? (
          <Change field="model" label="Model" hint={record.modelOverride
            ? "This move clears the saved model choice. The new profile supplies the default."
            : "The new profile supplies the default."}>
            <Values before={record.modelOverride ?? profileModel}
              after={destinationModel ? `Profile default (${destinationModel})` : "New profile default"} />
          </Change>
        ) : typeof set.model === "string" || set.clear_model ? (
          <Change field="model" label="Model" hint="A turn already in progress keeps its model. Check Details after saving to see which model the next turn uses.">
            <Values before={record.modelOverride ?? profileModel} after={typeof set.model === "string" ? set.model : profileModel} />
          </Change>
        ) : null}
        {instructions && (
          <Change field="instructions" label="Standing instructions" hint="New runs can use the changes after delivery. Check Details for pending instructions. Earlier turns stay intact.">
            {record.instructions.length > 0 && (
              <details>
                <summary>Previous instructions</summary>
                {record.instructions.map((section, index) => <p key={index}>{section}</p>)}
              </details>
            )}
            {instructions.length
              ? instructions.map((section, index) => (
                <div className="identity-review__section" key={index}>
                  {instructions.length > 1 && <span className="identity-form__hint">Section {index + 1}</span>}
                  <p>{section}</p>
                </div>
              ))
              : <strong>Clear all standing instructions</strong>}
          </Change>
        )}
        {typeof set.profile === "string" && (
          <Change field="profile" label="Profile" hint="Tool defaults follow the new profile.">
            <Values before={humanizeEnum(record.profile)} after={humanizeEnum(set.profile)} />
          </Change>
        )}
        {tools && <ToolChanges record={record} tools={tools} titleOf={titleOf} />}
        {typeof set.display_name === "string" && (
          <Change field="display-name" label="Display name">
            <Values before={record.displayName ?? ""} after={set.display_name} />
          </Change>
        )}
        {typeof set.presentation_group === "string" || set.clear_presentation_group ? (
          <Change field="group" label="Group">
            <Values before={record.presentationGroup ?? ""} after={String(set.presentation_group ?? "")} />
          </Change>
        ) : null}
        {connect.length + disconnect.length > 0 && (
          <Change field="peers" label="Peers">
            {connect.length > 0 && <p>Connect to {connect.join(", ")}</p>}
            {disconnect.length > 0 && <p>Disconnect from {disconnect.join(", ")}</p>}
          </Change>
        )}
        {typeof set.addressability === "string" && (
          <Change field="addressability" label="Reachability">
            <Values before={reachWords(record.addressability)} after={reachWords(set.addressability)} />
          </Change>
        )}
        {typeof set.runtime_mode_override === "string" && (
          <Change field="runtime" label="How it runs">
            <Values before={runModeWords(record.runtimeMode)} after={runModeWords(set.runtime_mode_override)} />
          </Change>
        )}
        {labels.length + removed.length > 0 && (
          <Change field="labels" label="Labels">
            {labels.map(([key, value]) => <p key={key}>{key} = {value}</p>)}
            {removed.map((key) => <p key={key}>Remove {key}</p>)}
          </Change>
        )}
        {Object.hasOwn(set, "context") && (
          <Change field="context" label="Replace context">
            <p className="identity-form__code">{JSON.stringify(set.context, null, 2)}</p>
          </Change>
        )}
      </dl>
    </section>
  );
}
