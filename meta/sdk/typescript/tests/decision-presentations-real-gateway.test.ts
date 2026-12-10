/**
 * A typed decision presentation against a real gateway.
 *
 * One `rpc_gateway` process over a persistent state directory for each row,
 * for a launch with a roster of one long-term agent built through the
 * self-hosted model route with no credential. The model is a local
 * chat-completions fake that calls the stock tool `ask_user` once: that holds
 * a durable decision (a question set, whose approver id is `ask_user`) with
 * no provider key and no seeded state.
 *
 * Each row reads the held decision's rendering (`decisionsRendering`) and
 * presents it (`decisionsPresent`):
 *
 * 1. As a record, written by hand from the rendering answer: the gateway
 *    records it. This is what a host did before the typed form, and it
 *    passes on a tree without the typed form.
 * 2. Typed, built with `DecisionPresentation.fromRendering`: the gateway
 *    records what the record would have said, for a rendering read as one
 *    part and for one read in parts; and a summary that shows no part counts
 *    when its link served the held rendering.
 * 3. Typed, from an answer that holds no part: the SDK builds what it was
 *    given and the gateway refuses it as incomplete. The SDK does not guess.
 * 4. The three value rules the typed form applies when a value is built (the
 *    form of a digest, the five texts that are not empty, a part size of at
 *    least 1) are the gateway's own and no stricter: each value the typed
 *    form refuses is refused by the gateway as a value fault when it is sent
 *    as a record, and the nearest value the typed form accepts passes the
 *    gateway's value check.
 *
 * The gateway process takes this process's environment, so each row first
 * makes that environment an allow list: every name that is not on it is
 * removed, whatever it is called, and comes back when the row ends. No
 * provider key reaches the gateway, and none is set as a placeholder.
 *
 * The rows run when META_RPC_GATEWAY_BIN names a built rpc_gateway. They are
 * skipped only when the variable is not set; a variable that is set and
 * names no executable file fails the row. `scripts/productization.cjs
 * --gateway-cases` names the four among its gateway cases: there a row that
 * is skipped or fails produces no pass receipt.
 *
 * What these rows do not show: an attested decide that carries a
 * presentation (the mocked rows of `decision-presentations.test.ts` pin what
 * is sent; the gateway reads the carried presentation with the same type as
 * the presented one), and the review stage.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import type { Server } from "node:http";
import type { AddressInfo } from "node:net";
import {
  accessSync,
  constants,
  mkdirSync,
  mkdtempSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import * as sdk from "../src/index.js";
import { Meta, RpcError } from "../src/index.js";
import type { MetaRuntime } from "../src/index.js";

// The gateway the rows start: the one this variable names, and no other.
const gatewayBin = (process.env.META_RPC_GATEWAY_BIN ?? "").trim();
const skip =
  !gatewayBin &&
  "META_RPC_GATEWAY_BIN is not set: the rows need it to name a built rpc_gateway";

/** Whether `path` is a file this process may execute. */
function isExecutableFile(path: string): boolean {
  try {
    accessSync(path, constants.X_OK);
    return statSync(path).isFile();
  } catch {
    return false;
  }
}

const MODEL = "decision-presentation-row-fake";
const QUESTION_KIND = "ask_user.questions";
const AGENT = "agent-a";
// What a row sends the agent to make its model ask.
const ASK_NOW = "ASK-THE-PERSON-NOW-LIMA-6";
// What the model asks: the arguments of its one `ask_user` call.
const ASKED = {
  title: "Release plan",
  questions: [
    {
      id: "day",
      prompt: "Which day?",
      choices: [
        { id: "mon", label: "Monday" },
        { id: "fri", label: "Friday" },
      ],
    },
  ],
};
// The approver id of a held question set.
const ASK_USER = "ask_user";
// The answer the gateway gives a fault in a presentation's value: invalid
// params with no data, and a message that names the kind of value.
const INVALID_PARAMS = -32602;
const VALUE_FAULT = "invalid decision request: invalid ";

