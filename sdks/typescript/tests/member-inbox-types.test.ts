// The member inbox read answers parts in three states. A caller narrows on
// `state` before it reads a value, so a hidden or unread part cannot be
// taken for an empty list by the types either.
import type {
  MemberInboxPart,
  MemberInboxPartState,
  MeerkatClient,
  Mob,
  MobMemberInboxResult,
  WireMemberInboxInputRow,
  WireMemberInboxQueuedRow,
  WireMemberInboxSenderCounts,
} from "../src/index.js";
import { memberInboxIsComplete, memberInboxPartValue } from "../src/index.js";
import type { MobMemberInboxResult as GeneratedMobMemberInboxResult } from "../src/generated/types.js";

declare const client: MeerkatClient;
declare const mob: Mob;
declare const inbox: MobMemberInboxResult;

const fromMob: Promise<MobMemberInboxResult> = mob.memberInbox("desk");
const fromMobTail: Promise<MobMemberInboxResult> = mob.memberInbox("desk", { endedTail: 4 });
const fromClient: Promise<MobMemberInboxResult> = client.mobMemberInbox("mob-1", "desk");
void fromMob;
void fromMobTail;
void fromClient;

// A part's value is read only once its state is known to be observed.
if (inbox.queued.state === "observed") {
  const rows: readonly WireMemberInboxQueuedRow[] = inbox.queued.value;
  void rows;
} else if (inbox.queued.state === "not_observed") {
  const cause: string = inbox.queued.cause;
  void cause;
} else {
  const state: "hidden" = inbox.queued.state;
  void state;
}
// @ts-expect-error A part that may be hidden or unread has no value to read.
void inbox.delivered.value;

// An answer may have no sender list: an inbox that was not read names none.
// @ts-expect-error The sender list may be left out.
const always_listed: readonly WireMemberInboxSenderCounts[] = inbox.senders;
void always_listed;
const listed: readonly WireMemberInboxSenderCounts[] | null | undefined = inbox.senders;
void listed;

// Each of a sender's four counts is a part, never a bare number.
declare const sender: WireMemberInboxSenderCounts;
// @ts-expect-error A count that may be hidden or unread is no number.
const kept: number = sender.delivered_kept;
void kept;
// @ts-expect-error A sender's queued count is a part.
const queuedCount: number = sender.queued;
void queuedCount;
// @ts-expect-error A sender's waiting count is a part.
const waitingCount: number = sender.waiting;
void waitingCount;
// @ts-expect-error A sender's running count is a part.
const runningCount: number = sender.running;
void runningCount;
const runningOrNone: number | undefined = memberInboxPartValue(sender.running);
void runningOrNone;

// The helper answers the value or undefined, never a made-up empty value.
const waiting: readonly WireMemberInboxInputRow[] | undefined = memberInboxPartValue(inbox.waiting);
void waiting;
// @ts-expect-error The value of a part may be undefined.
const always: readonly WireMemberInboxInputRow[] = memberInboxPartValue(inbox.waiting);
void always;
const complete: boolean = memberInboxIsComplete(inbox);
void complete;

// The three states are the whole of a part.
const states: readonly MemberInboxPartState[] = ["observed", "not_observed", "hidden"];
void states;
const part: MemberInboxPart<number> = { state: "hidden" };
void part;
// @ts-expect-error A part names one of the three states.
const withheld: MemberInboxPart<number> = { state: "withheld" };
void withheld;

// The public result and the generated one are assignable both ways.
declare const generated: GeneratedMobMemberInboxResult;
const publicFromGenerated: MobMemberInboxResult = generated;
const generatedFromPublic: GeneratedMobMemberInboxResult = inbox as GeneratedMobMemberInboxResult;
void publicFromGenerated;
void generatedFromPublic;

// The read names a member, and the tail by `endedTail`; it names no caller.
// @ts-expect-error The option is `endedTail`.
void mob.memberInbox("desk", { ended_tail: 4 });
// @ts-expect-error The read names no caller.
void mob.memberInbox("desk", { caller: "scout" });
