/**
 * A question set pending before the gateway starts reaches an SDK host.
 *
 * A member's question set is a durable decision of kind
 * `ask_user.questions`. A gateway that starts over a state directory which
 * already holds one open tells its host of it with no list call
 * (`MetaRuntime.onDecisionNotice`); the host's first `decisionsList` returns
 * that one open set and writes its notice once more, and a later list
 * writes none.
 *
 * A second row follows the notice to its end as a host would: with the id
 * the notice names it reads the set (`MobHandle.gatingQuestions`; a set's
 * `pendingId` is the decision's id) and answers it
 * (`MobHandle.gatingAnswer`). Its first reply names a choice the first
 * question does not have: the gateway refuses it with the answer named
 * (`DecisionFieldInvalidError`), the set is still listed as it was, and the
 * corrected reply on the same `pendingId` is taken. The set then leaves the
 * open sets and its decision is no longer open. Its launch names a roster
 * (one long-term agent that is never sent anything): a gateway serves and
 * lists the questions of its agents only for a launch with a roster.
 *
 * A row between the two pins what a launch WITHOUT a roster does with that
 * same set, as the gateway is today: the notice still arrives, and it is
 * genuine (the decision is open in the store and `decisionsList` returns
 * it), but the set is not a readable question there:
 * `MobHandle.gatingQuestions` returns no set, and `MobHandle.gatingAnswer`
 * with the noticed id is refused as an id that is not pending (`RpcError`,
 * `-32602`, no typed refusal) and decides nothing.
 *
 * The pairing and its order
 * -------------------------
 *
 * No SDK call opens a question set, so these rows need a state directory
 * that was seeded before the gateway starts. Three steps, in this order:
 *
 * 1. The seed step, the ignored Rust test
 *    `seed_a_pending_question_set_for_an_sdk_row` of the Meta crate's
 *    `decision_notice_at_opening` test target, run by name. It holds one
 *    question set through another owner on the store, as the stock tool's
 *    host does, and writes a carrier file (the set's decision id, when it
 *    was seeded and after how many seconds it expires) BESIDE the directory,
 *    not in it: in the directory's parent, named as the directory with the
 *    suffix `.sdk-held-question-seed.json`. With the repository's cargo
 *    wrapper:
 *
 *        META_SDK_HELD_QUESTION_STATE=<a fresh directory> \
 *            cargo test -p meerkat-meta --test decision_notice_at_opening \
 *            -- --ignored --exact seed_a_pending_question_set_for_an_sdk_row
 *
 * 2. A gateway built from the same revision (`rpc_gateway`).
 *
 * 3. These rows, from `meta/sdk/typescript`, before the seeded set expires
 *    (the carrier file says when it was seeded and after how long it
 *    expires; the rows hold no number of their own for that):
 *
 *        META_RPC_GATEWAY_BIN=<path to that rpc_gateway> \
 *            META_SDK_HELD_QUESTION_STATE=<that directory> \
 *            npx tsx --test tests/held-question-at-opening-real-gateway.test.ts
 *
 * `scripts/run-sdk-held-question-rows.sh` (`make
 * test-sdk-held-question-rows`, from `meta`) does the three steps for both
 * SDKs, each on a seeded directory of its own under one temporary parent
 * that it removes, prints how many rows ran and how many were skipped, and
 * fails unless every row ran. Meta CI runs it in the `rust-integration`
 * shard that builds the seed step's test target. The SDK's ordinary suite
 * names no seeded directory and skips these rows with their reason; a seeded
 * directory named without a gateway is not a skip but a failure.
 *
 * The rows run in the order of this file, and the last one ends the set: a
 * seeded directory serves ONE run of this file. The last row leaves a
 * marker file beside the directory (the directory's name with the suffix
 * `.sdk-held-question-answered`), and every row refuses a directory that
 * has one. The Python SDK has the same rows
 * (`sdk/python/tests/test_held_question_at_opening_real_gateway.py`); they
 * need a seeded directory of their own.
 *
 * The directory is the fixture's own and disposable. These rows refuse a
 * path that is not absolute, a symbolic link or a path through one, any path
 * in the tree of `$HOME`, `$XDG_STATE_HOME` or `$XDG_CONFIG_HOME` (compared
 * in resolved form), a directory without its carrier file beside it, and an
 * expired seed. The gateway takes the directory as its persistent state,
 * which is intended: the decision store it must read lives there. It also
 * writes the rest of its own state there (its mob, sessions and logs).
 *
 * The gateway process gets an environment built from an allow list, not
 * this process's environment with names removed: `HOME` and the four XDG
 * homes are directories of the row, and `PATH`, the locale variables,
 * `TMPDIR` and the SDK transport's two stderr switches are passed on when
 * set (see `PASSED_ON`). Nothing else is inherited, so no provider key
 * reaches the gateway whatever its name. The names a row removes come back
 * when it ends.
 *
 * What these rows do not show
 * ---------------------------
 *
 * They run on the revision they are run on, not on a joined line. They show
 * nothing of a restart of a gateway, of how often a notice is delivered
 * across restarts, or of what a person is shown. The set was seeded before
 * the gateway started: a question that opens while the host is connected is
 * not shown here. The handler is registered once the runtime is built, so
 * the first notice reaches it from the notices the SDK keeps for a handler
 * that registers late. The second row answers as the embedding host (the
 * stdio decide trusts its host and records the `approverId` it names); it
 * does not show that the asking agent receives the answers, since the seeded
 * asker is no agent of the row's roster
 * (`question-opens-while-host-is-connected-real-gateway.test.ts` shows
 * that, for a question an agent of the launch asks). The rows record the calls of the
 * SDK's notice handler only, so a failed wait says that a notice was not
 * observed by the handler in time, not that the gateway wrote none.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  accessSync,
  constants,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, isAbsolute, join, sep } from "node:path";

import { DecisionFieldInvalidError, Meta, RpcError } from "../src/index.js";
import type { MetaRuntime, RosterProvider } from "../src/index.js";

const gatewayBin = (process.env.META_RPC_GATEWAY_BIN ?? "").trim();
const seededState = (process.env.META_SDK_HELD_QUESTION_STATE ?? "").trim();

const QUESTION_KIND = "ask_user.questions";
const SEED_STEP = "seed_a_pending_question_set_for_an_sdk_row";
const SEED_CARRIER_SUFFIX = ".sdk-held-question-seed.json";
// The marker the answering row leaves beside a seeded directory whose set it
// ended: such a directory holds no open set for another run.
const ANSWERED_MARKER_SUFFIX = ".sdk-held-question-answered";
// The approver the answering row names. The stdio decide trusts its host and
// records the name it gives; nobody is authenticated by it.
const ANSWERS_AS = "sdk-held-question-row";
// The one agent of the answering row's roster. It is not the seeded asker.
const ROSTER_AGENT = "held-question-row-agent";
// One question of the seeded set and one of its choices, as the seed step
// holds them: what the row without a roster names in the answer the gateway
// refuses.
const SEEDED_QUESTION = "q1";
const SEEDED_CHOICE = "a";
// A choice no question of the seeded set has: what the answering row names
// in the reply the gateway refuses for that one answer.
const NO_SUCH_CHOICE = "not-a-choice";

// How long a row waits for an observation it expects.
const WAIT_MS = 30_000;
// How long a row watches before it says that no further notice was observed.
const QUIET_MS = 500;

const NEEDS =
  "these rows need both META_RPC_GATEWAY_BIN (a built rpc_gateway) and " +
  "META_SDK_HELD_QUESTION_STATE (a directory seeded by the ignored Rust test " +
  `${SEED_STEP} of the Meta crate's decision_notice_at_opening target, ` +
  "run by name with --ignored)";

/** Whether `path` is a file this process may execute. */
function isExecutableFile(path: string): boolean {
  try {
    accessSync(path, constants.X_OK);
    return statSync(path).isFile();
  } catch {
    return false;
  }
}

