import React from "react";

import {
  TOOLS_RESET_LABEL,
  TOOLS_RESET_WITH_MOVE,
  TOOLS_RESET_WITH_MOVE_CHOSEN,
  TOOL_CHOICES_DROPPED_WITH_PROFILE,
  TOOL_CHOICES_HELD_BACK,
  TOOLS_OF_ANOTHER_PROFILE,
  TOOLS_ON_THE_FORMS_PROFILE,
  TOOL_ENTRIES_UNREADABLE,
  noStoredToolOverrides,
  toolAddedIn,
  toolEntriesSummary,
  toolEntryShown,
  toolTitlesOf,
  toolsAddedNotListedWords,
  toolsPageStatements,
  toolChoiceOf,
  toolChoiceUnsaved,
  toolChoiceUnsavedNote,
  toolDraftOf,
  toolStoredChoiceWords,
  toolUnitControl,
  toolUnitHint,
  toolUnitKey,
  toolUnitShown,
  toolUnitTitle,
  toolChoicesHeldBack,
  toolsResetChosenWithMove,
  toolsResetEffects,
  toolsResetGoesWithMove,
  toolsResetOffered,
  toolsSection,
  toolsSectionNotes,
  toolsUnreadableWords,
  withToolAdded,
  withToolChoice,
  withToolHandedBack,
  withoutToolChoices,
  type ToolOverrides,
  type ToolUnit,
  type ToolsSection,
} from "../lib/agent-tools";
import { readRefusalSentence, refusalDetail, type AgentRecord, type IdentityRefusal } from "../lib/identity-changes";
import type { AgentToolsResult, IdentityChangesApi } from "../lib/use-identity-changes";
import {
  Button,
  LoadingState,
  Notice,
  StatusPill,
  TechnicalDetails,
  TechnicalId,
  formatAbsoluteTime,
  plural,
  type Tone,
} from "../../../packages/console-components/src/panel-kit";
import { SearchPicker } from "../../../packages/console-components/src/panel-kit/search-picker";
import { pageRange, RangePager } from "../../../packages/console-components/src/panel-kit/page-controls";

const TONE: Record<string, Tone> = { ok: "ok", warn: "warn", crit: "crit", neutral: "neutral" };

/** Whose tools the section shows: an agent that exists, with the record
 * the form holds and the profile the form names (another than the
 * record's where the form holds a move: the section then shows the agent
 * as it would stand on that profile); or a profile alone, for an agent
 * that is being made (`profile` is empty until the form names one).
 * `visit` counts the
 * form's changes of profile: a profile chosen again is a section of its
 * own, closed until a person opens it, and what was read on an earlier
 * choosing of the same profile is not shown as if it were read now. The
 * form is told a section only when that section is read, so the section
 * a person sees and the one the form judges in are always the same. */
export type ToolsSubject =
  | { kind: "agent"; name: string; record: AgentRecord; profile: string; visit: number }
  | { kind: "new_agent"; profile: string; visit: number };

/** The section's own words, by its subject. */
const WORDS = {
  agent: {
    hint: "What this agent has now, what its next build includes, and what is stored for it. The shared profile is not changed here.",
    open: "Show this agent's tools",
    reading: "Reading the agent's tools",
    rows: "The agent's tools",
    choice: "this agent's choice",
    refusedByGateway: "The gateway answered, and did not show this agent's tools.",
    notAsked: "The console did not ask for this agent's tools.",
  },
  new_agent: {
    hint: "What the profile gives a new agent, and the new agent's own choices. The shared profile is not changed here.",
    open: "Show the profile's tools",
    reading: "Reading the profile's tools",
    rows: "The profile's tools",
    choice: "the new agent's choice",
    refusedByGateway: "The gateway answered, and did not show the profile's tools.",
    notAsked: "The console did not ask for the profile's tools.",
  },
} as const;

