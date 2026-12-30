import assert from "node:assert/strict";
import test from "node:test";

import type { ConsoleAgent } from "../types";
import { CONSOLE_RPC_METHODS } from "./contract";
import {
  CONSOLE_SCHEDULE_COMMANDS,
  NO_CONSOLE_SCHEDULES,
  consoleScheduleEditing,
  consoleScheduleOffer,
  describeFormerSender,
  describeInterval,
  describeLatestTakeover,
  describeSchedulePause,
  describeScheduleSender,
  describeScheduleSenderHistory,
  describeScheduleTakeover,
  describeScheduleTrigger,
  emptyScheduleDraft,
  localDateTimeInput,
  parseConsoleSchedule,
  parseConsoleScheduleList,
  scheduleCreateParams,
  scheduleDraftFromSchedule,
  scheduleErrorMessage,
  scheduleIsGone,
  scheduleResumeParams,
  scheduleTakeover,
  scheduleTakeoverConfirmLabel,
  scheduleTakeoverParams,
  scheduleUpdateParams,
  type ConsoleSchedule,
  type ConsoleScheduleDraft,
  type ConsoleScheduleTrigger,
} from "./schedules";

const WRITES = [
  CONSOLE_RPC_METHODS.scheduleCreate,
  CONSOLE_RPC_METHODS.scheduleUpdate,
  CONSOLE_RPC_METHODS.schedulePause,
  CONSOLE_RPC_METHODS.scheduleResume,
  CONSOLE_RPC_METHODS.scheduleDelete,
];

function agent(extra: Partial<ConsoleAgent> = {}): ConsoleAgent {
  return {
    agent_id: "alpha",
    member_id: "alpha",
    identity: "alpha",
    label: "Alpha",
    kind: "mob_agent",
    ...extra,
  };
}

function rpcError(code: number, data?: unknown, message = `rpc ${code}`): Error {
  return Object.assign(new Error(`rpc ${code}`), { rpcError: { code, message, data } });
}

function item(extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    schedule_id: "sch_1",
    identity: "alpha",
    name: "Standup",
    content: "Post the standup summary",
    trigger: { type: "interval", start_at_utc: "2030-01-01T09:00:00Z", every_seconds: 7200 },
    phase: "active",
    revision: 3,
    sender: "console:shared",
    defined_at_utc: "2030-01-01T08:00:00Z",
    created_at_utc: "2030-01-01T08:00:00Z",
    updated_at_utc: "2030-01-01T08:30:00Z",
    next_due_at_utc: "2030-01-01T11:00:00Z",
    ...extra,
  };
}

function schedule(extra: Record<string, unknown> = {}): ConsoleSchedule {
  const parsed = parseConsoleSchedule(item(extra));
  assert.notEqual(parsed, null);
  return parsed as ConsoleSchedule;
}

function draft(now: Date, extra: Partial<ConsoleScheduleDraft> = {}): ConsoleScheduleDraft {
  return { ...emptyScheduleDraft(now, "UTC"), content: "Check the queue", ...extra };
}

const verbatim = (iso: string) => iso;

test("the gateway offers the list alone, or the list with every write", () => {
  assert.deepEqual(consoleScheduleOffer([]), NO_CONSOLE_SCHEDULES);
  assert.deepEqual(consoleScheduleOffer(undefined), NO_CONSOLE_SCHEDULES);
  assert.deepEqual(consoleScheduleOffer([CONSOLE_RPC_METHODS.scheduleList]), { list: true, write: false });
  assert.deepEqual(
    consoleScheduleOffer([CONSOLE_RPC_METHODS.scheduleList, ...WRITES]),
    { list: true, write: true },
  );
  assert.deepEqual(
    consoleScheduleOffer([CONSOLE_RPC_METHODS.scheduleList, ...WRITES.slice(1)]),
    { list: true, write: false },
  );
  assert.deepEqual(consoleScheduleOffer([...WRITES]), NO_CONSOLE_SCHEDULES);
  assert.deepEqual(consoleScheduleOffer([42, null, CONSOLE_RPC_METHODS.scheduleList]), { list: true, write: false });
});