// How long a row waits for an observation it expects.
const WAIT_MS = 30_000;

// The whole environment of the gateway process is an allow list: the names
// below, passed on from this process when set, and the homes a row sets.
const PASSED_ON = [
  // Programs the gateway starts by name are found as on the host.
  "PATH",
  // The locale: the text encoding of the gateway's own output.
  "LANG",
  "LC_ALL",
  "LC_CTYPE",
  // Where the gateway's temporary files go.
  "TMPDIR",
  // The SDK transport's own switches for where the gateway's stderr goes.
  "META_GATEWAY_STDERR",
  "META_GATEWAY_STDERR_FILE",
];
// Set by a row to directories of its own, so the gateway writes nothing to
// the user's home or XDG homes.
const OWN_HOMES = ["HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME"];

const MOB_TOML = `[mob]
id = "decision-presentations-typescript"

[profiles.worker]
model = "${MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
`;

function configToml(baseUrl: string): string {
  return `[self_hosted]
default_model = "${MODEL}"

[self_hosted.servers.local]
transport = "openai_compatible"
base_url = "${baseUrl}"
api_style = "chat_completions"

[self_hosted.models.${MODEL}]
server = "local"
remote_model = "${MODEL}"

[realm.global]
default_binding = "local"

[realm.global.backend.local]
provider = "self_hosted"
backend_kind = "self_hosted"
server = "local"

[realm.global.auth.local_auth]
provider = "self_hosted"
auth_method = "none"
source = { kind = "platform_default" }

[realm.global.binding.local]
backend_profile = "local"
auth_profile = "local_auth"
`;
}

type Wire = Record<string, unknown>;

/**
 * A chat-completions endpoint that calls `ask_user` once, at the first
 * request that carries the trigger, and answers every other request with
 * text.
 */
class AskingModel {
  asked = false;
  private readonly server: Server;

  private constructor(server: Server) {
    this.server = server;
  }

