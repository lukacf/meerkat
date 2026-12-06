// The Work orders panel's door in the Console app: what the gateway offers
// (from its `meta/capabilities` answer), the panel's api over the console's
// commands, and the values the panel is handed (members, titles, the items
// the caller holds). The app passes values in; nothing here reads state.
//
// The order doors are served for the mob a request names: a request for a
// hosted team names its mob, a request for the launch team names none (as
// the WorkGraph item commands do), and on a shared console over several
// team runtimes a request names the team's runtime. The caller is the
// signed-in person, bound by the door; no request names a member's door.

import { useEffect, useRef, type ReactNode } from "react";

import { CONSOLE_COMMAND_NAMES, type ConsoleCommandName } from "./headless";
import { CONSOLE_RPC_METHODS } from "./contract";
import { workGraphOwnerMemberEntry } from "./workgraph-layout";
import { workGraphClaimOwnedBy } from "./workgraph-actions";
import { mobIdParam } from "./network";
import type { WorkOrderDoor, WorkOrderWrite } from "./work-orders";
import type { WorkOrderHeldItem, WorkOrderMember, WorkOrdersApi, WorkOrdersAsked } from "../panels/WorkOrdersPanel";
import type { AgentDirectory } from "../../../packages/console-components/src/panel-kit/agents";
import { mobState } from "../../../packages/console-core/src/mobs";
import type { WorkGraphWireItem } from "../types";

/** The feature a gateway names in `meta/capabilities.feature_capabilities`
 * where its door serves work orders to this caller: the mob has a
 * WorkGraph, the launch bound its host's part, and the caller may read
 * orders. The panel is shown on it and on nothing else. The capabilities
 * are the gateway's for its launch door: a hosted team whose mob has no
 * WorkGraph answers its reads `workgraph_unavailable`, and the panel says
 * that read's sentence for it and offers no write there. */
export const WORK_ORDERS_FEATURE = "work_orders.v1";

/** The reads the panel's three lists make. */
const LIST_METHODS: readonly string[] = [CONSOLE_RPC_METHODS.workOrderList, CONSOLE_RPC_METHODS.workOrderPending];

/** Every order write. The door's access check is one for all of them, so
 * the caller holds all or none; the panel's writes are offered only where
 * every one is listed. */
const WRITE_METHODS: readonly string[] = [
  CONSOLE_RPC_METHODS.workOrderOffer,
  CONSOLE_RPC_METHODS.workOrderWithdraw,
  CONSOLE_RPC_METHODS.workOrderAccept,
  CONSOLE_RPC_METHODS.workOrderDecline,
  CONSOLE_RPC_METHODS.workOrderClose,
  CONSOLE_RPC_METHODS.workOrderSever,
];

/** What the gateway offers of work orders to this caller. */
export interface ConsoleWorkOrdersOffer {
  /** The panel: the feature is named and the lists are listed. */
  panel: boolean;
  /** Every order write is listed. */
  writes: boolean;
  /** The read of one order by its id is listed. */
  readOne: boolean;
}

export const NO_CONSOLE_WORK_ORDERS: ConsoleWorkOrdersOffer = { panel: false, writes: false, readOne: false };

/**
 * What `meta/capabilities` offers of work orders. The panel is offered only
 * where the answer names the feature AND lists the two list reads the
 * panel makes: a feature name alone opens nothing the panel could read. An
 * answer that is absent, or whose members are no lists, offers nothing.
 */
export function consoleWorkOrdersOffer(
  capabilities: { methods?: unknown; featureCapabilities?: unknown } | null | undefined,
): ConsoleWorkOrdersOffer {
  const texts = (value: unknown) => new Set((Array.isArray(value) ? value : []).filter((entry): entry is string => typeof entry === "string"));
  const methods = texts(capabilities?.methods);
  const features = texts(capabilities?.featureCapabilities);
  const panel = features.has(WORK_ORDERS_FEATURE) && LIST_METHODS.every((method) => methods.has(method));
  if (!panel) return NO_CONSOLE_WORK_ORDERS;
  return {
    panel,
    writes: WRITE_METHODS.every((method) => methods.has(method)),
    readOne: methods.has(CONSOLE_RPC_METHODS.workOrderGet),
  };
}