/**
 * Why the rows are skipped, or `false` when they run. A row is skipped only
 * while NO seeded directory is named: with neither variable set, or with a
 * gateway and no seeded directory. A seeded directory that is named is a
 * request to run the rows, so nothing supplied with it is a reason to skip:
 * the row runs and fails for a gateway variable that is not set or names no
 * executable file (`theGatewayIsExecutable`), as it does for a seeded
 * directory that was supplied and is wrong. A set gateway variable that
 * names no executable file fails the row with no seeded directory too.
 */
function whySkipped(): string | false {
  if (seededState) return false;
  if (!gatewayBin) return `META_RPC_GATEWAY_BIN is not set: ${NEEDS}`;
  if (isExecutableFile(gatewayBin)) {
    return `META_SDK_HELD_QUESTION_STATE is not set: ${NEEDS}`;
  }
  return false;
}

const skip = whySkipped();

/**
 * Fail the row for a gateway that was not supplied with a seeded directory,
 * or that was supplied and is wrong.
 */
function theGatewayIsExecutable(): void {
  assert.ok(
    gatewayBin,
    "META_SDK_HELD_QUESTION_STATE names a seeded directory and " +
      `META_RPC_GATEWAY_BIN is not set: ${NEEDS}`,
  );
  assert.ok(
    isExecutableFile(gatewayBin),
    `META_RPC_GATEWAY_BIN names no executable file: ${gatewayBin}`,
  );
}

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
id = "held-question-at-opening-real-gateway-typescript"

