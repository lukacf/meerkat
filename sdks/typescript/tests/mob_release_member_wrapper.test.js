/**
 * The member release wrapper (`mob/release_member`) and the member retire
 * wrappers (`mob/retire`) send the exact RPC literal with snake_case params,
 * on the client and on the mob handle. The release and the `...WithResult`
 * retire methods answer the typed result, whose `reporting_members` names
 * the members that reported their work to the member. The retire wrappers
 * of the last release (`retireMobMember`, `Mob.retire`) resolve nothing and
 * do not read the answer, as they did there.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { MeerkatClient } from "../dist/client.js";
import { Mob } from "../dist/mob.js";

function fakeClient(results) {
  const client = new MeerkatClient();
  const calls = [];
  client.request = async (method, params) => {
    calls.push({ method, params });
    const result = results[method];
    if (!result) {
      throw new Error(`no canned result for ${method}`);
    }
    return structuredClone(result);
  };
  return { client, calls };
}

const reporting = [{ mob_id: "mob-2", agent_identity: "worker-2" }];
const released = {
  "mob/release_member": {
    mob_id: "mob-1",
    agent_identity: "worker-1",
    release: "released",
    session_id: "session-1",
    reporting_members: reporting,
    mob_kept: true,
  },
};
const retired = {
  "mob/retire": { retired: true, reporting_members: reporting },
};

describe("member release wrapper", () => {
  it("MeerkatClient.releaseMobMember issues mob/release_member", async () => {
    const { client, calls } = fakeClient(released);

    const result = await client.releaseMobMember("mob-1", "worker-1");

    assert.deepEqual(calls, [
      {
        method: "mob/release_member",
        params: { mob_id: "mob-1", agent_identity: "worker-1" },
      },
    ]);
    assert.deepEqual(result, released["mob/release_member"]);
  });

  it("Mob.releaseMember issues the release for its mob", async () => {
    const { client, calls } = fakeClient(released);
    const mob = new Mob(client, "mob-1");

    const result = await mob.releaseMember("worker-1");

    assert.deepEqual(calls, [
      {
        method: "mob/release_member",
        params: { mob_id: "mob-1", agent_identity: "worker-1" },
      },
    ]);
    assert.deepEqual(result.reporting_members, reporting);
  });

  it("the expected session is sent only when given", async () => {
    const { client, calls } = fakeClient({
      "mob/release_member": { mob_id: "mob-1", agent_identity: "worker-1", release: "stale" },
    });
    const mob = new Mob(client, "mob-1");

    const byClient = await client.releaseMobMember("mob-1", "worker-1", "session-0");
    const byMob = await mob.releaseMember("worker-1", "session-0");

    const conditioned = {
      method: "mob/release_member",
      params: { mob_id: "mob-1", agent_identity: "worker-1", expected_session_id: "session-0" },
    };
    assert.deepEqual(calls, [conditioned, conditioned]);
    // A stale expectation released nobody: no session, nothing kept, and
    // no word about a keep.
    for (const result of [byClient, byMob]) {
      assert.deepEqual(result, {
        mob_id: "mob-1",
        agent_identity: "worker-1",
        release: "stale",
        reporting_members: [],
        mob_kept: false,
      });
    }
  });

  it("the keep member is read as sent", async () => {
    // Three answers a reader may meet: no keep member, a keep member with
    // a reason this SDK knows, and one with a reason it does not know. A
    // reason is passed on as sent and is never read as kept.
    const base = { mob_id: "mob-1", agent_identity: "worker-1", release: "released" };
    const answer = async (result) =>
      fakeClient({ "mob/release_member": result }).client.releaseMobMember("mob-1", "worker-1");

    const without = await answer({ ...base });
    const known = await answer({ ...base, keep_not_recorded: { reason: "record_failed" } });
    const unknown = await answer({
      ...base,
      release: "a_word_from_a_later_host",
      keep_not_recorded: { reason: "a_reason_from_a_later_host" },
    });

    assert.equal(without.keep_not_recorded, undefined);
    assert.equal(without.mob_kept, false);
    assert.deepEqual(known.keep_not_recorded, { reason: "record_failed" });
    assert.equal(known.mob_kept, false);
    assert.equal(unknown.release, "a_word_from_a_later_host");
    assert.deepEqual(unknown.keep_not_recorded, { reason: "a_reason_from_a_later_host" });
    assert.equal(unknown.mob_kept, false);
  });

  it("a malformed release answer is refused", async () => {
    const base = { mob_id: "mob-1", agent_identity: "worker-1", release: "released" };
    for (const broken of [
      { mob_id: "mob-1", agent_identity: "worker-1" },
      { ...base, session_id: 7 },
      { ...base, keep_not_recorded: "record_failed" },
      { ...base, keep_not_recorded: {} },
    ]) {
      const { client } = fakeClient({ "mob/release_member": broken });
      await assert.rejects(
        client.releaseMobMember("mob-1", "worker-1"),
        (error) => error.code === "INVALID_RESPONSE",
      );
    }
  });
});

describe("member retire wrapper", () => {
  it("MeerkatClient.retireMobMemberWithResult answers the reporting members", async () => {
    const { client, calls } = fakeClient(retired);

    const result = await client.retireMobMemberWithResult("mob-1", "worker-1");

    assert.deepEqual(calls, [
      {
        method: "mob/retire",
        params: { mob_id: "mob-1", agent_identity: "worker-1" },
      },
    ]);
    assert.deepEqual(result, retired["mob/retire"]);
  });

  it("Mob.retireWithResult answers the reporting members for its mob", async () => {
    const { client, calls } = fakeClient(retired);
    const mob = new Mob(client, "mob-1");

    const result = await mob.retireWithResult("worker-1");

    assert.deepEqual(calls, [
      {
        method: "mob/retire",
        params: { mob_id: "mob-1", agent_identity: "worker-1" },
      },
    ]);
    assert.equal(result.retired, true);
    assert.deepEqual(result.reporting_members, reporting);
  });

  it("the released retire wrappers resolve nothing and read nothing", async () => {
    // `retireMobMember` and `Mob.retire` are what the last release had: they
    // send the call, resolve undefined and do not read the answer, so an
    // answer the `...WithResult` methods refuse (`{}`) does not reject here.
    for (const answer of [{}, retired["mob/retire"]]) {
      const { client, calls } = fakeClient({ "mob/retire": answer });
      const mob = new Mob(client, "mob-1");

      const byClient = await client.retireMobMember("mob-1", "worker-1");
      const byMob = await mob.retire("worker-1");

      assert.equal(byClient, undefined);
      assert.equal(byMob, undefined);
      const sent = {
        method: "mob/retire",
        params: { mob_id: "mob-1", agent_identity: "worker-1" },
      };
      assert.deepEqual(calls, [sent, sent]);
    }
  });

  it("retireMobMemberWithResult refuses an answer without retired", async () => {
    for (const broken of [{}, { retired: "yes" }, { reporting_members: [] }]) {
      const { client } = fakeClient({ "mob/retire": broken });
      await assert.rejects(
        client.retireMobMemberWithResult("mob-1", "worker-1"),
        (error) => error.code === "INVALID_RESPONSE",
      );
    }
  });

  it("an answer without the list decodes as no reporting members", async () => {
    const { client } = fakeClient({
      "mob/release_member": {
        mob_id: "mob-1",
        agent_identity: "worker-1",
        release: "nothing_to_release",
      },
      "mob/retire": { retired: true },
    });

    const releasedResult = await client.releaseMobMember("mob-1", "worker-1");
    const retiredResult = await client.retireMobMemberWithResult("mob-1", "worker-1");

    assert.deepEqual(releasedResult.reporting_members, []);
    assert.equal(releasedResult.mob_kept, false);
    assert.deepEqual(retiredResult.reporting_members, []);
  });

  it("a malformed reporting member row is refused", async () => {
    const { client } = fakeClient({
      "mob/retire": { retired: true, reporting_members: [{ mob_id: "mob-2" }] },
    });

    await assert.rejects(
      client.retireMobMemberWithResult("mob-1", "worker-1"),
      (error) => error.code === "INVALID_RESPONSE",
    );
    // The released wrapper does not read the answer, so it does not judge it.
    assert.equal(await client.retireMobMember("mob-1", "worker-1"), undefined);
  });

  it("the with-result methods read the list from the answer themselves", async () => {
    // The typed contract of `mob/retire` names the released result, which has
    // no list: the `...WithResult` methods read `reporting_members` from the
    // answer and judge it. An older server's answer, without the member, is
    // an empty list; a member that is not a list of rows with a string
    // `mob_id` and `agent_identity` is refused.
    const older = fakeClient({ "mob/retire": { retired: true } });
    const byClient = await older.client.retireMobMemberWithResult("mob-1", "worker-1");
    const byMob = await new Mob(older.client, "mob-1").retireWithResult("worker-1");
    for (const result of [byClient, byMob]) {
      assert.deepEqual(result, { retired: true, reporting_members: [] });
    }

    for (const malformed of [
      "worker-2",
      { mob_id: "mob-2", agent_identity: "worker-2" },
      ["worker-2"],
      [{ mob_id: "mob-2" }],
      [{ mob_id: "mob-2", agent_identity: 2 }],
      [{ mob_id: null, agent_identity: "worker-2" }],
      null,
    ]) {
      const { client } = fakeClient({
        "mob/retire": { retired: true, reporting_members: malformed },
      });
      for (const retire of [
        () => client.retireMobMemberWithResult("mob-1", "worker-1"),
        () => new Mob(client, "mob-1").retireWithResult("worker-1"),
      ]) {
        await assert.rejects(
          retire(),
          (error) => error.code === "INVALID_RESPONSE",
          JSON.stringify(malformed),
        );
      }
    }
  });
});