/** What the section says of a read the gateway answered with a refusal:
 * an answer, and no failed read. The family's own refusal is said in the
 * family's sentence for a refused read, as its other reads say it. A
 * refusal that is not the family's is said in a plain sentence of its own,
 * which borrows none of the family's words: the gateway's own, or the
 * console's own where it sent nothing. The gateway's own is every answer
 * that is an error and not the family's refusal: a caller it does not let
 * see the agent, and a fault of its own too, so the sentence says what is
 * true of both (it answered, and the tools are not shown), not that it
 * refused. The answer's own words stay under Details. */
function refusedReadWords(refusal: IdentityRefusal, words: { refusedByGateway: string; notAsked: string }): string {
  if (!refusal.origin) return readRefusalSentence(refusal);
  return refusal.origin === "gateway" ? words.refusedByGateway : words.notAsked;
}

/** What the section holds once it was opened. `section` is the answer's
 * tools with the record's stored choices, made when the answer came. */
type Read =
  | { kind: "reading" }
  /** `other` says that the answer is the tools of another profile than the
   * one asked for: it is shown as that, and is no section. */
  | { kind: "answer"; result: AgentToolsResult; section: ToolsSection | null; other: boolean };

/** A refused save of the agent's tool choices, where the refusal names
 * them: the console's sentence, the gateway's own under Details, and the
 * family it names where it names one, or the single tool. */
export interface ToolsFieldError {
  sentence: string;
  detail?: string;
  family?: string;
  /** The name of the tool the refusal names, of the list that was sent. */
  tool?: string;
}

/** What a form may ask of the Tools section it mounts. */
export interface AgentToolsFieldHandle {
  /** Read the tools again, as the section's own button does, without a
   * person's click. A section no one opened is not read. */
  readAgain: () => void;
}

/**
 * The Tools section of the Edit agent form and of the New agent form. For
 * each tool family the gateway lists it shows, for an agent that exists,
 * what the agent has now, what its next build includes and what its record
 * stores; for a new agent, what the chosen profile gives its first build.
 * Each is in the words of the model (lib/agent-tools.ts). Where the gateway
 * says the caller may make tool choices, each family has its choice: as the
 * profile says, or enable, each offered as the gateway offers it; and the
 * agent's own choices can be reset to the profile's. Under each family its
 * tools are listed one by one, as the gateway lists them: whether the
 * profile gives a tool, whether it is added for the agent, and whether it
 * may be added and handed back, with the reason where it may not. A tool
 * can be added and a tool that was added can be handed back; nothing here
 * removes a tool or a family from what the profile gives. A choice is the
 * form's until the form is sent: this section sends nothing itself.
 * A section that is read-only offers nothing, but for one: where the form
 * holds a move and the host's rules allow no tool choices for the agent on
 * the profile moved to, it offers the reset, which goes in the same save
 * as the move.
 *
 * Nothing is read until a person opens it, and then only this agent's
 * tools, or this profile's; it is read again when a person asks, and in
 * one case by the form itself ({@link AgentToolsFieldHandle}): after a
 * save the gateway refused this person, so that a section read before the
 * refusal offers nothing the gateway no longer gives. For
 * an agent the stored choices are the record's the form holds, and the
 * read is checked to be of that record's revision: where it is not, the
 * section says so and offers to read the agent again, which reads the
 * form's record again. A new agent has no record and no stored choice.
 */