/**
 * The door value the panel is handed.
 * - `readOnly` is the console's own read-only flag.
 * - `writes` says whether the gateway lists the order writes for this
 *   caller.
 * - `operator` says whether the caller is an operator of the host, from the
 *   Console's own access view: access control is known not to be enforced
 *   (then every caller is one), or the caller is a listed access admin.
 *   A caller who holds the runtime's admin permission by a rule, without
 *   being a listed admin, is NOT recognised here: the console has no read
 *   that says so, and the operator's form is then not shown (fail closed;
 *   the gateway would still take that caller's request).
 */
export function consoleWorkOrderDoor(input: {
  readOnly: boolean;
  offer: ConsoleWorkOrdersOffer;
  /** Whether the host enforces access control; undefined where the console
   * has not read it. */
  accessEnforced: boolean | undefined;
  /** `whoami`'s word that the caller is a listed access admin. */
  callerCanAdminister: boolean | undefined;
}): WorkOrderDoor {
  return {
    readOnly: input.readOnly,
    writes: input.offer.writes === true,
    operator: input.accessEnforced === false || input.callerCanAdminister === true,
  };
}

const WRITE_COMMANDS: Readonly<Record<WorkOrderWrite, ConsoleCommandName>> = {
  offer: CONSOLE_COMMAND_NAMES.workOrderOffer,
  withdraw: CONSOLE_COMMAND_NAMES.workOrderWithdraw,
  accept: CONSOLE_COMMAND_NAMES.workOrderAccept,
  decline: CONSOLE_COMMAND_NAMES.workOrderDecline,
  close: CONSOLE_COMMAND_NAMES.workOrderClose,
  sever: CONSOLE_COMMAND_NAMES.workOrderSever,
};

/** How a team stands in the console's own list of mobs: loaded; asleep
 * (listed and not loaded: a person's act loads it); or unavailable (listed
 * and not loaded, and nothing asked from here loads it). */
export type WorkOrderTeamStanding = "loaded" | "asleep" | "unavailable";

/** A team whose work orders the panel shows: the launch team, a hosted
 * team (a mob with a door of its own), or a team runtime of a shared
 * console. */
export interface WorkOrderTeam {
  /** The team's key in the picker and in what the console keeps per team.
   * A hosted team's key holds the marker of identity its list entry
   * carries (`incarnation`), so a mob created again under the same id is
   * another team: the choice, the shown lists and the kept keys of the
   * former one are not its own. */
  key: string;
  /** Its name for people; never its id. */
  label: string;
  /** The mob a request for it names; null for the launch team, whose
   * request names none. */
  mobId: string | null;
  /** The team runtime a request for it names on a shared console; null on
   * a console of one launch. */
  runtimeKey: string | null;
  /** How it stands. The launch team and a team runtime are loaded. */
  standing: WorkOrderTeamStanding;
}

/** What the launch team and a team without a name are called. */
export const LAUNCH_TEAM_LABEL = "This team";
export const UNNAMED_TEAM_LABEL = "Another team";

/**
 * The teams whose work orders this console can ask for.
 * - On a shared console over several team runtimes (`runtimes` is a list):
 *   one team per runtime, named by the runtime's key in every request.
 * - Otherwise the launch team, and, where the gateway judges a request's
 *   mob (`addressing`), every hosted team: a listed mob that is its own
 *   door, loaded or not. A mob nested under another door is that door's
 *   and is no team of its own here.
 *
 * A hosted team carries its standing, from the console's own list of mobs
 * and nothing else, and it fails closed:
 * - loaded only where the table of doors does not count it as not loaded
 *   AND its listed state is one this console knows as loaded (`running`
 *   or `stopped`);
 * - asleep where the table counts it as not loaded and its state is
 *   `dormant`;
 * - unavailable otherwise: a state that is absent or a word this console
 *   does not know is never read as loaded, whatever the table says.
 * The list gives no reason beyond the state, so none is said. Listing a
 * team asks nothing of it: {@link chosenWorkOrderTeam} says which is asked.
 *
 * A list entry that is null, or whose id is no text, is skipped. Where the
 * list carries no `incarnation` for a mob, its key is its id alone, and a
 * mob created again under that id cannot be told from the former one here.
 */
