// The no-action record read answers the record with its run's id beside the
// reason, or `null`. The reason is an open word: a known one narrows, any
// other string is still a reason.
import type {
  DeferredSession,
  KnownNoActionReason,
  MeerkatClient,
  Session,
  WireNoActionRecord,
} from "../src/index.js";
import { NO_ACTION_REASONS, isKnownNoActionReason } from "../src/index.js";
import type { WireNoActionRecord as GeneratedWireNoActionRecord } from "../src/generated/types.js";

declare const client: MeerkatClient;
declare const session: Session;
declare const deferred: DeferredSession;

const RUN_ID = "01936f8b-0000-7000-8000-000000000042";

// Every wrapper answers the record or null, with or without a named run.
const fromSession: Promise<WireNoActionRecord | null> = session.noActionRecord();
const fromSessionRun: Promise<WireNoActionRecord | null> = session.noActionRecord({
  runId: RUN_ID,
});
const fromDeferred: Promise<WireNoActionRecord | null> = deferred.noActionRecord({
  runId: RUN_ID,
});
const fromClient: Promise<WireNoActionRecord | null> = client.noActionRecord("s-1");
const fromClientRun: Promise<WireNoActionRecord | null> = client.noActionRecord("s-1", {
  runId: RUN_ID,
});
void fromSession;
void fromSessionRun;
void fromDeferred;
void fromClient;
void fromClientRun;

// The record holds its run's id and the reason, both strings.
declare const record: WireNoActionRecord;
const runId: string = record.run_id;
const reason: string = record.reason;
void runId;
void reason;

// The answer is not the bare reason: a caller cannot take it for a string.
// @ts-expect-error The read answers a record, not a reason word.
const bare: Promise<string | null> = session.noActionRecord();
void bare;

// The public record and the generated one are assignable both ways.
declare const generated: GeneratedWireNoActionRecord;
const publicFromGenerated: WireNoActionRecord = generated;
const generatedFromPublic: GeneratedWireNoActionRecord = record;
void publicFromGenerated;
void generatedFromPublic;

// A known word narrows; a word this SDK does not know stays a string.
if (isKnownNoActionReason(record.reason)) {
  const known: KnownNoActionReason = record.reason;
  void known;
}
const first: KnownNoActionReason = NO_ACTION_REASONS[0];
void first;
// @ts-expect-error A word outside the list is not a known reason.
const unknown: KnownNoActionReason = "deferred_to_a_colleague";
void unknown;

// The run is named by `runId`; a session id is not an option of the read.
// @ts-expect-error The option is `runId`.
void session.noActionRecord({ run_id: RUN_ID });
// @ts-expect-error The client read names the session first.
void client.noActionRecord({ runId: RUN_ID });
