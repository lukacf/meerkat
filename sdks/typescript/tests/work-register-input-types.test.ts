// Compile against the public SDK. Each step and outcome must narrow without a cast.
import { MeerkatClient } from "../src/index.js";
import type {
  WorkRegisterClient, WorkRegisterTransport, WorkDecisionSubject, WorkDecisionTerms, WorkRegisterInput,
  WorkRegisterInputParams, WorkRegisterOutcome, WorkRegisterReadback, WorkRegisterReceipt,
  WorkRegisterStep, WorkRulingRevocation, WorkRulingSpend,
} from "../src/index.js";

const base = { responsibility_id: "resp-1", expected_version: 7 };
const input: WorkRegisterInput = { ...base, step: "spend", ruling_id: "ruling-1", action_id: "release-1" };
const request: WorkRegisterInputParams = { input_key: "key-1", input };

const transport: WorkRegisterTransport = async (method, params) => {
  if (method === "workgraph/register/input") {
    const step: WorkRegisterStep = params.input.step;
    return { outcome: "conflict", input_key: params.input_key, step };
  }
  throw new Error("read unavailable");
};
function checkTransport() {
  const register: WorkRegisterClient = MeerkatClient.forWorkRegister(transport);
  const pending: Promise<WorkRegisterOutcome> = register.submitWorkGraphRegisterInput(request);
  // @ts-expect-error A register connection cannot start a session.
  void register.createSession;
  // @ts-expect-error A register transport only receives register methods.
  void transport("session/create", {});
  // @ts-expect-error The method selects the shape of its parameters.
  void transport("workgraph/register/input", { work_id: "work-1" });
  void pending;
}

async function submit(client: MeerkatClient): Promise<WorkRegisterReceipt | WorkRegisterStep> {
  const result: WorkRegisterOutcome = await client.submitWorkGraphRegisterInput(request);
  if (result.outcome === "conflict") {
    // @ts-expect-error A conflicting write has no receipt.
    void result.receipt;
    return result.step;
  }
  const key: string = result.receipt.identity.key;
  void key;
  return result.receipt;
}

function history(snapshot: WorkRegisterReadback) {
  const spent: WorkRulingSpend | undefined | null = snapshot.spent?.[0].ruling.spend;
  const revoked: WorkRulingRevocation | undefined | null = snapshot.deleted?.[0].ruling.revocation;
  const grant = snapshot.lapsed?.[0].ruling.grant.source;
  if (grant?.kind === "host_declaration_with_terms") {
    const terms: WorkDecisionTerms = grant.terms;
    const subject: WorkDecisionSubject = terms.subject;
    return subject;
  }
  return spent ?? revoked;
}

// @ts-expect-error Revoking a ruling requires a reason.
const badRevoke: WorkRegisterInput = { ...base, step: "revoke", ruling_id: "ruling-1" };
// @ts-expect-error A key pins a request and cannot name the authenticated caller.
const forged: WorkRegisterInputParams = { ...request, actor: "reader" };
// @ts-expect-error Only the host can supply the grant.
const badGrant: WorkRegisterInput = { ...input, grant: "admin" };
// @ts-expect-error Every step after open uses a version.
const unversioned: WorkRegisterInput = { step: "take_over", work_id: "work-1" };

void [checkTransport, submit, history, badRevoke, forged, badGrant, unversioned];
