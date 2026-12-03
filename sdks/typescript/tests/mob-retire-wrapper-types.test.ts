// The retire wrappers of the last release keep their released signatures:
// `MeerkatClient.retireMobMember` and `Mob.retire` resolve nothing, so code
// written against that release type-checks unchanged. The answer of the call
// (`MobRetireMemberResult`: what the released `MobRetireResult` carried plus
// `reporting_members`) comes from the `...WithResult` methods only.
import { MeerkatClient, Mob } from "../src/index.js";
import type { MobReportingMember, MobRetireMemberResult } from "../src/index.js";
import type { MobRetireResult as ReleasedMobRetireResult } from "../src/generated/types.js";

declare const client: MeerkatClient;
declare const mob: Mob;

// The shapes a caller of the last release may have written. Each of them
// stops compiling when a wrapper resolves a value.
const pending: Promise<void> = client.retireMobMember("mob-1", "worker-1");
const pendingByMob: Promise<void> = mob.retire("worker-1");
const callback: () => Promise<void> = () => client.retireMobMember("mob-1", "worker-1");
const callbackByMob: () => Promise<void> = () => mob.retire("worker-1");
const returned = async (): Promise<void> => {
  return client.retireMobMember("mob-1", "worker-1");
};
const tasks: Array<() => Promise<void>> = [
  () => client.retireMobMember("mob-1", "worker-1"),
  () => mob.retire("worker-1"),
];

/** A subclass that overrides the wrapper with the released signature. */
class RecordingClient extends MeerkatClient {
  readonly retiredMembers: string[] = [];

  async retireMobMember(mobId: string, agentIdentity: string): Promise<void> {
    this.retiredMembers.push(`${mobId}/${agentIdentity}`);
  }
}

/** A subclass of the mob handle that does the same. */
class RecordingMob extends Mob {
  async retire(agentIdentity: string): Promise<void> {
    void agentIdentity;
  }
}

// A double typed by the client's own method.
const double: MeerkatClient["retireMobMember"] = async (): Promise<void> => {};
const doubleByMob: Mob["retire"] = async (): Promise<void> => {};

async function readsTheAnswer(): Promise<void> {
  const answer: MobRetireMemberResult = await client.retireMobMemberWithResult(
    "mob-1",
    "worker-1",
  );
  const answerByMob: MobRetireMemberResult = await mob.retireWithResult("worker-1");
  const retired: boolean = answer.retired;
  const reporting: readonly MobReportingMember[] = answer.reporting_members ?? [];
  // The answer is still what the released type describes.
  const asReleased: ReleasedMobRetireResult = answer;

  // @ts-expect-error The released wrapper resolves nothing.
  const fromReleased: MobRetireMemberResult = await client.retireMobMember("mob-1", "worker-1");
  // @ts-expect-error The released mob wrapper resolves nothing.
  const fromReleasedMob: MobRetireMemberResult = await mob.retire("worker-1");
  void [answerByMob, retired, reporting, asReleased, fromReleased, fromReleasedMob];
}

// The released generated type is exactly its released shape.
const released: ReleasedMobRetireResult = { retired: true };
// @ts-expect-error The released type has no list of reporting members.
const releasedWithList: ReleasedMobRetireResult = { retired: true, reporting_members: [] };

void [
  pending,
  pendingByMob,
  callback,
  callbackByMob,
  returned,
  tasks,
  RecordingClient,
  RecordingMob,
  double,
  doubleByMob,
  readsTheAnswer,
  released,
  releasedWithList,
];