export function workOrderTeams(input: {
  runtimes?: ReadonlyArray<{ key?: string | null; label?: string | null }> | null;
  addressing: boolean;
  doors: ReadonlyMap<string, string | null>;
  /** The listed mobs that are not loaded, by the console's table of doors. */
  notLoaded: ReadonlySet<string>;
  /** The console's list of mobs (the connection's newest, which the table
   * of doors was built from): each mob's state and marker of identity. */
  listedMobs: ReadonlyArray<ListedMob | null | undefined> | null | undefined;
  launchMobId: string | null;
  mobName: (mobId: string) => string | null | undefined;
}): WorkOrderTeam[] {
  if (input.runtimes) {
    const teams: WorkOrderTeam[] = [];
    for (const runtime of input.runtimes) {
      const key = (runtime.key ?? "").trim();
      if (!key || teams.some((team) => team.runtimeKey === key)) continue;
      teams.push({ key: `runtime:${key}`, label: (runtime.label ?? "").trim() || UNNAMED_TEAM_LABEL, mobId: null, runtimeKey: key, standing: "loaded" });
    }
    return teams;
  }
  const launch = input.launchMobId ? input.mobName(input.launchMobId)?.trim() : undefined;
  const teams: WorkOrderTeam[] = [{ key: "", label: launch || LAUNCH_TEAM_LABEL, mobId: null, runtimeKey: null, standing: "loaded" }];
  if (input.addressing !== true) return teams;
  for (const [mob, door] of input.doors) {
    if (!mob || door !== mob || mob === input.launchMobId) continue;
    const listed = listedMobOf(input.listedMobs, mob);
    const state = mobState(listed?.state);
    const standing: WorkOrderTeamStanding = input.notLoaded.has(mob)
      ? (state === "dormant" ? "asleep" : "unavailable")
      : (state === "running" || state === "stopped" ? "loaded" : "unavailable");
    const incarnation = typeof listed?.incarnation === "string" ? listed.incarnation.trim() : "";
    // Each part is escaped, so the "@" between them is the only one: no id and marker spell another team's key.
    const key = incarnation ? `mob:${keyPart(mob)}@${keyPart(incarnation)}` : `mob:${keyPart(mob)}`;
    teams.push({ key, label: input.mobName(mob)?.trim() || UNNAMED_TEAM_LABEL, mobId: mob, runtimeKey: null, standing });
  }
  return teams;
}

/** One part of a team's key: the text with its "%" and its "@" escaped
 * ("%25", "%40"), and every other character as it is. No two texts give
 * one part, and no text can make it throw (an id or a marker is the
 * gateway's, and need not be well formed: a lone surrogate stays as it
 * is). */
function keyPart(text: string): string {
  return text.replace(/[%@]/g, (mark) => (mark === "%" ? "%25" : "%40"));
}

/** One mob as the console's list of mobs has it: what this module reads of it. */
export interface ListedMob {
  mob_id?: string | null;
  state?: string | null;
  incarnation?: string | null;
}

/** The list's entry of one mob. An entry that is null, or whose id is no
 * text, is skipped: a list is the gateway's, and is not trusted to be
 * well formed. */
function listedMobOf(listedMobs: ReadonlyArray<ListedMob | null | undefined> | null | undefined, mobId: string): ListedMob | null {
  for (const mob of listedMobs ?? []) {
    if (typeof mob?.mob_id === "string" && mob.mob_id.trim() === mobId) return mob;
  }
  return null;
}

/** The team a person may choose by `key` in the picker: a listed team that
 * is not unavailable. Null otherwise: a key of a team that is not listed,
 * or that is unavailable, is no choice, and nothing is kept of it. */
export function choosableWorkOrderTeam(teams: readonly WorkOrderTeam[], key: string): WorkOrderTeam | null {
  const team = teams.find((listed) => listed.key === key);
  return team && team.standing !== "unavailable" ? team : null;
}