[profiles.default]
model = "gpt-5.5"
`;

type Notice = Record<string, unknown>;

/** The carrier file of a seeded directory: beside it, never inside it. */
function carrierOf(state: string): string {
  return join(dirname(state), basename(state) + SEED_CARRIER_SUFFIX);
}

/** The marker of a seeded directory whose set was answered: beside it. */
function answeredMarkerOf(state: string): string {
  return join(dirname(state), basename(state) + ANSWERED_MARKER_SUFFIX);
}

function within(path: string, tree: string): boolean {
  return path === tree || path.startsWith(tree.endsWith(sep) ? tree : tree + sep);
}

/** The seeded directory, or a failure that says why it is not used. */
function seededDirectory(): string {
  const state = seededState;
  assert.ok(isAbsolute(state), `META_SDK_HELD_QUESTION_STATE is not an absolute path: ${state}`);
  assert.ok(existsSync(state), `the seeded directory does not exist: ${state}; run ${SEED_STEP} first`);
  const entry = lstatSync(state);
  assert.ok(!entry.isSymbolicLink(), `the seeded directory is a symbolic link: ${state}`);
  assert.ok(entry.isDirectory(), `the seeded path is not a directory: ${state}`);
  assert.equal(
    realpathSync(dirname(state)),
    dirname(state),
    `the path of the seeded directory holds a symbolic link or a relative part: ${state}`,
  );
  const resolved = realpathSync(state);
  for (const name of ["HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME"]) {
    const location = process.env[name];
    if (!location || !existsSync(location)) continue;
    const tree = realpathSync(location);
    assert.ok(
      !within(resolved, tree),
      `the seeded directory lies in the tree of ${name} (${tree}): ${state}`,
    );
  }
  const carrier = carrierOf(state);
  assert.ok(
    existsSync(carrier) && lstatSync(carrier).isFile(),
    `there is no carrier file ${carrier} beside ${state}: it was not seeded by ` +
      `${SEED_STEP} (run that step by name with --ignored on a fresh directory)`,
  );
  const marker = answeredMarkerOf(state);
  assert.ok(
    !existsSync(marker),
    `the question set of ${state} was answered by an earlier run of this file ` +
      `(${marker} says so): run ${SEED_STEP} again on a fresh directory`,
  );
  return state;
}

/**
 * The seeded decision id and a note of the seed's age. Fails, before
 * anything is started, when the seeded set has expired. The expiry is the
 * carrier's own; the rows hold no number for it.
 */
function seedOf(state: string): { seededId: string; note: string } {
  const carrier = JSON.parse(readFileSync(carrierOf(state), "utf-8")) as {
    decision_id: string;
    kind: string;
    seeded_at_ms: number;
    expires_after_seconds: number;
  };
  assert.equal(carrier.kind, QUESTION_KIND, JSON.stringify(carrier));
  const ageSeconds = (Date.now() - carrier.seeded_at_ms) / 1000;
  const note =
    `seeded ${Math.floor(ageSeconds / 60)} minutes ago; the question set expires ` +
    `${Math.floor(carrier.expires_after_seconds / 60)} minutes after its seed`;
  assert.ok(
    ageSeconds < carrier.expires_after_seconds,
    `the seed is too old to use: ${note}. Run ${SEED_STEP} again on a fresh directory`,
  );
  return { seededId: carrier.decision_id, note };
}

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/** Wait until the handler received `count` notices. */
async function observed(notices: Notice[], count: number, what: string, note: string): Promise<void> {
  const deadline = Date.now() + WAIT_MS;
  while (notices.length < count) {
    assert.ok(
      Date.now() < deadline,
      `${what}: not observed by the handler within ${WAIT_MS / 1000} s ` +
        `(the handler received ${notices.length} of ${count}; ${note})`,
    );
    await sleep(10);
  }
}

/** The answer of `call`, or a failure that names what was awaited. */
async function answered<T>(call: Promise<T>, what: string, note: string): Promise<T> {
  let timer: NodeJS.Timeout | undefined;
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(
      () => reject(new Error(`${what}: not received within ${WAIT_MS / 1000} s (${note})`)),
      WAIT_MS,
    );
  });
  try {
    return await Promise.race([call, late]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * A roster of one long-term agent: what makes the launch one whose gateway
 * serves and lists its agents' questions. The agent is not the seeded asker
 * and is never sent anything, so no model is asked.
 */
const ONE_AGENT_ROSTER: RosterProvider = {
  roster: async () => [
    {
      identity: ROSTER_AGENT,
      profile: "default",
      addressability: "addressable",
      displayName: null,
      labels: {},
      context: null,
      additionalInstructions: [],
      runtimeModeOverride: "turn_driven",
    },
  ],
};

/**
 * Run `row` against a gateway that takes the seeded directory as its state
 * and inherits the allow list only, for a launch with `roster` when one is
 * given. The notices its handler received are handed to the row as they
 * arrive.
 */
async function withGatewayOver(
  state: string,
  note: string,
  row: (runtime: MetaRuntime, notices: Notice[]) => Promise<void>,
  roster?: RosterProvider,
): Promise<void> {
  const own = mkdtempSync(join(tmpdir(), "meta-held-question-"));
  const before = { ...process.env };
  // The gateway process takes this process's environment when its transport
  // is built, which happens after this point. Make that environment the
  // allow list first; what is removed here comes back in the finally block.
  for (const name of Object.keys(process.env)) {
    if (!PASSED_ON.includes(name)) delete process.env[name];
  }
  for (const name of OWN_HOMES) {
    const home = join(own, name.toLowerCase());
    mkdirSync(home);
    process.env[name] = home;
  }
  let runtime: MetaRuntime | undefined;
  try {
    const notAllowed = Object.keys(process.env)
      .filter((name) => !PASSED_ON.includes(name) && !OWN_HOMES.includes(name))
      .sort();
    assert.deepEqual(notAllowed, [], `names outside the allow list would be inherited: ${notAllowed}`);

    const mobToml = join(own, "mob.toml");
    writeFileSync(mobToml, MOB_TOML);
    const builder = Meta.builder().gateway(gatewayBin).mob(mobToml).persistentState(state);
    if (roster) builder.rosterProvider(roster);
    runtime = await answered(
      builder.build(),
      "the gateway's start (build)",
      note,
    );
    const notices: Notice[] = [];
    runtime.onDecisionNotice((notice) => {
      notices.push(notice);
    });
    await row(runtime, notices);
  } finally {
    try {
      if (runtime) await runtime.shutdown();
    } finally {
      for (const name of Object.keys(process.env)) delete process.env[name];
      Object.assign(process.env, before);
      rmSync(own, { recursive: true, force: true });
    }
  }
}

describe("a question set pending before the gateway starts", { skip }, () => {
  it("is noticed to the host before any list", async () => {
    theGatewayIsExecutable();
    const state = seededDirectory();
    const { seededId, note } = seedOf(state);
    await withGatewayOver(state, note, async (runtime, notices) => {
      // The host has made no list call: the gateway tells of the open
      // question set on its own, once.
      await observed(notices, 1, "the notice of the seeded question set before any list", note);
      await sleep(QUIET_MS);
      assert.equal(
        notices.length,
        1,
        "more than one notice was observed by the handler before any list, " +
          `watched for ${QUIET_MS / 1000} s after the first: ${JSON.stringify(notices)}`,
      );
      const opening = notices[0];
      assert.equal(opening.decision_id, seededId, JSON.stringify(opening));
      assert.equal(opening.kind, QUESTION_KIND, JSON.stringify(opening));
      assert.equal(opening.event, "held", JSON.stringify(opening));
      assert.equal(opening.phase, "open", JSON.stringify(opening));
      assert.equal(opening.presentation ?? null, null, JSON.stringify(opening));

      // The host's first list returns exactly that one open question set
      // and writes its notice once more.
      const first = await answered(
        runtime.mobHandle().decisionsList(),
        "the first list's answer",
        note,
      );
      const listed = first.decisions as Record<string, unknown>[];
      assert.equal(listed.length, 1, `the first list returned ${listed.length} decisions`);
      assert.equal(listed[0].decision_id, seededId, JSON.stringify(listed[0]));
      assert.equal(listed[0].kind, QUESTION_KIND, JSON.stringify(listed[0]));
      assert.equal(listed[0].phase, "open", JSON.stringify(listed[0]));
      await observed(notices, 2, "the notice of the seeded question set at the first list", note);
      await sleep(QUIET_MS);
      assert.equal(
        notices.length,
        2,
        "more than one notice was observed by the handler at the first list, " +
          `watched for ${QUIET_MS / 1000} s after it: ${JSON.stringify(notices)}`,
      );
      const atList = notices[1];
      assert.equal(atList.decision_id, seededId, JSON.stringify(atList));
      assert.equal(atList.kind, QUESTION_KIND, JSON.stringify(atList));
      assert.equal(atList.event, "held", JSON.stringify(atList));

      // A later list writes none.
      await answered(runtime.mobHandle().decisionsList(), "the second list's answer", note);
      await sleep(QUIET_MS);
      assert.equal(
        notices.length,
        2,
        "a further notice was observed by the handler at the second list, " +
          `watched for ${QUIET_MS / 1000} s after its answer: ${JSON.stringify(notices)}`,
      );
    });
  });

  it("is not read and not answered on a launch without a roster", async () => {
    theGatewayIsExecutable();
    const state = seededDirectory();
    const { seededId, note } = seedOf(state);
    // A launch without a roster, as the first row's: its gateway serves no
    // questions, and still tells its host of the set its store holds.
    await withGatewayOver(state, note, async (runtime, notices) => {
      const handle = runtime.mobHandle();

      // The notice is genuine: it names an open decision of the store.
      await observed(notices, 1, "the notice of the seeded question set before any list", note);
      const noticed = notices[0];
      assert.equal(noticed.event, "held", JSON.stringify(noticed));
      assert.equal(noticed.kind, QUESTION_KIND, JSON.stringify(noticed));
      assert.equal(noticed.decision_id, seededId, JSON.stringify(noticed));

      // The questions read returns no set on this launch: the notice is not
      // a readable question here.
      const openSets = await answered(
        handle.gatingQuestions(),
        "the open question sets (gatingQuestions)",
        note,
      );
      assert.deepEqual(openSets, [], JSON.stringify(openSets));

      // A decide of the noticed id is not taken as the answer of a question
      // set: it is refused as an id that is not pending, with the code of
      // invalid params and no typed refusal of a decision. Nothing in the
      // refusal says that the id is a question set of the store.
      const refused: unknown = await answered(
        handle
          .gatingAnswer(seededId, {
            approverId: ANSWERS_AS,
            presentedDigest: String(noticed.rendering_ref),
            answers: [
              { questionId: SEEDED_QUESTION, answer: { kind: "choice", choiceId: SEEDED_CHOICE } },
            ],
          })
          .then(
            (result) => result,
            (error: unknown) => error,
          ),
        "the refusal of the answer (gatingAnswer)",
        note,
      );
      assert.ok(
        refused instanceof RpcError,
        `the answer was not refused with an RpcError: ${JSON.stringify(refused)}`,
      );
      assert.equal(refused.code, -32602, refused.message);
      assert.equal(refused.data ?? null, null, JSON.stringify(refused.data));

      // Nothing was decided: the decisions list still returns the set, open.
      const listed = await answered(
        handle.decisionsList(),
        "the list after the refusal (decisionsList)",
        note,
      );
      const rows = [
        ...((listed.decisions as Record<string, unknown>[] | undefined) ?? []),
        ...((listed.statuses as Record<string, unknown>[] | undefined) ?? []),
      ];
      const row = rows.find((one) => one.decision_id === seededId);
      assert.ok(row, `the list after the refusal does not name ${seededId}: ${JSON.stringify(listed)}`);
      assert.equal(row.phase, "open", JSON.stringify(row));
    });
  });

  it("is read and answered by the host with the id its notice names", async () => {
    theGatewayIsExecutable();
    const state = seededDirectory();
    const { seededId, note } = seedOf(state);
    await withGatewayOver(state, note, async (runtime, notices) => {
      const handle = runtime.mobHandle();

      // The notice is all the host has: the id of an open decision and its
      // kind, which says that an agent asked a person something.
      await observed(notices, 1, "the notice of the seeded question set before any list", note);
      const noticed = notices[0];
      assert.equal(noticed.event, "held", JSON.stringify(noticed));
      assert.equal(noticed.kind, QUESTION_KIND, JSON.stringify(noticed));
      assert.equal(noticed.decision_id, seededId, JSON.stringify(noticed));

      // With that id the host reads what was asked: the one open set whose
      // pending id is the decision's id.
      const openSets = await answered(
        handle.gatingQuestions(),
        "the open question sets (gatingQuestions)",
        note,
      );
      const named = openSets.filter((one) => one.pendingId === noticed.decision_id);
      assert.equal(
        named.length,
        1,
        `gatingQuestions returned ${named.length} sets with the noticed id ` +
          `${String(noticed.decision_id)}: ${JSON.stringify(openSets)}`,
      );
      const asked = named[0];
      assert.ok(asked.questions.length > 0, JSON.stringify(asked));
      assert.ok(
        asked.questions.every((question) => question.choices.length > 0),
        JSON.stringify(asked),
      );
      assert.equal(asked.subjectDigest, noticed.rendering_ref, JSON.stringify([asked, noticed]));

      // A reply at fault in one answer does not end the request: the gateway
      // names the answer, the set is listed as it was, and the same pending
      // id takes the corrected reply below.
      const first = asked.questions[0];
      assert.ok(
        first.choices.every((choice) => choice.id !== NO_SUCH_CHOICE),
        JSON.stringify(first),
      );
      const refused: unknown = await answered(
        handle
          .gatingAnswer(asked.pendingId, {
            approverId: ANSWERS_AS,
            presentedDigest: asked.subjectDigest,
            answers: [
              { questionId: first.id, answer: { kind: "choice", choiceId: NO_SUCH_CHOICE } },
            ],
          })
          .then(
            (taken) => taken,
            (error: unknown) => error,
          ),
        "the refusal of a reply at fault in one answer (gatingAnswer)",
        note,
      );
      assert.ok(
        refused instanceof DecisionFieldInvalidError,
        `the reply was not refused with a DecisionFieldInvalidError: ${JSON.stringify(refused)}`,
      );
      assert.equal(refused.code, -32602, refused.message);
      assert.deepEqual(
        [refused.field, refused.questionId, refused.reason],
        ["answer", first.id, "unknown_choice"],
        JSON.stringify(refused.data),
      );
      const afterRefusal = await answered(
        handle.gatingQuestions(),
        "the open question sets after the refusal",
        note,
      );
      assert.deepEqual(
        afterRefusal
          .filter((one) => one.pendingId === asked.pendingId)
          .map((one) => one.subjectDigest),
        [asked.subjectDigest],
        JSON.stringify(afterRefusal),
      );

      // The host answers every question with its first choice, as the set it
      // read offers them.
      const result = await answered(
        handle.gatingAnswer(asked.pendingId, {
          approverId: ANSWERS_AS,
          presentedDigest: asked.subjectDigest,
          answers: asked.questions.map((question) => ({
            questionId: question.id,
            answer: { kind: "choice" as const, choiceId: question.choices[0].id },
          })),
        }),
        "the answer's result (gatingAnswer)",
        note,
      );
      // The set is ended from here on: say so beside the directory before
      // anything else can fail.
      writeFileSync(
        answeredMarkerOf(state),
        JSON.stringify({ decision_id: seededId, outcome: result.outcome }),
      );
      assert.equal(result.pendingId, seededId, JSON.stringify(result));
      assert.equal(result.kind, "question_set", JSON.stringify(result));
      assert.equal(result.outcome, "answered", JSON.stringify(result));

      // The answered set is no longer among the open sets, and its decision
      // is no longer open.
      const stillOpen = await answered(
        handle.gatingQuestions(),
        "the open question sets after the answer",
        note,
      );
      assert.deepEqual(
        stillOpen.map((one) => one.pendingId),
        [],
        JSON.stringify(stillOpen),
      );
      const listed = await answered(
        handle.decisionsList(),
        "the list after the answer (decisionsList)",
        note,
      );
      const rows = [
        ...((listed.decisions as Record<string, unknown>[] | undefined) ?? []),
        ...((listed.statuses as Record<string, unknown>[] | undefined) ?? []),
      ];
      const row = rows.find((one) => one.decision_id === seededId);
      assert.ok(row, `the list after the answer does not name ${seededId}: ${JSON.stringify(listed)}`);
      assert.notEqual(row.phase, "open", JSON.stringify(row));

      // A list notices open decisions only: the ended set gets no further
      // notice.
      await sleep(QUIET_MS);
      assert.equal(
        notices.length,
        1,
        "a further notice was observed by the handler after the answer, " +
          `watched for ${QUIET_MS / 1000} s after the list: ${JSON.stringify(notices)}`,
      );
      // A launch with a roster: the gateway serves and lists its agents'
      // questions only then.
    }, ONE_AGENT_ROSTER);
  });
});