export function AgentToolsField({
  loadTools,
  subject,
  draft,
  error,
  dropped = false,
  onDraft,
  onSection,
  onReloadAgent,
  handle,
}: {
  /** The gateway's read of an agent's tools: the caller mounts this
   * section only where the gateway serves it. */
  loadTools: NonNullable<IdentityChangesApi["loadTools"]>;
  /** Whose tools: the agent the form's changes name, with the record the
   * form holds; or the profile a new agent is being made on. */
  subject: ToolsSubject;
  /** The form's tool choices; null while the form holds what the record
   * holds (for a new agent: no choice). */
  draft: ToolOverrides | null;
  /** The refusal of the form's last save, where it names the tool choices. */
  error?: ToolsFieldError;
  /** The form dropped tool choices when another profile was chosen: the
   * section says so. */
  dropped?: boolean;
  /** A choice was made: the form's tool choices are now these. */
  onDraft: (next: ToolOverrides) => void;
  /** The section the choices are judged in, as it was last read; null
   * while there is none. The form builds its save from it. */
  onSection: (section: ToolsSection | null) => void;
  /** Read the form's record again: what the form changed is replaced by
   * what the record holds. Only a form of an agent that exists has it. */
  onReloadAgent?: () => void;
  /** The form's way to have the section read again ({@link AgentToolsFieldHandle}). */
  handle?: React.Ref<AgentToolsFieldHandle>;
}): React.JSX.Element {
  // What the section read is kept with what it was read against (the
  // agent's record, or the profile), and read through that key: another
  // record (the agent was read again) or another profile is another
  // section, closed until a person opens it. Nothing resets the state, so
  // nothing can undo a click: an effect that closed the section on another
  // record would also run after the first render, and close a section a
  // person had opened before it ran.
  const words = WORDS[subject.kind];
  const name = subject.kind === "agent" ? subject.name : "";
  // The profile the read names beside the agent, or alone: a new agent's
  // profile; for an agent, the profile the form names where that is
  // another than its record's (a move). An agent on its own profile is
  // read by its name alone.
  const profile = subject.kind === "new_agent"
    ? subject.profile
    : subject.profile && subject.profile !== subject.record.profile ? subject.profile : "";
  const moved = subject.kind === "agent" && profile !== "";
  const digest = subject.kind === "agent" ? subject.record.specDigest : undefined;
  // The profile the record holds: a read made on another shows the agent as the move would leave it.
  const recordProfile = subject.kind === "agent" ? subject.record.profile : undefined;
  const visit = subject.visit;
  const key = subject.kind === "agent" ? `agent\n${name}\n${digest}\n${profile}\n${visit}` : `profile\n${profile}\n${visit}`;
  // A new agent has no record: nothing is stored for it.
  const none = React.useMemo(() => noStoredToolOverrides(), []);
  const stored = subject.kind === "agent" ? subject.record.toolOverrides : none;
  // What the read is asked for; nothing until a new agent's profile is named.
  const asked = React.useMemo(() => (name ? (profile ? { name, profile } : { name }) : profile ? { profile } : null), [name, profile]);
  const [kept, setKept] = React.useState<{ key: string; read: Read } | null>(null);
  const read = kept && kept.key === key ? kept.read : null;
  const load = React.useRef(loadTools);
  load.current = loadTools;
  const tell = React.useRef(onSection);
  tell.current = onSection;
  // One read at a time: an answer to an earlier question is dropped. The
  // form is told the section the choices are judged in at the moment it
  // changes, with the section's own state and not from an effect a render
  // later: a save made in between is judged in the section a person sees.
  // An answer may come after the form took another record (the agent was
  // read again while the tools were being read) or another profile.
  // Nothing here decides whether the form still holds what the read was
  // begun on: a section carries the digest of the record it was made on,
  // or the profile it was read for, and the form judges only in a section
  // of the record, or the profile, it holds.
  const [jump, setJump] = React.useState<ToolJump>();
  const turn = React.useRef(0);
  const ask = React.useCallback(() => {
    if (!asked) return;
    const mine = (turn.current += 1);
    setJump(undefined);
    setKept({ key, read: { kind: "reading" } });
    tell.current(null);
    const answer = (result: AgentToolsResult) => {
      if (turn.current !== mine) return;
      // A read that names a profile is filed under the profile that was
      // asked: an answer that names another, or none, is not that
      // profile's tools.
      const other = result.kind === "tools" && profile !== "" && result.tools.profile !== profile;
      const made = result.kind === "tools" && !other ? toolsSection(result.tools, stored, digest, recordProfile) : null;
      setKept({ key, read: { kind: "answer", result, section: made, other } });
      tell.current(made);
    };
    void load.current(asked).then(answer, () => answer({ kind: "unreadable" }));
  }, [asked, profile, key, stored, digest, recordProfile]);
  // The form's reading again is the button's own read, of the subject the
  // section shows now. Only a section a person opened is read: nothing of
  // tools is read that no one asked to see.
  const opened = read !== null;
  React.useImperativeHandle(handle, () => ({ readAgain: () => { if (opened) ask(); } }), [opened, ask]);

  const result = read?.kind === "answer" ? read.result : null;
  const section: ToolsSection | null = read?.kind === "answer" ? read.section : null;

  const groupName = React.useId();
  // Whether the rows are on the screen: a refusal that names a family shows
  // at that family's row, one that names a tool at that tool's row, and
  // either at the section's head where its row is not shown.
  const rowsShown = Boolean(section && read?.kind === "answer");
  const errorAtRow = Boolean(error && section && rowsShown && (
    error.family
      ? section.tools.units.some((unit) => unit.id === error.family)
      : error.tool ? section.tools.units.some((unit) => unit.entries.some((entry) => entry.name === error.tool)) : false
  ));
  const held = React.useMemo(() => section ? (draft ?? toolDraftOf(section)) : null, [section, draft]);
  const resetEffects = section && held ? toolsResetEffects(section, held) : [];
  // The reset that goes with a move is the one thing a read-only section offers: it is shown above the rows, with
  // what it is for. The reset of a section that may be changed stands below them, as it did.
  const resetWithMove = section ? toolsResetGoesWithMove(section) : false;
  const reset = section && held && toolsResetOffered(section, held) ? (
    <div className="identity-tools__reset">
      {resetWithMove ? (
        <span className="identity-form__hint" role="status" data-testid="identity-tools-reset-with-move">{TOOLS_RESET_WITH_MOVE}</span>
      ) : null}
      <Button size="sm" onClick={() => onDraft(withoutToolChoices(section, held))} data-testid="identity-tools-reset">{TOOLS_RESET_LABEL}</Button>
      <ul className="identity-tools__notes" data-testid="identity-tools-reset-effects">
        {resetEffects.map((line, index) => <li key={index}>{line}</li>)}
      </ul>
    </div>
  ) : null;
  // Choices the form holds and this section, read-only now, cannot send.
  const heldBack = section && held ? toolChoicesHeldBack(section, held) : false;
  return (
    <div className="identity-form__field identity-tools" data-field="tools" data-testid="identity-tools" data-invalid={error ? "true" : undefined}>
      <span className="identity-form__label">Tools</span>
      <span className="identity-form__hint">{words.hint}</span>
      {dropped ? (
        <span className="identity-tools__unsaved" role="status" data-testid="identity-tools-dropped">{TOOL_CHOICES_DROPPED_WITH_PROFILE}</span>
      ) : null}
      {error && !errorAtRow ? (
        <>
          <span className="identity-form__error" role="alert" data-testid="identity-tools-error">
            {error.family ? `${toolUnitTitle({ kind: "family", id: error.family })}: ${error.sentence}` : error.tool ? `${toolTitlesOf(section)(error.tool)}: ${error.sentence}` : error.sentence}
          </span>
          {error.detail ? (
            <TechnicalDetails summary="Details" inline={false} copyAll={false} showCount={false} className="identity-refusal__details" testId="identity-tools-error-details">
              <span className="identity-refusal__gateway">{error.detail}</span>
            </TechnicalDetails>
          ) : null}
        </>
      ) : null}
      {!asked ? (
        <span className="identity-form__hint" data-testid="identity-tools-choose-profile">Choose a profile to see its tools.</span>
      ) : read === null ? (
        <div className="cc-btn-row">
          <Button size="sm" onClick={ask} data-testid="identity-tools-open">{words.open}</Button>
        </div>
      ) : read.kind === "reading" ? (
        <LoadingState label={words.reading} rows={3} testId="identity-tools-loading" />
      ) : (
        <>
          {section && held ? (
            <>
              {section.state.mode === "read_only" ? (
                <Notice tone="neutral" role="status" testId="identity-tools-state">
                  <span data-testid="identity-tools-state-why" data-cause={section.state.cause}>{section.state.why}</span>
                </Notice>
              ) : (
                <ul className="identity-tools__notes" data-testid="identity-tools-notes">
                  {toolsSectionNotes(section).map((note, index) => <li key={index}>{note}</li>)}
                </ul>
              )}
              {toolsPageStatements(section).map((statement) => (
                <Notice key={statement.kind} tone={statement.tone === "warn" ? "warn" : "neutral"} role="status" testId={`identity-tools-page:${statement.kind}`}>
                  <span>{statement.text}</span>
                </Notice>
              ))}
              {toolsAddedNotListedWords(section) ? (
                <span className="identity-form__hint" role="status" data-testid="identity-tools-added-not-listed">{toolsAddedNotListedWords(section)}</span>
              ) : null}
              {moved ? (
                <span className="identity-form__hint" role="status" data-testid="identity-tools-move-note">{TOOLS_ON_THE_FORMS_PROFILE}</span>
              ) : null}
              {resetWithMove ? reset : null}
              {toolsResetChosenWithMove(section, held) ? (
                <div className="identity-tools__reset" data-testid="identity-tools-reset-chosen">
                  <span className="identity-tools__unsaved" role="status">{TOOLS_RESET_WITH_MOVE_CHOSEN}</span>
                  <Button size="sm" onClick={() => onDraft(toolDraftOf(section))} data-testid="identity-tools-reset-undo">Keep the stored choices</Button>
                </div>
              ) : null}
              {heldBack ? (
                <div className="identity-tools__reset" data-testid="identity-tools-held-back">
                  <span className="identity-tools__unsaved" role="status">{TOOL_CHOICES_HELD_BACK}</span>
                  <Button size="sm" onClick={() => onDraft(toolDraftOf(section))} data-testid="identity-tools-drop">Drop the choices made in this form</Button>
                </div>
              ) : null}
              <ToolFinder section={section} held={held} onJump={setJump} />
              <ul className="identity-tools__rows" data-testid="identity-tools-rows" aria-label={words.rows}>
                {section.tools.units.map((unit) => {
                  const shown = toolUnitShown(section, unit, formatAbsoluteTime);
                  const hint = toolUnitHint(unit);
                  const title = toolUnitTitle(unit);
                  const control = toolUnitControl(section, unit);
                  const chosen = toolChoiceOf(held, unit);
                  const unsaved = toolChoiceUnsaved(section, held, unit);
                  const rowError = error?.family === unit.id ? error : null;
                  return (
                    <li
                      className="identity-tools__row"
                      key={toolUnitKey(unit)}
                      data-testid={`identity-tool:${unit.id}`}
                      data-mark={shown.mark}
                      data-invalid={rowError ? "true" : undefined}
                    >
                      <span className="identity-tools__head">
                        <span className="identity-tools__title">{title}</span>
                        <StatusPill tone={TONE[shown.tone] ?? "neutral"} variant="quiet" testId="identity-tool-state">{shown.label}</StatusPill>
                      </span>
                      {hint ? <span className="identity-tools__hint">{hint}</span> : null}
                      {shown.lines.map((line, index) => (
                        <span className="identity-tools__line" key={index}>{line}</span>
                      ))}
                      <span className="identity-tools__stored">{toolStoredChoiceWords(section, unit)}</span>
                      {control.kind === "choices" ? (
                        <div className="identity-form__options identity-tools__choices" role="radiogroup" aria-label={`${title}: ${words.choice}`}>
                          {control.options.map((option) => (
                            <label key={option.value} className={option.offered ? "identity-form__option" : "identity-form__option is-refused"}>
                              <input
                                type="radio"
                                name={`${groupName}:${toolUnitKey(unit)}`}
                                value={option.value}
                                checked={chosen === option.value}
                                disabled={!option.offered}
                                onChange={() => onDraft(withToolChoice(section, held, unit, option.value))}
                                data-testid={`identity-tool-choice:${unit.id}:${option.value}`}
                              />
                              <span className="identity-form__option-name">{option.label}</span>
                              <span className="identity-form__option-hint">{option.offered ? option.hint : option.why}</span>
                            </label>
                          ))}
                        </div>
                      ) : control.why ? (
                        <span className="identity-tools__stored" data-testid={`identity-tool-why:${unit.id}`}>{control.why}</span>
                      ) : null}
                      {unsaved ? (
                        <span className="identity-tools__unsaved" data-testid={`identity-tool-unsaved:${unit.id}`}>{toolChoiceUnsavedNote(section, chosen, held)}</span>
                      ) : null}
                      {unit.entriesUnreadable ? (
                        <span className="identity-tools__stored" data-testid={`identity-tool-entries-unread:${unit.id}`}>{TOOL_ENTRIES_UNREADABLE}</span>
                      ) : null}
                      {unit.entries.length ? (
                        <ToolEntries
                          section={section} held={held} unit={unit} onDraft={onDraft} error={error}
                          jump={jump?.unit === unit ? jump : undefined} onJump={setJump}
                        />
                      ) : null}
                      {rowError ? (
                        <>
                          <span className="identity-form__error" role="alert" data-testid={`identity-tool-error:${unit.id}`}>{rowError.sentence}</span>
                          {rowError.detail ? (
                            <TechnicalDetails summary="Details" inline={false} copyAll={false} showCount={false} className="identity-refusal__details">
                              <span className="identity-refusal__gateway">{rowError.detail}</span>
                            </TechnicalDetails>
                          ) : null}
                        </>
                      ) : null}
                    </li>
                  );
                })}
              </ul>
              {resetWithMove ? null : reset}
              <TechnicalDetails
                summary="Details"
                inline={false}
                copyAll={false}
                showCount={false}
                className="identity-tools__details"
                testId="identity-tools-details"
                items={[
                  { label: "Profile", value: section.tools.profile, plain: true },
                  ...section.tools.units.map((unit) => ({ label: toolUnitTitle(unit), value: unit.id, plain: true })),
                ]}
              />
            </>
          ) : read.other ? (
            // An answer, and not the one asked for: nothing of it is shown, and it is not said as a read that failed.
            <Notice tone="warn" role="status" testId="identity-tools-other-profile">
              <span>{TOOLS_OF_ANOTHER_PROFILE}</span>
            </Notice>
          ) : result?.kind === "refused" ? (
            // An answered refusal is an answer: it is not said as a read that failed.
            <Notice tone="warn" role="status" testId="identity-tools-refused">
              <span data-testid="identity-tools-refused-sentence" data-origin={result.refusal.origin ?? "family"}>{refusedReadWords(result.refusal, words)}</span>
              {refusalDetail(result.refusal) ? (
                <TechnicalDetails summary="Details" inline={false} copyAll={false} showCount={false} className="identity-refusal__details" testId="identity-tools-refusal-details">
                  <span className="identity-refusal__gateway">{refusalDetail(result.refusal)}</span>
                </TechnicalDetails>
              ) : null}
            </Notice>
          ) : (
            // No answer the console can read: the call was lost, or it answered no units.
            <Notice tone="warn" role="status" testId="identity-tools-unread">
              <span>{toolsUnreadableWords(asked)}</span>
            </Notice>
          )}
          <div className="cc-btn-row">
            <Button size="sm" variant="ghost" onClick={ask} data-testid="identity-tools-reread">Read the tools again</Button>
            {onReloadAgent && section?.state.mode === "read_only" && section.state.cause === "not_one_revision" ? (
              <Button size="sm" variant="ghost" onClick={onReloadAgent} data-testid="identity-tools-reload-agent">
                Read the agent again
              </Button>
            ) : null}
          </div>
          {onReloadAgent && section?.state.mode === "read_only" && section.state.cause === "not_one_revision" ? (
            <span className="identity-form__hint" data-testid="identity-tools-reload-says">
              Reading the agent again replaces what you changed in this form, your tool choices included, with what the agent's record holds.
            </span>
          ) : null}
        </>
      )}
    </div>
  );
}