test("a viewer changes schedules on a writable console that offers the writes, for an agent that takes their sends", () => {
  const offer = { list: true, write: true };
  assert.deepEqual(
    consoleScheduleEditing({ offer, readOnly: false, accessEnforcing: true, agent: agent({ affordances: { can_send_message: true } }) }),
    { canChange: true, note: null },
  );
  assert.equal(consoleScheduleEditing({ offer, readOnly: false, accessEnforcing: false, agent: undefined }).canChange, true);

  const readOnly = consoleScheduleEditing({ offer, readOnly: true, accessEnforcing: false, agent: agent() });
  assert.equal(readOnly.canChange, false);
  assert.match(readOnly.note ?? "", /read-only/);

  const listOnly = consoleScheduleEditing({ offer: { list: true, write: false }, readOnly: false, accessEnforcing: false, agent: agent() });
  assert.equal(listOnly.canChange, false);
  assert.match(listOnly.note ?? "", /viewed but not changed/);

  const noSend = consoleScheduleEditing({
    offer,
    readOnly: false,
    accessEnforcing: true,
    agent: agent({ affordances: { can_send_message: false } }),
  });
  assert.equal(noSend.canChange, false);
  assert.match(noSend.note ?? "", /not message it/);

  const internal = consoleScheduleEditing({
    offer,
    readOnly: false,
    accessEnforcing: false,
    agent: agent({ affordances: { can_send_message: false } }),
  });
  assert.equal(internal.canChange, false);
  assert.match(internal.note ?? "", /takes no console messages/);

  const notManaged = consoleScheduleEditing({
    offer,
    readOnly: false,
    accessEnforcing: true,
    agent: agent({ affordances: { can_send_message: true, can_manage_schedules: false } }),
  });
  assert.equal(notManaged.canChange, false);
  assert.match(notManaged.note ?? "", /message this agent but not change its schedules/);
});

test("a list answer is read fail-closed: no schedules array lists none, and unreadable items are left out", () => {
  assert.deepEqual(parseConsoleScheduleList({}), []);
  assert.deepEqual(parseConsoleScheduleList(null), []);
  assert.deepEqual(parseConsoleScheduleList({ schedules: "none" }), []);
  const listed = parseConsoleScheduleList({
    identity: "alpha",
    schedules: [
      item(),
      item({ schedule_id: "" }),
      item({ schedule_id: "sch_2", identity: null }),
      item({ schedule_id: "sch_3", content: 7 }),
      "not a schedule",
      item({ schedule_id: "sch_4", name: "", sender: null, next_due_at_utc: null, phase: "paused", trigger: { type: "cron", expression: "* * * * *" } }),
      item({
        schedule_id: "sch_5",
        sender: "erin@example.test",
        sender_hidden: true,
        sender_history: [{ sender: "frank@example.test", replaced_at_utc: "2030-01-01T09:00:00Z" }],
      }),
      item({
        schedule_id: "sch_6",
        sender: "erin@example.test",
        sender_history: [
          { sender: "frank@example.test", defined_at_utc: "2030-01-01T07:00:00Z", replaced_at_utc: "2030-01-01T09:00:00Z" },
          "not a former sender",
          { sender: null, replaced_at_utc: 7 },
        ],
      }),
    ],
  });
  assert.deepEqual(listed.map((entry) => entry.scheduleId), ["sch_1", "sch_4", "sch_5", "sch_6"]);
  assert.deepEqual(listed[0], {
    scheduleId: "sch_1",
    identity: "alpha",
    name: "Standup",
    content: "Post the standup summary",
    trigger: { type: "interval", start_at_utc: "2030-01-01T09:00:00Z", every_seconds: 7200 },
    phase: "active",
    pausedForTarget: false,
    revision: 3,
    sender: "console:shared",
    senderHidden: false,
    senderHistory: [],
    definedAt: "2030-01-01T08:00:00Z",
    createdAt: "2030-01-01T08:00:00Z",
    updatedAt: "2030-01-01T08:30:00Z",
    nextDueAt: "2030-01-01T11:00:00Z",
  });
  assert.equal(listed[1].name, null);
  assert.equal(listed[1].sender, null);
  assert.equal(listed[1].nextDueAt, null);
  assert.equal(listed[1].trigger, null);
  assert.equal(listed[1].phase, "paused");
  assert.equal(listed[1].senderHidden, false);
  assert.equal(listed[2].senderHidden, true);
  assert.equal(listed[2].sender, null, "a withheld sender is never shown");
  assert.deepEqual(listed[2].senderHistory, [], "nor are the senders before it");
  assert.deepEqual(listed[3].senderHistory, [
    { sender: "frank@example.test", definedAt: "2030-01-01T07:00:00Z", replacedAt: "2030-01-01T09:00:00Z" },
    { sender: null, definedAt: null, replacedAt: null },
  ]);
});