/**
 * The team that is asked: the team of `key`, where it may be asked.
 * - A loaded team may.
 * - A team that is asleep may only as the person's own act: `chosenByPerson`
 *   is the key a person chose in the picker while the view is on screen.
 *   Asking a team that is asleep loads it, so a choice that is only
 *   remembered (made before the team went to sleep and the view was left)
 *   is not one: opening the view wakes nobody.
 * - A team that is unavailable never is, whatever chose it.
 * Otherwise the first loaded team is asked (the launch team; a team that
 * is no longer listed is not asked for either). Null where no team is
 * loaded at all.
 */
export function chosenWorkOrderTeam(teams: readonly WorkOrderTeam[], key: string | null | undefined, chosenByPerson?: string | null): WorkOrderTeam | null {
  const team = teams.find((listed) => listed.key === key);
  if (team && (team.standing === "loaded" || (team.standing === "asleep" && chosenByPerson === team.key))) return team;
  return teams.find((listed) => listed.standing === "loaded") ?? null;
}

/** A team as the picker lists it: by its name; a team that is asleep is
 * marked so; a team that is unavailable is marked so and cannot be chosen. */
export function workOrderTeamOption(team: WorkOrderTeam): { value: string; label: string; disabled?: boolean } {
  if (team.standing === "asleep") return { value: team.key, label: `${team.label} (asleep)` };
  if (team.standing === "unavailable") return { value: team.key, label: `${team.label} (unavailable)`, disabled: true };
  return { value: team.key, label: team.label };
}

/** What the picker says beside it while another listed team is asleep. */
export const TEAMS_ASLEEP_NOTE = "Work orders may wait in a team that is asleep. Choosing it wakes it.";
/** What it says while the team that is shown is asleep: the picker cannot
 * choose the option that is already chosen, and it is the person's own
 * acts on this team that wake it. */
export const SHOWN_TEAM_ASLEEP_NOTE = "This team is asleep. Reading its work orders again, or sending anything to it, wakes it.";

/**
 * The line beside the picker. Nothing wakes a sleeping team on its own; a
 * person's own act may, and the line says which act:
 * - while the team that is shown is asleep, that reading its work orders
 *   again or sending anything to it wakes it;
 * - while another listed team is asleep, that orders may wait there and
 *   that choosing it wakes it.
 * Both where both are so; null where no listed team is asleep.
 */
export function workOrderTeamsNote(teams: readonly WorkOrderTeam[], shown: Pick<WorkOrderTeam, "key" | "standing"> | null | undefined): string | null {
  const said: string[] = [];
  if (shown?.standing === "asleep") said.push(SHOWN_TEAM_ASLEEP_NOTE);
  if (teams.some((team) => team.standing === "asleep" && team.key !== shown?.key)) said.push(TEAMS_ASLEEP_NOTE);
  return said.length ? said.join(" ") : null;
}

/** A team's commands, saying of each whether it was answered. The app uses
 * it while a team that a person chose asleep is waking: the first answer
 * is its sign to read the lists of teams again. An answered refusal is an
 * answer too: the error carries a JSON-RPC error, as an answer or in a
 * response's body. Whose refusal it is (the team's, or the gateway's
 * before any team was loaded) those members do not say, and nothing here
 * reads it from them. Only an error that carries none is no answer. */
export function workOrderRunTelling(run: RunWorkOrderCommand, told: (answered: boolean) => void): RunWorkOrderCommand {
  return (command, params) => run(command, params).then(
    (answer) => {
      told(true);
      return answer;
    },
    (error: unknown) => {
      const failure = (error ?? {}) as { rpcError?: unknown; responseRpcError?: unknown };
      told(failure.rpcError !== undefined || failure.responseRpcError !== undefined);
      throw error;
    },
  );
}

/**
 * One mount of the Work orders panel, around the panel of the team that is
 * shown. The rule it keeps:
 *
 * Nothing wakes a sleeping team on its own; after a person chooses a
 * sleeping team in the picker, the panel may read that team again while
 * it is waking (a second pane, or the view opened again), and nothing
 * else does; a person's own act on a sleeping team that is shown
 * (reading its work orders again, or sending anything to it) may wake
 * it.
 *
 * A mount of the panel reads on its own. A team that is asleep comes to be
 * shown only by a person's choice in the picker, made in a view that is
 * already mounted. So a mount that finds its team asleep, and not waking
 * by that choice, is not the choice (a second pane, a pane moved in the
 * layout, a view opened again, any remount): it shows nothing of that
 * team, so that nothing is read for it, and says so once (`onNotTheChoice`:
 * the app forgets the choice, and the launch team is shown). A team that
 * is loaded is shown as it is, and a team that goes to sleep while it is
 * shown stays shown. The app says `asleep` of no team that the person's
 * choice is waking at this moment: a mount in that time shows the team the
 * person chose, and reads it.
 */