  static async start(): Promise<AskingModel> {
    const server = createServer();
    const model = new AskingModel(server);
    server.on("request", (request, response) => {
      const parts: Buffer[] = [];
      request.on("data", (part: Buffer) => parts.push(part));
      request.on("end", () => {
        const body = JSON.parse(Buffer.concat(parts).toString("utf-8") || "{}") as {
          messages?: unknown;
          stream?: boolean;
        };
        const chunks = model.answer(body.messages ?? []);
        if (body.stream) {
          response.writeHead(200, { "Content-Type": "text/event-stream" });
          for (const chunk of chunks) response.write(`data: ${JSON.stringify(chunk)}\n\n`);
          response.end("data: [DONE]\n\n");
          return;
        }
        const first = chunks[0].choices as { delta: unknown }[];
        const second = chunks[1].choices as { finish_reason: unknown }[];
        response.writeHead(200, { "Content-Type": "application/json" });
        response.end(
          JSON.stringify({
            id: "fake",
            object: "chat.completion",
            created: 1,
            model: MODEL,
            choices: [
              { index: 0, message: first[0].delta, finish_reason: second[0].finish_reason },
            ],
            usage: chunks[2].usage,
          }),
        );
      });
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    return model;
  }

  get baseUrl(): string {
    return `http://127.0.0.1:${(this.server.address() as AddressInfo).port}`;
  }

  private answer(messages: unknown): Wire[] {
    let delta: Wire;
    let finish: string;
    if (JSON.stringify(messages).includes(ASK_NOW) && !this.asked) {
      this.asked = true;
      delta = {
        role: "assistant",
        tool_calls: [
          {
            index: 0,
            id: "call-ask-1",
            type: "function",
            function: { name: "ask_user", arguments: JSON.stringify(ASKED) },
          },
        ],
      };
      finish = "tool_calls";
    } else {
      delta = { role: "assistant", content: "observed" };
      finish = "stop";
    }
    const base = { id: "fake", object: "chat.completion.chunk", created: 1, model: MODEL };
    return [
      { ...base, choices: [{ index: 0, delta, finish_reason: null }] },
      { ...base, choices: [{ index: 0, delta: {}, finish_reason: finish }] },
      { ...base, choices: [], usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 } },
    ];
  }

  async close(): Promise<void> {
    await new Promise<void>((resolve) => {
      this.server.close(() => resolve());
      this.server.closeAllConnections();
    });
  }
}

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/** Wait until `condition()` holds, or fail naming what was awaited. */
async function until(condition: () => boolean, what: string): Promise<void> {
  const deadline = Date.now() + WAIT_MS;
  while (!condition()) {
    assert.ok(Date.now() < deadline, `${what}: not observed within ${WAIT_MS / 1000} s`);
    await sleep(20);
  }
}

/** The typed presentation's constructor, read from the package when a row runs. */
type PresentationValue = { toDict(): Wire };
type PresentationType = {
  new (options: Wire): PresentationValue;
  fromRendering?: (rendering: Wire, shown: Wire) => PresentationValue;
};

function presentationType(): PresentationType {
  const value = (sdk as unknown as Wire).DecisionPresentation;
  assert.equal(
    typeof value,
    "function",
    "missing public typed presentation export: DecisionPresentation",
  );
  return value as PresentationType;
}

function fromRendering(rendering: Wire, shown: Wire): PresentationValue {
  const Presentation = presentationType();
  assert.equal(
    typeof Presentation.fromRendering,
    "function",
    "missing DecisionPresentation.fromRendering",
  );
  return Presentation.fromRendering!(rendering, shown);
}

/** The calls of a mob handle these rows make, each answering the gateway's object. */
type Handle = {
  decisionsGet(decisionId: string): Promise<Wire>;
  decisionsRendering(decisionId: string, options?: { maxPartBytes?: number }): Promise<Wire>;
  decisionsPresent(decisionId: string, presentation: unknown): Promise<Wire>;
};

/**
 * Run `row` against a gateway that holds one open question set: its mob
 * handle and the decision as the gateway reads it.
 */
async function withAHeldQuestion(row: (handle: Handle, decision: Wire) => Promise<void>): Promise<void> {
  assert.ok(
    isExecutableFile(gatewayBin),
    `META_RPC_GATEWAY_BIN names no executable file: ${gatewayBin}`,
  );
  const dir = mkdtempSync(join(tmpdir(), "meta-decision-presentations-"));
  const before = { ...process.env };
  // The gateway process takes this process's environment when its transport
  // is built, which happens after this point. Make that environment the
  // allow list first; what is removed here comes back in the finally block.
  for (const name of Object.keys(process.env)) {
    if (!PASSED_ON.includes(name)) delete process.env[name];
  }
  for (const name of OWN_HOMES) {
    const home = join(dir, name.toLowerCase());
    mkdirSync(home);
    process.env[name] = home;
  }
  const fake = await AskingModel.start();
  let runtime: MetaRuntime | undefined;
  const notices: Wire[] = [];
  try {
    const notAllowed = Object.keys(process.env)
      .filter((name) => !PASSED_ON.includes(name) && !OWN_HOMES.includes(name))
      .sort();
    assert.deepEqual(notAllowed, [], `names outside the allow list would be inherited: ${notAllowed}`);

    const mobToml = join(dir, "mob.toml");
    const config = join(dir, "config.toml");
    writeFileSync(mobToml, MOB_TOML);
    writeFileSync(config, configToml(fake.baseUrl));
    runtime = await Meta.builder()
      .gateway(gatewayBin)
      .mob(mobToml)
      .meerkatConfig(config)
      .persistentState(join(dir, "state"))
      .rosterProvider({
        // The launch's roster: one long-term agent, of the profile worker.
        roster: async () => [
          {
            identity: AGENT,
            profile: "worker",
            addressability: "addressable",
            displayName: null,
            labels: {},
            context: null,
            additionalInstructions: [],
          },
        ],
      })
      .build();
    runtime.onDecisionNotice((notice) => {
      notices.push(notice);
    });
    const handle = runtime.mobHandle() as unknown as Handle;

    await runtime.send(AGENT, `${ASK_NOW}: ask which day to release.`);
    await until(() => fake.asked, "the model's ask_user call");
    await until(() => notices.length >= 1, "the notice of the question the agent asked");
    const decision = (await handle.decisionsGet(String(notices[0].decision_id))).decision as Wire;
    assert.equal(decision.kind, QUESTION_KIND, JSON.stringify(decision));
    assert.equal(decision.phase, "open", JSON.stringify(decision));
    assert.equal(decision.approver_id, ASK_USER, JSON.stringify(decision));
    assert.deepEqual(decision.presentations ?? [], [], JSON.stringify(decision));
    assert.equal(
      decision.first_presented_to_approver_at_ms ?? null,
      null,
      JSON.stringify(decision),
    );
    await row(handle, decision);
  } finally {
    try {
      if (runtime) await runtime.shutdown();
    } finally {
      await fake.close();
      for (const name of Object.keys(process.env)) delete process.env[name];
      Object.assign(process.env, before);
      rmSync(dir, { recursive: true, force: true });
    }
  }
}

/**
 * The presentation of `rendering` shown whole to the approver, written by
 * hand as the gateway's request object.
 */
function recordOf(rendering: Wire, messageRef: string, atMs: number): Wire {
  const record: Wire = {
    audience: { kind: "approver", approver_id: ASK_USER },
    subject_digest: rendering.subject_digest,
    parts_shown: rendering.parts,
    channel_ref: "chat:owners",
    message_ref: messageRef,
    at_ms: atMs,
  };
  if (rendering.max_part_bytes !== undefined && rendering.max_part_bytes !== null) {
    record.max_part_bytes = rendering.max_part_bytes;
  }
  return record;
}

async function refusalOf(call: Promise<unknown>): Promise<RpcError> {
  let refused: unknown;
  try {
    await call;
  } catch (error) {
    refused = error;
  }
  assert.ok(refused instanceof RpcError, `the gateway refused nothing, or not as an RpcError: ${String(refused)}`);
  return refused;
}

function isAValueFault(error: RpcError): boolean {
  return (
    error.code === INVALID_PARAMS &&
    (error.data === undefined || error.data === null) &&
    error.message.startsWith(VALUE_FAULT)
  );
}

function describeRefusal(error: RpcError): string {
  return JSON.stringify({ code: error.code, message: error.message, data: error.data ?? null });
}

/** `build` throws a TypeError when the typed value is built. */
function refusedWhenBuilt(build: () => unknown): void {
  assert.throws(build, TypeError);
}

describe("a typed decision presentation against a real gateway", { skip }, () => {
  it("a presentation given as a record is recorded by the gateway", async () => {
    await withAHeldQuestion(async (handle, decision) => {
      const decisionId = String(decision.decision_id);
      const rendering = await handle.decisionsRendering(decisionId);
      assert.equal(rendering.subject_digest, decision.subject_digest, JSON.stringify(rendering));
      assert.equal((rendering.parts as unknown[]).length, 1, JSON.stringify(rendering));
      assert.equal("max_part_bytes" in rendering, false, JSON.stringify(rendering));

      const shownAtMs = Date.now();
      const record = recordOf(rendering, "message-1", shownAtMs);
      const recorded = (await handle.decisionsPresent(decisionId, record)).decision as Wire;
      assert.deepEqual(recorded.presentations, [record], JSON.stringify(recorded));
      assert.equal(recorded.first_presented_to_approver_at_ms, shownAtMs, JSON.stringify(recorded));
      assert.equal(recorded.phase, "open", JSON.stringify(recorded));
    });
  });

  it("a typed presentation built from the rendering is recorded by the gateway", async () => {
    const Presentation = presentationType();
    const approver = { kind: "approver", approverId: ASK_USER };
    await withAHeldQuestion(async (handle, decision) => {
      const decisionId = String(decision.decision_id);

      // Read as one part, and shown whole.
      const rendering = await handle.decisionsRendering(decisionId);
      const shownAtMs = Date.now();
      const typed = fromRendering(rendering, {
        audience: approver,
        channelRef: "chat:owners",
        messageRef: "message-1",
        atMs: shownAtMs,
      });
      // The typed value is the record a host wrote by hand before.
      assert.deepEqual(typed.toDict(), recordOf(rendering, "message-1", shownAtMs));
      let recorded = (await handle.decisionsPresent(decisionId, typed)).decision as Wire;
      assert.deepEqual(recorded.presentations, [typed.toDict()], JSON.stringify(recorded));
      assert.equal(recorded.first_presented_to_approver_at_ms, shownAtMs, JSON.stringify(recorded));

      // Read in parts of at most 16 bytes: the part size and every part are
      // carried over, and the gateway counts them.
      const inParts = await handle.decisionsRendering(decisionId, { maxPartBytes: 16 });
      assert.equal(inParts.max_part_bytes, 16, JSON.stringify(inParts));
      assert.ok((inParts.parts as unknown[]).length > 1, JSON.stringify(inParts));
      const typedInParts = fromRendering(inParts, {
        audience: approver,
        channelRef: "chat:owners",
        messageRef: "message-2",
        atMs: Date.now(),
      });
      const wire = typedInParts.toDict();
      assert.equal(wire.max_part_bytes, 16);
      assert.deepEqual(wire.parts_shown, inParts.parts);
      recorded = (await handle.decisionsPresent(decisionId, typedInParts)).decision as Wire;
      // The latest complete presentation to an audience is the one kept.
      assert.deepEqual(recorded.presentations, [wire], JSON.stringify(recorded));

      // A summary that showed no part, with the link that served the held
      // rendering: complete by its link.
      const summary = new Presentation({
        audience: approver,
        subjectDigest: decision.subject_digest,
        partsShown: [],
        channelRef: "chat:owners",
        messageRef: "message-3",
        atMs: Date.now(),
        link: {
          reference: "https://example.org/decisions/1",
          servedDigest: decision.subject_digest,
        },
      });
      recorded = (await handle.decisionsPresent(decisionId, summary)).decision as Wire;
      assert.deepEqual(recorded.presentations, [summary.toDict()], JSON.stringify(recorded));
    });
  });

  it("a typed presentation that shows nothing is refused incomplete by the gateway", async () => {
    await withAHeldQuestion(async (handle, decision) => {
      const decisionId = String(decision.decision_id);
      const rendering = await handle.decisionsRendering(decisionId);
      // An answer that holds no part builds a presentation that shows none.
      const nothing = fromRendering(
        { ...rendering, parts: [] },
        {
          audience: { kind: "approver", approverId: ASK_USER },
          channelRef: "chat:owners",
          messageRef: "message-1",
          atMs: Date.now(),
        },
      );
      assert.deepEqual(nothing.toDict().parts_shown, []);
      assert.equal("link" in nothing.toDict(), false);

      const refused = await refusalOf(handle.decisionsPresent(decisionId, nothing));
      assert.equal(refused.name, "RpcError", describeRefusal(refused));
      assert.equal(refused.code, INVALID_PARAMS, describeRefusal(refused));
      assert.deepEqual(
        refused.data,
        { kind: "decision_refused", decision_refusal: { kind: "presentation_incomplete" } },
        describeRefusal(refused),
      );

      // Nothing was recorded: the decision is as it was held.
      const after = (await handle.decisionsGet(decisionId)).decision as Wire;
      assert.deepEqual(after.presentations ?? [], [], JSON.stringify(after));
      assert.equal(after.first_presented_to_approver_at_ms ?? null, null, JSON.stringify(after));
      assert.equal(after.phase, "open", JSON.stringify(after));
    });
  });

  it("the typed value rules are the gateway's own and no stricter", async () => {
    const Presentation = presentationType();
    await withAHeldQuestion(async (handle, decision) => {
      const decisionId = String(decision.decision_id);
      const digest = String(decision.subject_digest);
      const rendering = await handle.decisionsRendering(decisionId);
      const shortDigest = digest.slice(0, -1);
      const parts = (rendering.parts as Wire[]).map((one) => ({
        index: one.index,
        count: one.count,
        partDigest: one.part_digest,
      }));

      const record = (changes: Wire = {}): Wire => ({
        ...recordOf(rendering, "message-1", Date.now()),
        ...changes,
      });
      const typed = (changes: Wire = {}): PresentationValue =>
        new Presentation({
          audience: { kind: "approver", approverId: ASK_USER },
          subjectDigest: digest,
          partsShown: parts,
          channelRef: "chat:owners",
          messageRef: "message-1",
          atMs: Date.now(),
          ...changes,
        });
      const theGatewayRefusesTheValue = async (sent: Wire, what: string): Promise<void> => {
        const refused = await refusalOf(handle.decisionsPresent(decisionId, sent));
        assert.ok(isAValueFault(refused), describeRefusal(refused));
        assert.equal(refused.message, `${VALUE_FAULT}${what}`, describeRefusal(refused));
      };

      // 1. The form of a digest. One hex digit short is refused when the
      //    typed value is built, and by the gateway as a value fault when the
      //    same text is sent as a record, in each of the three places.
      refusedWhenBuilt(() => typed({ subjectDigest: shortDigest }));
      refusedWhenBuilt(() =>
        typed({ partsShown: [{ index: 0, count: 1, partDigest: shortDigest }] }),
      );
      refusedWhenBuilt(() =>
        typed({ link: { reference: "document:1", servedDigest: shortDigest } }),
      );
      await theGatewayRefusesTheValue(record({ subject_digest: shortDigest }), "sha256 digest");
      await theGatewayRefusesTheValue(
        record({ parts_shown: [{ index: 0, count: 1, part_digest: shortDigest }] }),
        "sha256 digest",
      );
      await theGatewayRefusesTheValue(
        record({ link: { reference: "document:1", served_digest: shortDigest } }),
        "sha256 digest",
      );
      //    A digest of the right form that is not the held one is built, and
      //    the gateway reads it: its answer is the decision's refusal, not a
      //    value fault.
      const other = `sha256:${"0".repeat(64)}`;
      assert.notEqual(other, digest);
      let refused = await refusalOf(
        handle.decisionsPresent(
          decisionId,
          typed({
            subjectDigest: other,
            partsShown: [{ index: 0, count: 1, partDigest: other }],
          }),
        ),
      );
      assert.equal(isAValueFault(refused), false, describeRefusal(refused));
      assert.deepEqual(
        refused.data,
        { kind: "decision_refused", decision_refusal: { kind: "subject_changed" } },
        describeRefusal(refused),
      );

      // 2. The five texts are not empty.
      refusedWhenBuilt(() => typed({ audience: { kind: "approver", approverId: "" } }));
      refusedWhenBuilt(() => typed({ audience: { kind: "reviewer", reviewer: "" } }));
      refusedWhenBuilt(() => typed({ link: { reference: "", servedDigest: digest } }));
      refusedWhenBuilt(() => typed({ channelRef: "" }));
      refusedWhenBuilt(() => typed({ messageRef: "" }));
      await theGatewayRefusesTheValue(
        record({ audience: { kind: "approver", approver_id: "" } }),
        "approver id",
      );
      await theGatewayRefusesTheValue(
        record({ audience: { kind: "reviewer", reviewer: "" } }),
        "principal key",
      );
      await theGatewayRefusesTheValue(
        record({ link: { reference: "", served_digest: digest } }),
        "reference",
      );
      await theGatewayRefusesTheValue(record({ channel_ref: "" }), "reference");
      await theGatewayRefusesTheValue(record({ message_ref: "" }), "reference");
      //    One character is built, and the gateway takes it. The channel, the
      //    message and a link's reference of one character are recorded.
      const shortest = typed({
        channelRef: "c",
        messageRef: "m",
        partsShown: [],
        link: { reference: "r", servedDigest: digest },
      });
      let recorded = (await handle.decisionsPresent(decisionId, shortest)).decision as Wire;
      assert.deepEqual(recorded.presentations, [shortest.toDict()], JSON.stringify(recorded));
      //    A text of spaces only is not empty either. The gateway takes a
      //    space as a channel, a message and a link's reference, and records
      //    each as it was given: nothing is trimmed on the way.
      const spaces = typed({
        channelRef: " ",
        messageRef: "  ",
        partsShown: [],
        link: { reference: " ", servedDigest: digest },
      });
      recorded = (await handle.decisionsPresent(decisionId, spaces)).decision as Wire;
      assert.deepEqual(recorded.presentations, [spaces.toDict()], JSON.stringify(recorded));
      const kept = (recorded.presentations as Wire[])[0];
      assert.deepEqual([kept.channel_ref, kept.message_ref], [" ", "  "], JSON.stringify(kept));
      assert.equal((kept.link as Wire).reference, " ", JSON.stringify(kept));
      //    An approver id of one character passes the value check: the
      //    gateway's answer is that this decision has another audience.
      refused = await refusalOf(
        handle.decisionsPresent(
          decisionId,
          typed({ audience: { kind: "approver", approverId: "a" } }),
        ),
      );
      assert.equal(isAValueFault(refused), false, describeRefusal(refused));
      assert.deepEqual(
        refused.data,
        { kind: "decision_refused", decision_refusal: { kind: "wrong_audience" } },
        describeRefusal(refused),
      );
      //    An approver id and a reviewer are the two texts where the
      //    gateway's own rule goes further than "not empty": an approver id
      //    holds no whitespace, and a reviewer is a principal key. The typed
      //    form builds a space as an approver id, and a single character or
      //    a space as a reviewer; the gateway refuses each as a value fault,
      //    which names the rule the typed form leaves to it.
      refused = await refusalOf(
        handle.decisionsPresent(
          decisionId,
          typed({ audience: { kind: "approver", approverId: " " } }),
        ),
      );
      assert.ok(isAValueFault(refused), describeRefusal(refused));
      assert.equal(refused.message, `${VALUE_FAULT}approver id`, describeRefusal(refused));
      for (const text of ["r", " "]) {
        refused = await refusalOf(
          handle.decisionsPresent(
            decisionId,
            typed({ audience: { kind: "reviewer", reviewer: text } }),
          ),
        );
        assert.ok(isAValueFault(refused), describeRefusal(refused));
        assert.equal(refused.message, `${VALUE_FAULT}principal key`, describeRefusal(refused));
      }

      // 3. A part size is at least 1.
      refusedWhenBuilt(() => typed({ maxPartBytes: 0 }));
      await theGatewayRefusesTheValue(record({ max_part_bytes: 0 }), "part size");
      //    A part size of 1 is built and counted: the rendering read in parts
      //    of one byte and presented as read.
      const byByte = await handle.decisionsRendering(decisionId, { maxPartBytes: 1 });
      assert.equal(byByte.max_part_bytes, 1, JSON.stringify(byByte));
      assert.ok((byByte.parts as unknown[]).length > 1, JSON.stringify(byByte));
      const smallest = fromRendering(byByte, {
        audience: { kind: "approver", approverId: ASK_USER },
        channelRef: "chat:owners",
        messageRef: "message-4",
        atMs: Date.now(),
      });
      recorded = (await handle.decisionsPresent(decisionId, smallest)).decision as Wire;
      assert.deepEqual(recorded.presentations, [smallest.toDict()], JSON.stringify(recorded));
    });
  });
});