const ENTRIES_PER_PAGE = 12;
type ToolJump = { unit: ToolUnit; name: string };

// Only build the search index while the picker is open. Pending changes
// and tools with an available action come first within each search rank.
function ToolFinder({ section, held, onJump }: {
  section: ToolsSection;
  held: ToolOverrides;
  onJump: (jump: ToolJump) => void;
}) {
  const { units } = section.tools;
  const total = units.reduce((sum, unit) => sum + unit.entries.length, 0);
  const choices = React.useCallback(() => units.flatMap(unit => {
    const family = toolUnitTitle(unit);
    return unit.entries.map(entry => {
      const { title, nameDetail, label, control, unsaved } = toolEntryShown(section, held, entry);
      const state = control?.action === "add" && !control.undo ? "Can add" : label;
      const detail = [family, state, nameDetail].filter(Boolean).join(" · ");
      return {
        key: entry.name, label: title, detail, rank: unsaved ? 0 : control ? 1 : 2,
        search: [title, detail, unit.id, entry.description].join(" ").toLowerCase(),
      };
    });
  }).sort((a, b) => a.rank - b.rank), [section, units, held]);
  if (total <= ENTRIES_PER_PAGE) return null;
  return (
    <div className="identity-tools__find">
      <span>{plural(total, "tool")} · {plural(units.length, "family", "families")}</span>
      <SearchPicker
        label="Find a tool" noun="tool" caption="Find tool" searchIcon
        className="identity-tools__finder" testId="identity-tools-find"
        searchPlaceholder="Search by tool, family or status"
        value="" choices={choices}
        onChange={name => {
          const unit = units.find(family => family.entries.some(entry => entry.name === name));
          if (unit) onJump({ unit, name });
        }}
      />
    </div>
  );
}