export function WorkOrdersTeamMount(props: { asleep: boolean; onNotTheChoice: () => void; children: ReactNode }): ReactNode {
  // Whether this mount found its team asleep, until its team is one that is not.
  const foundAsleep = useRef(props.asleep);
  if (!props.asleep) foundAsleep.current = false;
  const { onNotTheChoice } = props;
  useEffect(() => {
    if (foundAsleep.current) onNotTheChoice();
    // Said once, for what this mount found.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return foundAsleep.current ? null : props.children;
}

/** What a request for a team names beside its own params: the hosted
 * team's mob, the team runtime of a shared console, and nothing for the
 * launch team of a console of one launch. */
export function workOrderTeamParams(team: Pick<WorkOrderTeam, "mobId" | "runtimeKey"> | null | undefined): Record<string, unknown> {
  return { ...(team?.runtimeKey ? { runtime_key: team.runtimeKey } : {}), ...mobIdParam(team?.mobId) };
}

/** The work items the app holds, where they are the team's: the app reads
 * the work graph of the launch door (on a shared console, of the runtime
 * `held.runtimeKey`), never a hosted team's. Undefined otherwise: an item
 * of another team is never titled or offered as this team's. */
export function workOrderTeamItems<TItem>(
  team: Pick<WorkOrderTeam, "mobId" | "runtimeKey"> | null | undefined,
  held: { items: readonly TItem[] | undefined; runtimeKey: string },
): readonly TItem[] | undefined {
  if (!team || team.mobId !== null) return undefined;
  return team.runtimeKey === null || team.runtimeKey === held.runtimeKey ? held.items : undefined;
}

/** Send one console command of the order doors: resolves with the door's
 * result, rejects with the command path's own error. */
export type RunWorkOrderCommand = (command: ConsoleCommandName, params: Record<string, unknown>) => Promise<unknown>;

/** The transport's failures that say a request never left the console: it
 * does not know the caller it acts for, or the browser must sign in. */
const NOT_SENT_TRANSPORT_FAILURES: readonly unknown[] = ["caller_unknown", "sign_in_redirect"];

/**
 * An error of the command path as the panel reads it. An answered error
 * (it carries `rpcError`, or `responseRpcError` of a refused response)
 * passes through UNCHANGED: the panel tells the refusal by its code and
 * typed members. An error that says the console sent nothing (the method
 * is not listed for this caller, or the transport refused to send) is
 * marked `workOrderNotSent`, so the panel says that nothing reached the
 * door instead of that an answer was lost. Told by the errors' typed
 * members only, never by their text. Every other error (a timeout, a lost
 * connection) passes through unchanged: the request may have been made.
 */
export function workOrderCommandError(error: unknown): unknown {
  const failure = error as { rpcError?: unknown; responseRpcError?: unknown; kind?: unknown; transportFailure?: unknown; message?: unknown } | null;
  if (!failure || typeof failure !== "object") return error;
  if (failure.rpcError !== undefined || failure.responseRpcError !== undefined) return error;
  const notSent = failure.kind === "console-capability-unavailable" || NOT_SENT_TRANSPORT_FAILURES.includes(failure.transportFailure);
  if (!notSent) return error;
  return Object.assign(new Error(typeof failure.message === "string" ? failure.message : "The request was not sent."), { workOrderNotSent: true as const, cause: error });
}

/**
 * The panel's api over the console's commands, for one team: every request
 * names the team as {@link workOrderTeamParams} says (the launch team of a
 * console of one launch: nothing is added to the params).
 * - "Waiting for me" is `orders/pending` with `role: "acceptor"` in so
 *   many words (the door's default part is the offerer's).
 * - "My orders" on a side is `orders/list` with `mine` the side.
 * - A write is the door's method of that name, with the params as given.
 * - The read of one order by its id is handed in only where the gateway
 *   lists it.
 */
export function consoleWorkOrdersApi(input: { door: WorkOrderDoor; offer: ConsoleWorkOrdersOffer; run: RunWorkOrderCommand; team?: WorkOrderTeam | null }): WorkOrdersApi {
  const named = workOrderTeamParams(input.team);
  // The team is named last: nothing a request carries can name another.
  const forTeam = (params: Record<string, unknown>) => (Object.keys(named).length > 0 ? { ...params, ...named } : params);
  const call = (command: ConsoleCommandName, params: Record<string, unknown>) =>
    input.run(command, forTeam(params)).catch((error: unknown) => { throw workOrderCommandError(error); });
  const from = (cursor: string | undefined) => (cursor ? { cursor } : {});
  return {
    door: input.door,
    read: (asked: WorkOrdersAsked, cursor?: string) => asked.list === "pending"
      ? call(CONSOLE_COMMAND_NAMES.workOrderPending, { role: "acceptor", ...from(cursor) })
      : call(CONSOLE_COMMAND_NAMES.workOrderList, { mine: asked.side, ...from(cursor) }),
    send: (write: WorkOrderWrite, params: Record<string, unknown>) => call(WRITE_COMMANDS[write], params),
    ...(input.offer.readOne === true ? { readOne: (orderId: string) => call(CONSOLE_COMMAND_NAMES.workOrderGet, { order_id: orderId }) } : {}),
  };
}

/** The part of a roster agent the member picker reads. */
export interface WorkOrderRosterAgent {
  identity?: string | null;
  member_id?: string | null;
}

/**
 * The members work can be offered to in a team: the agents behind that
 * team's door (`teamMobId`; null for the launch door), each by the name the
 * team's order door lowers (the agent's identity as that door knows it)
 * and with its title. An agent behind another door is not one: the team's
 * door would read its name as a member of its own. `doorOf` is the
 * console's own table of doors.
 */
export function workOrderMembers<TAgent extends WorkOrderRosterAgent>(
  agents: readonly TAgent[],
  titleOf: (agent: TAgent) => string,
  doorOf: (rowKey: string) => { mobId: string | null; identity: string },
  teamMobId: string | null,
): WorkOrderMember[] {
  const members: WorkOrderMember[] = [];
  const named = new Set<string>();
  for (const agent of agents) {
    const rowKey = (agent.identity || agent.member_id || "").trim();
    if (!rowKey) continue;
    const door = doorOf(rowKey);
    const name = door.identity.trim();
    if (door.mobId !== teamMobId || !name || named.has(name)) continue;
    named.add(name);
    members.push({ name, title: titleOf(agent).trim() || name });
  }
  return members;
}

/** A title for an owner's id, where the roster has one: the directory's
 * label for the id itself, or for the member a lowered owner key names.
 * Undefined otherwise: the panel then says a neutral word, never the id. */
export function workOrderOwnerTitle(ownerId: string, directory: AgentDirectory | undefined): string | undefined {
  const entry = directory?.lookup(ownerId) ?? workGraphOwnerMemberEntry(ownerId, directory);
  return entry?.label.trim() || undefined;
}

/** The titles of the work items the app holds, by item id. */
export function workOrderItemTitles(items: readonly WorkGraphWireItem[] | undefined): (itemId: string) => string | undefined {
  const titles = new Map<string, string>();
  for (const item of items ?? []) {
    const title = item.title?.trim();
    if (item.id && title) titles.set(item.id, title);
  }
  return (itemId) => titles.get(itemId);
}

/** The items the caller holds and may hand over: the items the app holds
 * whose claim is the caller's own, each with the revision that was read
 * (an item without one cannot be named in an offer). */
export function workOrderHeldItems(items: readonly WorkGraphWireItem[] | undefined, principal: string | undefined): WorkOrderHeldItem[] {
  const held: WorkOrderHeldItem[] = [];
  for (const item of items ?? []) {
    if (!item.id || !workGraphClaimOwnedBy(item, principal)) continue;
    if (typeof item.revision !== "number" || !Number.isSafeInteger(item.revision) || item.revision < 0) continue;
    held.push({ id: item.id, title: item.title?.trim() || "A work item", revision: item.revision });
  }
  return held;
}
