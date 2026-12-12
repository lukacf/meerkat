import type {
  MobDefinition,
  MobProfile,
  MobToolConfigInput,
  SpawnSpec,
  WireMobProfile,
  WireMobToolConfig,
} from "../src/index.js";

// A profile's tool table gives the profile's placed members the work order
// tools with `placed_work_orders`, in each form the SDK sends a tool table
// in. Checked with `tsc --noEmit`.
const given: MobToolConfigInput = { comms: true, placed_work_orders: true };
const shown: WireMobToolConfig = { comms: true, placed_work_orders: true };
// The key is optional in both forms: a table that does not set it is valid.
const plain: MobToolConfigInput = { comms: true };

const keeper: MobProfile = { model: "claude-sonnet-4-6", tools: given };
const definition: MobDefinition = {
  id: "mob-1",
  profiles: {
    keeper,
    clerk: { model: "claude-sonnet-4-6", tools: plain },
    // A profile written in place is checked like one built apart.
    scout: { model: "claude-sonnet-4-6", tools: { comms: true, placed_work_orders: true } },
  },
};

const overrideProfile: WireMobProfile = { model: "claude-sonnet-4-6", tools: shown };
const spawn: SpawnSpec = { profile: "keeper", agentIdentity: "outpost", overrideProfile };

// @ts-expect-error The key is a boolean.
const wrong: MobToolConfigInput = { comms: true, placed_work_orders: "yes" };

void [given, shown, plain, keeper, definition, overrideProfile, spawn, wrong];