function ToolEntries({ section, unit, held, error, onDraft, jump, onJump }: {
  section: ToolsSection;
  unit: ToolUnit;
  held: ToolOverrides;
  error?: ToolsFieldError;
  onDraft: (draft: ToolOverrides) => void;
  jump?: ToolJump;
  onJump: (jump: ToolJump) => void;
}) {
  const title = toolUnitTitle(unit);
  const { entries } = unit;
  const target = React.useRef<HTMLLIElement>(null);
  const problem = error?.tool ? entries.findIndex(entry => entry.name === error.tool) : -1;
  const [position, setPosition] = React.useState(() => {
    // Open at the first actionable or stored tool. Permission to hand a
    // tool back alone says nothing about whether an agent has it.
    const first = entries.findIndex(entry => entry.add.allowed || entry.stored === "add" || toolAddedIn(held, entry));
    return {
      open: first >= 0, page: Math.floor(Math.max(0, first) / ENTRIES_PER_PAGE),
      problem: -1, jump: undefined as ToolJump | undefined,
    };
  });
  // The form focuses a refused choice in its layout effect. Put that
  // exact row in the DOM in the same render, even on a different page.
  if (position.problem !== problem || position.jump !== jump) {
    const next = problem !== position.problem && problem >= 0 ? problem
      : jump && jump !== position.jump ? entries.findIndex(entry => entry.name === jump.name) : -1;
    setPosition({
      open: next >= 0 || position.open,
      page: next >= 0 ? Math.floor(next / ENTRIES_PER_PAGE) : position.page,
      jump, problem,
    });
  }
  React.useLayoutEffect(() => {
    const row = target.current;
    if (!jump || !row) return;
    row.focus({ preventScroll: true });
    const drawer = row.closest<HTMLElement>(".cc-drawer");
    if (!drawer) {
      row.scrollIntoView?.({ block: "center", inline: "nearest" });
      return;
    }
    // A tall row may not fit in a landscape drawer. Show its title
    // first, without scrolling the whole panel or covering its toolbar.
    const bounds = row.getBoundingClientRect();
    const inset = parseFloat(getComputedStyle(drawer).scrollPaddingTop) || 0;
    const finder = drawer.hasAttribute("data-pinned-heading")
      ? drawer.querySelector(".identity-tools__find")?.getBoundingClientRect().height ?? 0 : 0;
    const top = inset + finder;
    const gap = Math.max(0, (drawer.clientHeight - top - bounds.height) / 2);
    drawer.scrollTop += bounds.top - drawer.getBoundingClientRect().top - top - gap;
  }, [jump]);
  const range = pageRange(entries.length, ENTRIES_PER_PAGE, position.page);
  // Keep short lists available to browser Find while collapsed. Only
  // mount a page of a longer family when it is actually expanded.
  const visible = position.open || range.total === 1 ? entries.slice(range.start, range.end) : [];
  const hiddenProblem = problem >= 0 && (!position.open || problem < range.start || problem >= range.end);
  return (
    <>
      <details
        className="identity-tools__entries"
        data-testid={`identity-tool-entries:${unit.id}`}
        open={position.open}
        onToggle={event => {
          const open = event.currentTarget.open;
          setPosition(previous => previous.open === open ? previous : { ...previous, open });
        }}
      >
        <summary
          className="identity-tools__entries-summary"
          onClick={event => {
            // Native toggle events arrive later than a following submit.
            event.preventDefault();
            setPosition(previous => ({ ...previous, open: !previous.open }));
          }}
        >
          {toolEntriesSummary(held, unit)}
        </summary>
        <RangePager label={title} range={range} onChange={page => setPosition(previous => ({ ...previous, page }))} />
        <ul className="identity-tools__entry-rows" aria-label={`${title}: its tools one by one`}>
          {visible.map(entry => {
            const row = toolEntryShown(section, held, entry);
            const control = row.control;
            const entryError = error?.tool === entry.name ? error : null;
            return (
              <li
                className="identity-tools__entry"
                tabIndex={-1}
                ref={jump?.name === entry.name ? target : undefined}
                key={entry.name}
                data-testid={`identity-tool-entry:${entry.name}`}
                data-mark={row.mark}
                data-invalid={entryError ? "true" : undefined}
              >
                <span className="identity-tools__head">
                  <span className="identity-tools__entry-title">{row.title}</span>
                  <StatusPill tone={TONE[row.tone] ?? "neutral"} variant="quiet" testId="identity-tool-entry-state">{row.label}</StatusPill>
                </span>
                {row.description ? <span className="identity-tools__hint">{row.description}</span> : null}
                {row.lines.map((line, index) => (
                  <span className="identity-tools__line" key={index}>{line}</span>
                ))}
                {row.verdicts.map((verdict) => (
                  <span
                    className="identity-tools__line"
                    key={verdict.action}
                    data-testid={`identity-tool-entry-${verdict.action}:${entry.name}`}
                    data-allowed={verdict.allowed ? "true" : "false"}
                    data-reason={verdict.reason}
                    title={verdict.reason}
                  >
                    {verdict.sentence}
                  </span>
                ))}
                {control ? (
                  <div className="cc-btn-row">
                    <Button
                      size="sm"
                      onClick={() => onDraft(control.action === "add" ? withToolAdded(section, held, entry) : withToolHandedBack(section, held, entry))}
                      data-testid={`identity-tool-entry-control:${entry.name}`}
                      data-action={control.action}
                      data-undo={control.undo ? "true" : undefined}
                    >
                      {control.label}
                    </Button>
                  </div>
                ) : null}
                {row.unsaved ? (
                  <span className="identity-tools__unsaved" data-testid={`identity-tool-entry-unsaved:${entry.name}`}>{row.unsaved}</span>
                ) : null}
                {entryError ? (
                  <>
                    <span className="identity-form__error" role="alert" data-testid={`identity-tool-entry-error:${entry.name}`}>{entryError.sentence}</span>
                    {entryError.detail ? (
                      <TechnicalDetails summary="Details" inline={false} copyAll={false} showCount={false} className="identity-refusal__details">
                        <span className="identity-refusal__gateway">{entryError.detail}</span>
                      </TechnicalDetails>
                    ) : null}
                  </>
                ) : null}
                {/* The name under the title, as a detail: not where the title is the name itself. */}
                {row.nameDetail ? (
                  <TechnicalId value={row.nameDetail} label="Tool name" copy={false} className="identity-tools__entry-name" />
                ) : null}
              </li>
            );
          })}
        </ul>
      </details>
      {hiddenProblem ? (
        <Button className="identity-tools__review" size="sm" onClick={() => onJump({ unit, name: entries[problem].name })}>
          Review {entries[problem].title}
        </Button>
      ) : null}
    </>
  );
}
