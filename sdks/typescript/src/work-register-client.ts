import { MeerkatError } from "./generated/errors.js";
import type { RpcMethodParams } from "./generated/rpc_contracts.js";
import type {
  WorkRegisterCitation, WorkRegisterCiteParams, WorkRegisterInputParams,
  WorkRegisterOutcome, WorkRegisterReadParams, WorkRegisterReadback,
} from "./generated/types.js";
import { parseWorkRegisterCitation, parseWorkRegisterReadback } from "./work-register.js";
import { checkedRegisterInput, parseWorkRegisterOutcome } from "./work-register-input.js";

type RegisterMethod = "workgraph/register/read" | "workgraph/register/cite" | "workgraph/register/input";

/**
 * Send one call over a connection authenticated by the host. Resolve to the
 * JSON-RPC result. For an RPC error, throw MeerkatError with error.data as
 * details so workRegisterRefusal can read a typed refusal.
 */
export type WorkRegisterTransport = (
  ...args: { [M in RegisterMethod]: [method: M, params: RpcMethodParams<M>] }[RegisterMethod]
) => Promise<unknown>;

/** The three register operations over one caller-supplied transport. */
export class WorkRegisterClient {
  readonly #transport: { request: WorkRegisterTransport };

  constructor(request: WorkRegisterTransport) {
    if (typeof request !== "function") {
      throw new MeerkatError("INVALID_ARGS", "A work register transport is required");
    }
    this.#transport = { request };
  }

  /** Read one responsibility by its ID or by the work it stands for. */
  async readWorkGraphRegister(
    target: { responsibilityId: string } | { workId: string },
  ): Promise<WorkRegisterReadback> {
    const named = (target ?? {}) as { responsibilityId?: string | null; workId?: string | null };
    const responsibilityId = named.responsibilityId ?? undefined;
    const workId = named.workId ?? undefined;
    if ((responsibilityId === undefined) === (workId === undefined)) {
      throw new MeerkatError(
        "INVALID_ARGS",
        "readWorkGraphRegister needs exactly one of target.responsibilityId and target.workId",
      );
    }
    const params: WorkRegisterReadParams =
      responsibilityId !== undefined
        ? { responsibility_id: responsibilityId }
        : { work_id: workId as string };
    const result = await this.#transport.request("workgraph/register/read", params);
    return parseWorkRegisterReadback(result);
  }

  /** Submit a single input under a caller-chosen key. Reuse that key only for an exact retry. */
  async submitWorkGraphRegisterInput(params: WorkRegisterInputParams): Promise<WorkRegisterOutcome> {
    const request = checkedRegisterInput(params);
    const result = await this.#transport.request("workgraph/register/input", request);
    return parseWorkRegisterOutcome(result, request);
  }

  /** Recheck the original instruction with the host. A citation grants no permission. */
  async citeWorkGraphInstruction(target: WorkRegisterCiteParams): Promise<WorkRegisterCitation> {
    const { responsibility_id, proposal_id, ruling_id, work_id, topic, namespace, key } = target;
    const params: WorkRegisterCiteParams = {
      responsibility_id, proposal_id, ruling_id, work_id, topic, namespace, key,
    };
    const result = await this.#transport.request("workgraph/register/cite", params);
    return parseWorkRegisterCitation(result, params);
  }
}
