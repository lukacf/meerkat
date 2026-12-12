/**
 * The work order calls against a real gateway.
 *
 * `work-orders.test.ts` pins each call over a scripted transport and no
 * gateway. These rows run the shipping path, TypeScript SDK -> rpc_gateway ->
 * Meta's doors -> Core's order service: the host declares an exchange and
 * reads it, offers work to a member, is refused once by Core's code, accepts
 * work a member offered it, and withdraws what it offered.
 *
 * Core refuses an offer to oneself, so the order the host ACCEPTS is offered
 * by another party: the mob's one member, through its own tool
 * (`workgraph_order_offer`). No provider key is used: the member's profile
 * runs on the self-hosted model route with no credential, against a local
 * chat-completions fake that answers a turn whose text carries
 * `OFFER-TO-HOST key=<k>` with one call of that tool, once for each key, and
 * every other request with fixed text.
 *
 * The first row needs a gateway that serves the order doors. The second row
 * reads `declaredInThisRun` and needs a gateway that answers
 * `declared_in_this_run` on the exchange read and on an apply's answer:
 * against a gateway from before the member the row fails at the member, and
 * says so.
 *
 * The third row is an order between TWO mobs of one gateway process, over
 * the gateway's own stores (a persistent state directory, WorkGraph on): the
 * operator's declaration of a pair is applied and read back; a member of the
 * offering mob offers across through its own tool; the accepting mob's
 * member sees the carried half by its own read, with only the fields the
 * pair discloses, and accepts through its own tool; the offering member's
 * read of its own order then says accepted, with nothing done in between;
 * and the two refusals that tell nothing are answered whole (a member the
 * pair does not entitle, and a member that is no party of the order). Every
 * member acts through its own WorkGraph order tools, on a message the host
 * sends it: the scripted model answers `TOOL-STEP step=<s> tool=<name>
 * args=<base64 JSON>` with one call of that tool with those arguments, once
 * for each step. The second mob is created with the SDK's `mobs.create`;
 * nothing is reached that a host and its members cannot reach.
 *
 * The fourth and fifth rows are two more lives of such an order, each on a
 * gateway and two mobs of its own. The fourth applies the SAME declaration a
 * second time once an offer is carried, and reads what the accepting member
 * then holds: the same one receiving half, by its id, version and state. The
 * fifth reads `carried` on the sending half before the accept (the
 * operator's read and the offering member's own), has the accepting member
 * accept, record evidence and close the order completed with a result, and
 * reads that result on the offering member's own half. They need a gateway
 * whose Core answers `carried` and takes a close's `result`.
 *
 * Two rows, which stand after the row of a colleague's offer and are not
 * counted in the paragraph below, are about one spelling of Core's own
 * designation: an agent key whose id is a name alone, with no
 * `mob/<mob id>/agent/` before it. Such a key names the member of the
 * handle's mob that the name names, as the member form does: the first row
 * offers to a member by it (a name that is no member id, and a name that is
 * one), and the member finds the order pending under its own key and
 * accepts it; the second offers to names no member holds and is answered
 * what the member form is answered. They need a gateway that reads such a
 * key at the order door: a gateway that hands it on as it was written
 * commits an order whose acceptor no member is.
 *
 * The last four rows are about a member whose name is no member id as
 * written. A gateway seats a member under its name where the name is a
 * member id: an ASCII letter or `_`, then letters, digits, `-` or `_`, and
 * not beginning with `mk--`. Any other name is seated under the id that
 * encodes it (`identity:lead-1` under `mk--identity_clead-1`, `2nd.shift`
 * under `mk--2nd_x2e_shift`), and the member's owner key holds that id. The
 * sixth row offers to two such members by their names, through
 * `workOrderMember`: each offer is admitted, the order's acceptor is the
 * member's key, and the member finds the order pending by its own read and
 * accepts it by its own tool; an offer by Core's own designation, with the
 * key written from the name, is stored under the same key. The seventh has
 * a colleague offer to such a member through its own tool, with the key
 * written from the name (`mob/<mob id>/agent/<member name>`). Both need a
 * gateway that makes an acceptor's key the member's own before the order is
 * pinned: a gateway that puts the name into the key as written refuses the
 * offers (`authority_not_live`). The eighth offers by the member id, which
 * names the same member on every gateway that serves the order doors, and
 * the ninth offers to names no member holds: each is refused with the one
 * value, the answers do not differ, and nothing is written.
 *
 * The tenth and eleventh rows are one life of a DECLARED acceptor, read
 * whole: an exchange declaration names the member, the host seats the member
 * under its name, and the same declaration is applied again. A declared
 * member takes no offer until an apply reaches its seat. The tenth row
 * writes the declaration with a name that is no member id; the eleventh
 * writes it with the member id, and its readings are the ones the tenth
 * must equal. The tenth needs a gateway that reads a declared name as it
 * reads a name in an offer: a gateway that reads the declared name as a
 * member id never finds the member seated, and the member takes offers that
 * no apply admitted. The twelfth and thirteenth rows are the same pair for a
 * member of a mob the gateway hosts beside its launch mob (the host creates
 * it with `mobs.create`), every call made through that mob's handle.
 *
 * Which gateway. The TypeScript SDK's rows read META_RPC_GATEWAY_BIN (the
 * Python SDK's rows read META_GATEWAY_BIN; neither SDK reads the other's
 * variable). The rows run when META_RPC_GATEWAY_BIN names a built
 * rpc_gateway. They are skipped only when the variable is not set, and the
 * printed reason says so; a variable that is set and names no executable
 * file fails the rows. These rows look for no gateway of the tree's own:
 * the Python rows do, when their variable is not set.
 *
 * The gateway process gets an environment built from an allow list, not this
 * process's environment with names removed. `HOME`, `USERPROFILE` and the
 * four XDG homes point inside the fixture. No ambient provider key is sent
 * to the gateway.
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
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { Meta, PersistentTransport, WorkOrderRefusedError, workOrderAssign } from "@rkat/meta-sdk";
import type { MetaRuntime, MobHandle, WorkOrderExchange, WorkOrderRead } from "@rkat/meta-sdk";

const namedGateway = process.env.META_RPC_GATEWAY_BIN;
const skip = namedGateway === undefined &&
  "META_RPC_GATEWAY_BIN is not set: the rows need it to name a built rpc_gateway";

/** Check and launch the same file, even if the override was a bare name. */
function selectedGatewayBin(): string {
  assert.ok(namedGateway !== undefined && namedGateway.trim().length > 0,
    "META_RPC_GATEWAY_BIN must name an executable rpc_gateway file");
  const path = realpathSync(namedGateway);
  assert.ok(statSync(path).isFile(), "META_RPC_GATEWAY_BIN must name a file");
  accessSync(path, constants.X_OK);
  return path;
}

const MODEL = "work-orders-row-fake";
const MEMBER = "liaison";
const PAIR = "desk-to-liaison";
const OFFER_TOOL = "workgraph_order_offer";
const TRIGGER = /OFFER-TO-HOST key=([a-z0-9-]+)/g;
const STEP = /TOOL-STEP step=([a-z0-9-]+) tool=([a-z_]+) args=([A-Za-z0-9+/=]+)/g;
// The host door's caller, as an owner of the mob's graph.
const THE_HOST = { kind: "local", key: { kind: "principal", id: "host" } };

// How long a row waits for the member's offer to reach the host.
const WAIT_MS = 90_000;

