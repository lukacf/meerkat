/**
 * The SDK's record reader gives a reader outside an audience none of its
 * events.
 *
 * `listWorkGraphEventRecords` reads the `workgraph/events` method of a
 * running `rkat-rpc`. That method reads with the runtime's own service value,
 * which the host put in no audience. The row starts the built `rkat-rpc` over
 * a state root of its own and reads through the SDK; the items are written
 * through the library by a fixture binary (a host value over the same store),
 * because no command, tool or wire method sets an audience.
 *
 * Both binaries are the caller's, built from this tree and named exactly:
 * `MEERKAT_WORKGRAPH_AUDIENCE_RPC` (`rkat-rpc`) and
 * `MEERKAT_WORKGRAPH_AUDIENCE_SCENE` (`workgraph_audience_scene` of the
 * surface build fixtures). The names are this row's own: `MEERKAT_BIN_PATH`
 * is read by the client under test wherever a row gives it no binary, so a
 * lane that names it for the whole suite changes what those rows start.
 * Without the two names the row is skipped with its reason; with
 * `MEERKAT_REQUIRE_WORKGRAPH_AUDIENCE_ROWS=1` it fails instead.
 */

import { it } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { accessSync, constants, existsSync, mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";

import { MeerkatClient } from "../dist/index.js";

const REALM = "team";
// How many more events the row puts on the confidential item between the
// reader's two reads, and between the reader's two events.
const MORE_CONFIDENTIAL_EVENTS = 9;

const RPC = "MEERKAT_WORKGRAPH_AUDIENCE_RPC";
const SCENE = "MEERKAT_WORKGRAPH_AUDIENCE_SCENE";
const REQUIRE = "MEERKAT_REQUIRE_WORKGRAPH_AUDIENCE_ROWS";

const named = Object.fromEntries(
  [RPC, SCENE].map((name) => [name, process.env[name]?.trim() ?? ""]),
);
const missing = Object.keys(named).filter((name) => !named[name]);
const notRun =
  missing.length === 0
    ? false
    : `NOT RUN, so this row covers nothing here: it needs rkat-rpc and the scene fixture built from this tree, named by ${missing.join(" and ")}`;
const required = process.env[REQUIRE]?.trim() === "1";

const seqs = (page) => page.events.map((event) => event.seq);
/** Every member of the page the reader was given, as one text. */
const told = (page) => JSON.stringify(page);

it(
  "the record reader gives a reader outside an audience none of its events",
  { skip: notRun && !required ? notRun : false },
  async () => {
    assert.equal(notRun, false, String(notRun));
    for (const name of [RPC, SCENE]) {
      accessSync(named[name], constants.X_OK);
    }
    const temp = mkdtempSync(path.join(os.tmpdir(), "workgraph-audience-row-"));
    const stateRoot = path.join(temp, "realms");
    const storePath = path.join(stateRoot, REALM, "workgraph.sqlite3");
    const scene = (step, ...more) =>
      JSON.parse(
        execFileSync(named[SCENE], [step, storePath, REALM, ...more], { encoding: "utf8" }),
      );

    const client = new MeerkatClient(named[RPC]);
    let own;
    let later;
    try {
      await client.connect({
        realmId: REALM,
        stateRoot,
        contextRoot: path.join(temp, "project"),
        userConfigRoot: path.join(temp, "user"),
      });
      const read = (filter = {}) => client.listWorkGraphEventRecords(filter);

      // The server's first read makes the realm and its WorkGraph store.
      const empty = await read();
      assert.deepEqual(empty.events, [], told(empty));
      assert.ok(existsSync(storePath), `the realm's WorkGraph store is not at ${storePath}`);

      // The host's own value over the same store writes the items.
      const written = scene("seed");
      const publicId = written.public_id;
      const confidentialId = written.confidential_id;

      // One confidential event, then ten: the same page.
      const withOne = await read();
      scene("more-confidential", confidentialId, String(MORE_CONFIDENTIAL_EVENTS));
      const withTen = await read();
      assert.equal(told(withOne), told(withTen));

      // None of the item's events, and nothing of the item in any member.
      own = seqs(withTen);
      assert.equal(own.length, 1, told(withTen));
      assert.equal(withTen.events[0].item_id, publicId, told(withTen));
      const answer = told(withTen);
      for (const hidden of [
        confidentialId,
        written.confidential_title,
        written.confidential_label,
        written.audience,
      ]) {
        assert.ok(!answer.includes(hidden), `the page holds ${JSON.stringify(hidden)}: ${answer}`);
      }
      // Count, cut and mark are of what the reader is given.
      assert.equal(withTen.truncated, false, answer);
      assert.equal(withTen.next_after_seq, undefined, answer);
      assert.equal(withTen.event_high_water_mark, own[0], answer);

      // The reader's next event: its page is cut and continued over its own
      // events alone.
      scene("retitle-public", publicId);
      const first = await read({ limit: 1 });
      assert.deepEqual(seqs(first), [own[0]], told(first));
      assert.equal(first.truncated, true, told(first));
      assert.equal(first.next_after_seq, own[0], told(first));
      const second = await read({ after_seq: own[0], limit: 1 });
      later = seqs(second);
      assert.equal(later.length, 1, told(second));
      assert.equal(second.truncated, false, told(second));
      assert.equal(second.event_high_water_mark, later[0], told(second));
      assert.ok(!told(second).includes(confidentialId), told(second));
    } finally {
      await client.close();
      rmSync(temp, { recursive: true, force: true });
    }

    // THE RESIDUAL. The reader's two events are apart by the places of the
    // events it was not given: one confidential create and the writes after
    // it. This is what a sequence still tells; a feed that gives a reader no
    // place in the ledger turns exactly this assertion.
    const withheld = 1 + MORE_CONFIDENTIAL_EVENTS;
    assert.equal(later[0] - own[0] - 1, withheld);
  },
);