test("a schedule's timing reads in words", () => {
  const calendar = (extra: Partial<Extract<ConsoleScheduleTrigger, { type: "calendar" }>>): ConsoleScheduleTrigger => ({
    type: "calendar",
    timezone: "Europe/Paris",
    minute: { kind: "values", values: [5] },
    hour: { kind: "values", values: [9] },
    day_of_month: { kind: "any" },
    month: { kind: "any" },
    day_of_week: { kind: "any" },
    ...extra,
  });
  assert.equal(
    describeScheduleTrigger({ type: "once", due_at_utc: "2030-01-01T09:00:00Z" }, verbatim),
    "Once at 2030-01-01T09:00:00Z",
  );
  assert.equal(
    describeScheduleTrigger({ type: "interval", start_at_utc: "S", every_seconds: 7200, end_at_utc: "E" }, verbatim),
    "Every 2 hours from S until E",
  );
  assert.equal(describeScheduleTrigger(calendar({}), verbatim), "Daily at 09:05 (Europe/Paris)");
  assert.equal(
    describeScheduleTrigger(calendar({ day_of_week: { kind: "values", values: [5, 1, 2, 3, 4] } }), verbatim),
    "Weekdays at 09:05 (Europe/Paris)",
  );
  assert.equal(
    describeScheduleTrigger(calendar({ day_of_week: { kind: "values", values: [6, 0] } }), verbatim),
    "Weekends at 09:05 (Europe/Paris)",
  );
  assert.equal(
    describeScheduleTrigger(calendar({ day_of_week: { kind: "values", values: [3, 1] } }), verbatim),
    "Mon, Wed at 09:05 (Europe/Paris)",
  );
  assert.equal(
    describeScheduleTrigger(calendar({ minute: { kind: "values", values: [0, 30] } }), verbatim),
    "On a calendar (Europe/Paris)",
  );
  assert.equal(describeScheduleTrigger(null, verbatim), "A timing this console cannot show");
  assert.equal(describeInterval(60), "1 minute");
  assert.equal(describeInterval(90), "90 seconds");
  assert.equal(describeInterval(172_800), "2 days");
});

test("a new schedule's params carry its message, timing and optional name", () => {
  const now = new Date(2030, 0, 2, 8, 0, 0);
  const at = new Date(2030, 0, 2, 9, 30, 0);
  assert.deepEqual(
    scheduleCreateParams(draft(now, { timing: "once", at: localDateTimeInput(at), name: "  " }), now),
    { params: { content: "Check the queue", trigger: { type: "once", due_at_utc: at.toISOString() } } },
  );
  assert.deepEqual(
    scheduleCreateParams(draft(now, { timing: "once", at: localDateTimeInput(at), name: " Queue " }), now),
    { params: { content: "Check the queue", trigger: { type: "once", due_at_utc: at.toISOString() }, name: "Queue" } },
  );
  assert.deepEqual(
    scheduleCreateParams(draft(now, { timing: "once", at: localDateTimeInput(new Date(2030, 0, 2, 7, 0, 0)) }), now),
    { field: "at", error: "Pick a time in the future." },
  );
  assert.deepEqual(scheduleCreateParams(draft(now, { timing: "once", at: "soon" }), now), {
    field: "at", error: "Pick the date and time to send at.",
  });
  assert.deepEqual(scheduleCreateParams(draft(now, { content: "  " }), now), { field: "content", error: "Write the message to send." });

  assert.deepEqual(
    scheduleCreateParams(draft(now, { timing: "interval", every: "15", unit: "minutes", start: "" }), now),
    {
      params: {
        content: "Check the queue",
        trigger: {
          type: "interval",
          start_at_utc: new Date(now.getTime() + 15 * 60_000).toISOString(),
          every_seconds: 900,
        },
      },
    },
  );
  const start = new Date(2030, 0, 3, 6, 0, 0);
  assert.deepEqual(
    scheduleCreateParams(draft(now, { timing: "interval", every: "2", unit: "days", start: localDateTimeInput(start) }), now),
    { params: { content: "Check the queue", trigger: { type: "interval", start_at_utc: start.toISOString(), every_seconds: 172_800 } } },
  );
  assert.deepEqual(scheduleCreateParams(draft(now, { timing: "interval", every: "0", unit: "hours" }), now), {
    field: "every", error: "Repeat at least every 1 hour.",
  });

  assert.deepEqual(
    scheduleCreateParams(draft(now, { timing: "daily", time: "07:45", weekdays: [5, 1, 1], timezone: "Europe/Paris" }), now),
    {
      params: {
        content: "Check the queue",
        trigger: {
          type: "calendar",
          timezone: "Europe/Paris",
          minute: { kind: "values", values: [45] },
          hour: { kind: "values", values: [7] },
          day_of_month: { kind: "any" },
          month: { kind: "any" },
          day_of_week: { kind: "values", values: [1, 5] },
        },
      },
    },
  );
  const everyDay = scheduleCreateParams(draft(now, { timing: "daily", time: "07:45", weekdays: [0, 1, 2, 3, 4, 5, 6] }), now);
  assert.deepEqual("params" in everyDay ? (everyDay.params.trigger as { day_of_week: unknown }).day_of_week : null, { kind: "any" });
  assert.deepEqual(scheduleCreateParams(draft(now, { timing: "daily", time: "25:00" }), now), {
    field: "time", error: "Pick the time of day to send at.",
  });
  assert.deepEqual(scheduleCreateParams(draft(now, { timing: "daily", time: "07:45", timezone: " " }), now), {
    field: "timezone", error: "Name the time zone, for example UTC or Europe/Paris.",
  });
  assert.deepEqual(scheduleCreateParams(draft(now, { timing: "keep" }), now), { field: "timing", error: "Pick when to send." });
});