// The whole environment of the gateway process is an allow list: the names
// below, passed on from this process when set, and the homes the row sets.
const PASSED_ON = [
  "PATH",
  "LANG",
  "LC_ALL",
  "LC_CTYPE",
  "TMPDIR",
  "META_GATEWAY_STDERR",
  "META_GATEWAY_STDERR_FILE",
];
const OWN_HOMES = ["HOME", "USERPROFILE", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME"];

function mobToml(mobId: string): string {
  return `[mob]
id = "${mobId}"

[profiles.worker]
model = "${MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true

[profiles.worker.tools]
comms = true
workgraph = true
`;
}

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

/** A declaration with one row: the member is the acceptor of a pair. */
function declaration(mobId: string, revision = 1): string {
  return `[work_order_exchange]
revision = ${revision}

[[work_order_exchange.pair]]
id = "${PAIR}"
offerer_mob = "front-desk"
offerer_members = ["clerk"]
acceptor_mob = "${mobId}"
acceptor_member = "${MEMBER}"
`;
}

/**
 * A chat-completions endpoint that offers work to the host: a request whose
 * messages carry `OFFER-TO-HOST key=<k>` is answered with one call of
 * `workgraph_order_offer` (an assignment of a proposed item to the host,
 * under the key), once for each key, and every other request with fixed
 * text. It keeps the text of every request, so the result of the call is
 * there as the model was handed it, and whether the tool was among the tools
 * the model was offered.
 *
 * For the row between two mobs it also makes one tool call for a step: a
 * request whose messages carry `TOOL-STEP step=<s> tool=<name> args=<base64
 * JSON>` is answered with one call of that tool with those arguments, under
 * the call id `call-<s>`, once for each step. `results` keeps, for each
 * step, the content of the tool message that answered its call, as the
 * model was handed it. One model serves the members of every mob of the
 * gateway, so a step's name is the row's own and used once.
 */
class OfferingModel {
  readonly requests: string[] = [];
  readonly offered: boolean[] = [];
  readonly results = new Map<string, string>();
  private readonly sent = new Set<string>();
  private readonly server: Server;

  private constructor(server: Server) {
    this.server = server;
  }

  static async start(): Promise<OfferingModel> {
    const server = createServer();
    const model = new OfferingModel(server);
    server.on("request", (request, response) => {
      const parts: Buffer[] = [];
      request.on("data", (part: Buffer) => parts.push(part));
      request.on("end", () => {
        const body = JSON.parse(Buffer.concat(parts).toString("utf-8") || "{}") as {
          messages?: unknown;
          tools?: unknown;
          stream?: boolean;
        };
        const chunks = model.answer(body.messages ?? [], body.tools);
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
    await new Promise<void>((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", () => {
        server.off("error", reject);
        resolve();
      });
    });
    return model;
  }

  get baseUrl(): string {
    return `http://127.0.0.1:${(this.server.address() as AddressInfo).port}`;
  }

  private answer(messages: unknown, tools: unknown): Record<string, unknown>[] {
    const text = JSON.stringify(messages);
    this.requests.push(text);
    const names = Array.isArray(tools)
      ? tools.map((tool) => (tool as { function?: { name?: unknown } })?.function?.name)
      : [];
    this.offered.push(names.includes(OFFER_TOOL));
    for (const message of Array.isArray(messages) ? messages : []) {
      const one = message as { role?: unknown; tool_call_id?: unknown; content?: unknown };
      if (one === null || typeof one !== "object" || one.role !== "tool") continue;
      const call = typeof one.tool_call_id === "string" ? one.tool_call_id : "";
      if (!call.startsWith("call-") || this.results.has(call.slice(5))) continue;
      this.results.set(
        call.slice(5),
        typeof one.content === "string" ? one.content : JSON.stringify(one.content),
      );
    }
    const waiting = [...text.matchAll(STEP)].filter((match) => !this.sent.has(match[1]));
    const step = waiting[waiting.length - 1];
    const keys = [...text.matchAll(TRIGGER)].map((match) => match[1]);
    const key = keys[keys.length - 1];
    let delta: Record<string, unknown>;
    let finish: string;
    if (step !== undefined) {
      this.sent.add(step[1]);
      delta = {
        role: "assistant",
        tool_calls: [
          {
            index: 0,
            id: `call-${step[1]}`,
            type: "function",
            function: {
              name: step[2],
              arguments: Buffer.from(step[3], "base64").toString("utf-8"),
            },
          },
        ],
      };
      finish = "tool_calls";
    } else if (key !== undefined && !this.sent.has(key)) {
      this.sent.add(key);
      delta = {
        role: "assistant",
        tool_calls: [
          {
            index: 0,
            id: `call-${key}`,
            type: "function",
            function: {
              name: OFFER_TOOL,
              arguments: JSON.stringify({
                kind: "assign",
                acceptor: THE_HOST,
                subject: { proposed: { title: `Work the member hands the host (${key})` } },
                input_key: key,
              }),
            },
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

  /** The end of the last requests, for a failure's message. */
  tail(): string {
    return JSON.stringify(this.requests.slice(-3).map((text) => text.slice(-1500)));
  }

  async close(): Promise<void> {
    await new Promise<void>((resolve) => {
      this.server.close(() => resolve());
      this.server.closeAllConnections();
    });
  }
}

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/** The declared member `member` of an answer of the exchange calls. */
function memberRow(exchange: WorkOrderExchange, member: string) {
  const row = exchange.members.find((one) => one.member === member);
  assert.ok(row, `no declared member ${member} in ${JSON.stringify(exchange)}`);
  return row;
}

/** The orders still offered to the host, once there is one. */
async function offeredToTheHost(
  handle: MobHandle,
  fake: OfferingModel,
): Promise<readonly WorkOrderRead[]> {
  const deadline = Date.now() + WAIT_MS;
  for (;;) {
    const page = await handle.workgraphOrdersPending({ role: "acceptor" });
    if (page.orders.length > 0) return page.orders;
    assert.ok(
      Date.now() < deadline,
      "the member's offer did not reach the host: tool offered to the model " +
        `${JSON.stringify(fake.offered.slice(-3))}, last requests ${fake.tail()}`,
    );
    await sleep(200);
  }
}

type Json = Record<string, unknown>;

/**
 * Have the seated member `member` of the handle's mob call `tool` with
 * `args` through its own tools, on a message the host sends it, and return
 * the tool's answer as the member's model was handed it (text).
 */
async function theMemberCalls(
  handle: MobHandle,
  fake: OfferingModel,
  member: string,
  step: string,
  tool: string,
  args: Json,
): Promise<string> {
  const payload = Buffer.from(JSON.stringify(args), "utf-8").toString("base64");
  await handle.send(member, `TOOL-STEP step=${step} tool=${tool} args=${payload}`);
  const deadline = Date.now() + WAIT_MS;
  for (;;) {
    const shown = fake.results.get(step);
    if (shown !== undefined) return shown;
    assert.ok(
      Date.now() < deadline,
      `the step ${step} of ${member} was not answered: ${fake.tail()}`,
    );
    await sleep(100);
  }
}

/**
 * One pair between the two mobs: the liaison of the offering mob may offer to
 * the keeper of the accepting mob, and only an offer's title crosses.
 */
function twoMobDeclaration(offeringMob: string, acceptingMob: string): string {
  return `[work_order_exchange]
revision = 1

[[work_order_exchange.pair]]
id = "desk-to-vault"
offerer_mob = "${offeringMob}"
offerer_members = ["liaison"]
acceptor_mob = "${acceptingMob}"
acceptor_member = "keeper"
disclose = ["title"]
`;
}

/**
 * `shown`, the answer a member's tool was handed, is Core's refusal `code`
 * with exactly the typed `fields`: its keys, its code and its fields are
 * compared with literals. The message's wording is not: a row compares two
 * answers that must tell the same with each other, whole, so a change of
 * wording alone turns no row red.
 */
function isTheRefusal(shown: string, code: string, fields: Json = {}): void {
  const answer = JSON.parse(shown) as Json;
  assert.deepEqual(Object.keys(answer).sort(), ["data", "error", "message"], shown);
  assert.equal(answer.error, "execution_failed", shown);
  assert.deepEqual(answer.data, { refusal: { code, ...fields } }, shown);
  assert.equal(typeof answer.message === "string" && answer.message.length > 0, true, shown);
}

/**
 * Run `row` against a gateway of its own for the mob `mobId`, with the
 * gateway's environment made of the allow list and homes of the row.
 */
async function withAGateway(
  mobId: string,
  row: (handle: MobHandle, fake: OfferingModel, runtime: MetaRuntime) => Promise<void>,
): Promise<void> {
  const gatewayBin = selectedGatewayBin();
  const dir = mkdtempSync(join(tmpdir(), "meta-work-orders-"));
  let fake: OfferingModel | undefined;
  let runtime: MetaRuntime | undefined;
  try {
    const env: NodeJS.ProcessEnv = {};
    for (const name of PASSED_ON) {
      const value = process.env[name];
      if (value !== undefined) env[name] = value;
    }
    for (const name of OWN_HOMES) {
      const home = join(dir, name.toLowerCase());
      mkdirSync(home);
      env[name] = home;
    }
    fake = await OfferingModel.start();
    const mob = join(dir, "mob.toml");
    const config = join(dir, "config.toml");
    writeFileSync(mob, mobToml(mobId));
    writeFileSync(config, configToml(fake.baseUrl));
    runtime = await Meta.builder()
      .gateway(gatewayBin)
      .gatewayTransport(({ gatewayBin: binary, timeoutMs }) => {
        // The real transport snapshots process.env synchronously. Do not
        // replace it across a listen, build, row or shutdown await.
        const ambient = process.env;
        try {
          process.env = env;
          return new PersistentTransport(binary, { timeout: timeoutMs });
        } finally {
          process.env = ambient;
        }
      })
      .mob(mob)
      .meerkatConfig(config)
      .persistentState(join(dir, "state"))
      .workgraph(true)
      .build();
    await row(runtime.mobHandle(), fake, runtime);
  } finally {
    try {
      await runtime?.shutdown();
    } finally {
      try {
        await fake?.close();
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    }
  }
}

/**
 * Wait until the mob says of each of `members` that it owns no open run
 * (`meta/member_status`: `progress.runState` is `idle`).
 *
 * A member's tool step is seen as soon as its tool answered, and its turn
 * ends after that. The row reads the members' seats once no run of theirs
 * is open, so both reads are made of members at rest. Whether a run in
 * flight changes what those reads answer was not shown.
 */
async function noRunIsOpen(handle: MobHandle, ...members: string[]): Promise<void> {
  const deadline = Date.now() + WAIT_MS;
  for (const member of members) {
    for (;;) {
      const status = await handle.memberStatus(member);
      if (status.progress?.runState === "idle") break;
      assert.ok(
        Date.now() < deadline,
        `${member} still owns an open run: ${JSON.stringify(status)}`,
      );
      await sleep(100);
    }
  }
}

/**
 * Two mobs of the gateway (the launch's, and one the host creates) with the
 * pair between them applied once, and one offer of the offering mob's liaison
 * carried to the accepting mob's keeper. Answers the accepting mob's handle,
 * the declaration's text, the sending half's id, the receiving half as the
 * keeper's own read by id holds it, and the short row the keeper's pending
 * read answers for it.
 */
async function aPairAppliedAndAnOfferCarried(
  desk: MobHandle,
  fake: OfferingModel,
  runtime: MetaRuntime,
  deskMob: string,
  vaultMob: string,
  title: string,
): Promise<{ vault: MobHandle; text: string; sentId: string; received: Json; pendingRow: Json }> {
  const created = await runtime.mobs.create(mobToml(vaultMob));
  assert.deepEqual([created.mobId, created.default], [vaultMob, false]);
  const vault = runtime.mob(vaultMob);
  await desk.ensureMember("liaison", "worker");
  await vault.ensureMember("keeper", "worker");
  const text = twoMobDeclaration(deskMob, vaultMob);
  const applied = await desk.workgraphExchangesApply(text);
  assert.deepEqual([applied.outcome, applied.revision], ["applied", 1], JSON.stringify(applied));
  const offered = JSON.parse(
    await theMemberCalls(desk, fake, "liaison", "liaison-offers-across", "workgraph_order_offer", {
      kind: "assign",
      acceptor: { kind: "counterpart", exchange: "desk-to-vault", party_ref: "keeper" },
      subject: { proposed: { title } },
      input_key: "liaison-offers-across",
    }),
  ) as { outcome?: string; receipt: { order_id: string } };
  assert.equal(offered.outcome, "committed", JSON.stringify(offered));
  const sentId = offered.receipt.order_id;
  // The host carries the half by itself, so the member reads until it is
  // there. A pending read answers one short row per order.
  let shown = "";
  let rows: Json[] = [];
  for (let attempt = 0; attempt < 40 && rows.length === 0; attempt += 1) {
    if (attempt > 0) await sleep(500);
    shown = await theMemberCalls(
      vault,
      fake,
      "keeper",
      `keeper-reads-${attempt}`,
      "workgraph_order_pending",
      {},
    );
    rows = (JSON.parse(shown) as { rows: Json[] }).rows;
  }
  assert.equal(rows.length, 1, shown);
  const pendingRow = rows[0];
  assert.deepEqual([pendingRow.state, pendingRow.kind], ["offered", "assign"], shown);
  // The row names the order. The whole half is the member's read by id; it
  // states the other side's order, which a row does not.
  shown = await theMemberCalls(
    vault,
    fake,
    "keeper",
    "keeper-reads-the-carried-half",
    "workgraph_order_get",
    { order_id: pendingRow.id },
  );
  const received = (JSON.parse(shown) as { order: Json }).order;
  assert.deepEqual(
    [received.id, received.version, received.state, received.counterpart_order],
    [pendingRow.id, pendingRow.version, "offered", sentId],
    shown,
  );
  return { vault, text, sentId, received, pendingRow };
}

// Names the gateway seats under an id that encodes the name, and those ids:
// a name with a colon, and a name with a leading digit and a dot. A second
// name with a colon is a colleague's.
const NAMED = "identity:lead-1";
const NAMED_ID = "mk--identity_clead-1";
const NAMED_TOO = "2nd.shift";
const NAMED_TOO_ID = "mk--2nd_x2e_shift";
const COLLEAGUE = "team:alice";

/** The owner key of the member of `mobId` seated under `memberId`. */
function theKeyOf(mobId: string, memberId: string): Json {
  return { kind: "agent", id: `mob/${mobId}/agent/${memberId}` };
}

/**
 * Core's own designation of an owner of this graph, with an agent key whose
 * id is a name alone: no `mob/<mob id>/agent/` stands before it.
 */
function anAgentKeyThatHoldsTheNameAlone(name: string): Json {
  return { kind: "local", key: { kind: "agent", id: name } };
}

/**
 * The member named `member`, seated under `memberId`, finds the order
 * `orderId` pending by its own read, with its own key as the acceptor, and
 * accepts it by its own tool; the host's read of the order then says
 * accepted.
 */
async function theMemberFindsAndAccepts(
  handle: MobHandle,
  fake: OfferingModel,
  mobId: string,
  member: string,
  memberId: string,
  orderId: string,
  step: string,
): Promise<void> {
  let shown = await theMemberCalls(
    handle,
    fake,
    member,
    `${step}-reads-pending`,
    "workgraph_order_pending",
    { answer: "full" },
  );
  const orders = (JSON.parse(shown) as { orders?: Json[] }).orders ?? [];
  assert.equal(orders.length, 1, shown);
  const received = orders[0];
  assert.deepEqual(
    [received.id, received.state, received.standing],
    [orderId, "offered", "current"],
    shown,
  );
  assert.deepEqual((received.acceptor as Json).key, theKeyOf(mobId, memberId), shown);
  shown = await theMemberCalls(handle, fake, member, `${step}-accepts`, "workgraph_order_accept", {
    order_id: orderId,
    expected_version: received.version,
    input_key: `${step}-accepts`,
  });
  const accepted = JSON.parse(shown) as { outcome?: string; receipt?: { state?: string } };
  assert.equal(accepted.outcome, "committed", shown);
  assert.equal(accepted.receipt?.state, "accepted", shown);
  const held = await handle.workgraphOrdersGet(orderId);
  assert.deepEqual([held.state, held.knownState], ["accepted", true], JSON.stringify(held));
}

/**
 * A declaration with one row: the acceptor of the pair is `member` of this
 * mob, in the words the host wrote: a name, or a member id.
 */
function declarationNaming(mobId: string, member: string): string {
  return `[work_order_exchange]
revision = 1

[[work_order_exchange.pair]]
id = "${PAIR}"
offerer_mob = "front-desk"
offerer_members = ["clerk"]
acceptor_mob = "${mobId}"
acceptor_member = "${member}"
`;
}

// What a declared member reads and answers, whichever way the declaration
// names it: it takes no offer before an apply reaches its seat.
const A_DECLARED_MEMBER_IS_HELD: Json = {
  "apply 1": ["applied", false, "no_live_seat"],
  "read after the seat": [false, "no_apply_in_this_load"],
  "offer before the apply, by member id": "refused authority_not_live",
  "offer before the apply, by name": "refused authority_not_live",
  "orders written before the apply": 0,
  "apply 2": ["unchanged", true, null, true],
  "offer after the apply, by member id": "committed",
  "offer after the apply, by name": "committed",
  "orders under the member's key after the apply": 2,
};

/**
 * One life of a declared acceptor, as readings: the declaration names the
 * member `declaredAs`, the host seats the member under its name, and the
 * same declaration is applied a second time. Each reading is taken whatever
 * the one before it was, so a run that differs shows every cell.
 *
 * The member's row is looked up under the text the host declared it by, in
 * the mob `mobId`, whose handle `handle` is. An offer names the member by
 * its member id and by its name, from the host's door of that mob.
 */
async function whatADeclaredMemberReadsAndAnswers(
  handle: MobHandle,
  mobId: string,
  declaredAs: string,
): Promise<Json> {
  const text = declarationNaming(mobId, declaredAs);
  const readings: Json = {};
  const rowOf = (exchange: WorkOrderExchange) =>
    exchange.members.find((one) => one.member === declaredAs && one.mob === mobId);
  const offer = async (
    when: string,
    spelling: string,
    how: string,
  ): Promise<string | undefined> => {
    const reading = `offer ${when} the apply, ${how}`;
    try {
      const committed = await handle.workgraphOrdersOffer(
        `${when}-the-apply-${how.replaceAll(" ", "-")}`,
        workOrderAssign(spelling, "Check the figures"),
      );
      readings[reading] = committed.outcome;
      return committed.receipt?.orderId ?? undefined;
    } catch (error) {
      if (!(error instanceof WorkOrderRefusedError)) throw error;
      readings[reading] = `refused ${error.kind}`;
      return undefined;
    }
  };

  // The first apply: the member is not seated yet.
  const declared = await handle.workgraphExchangesApply(text);
  let row = rowOf(declared);
  readings["apply 1"] = [declared.outcome, row?.pinned ?? null, row?.reason ?? null];

  // The host seats the member under its name; no apply has reached the seat.
  await handle.ensureMember(NAMED, "worker");
  row = rowOf(await handle.workgraphExchangesGet());
  readings["read after the seat"] = [row?.pinned ?? null, row?.reason ?? null];
  await offer("before", NAMED_ID, "by member id");
  await offer("before", NAMED, "by name");
  readings["orders written before the apply"] = (await handle.workgraphOrdersList()).orders.length;

  // The same declaration again is an apply to the seat the member has now.
  const again = await handle.workgraphExchangesApply(text);
  row = rowOf(again);
  readings["apply 2"] = [
    again.outcome,
    row?.pinned ?? null,
    row?.reason ?? null,
    (row?.seat ?? null) !== null,
  ];
  const key = theKeyOf(mobId, NAMED_ID);
  let underTheKey = 0;
  for (const orderId of [
    await offer("after", NAMED_ID, "by member id"),
    await offer("after", NAMED, "by name"),
  ]) {
    if (orderId === undefined) continue;
    const stored = await handle.workgraphOrdersGet(orderId);
    const storedKey = stored.acceptor?.key as Json | undefined;
    if (storedKey?.kind === key.kind && storedKey?.id === key.id) underTheKey += 1;
  }
  readings["orders under the member's key after the apply"] = underTheKey;
  return readings;
}

/**
 * The handle of a mob the gateway hosts beside its launch mob: the host
 * creates it with the SDK's `mobs.create`.
 */
async function aHostedMob(runtime: MetaRuntime, mobId: string): Promise<MobHandle> {
  const created = await runtime.mobs.create(mobToml(mobId));
  assert.deepEqual([created.mobId, created.default], [mobId, false], JSON.stringify(created));
  return runtime.mob(mobId);
}

describe("the work order calls against a real gateway", { skip }, () => {
  it("the host declares, reads, offers, is refused by code and accepts", async () => {
    const mobId = "work-orders-real-typescript";
    await withAGateway(mobId, async (handle, fake) => {
      const text = declaration(mobId);

      // The host declares the exchange. The row names a member that is not
      // seated yet: the apply pins nothing.
      const declared = await handle.workgraphExchangesApply(text);
      assert.deepEqual(
        [declared.outcome, declared.knownOutcome, declared.revision],
        ["applied", true, 1],
        JSON.stringify(declared),
      );
      assert.deepEqual(
        declared.pairs.map((row) => row.id),
        [PAIR],
      );
      assert.equal(declared.pairs[0].inForce, true, JSON.stringify(declared));
      const beforeTheSeat = memberRow(declared, MEMBER);
      assert.deepEqual(
        [beforeTheSeat.pinned, beforeTheSeat.reason, beforeTheSeat.knownReason],
        [false, "no_live_seat", true],
        JSON.stringify(beforeTheSeat),
      );

      await handle.ensureMember(MEMBER, "worker");

      // The read shows the same table, and the member seated and reached by
      // no apply.
      const read = await handle.workgraphExchangesGet();
      assert.deepEqual([read.revision, read.outcome], [1, null], JSON.stringify(read));
      assert.deepEqual(
        read.pairs.map((row) => row.id),
        [PAIR],
      );
      const unmarked = memberRow(read, MEMBER);
      assert.deepEqual(
        [unmarked.pinned, unmarked.knownStanding, unmarked.knownReason],
        [false, true, true],
        JSON.stringify(unmarked),
      );

      // One refusal, by Core's code: the declared member takes no offer
      // until an apply reaches its seat. Nothing is written.
      const offer = workOrderAssign(MEMBER, "Review the release notes");
      await assert.rejects(handle.workgraphOrdersOffer("host-offers-1", offer), (error) => {
        assert.ok(error instanceof WorkOrderRefusedError, String(error));
        assert.deepEqual(
          [error.code, error.kind, error.knownKind],
          [-32061, "authority_not_live", true],
        );
        return true;
      });
      assert.equal((await handle.workgraphOrdersPending()).orders.length, 0);

      // The same declaration again is an apply to the seat the member has
      // now, and the refused key is a new attempt.
      const again = await handle.workgraphExchangesApply(text);
      assert.deepEqual([again.outcome, again.revision], ["unchanged", 1], JSON.stringify(again));
      const marked = memberRow(again, MEMBER);
      assert.equal(marked.pinned, true, JSON.stringify(marked));
      assert.ok(marked.seat, JSON.stringify(marked));
      const committed = await handle.workgraphOrdersOffer("host-offers-1", offer);
      assert.deepEqual(
        [committed.outcome, committed.knownOutcome],
        ["committed", true],
        JSON.stringify(committed),
      );
      const replayed = await handle.workgraphOrdersOffer("host-offers-1", offer);
      assert.equal(replayed.outcome, "replayed", JSON.stringify(replayed));
      assert.ok(committed.receipt?.orderId, JSON.stringify(committed));
      assert.equal(replayed.receipt?.orderId, committed.receipt.orderId);

      // The host reads what it offered: in its pending orders and by id.
      const mine = (await handle.workgraphOrdersPending()).orders;
      assert.equal(mine.length, 1, JSON.stringify(mine));
      const offered = mine[0];
      assert.equal(offered.id, committed.receipt.orderId);
      assert.deepEqual(
        [offered.kind, offered.state, offered.standing],
        ["assign", "offered", "current"],
      );
      assert.deepEqual(
        [offered.knownKind, offered.knownState, offered.knownStanding],
        [true, true, true],
      );
      assert.equal(typeof offered.version, "number", JSON.stringify(offered));
      const offeredVersion = offered.version as number;
      const byId = await handle.workgraphOrdersGet(offered.id);
      assert.deepEqual(
        [byId.id, byId.version, byId.state],
        [offered.id, offeredVersion, "offered"],
      );
      assert.deepEqual(
        (await handle.workgraphOrdersList()).orders.map((order) => order.id),
        [offered.id],
      );

      // The member offers work to the host through its own tool, and the
      // host accepts it: once under its key, and the same key again replays.
      await handle.send(MEMBER, "OFFER-TO-HOST key=liaison-offers-1");
      const handedOver = await offeredToTheHost(handle, fake);
      assert.equal(handedOver.length, 1, JSON.stringify(handedOver));
      const handed = handedOver[0];
      assert.deepEqual([handed.kind, handed.state], ["assign", "offered"], JSON.stringify(handed));
      assert.deepEqual(handed.acceptor?.key, THE_HOST.key, JSON.stringify(handed));
      assert.equal(typeof handed.version, "number", JSON.stringify(handed));
      const handedVersion = handed.version as number;
      const accepted = await handle.workgraphOrdersAccept(
        "host-accepts-1",
        handed.id,
        handedVersion,
      );
      assert.equal(accepted.outcome, "committed", JSON.stringify(accepted));
      const onceMore = await handle.workgraphOrdersAccept(
        "host-accepts-1",
        handed.id,
        handedVersion,
      );
      assert.equal(onceMore.outcome, "replayed", JSON.stringify(onceMore));
      const held = await handle.workgraphOrdersGet(handed.id);
      assert.deepEqual([held.state, held.knownState], ["accepted", true], JSON.stringify(held));
      assert.ok((held.version ?? 0) > handedVersion, JSON.stringify(held));
      assert.equal((await handle.workgraphOrdersPending({ role: "acceptor" })).orders.length, 0);

      // A second refusal by its code: the host is the offerer of its own
      // order, not the party it was offered to.
      await assert.rejects(
        handle.workgraphOrdersAccept("host-accepts-own", offered.id, offeredVersion),
        (error) => {
          assert.ok(error instanceof WorkOrderRefusedError, String(error));
          assert.deepEqual([error.kind, error.knownKind], ["not_intended_acceptor", true]);
          return true;
        },
      );

      // The offerer withdraws the order it offered.
      const withdrawn = await handle.workgraphOrdersWithdraw(
        "host-withdraws-1",
        offered.id,
        offeredVersion,
        { reason: "no longer needed" },
      );
      assert.equal(withdrawn.outcome, "committed", JSON.stringify(withdrawn));
      assert.equal((await handle.workgraphOrdersPending()).orders.length, 0);
      assert.equal((await handle.workgraphOrdersGet(offered.id)).state, "withdrawn");
    });
  });

  it("an apply and the read say that this run declared the table", async () => {
    const mobId = "work-orders-declared-typescript";
    await withAGateway(mobId, async (handle) => {
      // An apply that answered in this run says true, on its own answer and
      // on the read after it. A gateway that answers no such member reads
      // null here, which fails the row: it is from before the member.
      const applied = await handle.workgraphExchangesApply(declaration(mobId));
      assert.equal(applied.outcome, "applied", JSON.stringify(applied));
      assert.equal(
        applied.declaredInThisRun,
        true,
        "the apply's answer does not say that this run declared the table " +
          `(null: the gateway answers no such member): ${String(applied.declaredInThisRun)}`,
      );
      const read = await handle.workgraphExchangesGet();
      assert.equal(read.declaredInThisRun, true, JSON.stringify(read));
      assert.deepEqual(
        read.pairs.map((row) => row.id),
        [PAIR],
      );
      assert.equal(read.pairs[0].inForce, true, JSON.stringify(read));
    });
  });

  it("an order between two mobs of one gateway, and the refusals that tell nothing", async () => {
    const deskMob = "work-orders-two-mobs-desk-typescript";
    const vaultMob = "work-orders-two-mobs-vault-typescript";
    const pair = "desk-to-vault";
    const title = "Count what the vault holds";
    const description = "the-desks-own-description-7c1";
    const note = "the-desks-own-note-4e9";
    // An answer the accepting side gets about the carried half holds nothing
    // the pair withholds: neither the desk's description nor its note, and
    // no description and no terms at all.
    const withholds = (shown: string, what: string): void => {
      for (const withheld of [description, note, '"description"', '"terms"']) {
        assert.equal(shown.includes(withheld), false, `${what}: ${withheld} in ${shown}`);
      }
    };
    // The offering member's own order still holds what it wrote: the
    // withholding is on the carried half, and nothing was lost.
    const kept = (order: Json, when: string): void => {
      const shownAs = `${when}: ${JSON.stringify(order)}`;
      assert.deepEqual(order.subject, { proposed: { title, description } }, shownAs);
      assert.deepEqual(order.terms, { note }, shownAs);
    };
    await withAGateway(deskMob, async (desk, fake, runtime) => {
      // Two mobs of one gateway: the launch's, and one the host creates.
      const created = await runtime.mobs.create(mobToml(vaultMob));
      assert.deepEqual([created.mobId, created.default], [vaultMob, false]);
      const vault = runtime.mob(vaultMob);
      await desk.ensureMember("liaison", "worker");
      await desk.ensureMember("clerk", "worker");
      await vault.ensureMember("keeper", "worker");

      // 1. The operator's declaration of a pair between the two mobs is
      // applied, and read back through the other mob's handle: the exchange
      // is the host's own.
      const applied = await desk.workgraphExchangesApply(twoMobDeclaration(deskMob, vaultMob));
      assert.deepEqual([applied.outcome, applied.revision], ["applied", 1], JSON.stringify(applied));
      const read = await vault.workgraphExchangesGet();
      for (const answered of [applied, read]) {
        const shownAs = JSON.stringify(answered);
        assert.equal(answered.pairs.length, 1, shownAs);
        const row = answered.pairs[0];
        assert.deepEqual(
          [row.id, row.inForce, row.offererMob, row.acceptorMob, row.acceptorMember],
          [pair, true, deskMob, vaultMob, "keeper"],
          shownAs,
        );
        assert.deepEqual(row.offerers, { kind: "members", members: ["liaison"] }, shownAs);
        assert.deepEqual(row.disclose, ["title"], shownAs);
        assert.equal(answered.members.length, 1, shownAs);
        assert.equal(answered.offerers.length, 1, shownAs);
        const keeper = answered.members[0];
        const liaison = answered.offerers[0];
        assert.deepEqual(
          [keeper.mob, keeper.member, keeper.pinned, keeper.pairs],
          [vaultMob, "keeper", true, [pair]],
          shownAs,
        );
        assert.deepEqual(
          [liaison.mob, liaison.member, liaison.pinned, liaison.pairs],
          [deskMob, "liaison", true, [pair]],
          shownAs,
        );
      }
      assert.deepEqual([read.revision, read.outcome], [1, null], JSON.stringify(read));

      // 2. A member of the offering mob offers across through its own tool,
      // to the pair's counterpart.
      const across = { kind: "counterpart", exchange: pair, party_ref: "keeper" };
      const offered = JSON.parse(
        await theMemberCalls(desk, fake, "liaison", "liaison-offers-across", "workgraph_order_offer", {
          kind: "assign",
          acceptor: across,
          subject: { proposed: { title, description } },
          terms: { note },
          input_key: "liaison-offers-across",
        }),
      ) as { outcome?: string; receipt: { state?: string; order_id: string } };
      assert.equal(offered.outcome, "committed", JSON.stringify(offered));
      assert.equal(offered.receipt.state, "offered", JSON.stringify(offered));
      const sentId = offered.receipt.order_id;
      // The offering member's own read of its order holds the description
      // and the note it wrote.
      const afterTheOffer = (
        JSON.parse(
          await theMemberCalls(
            desk,
            fake,
            "liaison",
            "liaison-reads-after-the-offer",
            "workgraph_order_get",
            { order_id: sentId },
          ),
        ) as { order: Json }
      ).order;
      assert.equal(afterTheOffer.id, sentId, JSON.stringify(afterTheOffer));
      kept(afterTheOffer, "after the offer");

      // 3. The accepting mob's member sees the carried half by its own read,
      // with only the fields the pair discloses: the title, and neither the
      // description nor the terms. The host carries the half by itself, so
      // the member reads until it is there. The read asks for the whole
      // orders (`answer: "full"`): the default answer is one short row per
      // order, and this row judges what the whole document discloses.
      let shown = "";
      let orders: Json[] = [];
      for (let attempt = 0; attempt < 40 && orders.length === 0; attempt += 1) {
        if (attempt > 0) await sleep(500);
        shown = await theMemberCalls(
          vault,
          fake,
          "keeper",
          `keeper-reads-${attempt}`,
          "workgraph_order_pending",
          { answer: "full" },
        );
        orders = (JSON.parse(shown) as { orders: Json[] }).orders;
      }
      assert.equal(orders.length, 1, shown);
      const received = orders[0];
      assert.deepEqual(
        [received.kind, received.state, received.standing],
        ["assign", "offered", "current"],
        shown,
      );
      assert.deepEqual(received.subject, { proposed: { title } }, shown);
      assert.equal("terms" in received, false, shown);
      withholds(shown, "the accepting member's pending read");
      // What the half states beside the disclosed fields: the pair, the name
      // the offering mob holds the offerer under, and the other side's order.
      assert.deepEqual(
        received.offerer,
        { kind: "counterpart", exchange: pair, generation: 1, party_ref: "liaison" },
        shown,
      );
      assert.equal(received.counterpart_order, sentId, shown);
      assert.deepEqual(
        (received.acceptor as Json).key,
        { kind: "agent", id: `mob/${vaultMob}/agent/keeper` },
        shown,
      );
      const receivedId = received.id as string;
      assert.notEqual(receivedId, sentId);
      // Its read of the half by id is the same order, and withholds the same.
      shown = await theMemberCalls(
        vault,
        fake,
        "keeper",
        "keeper-reads-by-id",
        "workgraph_order_get",
        { order_id: receivedId },
      );
      assert.deepEqual(JSON.parse(shown), { order: received }, shown);
      withholds(shown, "the accepting member's read by id");

      // 5a. A member the pair does not entitle offers across: answered
      // `authority_not_live`, the whole answer, the same in every byte as an
      // offer under a pair that does not exist.
      const notEntitled = await theMemberCalls(
        desk,
        fake,
        "clerk",
        "clerk-offers-across",
        "workgraph_order_offer",
        {
          kind: "assign",
          acceptor: across,
          subject: { proposed: { title: "Not the clerk's to send" } },
          input_key: "clerk-offers-across",
        },
      );
      const noSuchPair = await theMemberCalls(
        desk,
        fake,
        "clerk",
        "clerk-offers-nowhere",
        "workgraph_order_offer",
        {
          kind: "assign",
          acceptor: { kind: "counterpart", exchange: "no-such-pair", party_ref: "keeper" },
          subject: { proposed: { title: "Not the clerk's to send" } },
          input_key: "clerk-offers-nowhere",
        },
      );
      isTheRefusal(notEntitled, "authority_not_live");
      assert.equal(notEntitled, noSuchPair);
      // The answer names no pair, no party and no mob.
      for (const named of [pair, "keeper", "liaison", deskMob, vaultMob]) {
        assert.equal(notEntitled.includes(named), false, `${named} in ${notEntitled}`);
      }

      // 5b. A member that is no party of the order reads it by id: answered
      // exactly what an order that does not exist is answered, with the id
      // it asked and nothing of the order or of the other mob. Both halves,
      // and an id no order has.
      const noOrderId = sentId.slice(0, -4) + (sentId.endsWith("0000") ? "ffff" : "0000");
      const answers = new Map<string, string>();
      for (const [name, orderId] of [
        ["sent", sentId],
        ["received", receivedId],
        ["none", noOrderId],
      ]) {
        const answer = await theMemberCalls(
          desk,
          fake,
          "clerk",
          `clerk-reads-${name}`,
          "workgraph_order_get",
          { order_id: orderId },
        );
        isTheRefusal(answer, "order_not_found", { order_id: orderId });
        answers.set(name, answer);
      }
      const ofNone = answers.get("none") as string;
      assert.equal(answers.get("sent"), ofNone.replaceAll(noOrderId, sentId));
      assert.equal(answers.get("received"), ofNone.replaceAll(noOrderId, receivedId));
      for (const answer of answers.values()) {
        for (const told of [vaultMob, deskMob, "keeper", "liaison", pair, title]) {
          assert.equal(answer.includes(told), false, `${told} in ${answer}`);
        }
      }

      // 4. The accepting member accepts through its own tool, and the
      // offering side's read of its own half says accepted, by itself:
      // nothing is done between the accept and the reads.
      shown = await theMemberCalls(
        vault,
        fake,
        "keeper",
        "keeper-accepts",
        "workgraph_order_accept",
        {
          order_id: receivedId,
          expected_version: received.version,
          input_key: "keeper-accepts",
        },
      );
      const accepted = JSON.parse(shown) as { outcome?: string; receipt: { state?: string } };
      assert.equal(accepted.outcome, "committed", shown);
      assert.equal(accepted.receipt.state, "accepted", shown);
      withholds(shown, "the accept's own answer");
      shown = await theMemberCalls(
        vault,
        fake,
        "keeper",
        "keeper-reads-after-the-accept",
        "workgraph_order_get",
        { order_id: receivedId },
      );
      assert.equal((JSON.parse(shown) as { order: Json }).order.state, "accepted", shown);
      withholds(shown, "the accepting member's read by id after the accept");
      let own: Json = {};
      for (let attempt = 0; attempt < 40; attempt += 1) {
        if (attempt > 0) await sleep(500);
        own = (
          JSON.parse(
            await theMemberCalls(
              desk,
              fake,
              "liaison",
              `liaison-reads-${attempt}`,
              "workgraph_order_get",
              { order_id: sentId },
            ),
          ) as { order: Json }
        ).order;
        if (own.state !== "offered") break;
      }
      assert.deepEqual([own.id, own.state], [sentId, "accepted"], JSON.stringify(own));
      assert.deepEqual(
        own.acceptor,
        { kind: "counterpart", exchange: pair, generation: 1, party_ref: "keeper" },
        JSON.stringify(own),
      );
      // The offerer's own half keeps what it wrote, after the accept too.
      kept(own, "after the accept");

      // The operator's read of each half by its id, naming its mob, through
      // the SDK: the same two orders, each in its own mob.
      const sending = await desk.workgraphOrdersGet(sentId);
      const receiving = await vault.workgraphOrdersGet(receivedId);
      assert.deepEqual(
        [sending.state, sending.kind, sending.counterpartOrder],
        ["accepted", "assign", null],
      );
      assert.deepEqual(
        [receiving.state, receiving.kind, receiving.counterpartOrder],
        ["accepted", "assign", sentId],
      );
      assert.deepEqual(sending.acceptor, own.acceptor);
      assert.deepEqual(receiving.offerer, received.offerer);

      // Nothing was written by the refused offers, on either side, by the
      // end of the row: each member's own list holds what it held. A list
      // answers one short row per order by default; a row names its order.
      const listOf = async (handle: MobHandle, member: string): Promise<string> =>
        theMemberCalls(handle, fake, member, `${member}-lists`, "workgraph_order_list", {});
      const idsIn = (listed: string): unknown[] =>
        (JSON.parse(listed) as { rows: Json[] }).rows.map((row) => row.id);
      assert.deepEqual(idsIn(await listOf(desk, "clerk")), []);
      assert.deepEqual(idsIn(await listOf(desk, "liaison")), [sentId]);
      shown = await listOf(vault, "keeper");
      assert.deepEqual(idsIn(shown), [receivedId]);
      // A short row holds neither a description nor terms, whatever the pair
      // discloses: of the withholding, this pins only that a row leaks
      // nothing.
      withholds(shown, "the accepting member's list of short rows");
      // The whole orders of the same list are what the pair's withholding is
      // judged on.
      shown = await theMemberCalls(
        vault,
        fake,
        "keeper",
        "keeper-lists-the-whole-orders",
        "workgraph_order_list",
        { answer: "full" },
      );
      withholds(shown, "the accepting member's whole list");
      assert.deepEqual(
        (JSON.parse(shown) as { orders: Json[] }).orders.map((order) => order.id),
        [receivedId],
        shown,
      );
    });
  });

  // A second apply, and the result read. Both rows need a gateway whose
  // Core answers `carried` on an order's read and takes a `result` on a
  // completed close.
  //
  // Where a red in them is a fact of the fixture before it is the product's.
  // Each of these is read from the source:
  // - The member adds its evidence at the item revision the host read. Any
  //   other write of the accepted item between that read and the add refuses
  //   the add, and the row asserts the add's receipt: one evidence on the item.
  // - The member rows of the second apply's answer equal those of the read
  //   before it only where both members, having run turns, are still read as
  //   seated in the same seats.
  // - That the accepting member is offered `workgraph_add_evidence` beside
  //   the order tools is read from the tool surface its profile turns on
  //   (`tools.workgraph`), not from a member's composed tool list.

  it("the same declaration applied again leaves the receiving half as it was", async () => {
    // A re-apply, through the real gateway. The second apply makes a pass of
    // its own before it answers, and the pass writes nothing twice: the
    // accepting member then holds the same one receiving half (its id, its
    // version, its state), and the apply's answer names nothing left not
    // carried.
    const deskMob = "work-orders-reapply-desk-typescript";
    const vaultMob = "work-orders-reapply-vault-typescript";
    const pair = "desk-to-vault";
    await withAGateway(deskMob, async (desk, fake, runtime) => {
      const { vault, text, sentId, received, pendingRow } = await aPairAppliedAndAnOfferCarried(
        desk,
        fake,
        runtime,
        deskMob,
        vaultMob,
        "Count what the vault holds",
      );
      const receivedId = received.id as string;

      // The same declaration again: the table is unchanged, both declared
      // members are pinned, and nothing is left not carried under the pair.
      // Both declared members have run turns. Neither owns an open run when
      // its seat is read, by the read before the apply or by the apply.
      await noRunIsOpen(desk, "liaison");
      await noRunIsOpen(vault, "keeper");
      const before = await desk.workgraphExchangesGet();
      const again = await desk.workgraphExchangesApply(text);
      const shownAs = JSON.stringify(again);
      assert.deepEqual([again.outcome, again.revision], ["unchanged", 1], shownAs);
      assert.equal(again.pairs.length, 1, shownAs);
      assert.deepEqual(
        [again.pairs[0].id, again.pairs[0].inForce, again.pairs[0].notCarried],
        [pair, true, []],
        shownAs,
      );
      // The answer's rows of the declared members: the one acceptor and the
      // one offerer the row names, each pinned in the seat it has, with no
      // reason. They are the rows of the read before the apply: the seats are
      // the same seats.
      assert.deepEqual(
        again.members.map((row) => [row.mob, row.member, row.pairs, row.standing, row.reason]),
        [[vaultMob, "keeper", [pair], "pinned", null]],
        shownAs,
      );
      assert.deepEqual(
        again.offerers.map((row) => [row.mob, row.member, row.pairs, row.standing, row.reason]),
        [[deskMob, "liaison", [pair], "pinned", null]],
        shownAs,
      );
      assert.equal(
        again.members[0].seat !== null && again.offerers[0].seat !== null,
        true,
        shownAs,
      );
      assert.deepEqual(
        [again.members, again.offerers],
        [before.members, before.offerers],
        `${JSON.stringify(before)} then ${shownAs}`,
      );

      // What the accepting member holds after the second apply: the same
      // receiving half and no other. Pending (the same one short row, with
      // the half's id, version and state), by id, and its whole list.
      let shown = await theMemberCalls(
        vault,
        fake,
        "keeper",
        "keeper-pending-after-the-second-apply",
        "workgraph_order_pending",
        {},
      );
      const rowsAfter = (JSON.parse(shown) as { rows: Json[] }).rows;
      assert.deepEqual(rowsAfter, [pendingRow], shown);
      assert.deepEqual(
        rowsAfter.map((row) => [row.id, row.version, row.state]),
        [[receivedId, received.version, "offered"]],
        shown,
      );
      shown = await theMemberCalls(
        vault,
        fake,
        "keeper",
        "keeper-reads-after-the-second-apply",
        "workgraph_order_get",
        { order_id: receivedId },
      );
      assert.deepEqual(JSON.parse(shown), { order: received }, shown);
      shown = await theMemberCalls(
        vault,
        fake,
        "keeper",
        "keeper-lists-after-the-second-apply",
        "workgraph_order_list",
        {},
      );
      assert.deepEqual(
        (JSON.parse(shown) as { rows: Json[] }).rows.map((row) => [
          row.id,
          row.version,
          row.state,
        ]),
        [[receivedId, received.version, "offered"]],
        shown,
      );

      // The operator's read of each half through the SDK: one order in each
      // mob, as before, and the sending half's offer read as carried: the
      // pass the apply made read the half with its receiving half.
      const receiving = await vault.workgraphOrdersGet(receivedId);
      assert.deepEqual(
        [receiving.id, receiving.version, receiving.state, receiving.counterpartOrder],
        [receivedId, received.version, "offered", sentId],
      );
      const sending = await desk.workgraphOrdersGet(sentId);
      assert.deepEqual(
        [sending.state, sending.carried, sending.knownCarried],
        ["offered", "carried", true],
        JSON.stringify(sending),
      );
      shown = await theMemberCalls(
        desk,
        fake,
        "liaison",
        "liaison-lists-after-the-second-apply",
        "workgraph_order_list",
        {},
      );
      assert.deepEqual(
        (JSON.parse(shown) as { rows: Json[] }).rows.map((row) => row.id),
        [sentId],
        shown,
      );
    });
  });

  it("the offerer reads the result the other side closed with", async () => {
    // The result of an order between two mobs, through the real gateway.
    // Before the accept, the operator's read of the sending half and the
    // offering member's own read say whether the other side has the offer
    // (`carried`); the accepting member's read of its half never holds that
    // member, and once the half is accepted nothing is asked. The accepting
    // member accepts, records evidence on the item the accept created, and
    // closes the order completed with a result. The offering member's own
    // read of its half then says closed with that result, by itself; of the
    // evidence only its kind and a digest crossed.
    const deskMob = "work-orders-result-desk-typescript";
    const vaultMob = "work-orders-result-vault-typescript";
    const result = "the-vault-holds-41-crates-b7e";
    const finding = "the-keepers-own-finding-9d2";
    await withAGateway(deskMob, async (desk, fake, runtime) => {
      const { vault, sentId, received } = await aPairAppliedAndAnOfferCarried(
        desk,
        fake,
        runtime,
        deskMob,
        vaultMob,
        "Count what the vault holds",
      );
      const receivedId = received.id as string;
      assert.equal("carried" in received, false, JSON.stringify(received));

      // Before the accept. The operator's read of the sending half holds
      // `carried` while the half is offered, always one of the listed values;
      // it says carried once a pass of the host read the half with its
      // receiving half. The offering member's own read says the same.
      let sending = await desk.workgraphOrdersGet(sentId);
      for (let attempt = 0; attempt < 40; attempt += 1) {
        assert.equal(sending.state, "offered", JSON.stringify(sending));
        assert.equal(
          sending.carried !== null && sending.knownCarried,
          true,
          JSON.stringify(sending),
        );
        if (sending.carried === "carried") break;
        await sleep(500);
        sending = await desk.workgraphOrdersGet(sentId);
      }
      assert.equal(sending.carried, "carried", JSON.stringify(sending));
      let own = (
        JSON.parse(
          await theMemberCalls(
            desk,
            fake,
            "liaison",
            "liaison-reads-before-the-accept",
            "workgraph_order_get",
            { order_id: sentId },
          ),
        ) as { order: Json }
      ).order;
      assert.deepEqual([own.state, own.carried], ["offered", "carried"], JSON.stringify(own));

      // The accepting member accepts through its own tool; the accept creates
      // the item it now holds.
      let shown = await theMemberCalls(
        vault,
        fake,
        "keeper",
        "keeper-accepts",
        "workgraph_order_accept",
        {
          order_id: receivedId,
          expected_version: received.version,
          input_key: "keeper-accepts",
        },
      );
      const accepted = JSON.parse(shown) as {
        outcome?: string;
        receipt: { state?: string; order_version: number; item: { item_id: string } };
      };
      assert.deepEqual(
        [accepted.outcome, accepted.receipt.state],
        ["committed", "accepted"],
        shown,
      );
      const itemId = accepted.receipt.item.item_id;
      const version = accepted.receipt.order_version;
      // Once the sending half reads accepted, nothing is asked about it.
      sending = await desk.workgraphOrdersGet(sentId);
      for (let attempt = 0; attempt < 40 && sending.state === "offered"; attempt += 1) {
        await sleep(500);
        sending = await desk.workgraphOrdersGet(sentId);
      }
      assert.deepEqual(
        [sending.state, sending.carried],
        ["accepted", null],
        JSON.stringify(sending),
      );

      // The accepting member records evidence on the item and closes the
      // order completed, with what it found said to the other side. The
      // item's revision is read by the host, through the accepting mob's
      // handle.
      const item = await vault.workgraphGet(itemId);
      shown = await theMemberCalls(
        vault,
        fake,
        "keeper",
        "keeper-adds-evidence",
        "workgraph_add_evidence",
        {
          id: itemId,
          expected_revision: item.revision,
          evidence: { kind: "finding", id: "keepers-count-1", summary: finding },
        },
      );
      // A member's own write answers a receipt: what the write changed.
      const evidenced = JSON.parse(shown) as { receipt: { changed: Json } };
      const changed = evidenced.receipt.changed;
      assert.deepEqual(
        [changed.kind, changed.evidence_id, changed.evidence_kind, changed.evidence_count],
        ["evidence_added", "keepers-count-1", "finding", 1],
        shown,
      );
      shown = await theMemberCalls(
        vault,
        fake,
        "keeper",
        "keeper-closes",
        "workgraph_order_close",
        {
          order_id: receivedId,
          expected_version: version,
          outcome: "completed",
          evidence_ids: ["keepers-count-1"],
          result,
          input_key: "keeper-closes",
        },
      );
      const closed = JSON.parse(shown) as { outcome?: string; receipt: { state?: string } };
      assert.deepEqual([closed.outcome, closed.receipt.state], ["committed", "closed"], shown);
      shown = await theMemberCalls(
        vault,
        fake,
        "keeper",
        "keeper-reads-after-the-close",
        "workgraph_order_get",
        { order_id: receivedId },
      );
      assert.deepEqual(
        (JSON.parse(shown) as { order: Json }).order.closure,
        { outcome: "completed", evidence: [{ kind: "item", evidence_id: "keepers-count-1" }], result },
        shown,
      );

      // The offering member's own read of its half says closed, with the
      // result, by itself: nothing is done between the close and the reads.
      for (let attempt = 0; attempt < 40; attempt += 1) {
        if (attempt > 0) await sleep(500);
        shown = await theMemberCalls(
          desk,
          fake,
          "liaison",
          `liaison-reads-${attempt}`,
          "workgraph_order_get",
          { order_id: sentId },
        );
        own = (JSON.parse(shown) as { order: Json }).order;
        if (own.state !== "accepted") break;
      }
      assert.deepEqual([own.id, own.state], [sentId, "closed"], shown);
      assert.equal("carried" in own, false, shown);
      const closure = own.closure as { outcome?: string; result?: string; evidence: Json[] };
      assert.deepEqual([closure.outcome, closure.result], ["completed", result], shown);
      // Of the evidence, its kind and a digest; never what it says, nor its id.
      assert.equal(closure.evidence.length, 1, shown);
      const digest = closure.evidence[0];
      assert.deepEqual(Object.keys(digest).sort(), ["digest", "evidence_kind", "kind"], shown);
      assert.deepEqual(
        [digest.kind, digest.evidence_kind],
        ["counterpart_digest", "finding"],
        shown,
      );
      assert.equal(
        typeof digest.digest === "string" && digest.digest.startsWith("sha256:"),
        true,
        shown,
      );
      for (const stays of [finding, "keepers-count-1"]) {
        assert.equal(shown.includes(stays), false, `${stays} in ${shown}`);
      }

      // The operator's read of each half through the SDK holds the same
      // result.
      sending = await desk.workgraphOrdersGet(sentId);
      const receiving = await vault.workgraphOrdersGet(receivedId);
      assert.deepEqual(
        [sending.state, sending.carried],
        ["closed", null],
        JSON.stringify(sending),
      );
      assert.equal(sending.closure?.result, result, JSON.stringify(sending));
      assert.deepEqual([receiving.state, receiving.counterpartOrder], ["closed", sentId]);
      assert.equal(receiving.closure?.result, result, JSON.stringify(receiving));
    });
  });

  it("a member whose name is no member id is offered work by its name", async () => {
    const mobId = "work-orders-named-typescript";
    await withAGateway(mobId, async (handle, fake) => {
      const named: [string, string, string][] = [
        [NAMED, NAMED_ID, "named"],
        [NAMED_TOO, NAMED_TOO_ID, "named-too"],
      ];
      for (const [member] of named) await handle.ensureMember(member, "worker");

      for (const [member, memberId, step] of named) {
        // The host offers by the member's name. A gateway that puts the name
        // into the key as written refuses the offer (`authority_not_live`),
        // and the row fails here.
        const committed = await handle.workgraphOrdersOffer(
          `host-offers-to-${step}`,
          workOrderAssign(member, "Check the figures"),
        );
        assert.deepEqual(
          [committed.outcome, committed.knownOutcome],
          ["committed", true],
          `${member}: ${JSON.stringify(committed)}`,
        );
        const orderId = committed.receipt?.orderId;
        assert.ok(orderId, JSON.stringify(committed));

        // The stored acceptor is the member's key: the id it is seated
        // under, not the name as written.
        const stored = await handle.workgraphOrdersGet(orderId);
        assert.deepEqual(
          [stored.kind, stored.state, stored.standing],
          ["assign", "offered", "current"],
          JSON.stringify(stored),
        );
        assert.deepEqual(
          stored.acceptor?.key,
          theKeyOf(mobId, memberId),
          `${member}: ${JSON.stringify(stored)}`,
        );
        assert.deepEqual(
          (await handle.workgraphOrdersPending()).orders.map((order) => order.id),
          [orderId],
        );

        // The member finds it and accepts it, by its own tools.
        await theMemberFindsAndAccepts(handle, fake, mobId, member, memberId, orderId, step);
        assert.equal((await handle.workgraphOrdersPending()).orders.length, 0);
      }

      // The door's other form of an acceptor, Core's own designation of an
      // owner of this graph, with the member's key written from its name:
      // the same member, and the stored key is the member's.
      const byKey = await handle.workgraphOrdersOffer(
        "host-offers-by-the-key-of-the-name",
        workOrderAssign({ kind: "local", key: theKeyOf(mobId, NAMED) }, "Check the totals"),
      );
      assert.deepEqual(
        [byKey.outcome, byKey.knownOutcome],
        ["committed", true],
        JSON.stringify(byKey),
      );
      const secondId = byKey.receipt?.orderId;
      assert.ok(secondId, JSON.stringify(byKey));
      const second = await handle.workgraphOrdersGet(secondId);
      assert.deepEqual(second.acceptor?.key, theKeyOf(mobId, NAMED_ID), JSON.stringify(second));
    });
  });

  it("a colleague offers work to a member by the key of its name", async () => {
    const mobId = "work-orders-colleague-typescript";
    await withAGateway(mobId, async (handle, fake) => {
      await handle.ensureMember(NAMED, "worker");
      await handle.ensureMember(COLLEAGUE, "worker");

      // The colleague, whose own name is no member id either, offers
      // through its own tool, with the key written from the name:
      // `mob/<mob id>/agent/<member name>`. A gateway that hands the key to
      // the order service as the member wrote it answers the member
      // `authority_not_live`, and the row fails here.
      const shown = await theMemberCalls(
        handle,
        fake,
        COLLEAGUE,
        "colleague-offers-by-name",
        "workgraph_order_offer",
        {
          kind: "assign",
          acceptor: { kind: "local", key: theKeyOf(mobId, NAMED) },
          subject: { proposed: { title: "Count the stock" } },
          input_key: "colleague-offers-by-name",
        },
      );
      const offered = JSON.parse(shown) as {
        outcome?: string;
        receipt?: { state?: string; order_id?: string };
      };
      assert.equal(offered.outcome, "committed", shown);
      assert.equal(offered.receipt?.state, "offered", shown);
      const orderId = offered.receipt?.order_id;
      assert.ok(orderId, shown);

      // The stored acceptor is the colleague's key.
      const stored = await handle.workgraphOrdersGet(orderId);
      assert.deepEqual([stored.kind, stored.state], ["assign", "offered"], JSON.stringify(stored));
      assert.deepEqual(stored.acceptor?.key, theKeyOf(mobId, NAMED_ID), JSON.stringify(stored));

      // The colleague finds it and accepts it, by its own tools.
      await theMemberFindsAndAccepts(
        handle,
        fake,
        mobId,
        NAMED,
        NAMED_ID,
        orderId,
        "offered-by-a-colleague",
      );
    });
  });

  it("an offer by an agent key that holds a name alone reaches the member", async () => {
    // Core's own designation with an agent key whose id is a name alone
    // names the member of the handle's mob that the name names: for a name
    // that is no member id and for a name that is one. A gateway that hands
    // such a key on as it was written commits an order no member can find:
    // its acceptor is the key as written, with no seat.
    const mobId = "work-orders-bare-key-typescript";
    await withAGateway(mobId, async (handle, fake) => {
      const members: [string, string, string][] = [
        [NAMED, NAMED_ID, "name"],
        ["clerk", "clerk", "member-id"],
      ];
      for (const [member] of members) await handle.ensureMember(member, "worker");

      const readings: Json = {};
      const wanted: Json = {};
      const orderIds = new Map<string, string>();
      for (const [member, memberId, step] of members) {
        const committed = await handle.workgraphOrdersOffer(
          `host-offers-by-a-bare-key-${step}`,
          workOrderAssign(anAgentKeyThatHoldsTheNameAlone(member), "Check the figures"),
        );
        const orderId = committed.receipt?.orderId;
        assert.ok(orderId, JSON.stringify(committed));
        orderIds.set(member, orderId);
        const stored = await handle.workgraphOrdersGet(orderId);
        const acceptor = (stored.acceptor ?? {}) as Json;
        const shown = await theMemberCalls(
          handle,
          fake,
          member,
          `bare-key-${step}-looks`,
          "workgraph_order_pending",
          { answer: "full" },
        );
        const pending = (JSON.parse(shown) as { orders?: Json[] }).orders ?? [];
        readings[member] = {
          outcome: committed.outcome,
          "acceptor key": acceptor.key ?? null,
          "acceptor has a seat": (acceptor.seat ?? null) !== null,
          "the member finds the order pending":
            pending.length === 1 && pending[0].id === orderId,
        };
        wanted[member] = {
          outcome: "committed",
          "acceptor key": theKeyOf(mobId, memberId),
          "acceptor has a seat": true,
          "the member finds the order pending": true,
        };
      }
      assert.deepEqual(readings, wanted, JSON.stringify(readings));

      // Each member accepts its order by its own tool.
      for (const [member, memberId, step] of members) {
        await theMemberFindsAndAccepts(
          handle,
          fake,
          mobId,
          member,
          memberId,
          orderIds.get(member) as string,
          `bare-key-${step}`,
        );
      }
    });
  });

  it("an offer by an agent key that holds a name nobody holds is refused as the member form is", async () => {
    // Where no member of the handle's mob holds the name, such a key is
    // answered what the member form is answered for that name: the one
    // refusal about an acceptor, the same in every field, and nothing is
    // written. A gateway that hands the key on as it was written commits
    // the offer.
    const mobId = "work-orders-bare-nobody-typescript";
    await withAGateway(mobId, async (handle) => {
      // The mob seats a member: the answers below are about the names.
      await handle.ensureMember(NAMED, "worker");
      const answered = async (operationKey: string, acceptor: string | Json): Promise<unknown[]> => {
        try {
          const committed = await handle.workgraphOrdersOffer(
            operationKey,
            workOrderAssign(acceptor, "Nobody's work"),
          );
          return [committed.outcome];
        } catch (error) {
          if (!(error instanceof WorkOrderRefusedError)) throw error;
          return ["refused", error.code, error.kind, error.details, error.message];
        }
      };

      const readings: Json = {};
      const wanted: Json = {};
      for (const [attempt, nobody] of ["ghost", "identity:nobody"].entries()) {
        const byTheMemberForm = await answered(`host-offers-to-nobody-${attempt}-member`, nobody);
        assert.deepEqual(
          byTheMemberForm.slice(0, 3),
          ["refused", -32061, "authority_not_live"],
          `${nobody}: ${JSON.stringify(byTheMemberForm)}`,
        );
        readings[nobody] = await answered(
          `host-offers-to-nobody-${attempt}-bare-key`,
          anAgentKeyThatHoldsTheNameAlone(nobody),
        );
        wanted[nobody] = byTheMemberForm;
      }
      readings["orders written"] = (await handle.workgraphOrdersList()).orders.length;
      wanted["orders written"] = 0;
      assert.deepEqual(readings, wanted, JSON.stringify(readings));
    });
  });

  it("a member offered work by its member id is the member its name names", async () => {
    const mobId = "work-orders-member-id-typescript";
    await withAGateway(mobId, async (handle, fake) => {
      await handle.ensureMember(NAMED, "worker");

      // The id a member is seated under names it as well, and the order's
      // acceptor is the same key as an offer by the name gets.
      const committed = await handle.workgraphOrdersOffer(
        "host-offers-by-member-id",
        workOrderAssign(NAMED_ID, "Check the figures"),
      );
      assert.deepEqual(
        [committed.outcome, committed.knownOutcome],
        ["committed", true],
        JSON.stringify(committed),
      );
      const orderId = committed.receipt?.orderId;
      assert.ok(orderId, JSON.stringify(committed));
      const stored = await handle.workgraphOrdersGet(orderId);
      assert.deepEqual(stored.acceptor?.key, theKeyOf(mobId, NAMED_ID), JSON.stringify(stored));

      await theMemberFindsAndAccepts(handle, fake, mobId, NAMED, NAMED_ID, orderId, "offered-by-id");
    });
  });

  it("an offer to a name no member holds is refused and writes nothing", async () => {
    const mobId = "work-orders-nobody-typescript";
    await withAGateway(mobId, async (handle) => {
      // The mob seats a member: the refusals below are about the names. A
      // member id as written, a name that would be seated under an encoded
      // id, and such an id.
      await handle.ensureMember(NAMED, "worker");
      const nobodies = ["ghost", "identity:nobody", "mk--identity_cnobody"];
      const told: string[] = [];
      for (const [attempt, nobody] of nobodies.entries()) {
        await assert.rejects(
          handle.workgraphOrdersOffer(
            `host-offers-to-nobody-${attempt}`,
            workOrderAssign(nobody, "Nobody's work"),
          ),
          (error) => {
            assert.ok(error instanceof WorkOrderRefusedError, `${nobody}: ${String(error)}`);
            assert.deepEqual(
              [error.code, error.kind, error.knownKind],
              [-32061, "authority_not_live", true],
              nobody,
            );
            told.push(JSON.stringify([error.details, error.message]));
            return true;
          },
        );
      }
      // None of the answers tells which of the three the name was.
      assert.deepEqual(told, [told[0], told[0], told[0]]);
      assert.equal((await handle.workgraphOrdersPending()).orders.length, 0);
      assert.equal((await handle.workgraphOrdersList()).orders.length, 0);
    });
  });

  it("a declaration by a member's name holds the member until an apply reaches its seat", async () => {
    // A declaration that names its acceptor by a name that is no member id
    // holds that member as one written with the member id does. On a gateway
    // that reads the declared name as a member id, the row never leaves
    // `no_live_seat` and the member takes offers that no apply admitted.
    const mobId = "work-orders-by-name-typescript";
    await withAGateway(mobId, async (handle) => {
      const readings = await whatADeclaredMemberReadsAndAnswers(handle, mobId, NAMED);
      assert.deepEqual(readings, A_DECLARED_MEMBER_IS_HELD, JSON.stringify(readings));
    });
  });

  it("a declaration by the member id holds the member until an apply reaches its seat", async () => {
    // The same life with the declaration written with the member id: the
    // readings a declaration by the name must equal.
    const mobId = "work-orders-by-id-typescript";
    await withAGateway(mobId, async (handle) => {
      const readings = await whatADeclaredMemberReadsAndAnswers(handle, mobId, NAMED_ID);
      assert.deepEqual(readings, A_DECLARED_MEMBER_IS_HELD, JSON.stringify(readings));
    });
  });

  it("a declaration by a member's name holds a member of a hosted mob", async () => {
    // The same life for a member of a mob the gateway hosts beside its
    // launch mob, the declaration written with the member's name: the
    // readings are those of the launch mob's member. Every call is made
    // through the hosted mob's handle.
    const hostedMob = "work-orders-by-name-hosted-typescript";
    await withAGateway("work-orders-by-name-launch-typescript", async (_launch, _fake, runtime) => {
      const hosted = await aHostedMob(runtime, hostedMob);
      const readings = await whatADeclaredMemberReadsAndAnswers(hosted, hostedMob, NAMED);
      assert.deepEqual(readings, A_DECLARED_MEMBER_IS_HELD, JSON.stringify(readings));
    });
  });

  it("a declaration by the member id holds a member of a hosted mob", async () => {
    // The hosted mob's member with the declaration written with the member
    // id: the readings a declaration by the name must equal there.
    const hostedMob = "work-orders-by-id-hosted-typescript";
    await withAGateway("work-orders-by-id-launch-typescript", async (_launch, _fake, runtime) => {
      const hosted = await aHostedMob(runtime, hostedMob);
      const readings = await whatADeclaredMemberReadsAndAnswers(hosted, hostedMob, NAMED_ID);
      assert.deepEqual(readings, A_DECLARED_MEMBER_IS_HELD, JSON.stringify(readings));
    });
  });
});
