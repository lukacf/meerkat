// The generated typed contract of `mob/retire` is the one the last release
// had: its result is the released `MobRetireResult`. This file is written as
// a typed consumer of that release's generated contract would write it, and
// is judged by the suite's `tsc --noEmit -p tests/tsconfig.json`.
//
// The contract names the released type, whose member (`retired`) the answer
// carries. The answer carries one more member, `reporting_members`, which
// the contract does not type: `MobRetireMemberResult` types it, and
// `retireMobMemberWithResult` and `Mob.retireWithResult` resolve that type.
import type {
  RpcMethodContracts,
  RpcMethodParams,
  RpcMethodResult,
} from "../src/generated/rpc_contracts.js";
import type { MobMemberParams, MobRetireResult } from "../src/generated/types.js";

/** A request function typed by the generated contract. */
type Request = <M extends keyof RpcMethodContracts>(
  method: M,
  params: RpcMethodContracts[M]["params"],
) => Promise<RpcMethodContracts[M]["result"]>;

declare const request: Request;

const member: MobMemberParams = { mob_id: "mob-1", agent_identity: "worker-1" };

// A caller that annotates the answer with the released type.
async function retire(): Promise<boolean> {
  const answer: MobRetireResult = await request("mob/retire", member);
  return answer.retired;
}

// A double of the `mob/retire` branch, typed by the generated contract, that
// resolves the released shape.
const retireDouble: (
  params: RpcMethodParams<"mob/retire">,
) => Promise<RpcMethodResult<"mob/retire">> = async () => ({ retired: true });

// The lines above also compile against a contract that names a wider result:
// a type with one more optional member accepts the released shape. The two
// checks below tell the contracts apart.

/** Whether two types are the same type. */
type Same<A, B> =
  (<T>() => T extends A ? 1 : 2) extends <T>() => T extends B ? 1 : 2 ? true : false;

// The contract's result is exactly what the last release generated.
const resultIsTheReleasedOne: Same<
  RpcMethodResult<"mob/retire">,
  MobRetireResult & Record<string, unknown>
> = true;

// The contract does not type the list of reporting members: read through the
// contract it is an unknown member, as it was in the last release.
async function listIsNotTyped(): Promise<void> {
  const answer = await request("mob/retire", member);
  const untyped: unknown = answer.reporting_members;
  // @ts-expect-error The released contract has no typed list of reporting members.
  const typed: ReadonlyArray<{ mob_id: string; agent_identity: string }> | undefined =
    answer.reporting_members;
  void [untyped, typed];
}

void [retire, retireDouble, resultIsTheReleasedOne, listIsNotTyped];