test("an invalid calendar date or an interval outside the supported date range is not sent", () => {
  const now = new Date(2030, 0, 2, 8, 0, 0);
  const invalid = "2030-02-30T09:00";
  assert.deepEqual(scheduleCreateParams(draft(now, { timing: "once", at: invalid }), now), {
    field: "at", error: "Pick the date and time to send at.",
  });
  assert.deepEqual(scheduleCreateParams(draft(now, { timing: "interval", start: invalid }), now), {
    field: "start", error: "Pick the date and time of the first send.",
  });
  for (const start of ["", "2030-03-01T09:00"]) {
    assert.deepEqual(scheduleCreateParams(draft(now, { timing: "interval", start, every: "1000000000000", unit: "days" }), now), {
      field: "every", error: "Choose a shorter interval.",
    });
  }
});

test("an edit keeps the timing unless it is changed, and names only a changed name", () => {
  const now = new Date(2030, 0, 2, 8, 0, 0);
  const existing = schedule();
  const edit = scheduleDraftFromSchedule(existing, now, "UTC");
  assert.equal(edit.timing, "keep");
  assert.equal(edit.name, "Standup");
  assert.equal(edit.content, "Post the standup summary");
  assert.equal(edit.every, "2");
  assert.equal(edit.unit, "hours");
  assert.equal(edit.start, localDateTimeInput(new Date("2030-01-01T09:00:00Z")));

  assert.deepEqual(scheduleUpdateParams(existing, { ...edit, content: "Post it now" }, now), {
    params: { schedule_id: "sch_1", content: "Post it now", expected_revision: 3 },
  });
  assert.deepEqual(scheduleUpdateParams(existing, { ...edit, name: "Daily standup" }, now), {
    params: { schedule_id: "sch_1", content: "Post the standup summary", name: "Daily standup", expected_revision: 3 },
  });
  assert.deepEqual(scheduleUpdateParams(existing, { ...edit, name: "" }, now), {
    params: { schedule_id: "sch_1", content: "Post the standup summary", name: "", expected_revision: 3 },
  });
  const at = new Date(2030, 0, 5, 10, 0, 0);
  assert.deepEqual(scheduleUpdateParams(existing, { ...edit, timing: "once", at: localDateTimeInput(at) }, now), {
    params: {
      schedule_id: "sch_1",
      content: "Post the standup summary",
      trigger: { type: "once", due_at_utc: at.toISOString() },
      expected_revision: 3,
    },
  });
  assert.deepEqual(scheduleUpdateParams(existing, { ...edit, content: "" }, now), { field: "content", error: "Write the message to send." });

  const daily = scheduleDraftFromSchedule(
    schedule({
      trigger: {
        type: "calendar",
        timezone: "Asia/Tokyo",
        minute: { kind: "values", values: [0] },
        hour: { kind: "values", values: [18] },
        day_of_month: { kind: "any" },
        month: { kind: "any" },
        day_of_week: { kind: "values", values: [1, 3] },
      },
    }),
    now,
    "UTC",
  );
  assert.equal(daily.time, "18:00");
  assert.deepEqual(daily.weekdays, [1, 3]);
  assert.equal(daily.timezone, "Asia/Tokyo");
});

