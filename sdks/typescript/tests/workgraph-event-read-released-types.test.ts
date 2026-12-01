// A consumer typed against the WorkGraph event read as the last release
// published it. Everything in the first part is code such a consumer holds;
// it type-checks unchanged. The second part holds that the recorded read is
// a way of its own beside it.
import { MeerkatClient } from "../src/index.js";
import type { WorkGraphEvent, WorkGraphEventsResponse } from "../src/index.js";
import type {
  WorkGraphEventRecord,
  WorkGraphFeedPage,
  WorkOwnerKey,
} from "../src/index.js";

type Equal<A, B> =
  (<T>() => T extends A ? 1 : 2) extends
  (<T>() => T extends B ? 1 : 2) ? true : false;

// The released event, member for member.
type ReleasedEvent = {
  at: string;
  facts?: unknown[];
  item_id?: string | null;
  kind: WorkGraphEvent["kind"];
  namespace: string;
  payload?: unknown;
  realm_id: string;
  seq?: number | null;
};
const eventIsReleased: Equal<
  { [K in keyof WorkGraphEvent]: WorkGraphEvent[K] },
  ReleasedEvent
> = true;
const eventKeysAreReleased: Equal<
  keyof WorkGraphEvent,
  "at" | "facts" | "item_id" | "kind" | "namespace" | "payload" | "realm_id" | "seq"
> = true;

// A consumer builds one with a literal of the released members.
const built: WorkGraphEvent = {
  at: "2026-11-30T10:00:00Z",
  kind: "created",
  namespace: "default",
  realm_id: "example",
};

// The released answer type and the released client method.
const responseEventsAreReleased: Equal<WorkGraphEventsResponse["events"], WorkGraphEvent[]> = true;
const responseKeysAreReleased: Equal<
  keyof WorkGraphEventsResponse,
  "event_high_water_mark" | "events" | "next_after_seq" | "truncated"
> = true;
type ReleasedRead = Awaited<ReturnType<MeerkatClient["listWorkGraphEvents"]>>;
const releasedReadKeys: Equal<
  keyof ReleasedRead,
  "event_high_water_mark" | "events" | "next_after_seq" | "truncated"
> = true;
const releasedReadEvents: Equal<ReleasedRead["events"], unknown[]> = true;

async function consume(client: MeerkatClient): Promise<string[]> {
  const { events } = await client.listWorkGraphEvents({ realm_id: "example", limit: 10 });
  return events.map((entry) => {
    const event = entry as WorkGraphEvent;
    return `${event.seq ?? "-"} ${event.kind} ${event.at}`;
  });
}

// @ts-expect-error The released event has no actor member.
const noActor: WorkGraphEvent["actor"] = undefined;

// The recorded read beside it: the event's members with the two facts the
// store records, each optional (an older server's answer gives none).
type RecordedRead = Awaited<ReturnType<MeerkatClient["listWorkGraphEventRecords"]>>;
const recordedReadIsTyped: Equal<RecordedRead, WorkGraphFeedPage> = true;
const recordedEvents: Equal<RecordedRead["events"], WorkGraphEventRecord[]> = true;
const recordHoldsTheEvent: WorkGraphEventRecord extends WorkGraphEvent ? true : false = true;
const actorIsOptional: Equal<WorkGraphEventRecord["actor"], WorkOwnerKey | null | undefined> = true;
const earlierLabelsAreOptional: Equal<
  WorkGraphEventRecord["previous_labels"],
  string[] | null | undefined
> = true;
// A record is read where an event is asked for.
const asEvent: WorkGraphEvent = {} as WorkGraphEventRecord;

void [
  eventIsReleased,
  eventKeysAreReleased,
  built,
  responseEventsAreReleased,
  responseKeysAreReleased,
  releasedReadKeys,
  releasedReadEvents,
  consume,
  noActor,
  recordedReadIsTyped,
  recordedEvents,
  recordHoldsTheEvent,
  actorIsOptional,
  earlierLabelsAreOptional,
  asEvent,
];