test("an edit carries the revision the console showed, so a change made meanwhile is refused, not overwritten", () => {
  const now = new Date(2030, 0, 2, 8, 0, 0);
  const existing = schedule();
  const edit = scheduleDraftFromSchedule(existing, now, "UTC");
  assert.deepEqual(scheduleUpdateParams(existing, { ...edit, content: "Post it now" }, now), {
    params: { schedule_id: "sch_1", content: "Post it now", expected_revision: 3 },
  });
  // A schedule whose revision the console could not read sends none.
  const unread = schedule({ revision: "3" });
  assert.equal(unread.revision, null);
  assert.deepEqual(scheduleUpdateParams(unread, { ...edit, content: "Post it now" }, now), {
    params: { schedule_id: "sch_1", content: "Post it now" },
  });
});

test("a refusal reads by its kind, and server text shows only for invalid params", () => {
  const list = CONSOLE_SCHEDULE_COMMANDS.list;
  const create = CONSOLE_SCHEDULE_COMMANDS.create;
  assert.match(scheduleErrorMessage(rpcError(-32010, { kind: "read_only" }), create), /read-only/);
  assert.match(scheduleErrorMessage(rpcError(-32030, { kind: "access_denied" }), list), /not view this agent's schedules/);
  assert.match(scheduleErrorMessage(rpcError(-32030, { kind: "access_denied" }), create), /not message this agent/);
  assert.equal(
    scheduleErrorMessage(rpcError(-32030, { kind: "access_denied", action: "schedule.manage" }), create),
    "You may not change this agent's schedules.",
  );
  assert.match(scheduleErrorMessage(rpcError(-32047, { kind: "candidate_launch" }), create), /candidate launch/);
  assert.equal(scheduleErrorMessage(rpcError(-32001, { kind: "schedule_not_found" }), create), "This schedule no longer exists.");
  assert.match(
    scheduleErrorMessage(rpcError(-32009, { kind: "schedule_revision_conflict" }), CONSOLE_SCHEDULE_COMMANDS.update),
    /changed meanwhile/,
  );
  assert.match(scheduleErrorMessage(rpcError(-32001, { kind: "unknown_identity" }), create), /does not know this agent/);
  assert.match(scheduleErrorMessage(rpcError(-32002, { kind: "not_addressable" }), create), /takes no console messages/);
  assert.match(scheduleErrorMessage(rpcError(-32004, { kind: "governed_target" }), create), /governed input/);
  assert.match(scheduleErrorMessage(rpcError(-32004, { kind: "schedule_host_unavailable" }), create), /No schedule host/);
  assert.equal(
    scheduleErrorMessage(rpcError(-32602, undefined, "invalid trigger: unknown timezone"), create),
    "The gateway refused the schedule: invalid trigger: unknown timezone",
  );
  assert.equal(scheduleErrorMessage(rpcError(-32601), create), "This console no longer offers schedules.");
  assert.equal(
    scheduleErrorMessage(rpcError(-32000, { error: "internal_error", detail: "store path /private" }, "store path /private"), create),
    "The gateway could not complete the schedule request.",
  );
  assert.equal(scheduleErrorMessage(new Error("network down"), create), "network down");
  assert.equal(scheduleErrorMessage("odd", create), "The schedule request failed.");
  assert.equal(scheduleIsGone(rpcError(-32001, { kind: "schedule_not_found" })), true);
  assert.equal(scheduleIsGone(rpcError(-32001, { kind: "unknown_identity" })), false);
  assert.equal(scheduleIsGone(new Error("x")), false);
});

test("a schedule's sender reads in words; a console identity is never shown as its key", () => {
  assert.equal(describeScheduleSender("console:shared"), "the shared console identity");
  assert.equal(describeScheduleSender("console:night_shift"), "the night shift console identity");
  assert.equal(describeScheduleSender(null), "this console");
  assert.equal(describeScheduleSender("  "), "this console");
  // An agent sender reads by its name; any other principal as it is.
  assert.equal(describeScheduleSender("identity:alpha", (key) => (key === "identity:alpha" ? "Alpha" : undefined)), "Alpha");
  assert.equal(describeScheduleSender("operator@example.test"), "operator@example.test");
  for (const sender of ["console:shared", "console:night_shift"]) {
    assert.doesNotMatch(describeScheduleSender(sender), /console:/, sender);
  }
});

test("a takeover refusal names who the schedule sends as, and its confirmation repeats the change as a takeover", () => {
  const update = CONSOLE_SCHEDULE_COMMANDS.update;
  const resume = CONSOLE_SCHEDULE_COMMANDS.resume;
  const refused = rpcError(-32009, { kind: "sender_takeover_required", sender: "erin@example.test" });
  assert.deepEqual(scheduleTakeover(refused), { sender: "erin@example.test" });
  assert.deepEqual(scheduleTakeover(rpcError(-32009, { kind: "sender_takeover_required", sender: null })), { sender: null });
  assert.equal(scheduleTakeover(rpcError(-32009, { kind: "schedule_revision_conflict" })), null);
  assert.equal(scheduleTakeover(new Error("x")), null);
  assert.match(scheduleErrorMessage(refused, update), /sends as someone else/);

  assert.equal(
    describeScheduleTakeover({ sender: "erin@example.test" }, update),
    "This schedule sends as erin@example.test. Saving your change makes you its sender: it sends as you from then on.",
  );
  assert.equal(
    describeScheduleTakeover({ sender: null }, resume),
    "This schedule sends as this console. Resuming it makes you its sender: it sends as you from then on.",
  );
  assert.equal(scheduleTakeoverConfirmLabel(update), "Take over and save");
  assert.equal(scheduleTakeoverConfirmLabel(resume), "Take over and resume");
  assert.deepEqual(scheduleTakeoverParams({ schedule_id: "sch_1", expected_revision: 3 }), {
    schedule_id: "sch_1",
    expected_revision: 3,
    take_over_sender: true,
  });
  assert.deepEqual(scheduleResumeParams(schedule()), { schedule_id: "sch_1", expected_revision: 3 });
  assert.deepEqual(scheduleResumeParams(schedule({ revision: null })), { schedule_id: "sch_1" });
});

test("a schedule's earlier senders read in words, the latest takeover first", () => {
  const history = [
    { sender: "frank@example.test", definedAt: "2030-01-01T07:00:00Z", replacedAt: "2030-01-01T09:00:00Z" },
    { sender: null, definedAt: null, replacedAt: "2030-01-02T09:00:00Z" },
  ];
  assert.equal(describeLatestTakeover([], undefined, verbatim), null);
  assert.equal(describeLatestTakeover(history, undefined, verbatim), "Taken over from this console on 2030-01-02T09:00:00Z");
  assert.equal(
    describeScheduleSenderHistory(history, undefined, verbatim),
    "Sent as frank@example.test until 2030-01-01T09:00:00Z\nSent as this console until 2030-01-02T09:00:00Z",
  );
  assert.equal(
    describeFormerSender({ sender: "identity:alpha", definedAt: null, replacedAt: null }, (key) => (key === "identity:alpha" ? "Alpha" : undefined)),
    "Sent as Alpha",
  );
});

test("a schedule paused because its agent is archived says so, and a pause by name does not", () => {
  const forAgent = parseConsoleSchedule(item({ phase: "paused", paused_for_target: true }));
  const byName = parseConsoleSchedule(item({ phase: "paused" }));
  const active = parseConsoleSchedule(item());
  assert.equal(forAgent?.pausedForTarget, true);
  assert.equal(byName?.pausedForTarget, false);
  assert.equal(active?.pausedForTarget, false);
  // Only the gateway's `true` says so.
  assert.equal(parseConsoleSchedule(item({ phase: "paused", paused_for_target: "yes" }))?.pausedForTarget, false);
  assert.equal(
    describeSchedulePause(forAgent!),
    "Paused because its agent is archived. It resumes when the agent is unarchived.",
  );
  assert.equal(describeSchedulePause(byName!), null);
  assert.equal(describeSchedulePause(active!), null);
  // An active schedule is never described as paused, whatever the answer carries.
  assert.equal(describeSchedulePause(parseConsoleSchedule(item({ paused_for_target: true }))!), null);
});

test("a schedule refused because its agent is archived reads in the console's words", () => {
  const archived = rpcError(-32603, { kind: "identity_archived", identity: "alpha" }, "identity alpha is archived: internal words");
  for (const command of [CONSOLE_SCHEDULE_COMMANDS.create, CONSOLE_SCHEDULE_COMMANDS.update]) {
    assert.equal(
      scheduleErrorMessage(archived, command),
      "This agent is archived, so its schedules cannot be created or changed until it is unarchived.",
    );
  }
});
