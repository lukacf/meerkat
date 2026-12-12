import type { MobDefinition, Profile, ToolConfig } from '../src/index.js';

// A profile's tool table may carry `placed_work_orders`, the key that gives
// the profile's members a mob places on a member host the work order tools.
// The browser runtime places no member, so the key changes nothing there; a
// definition written for a host that does still type-checks. Checked with
// `tsc --noEmit`.
const tools: ToolConfig = { comms: true, placed_work_orders: true };
// The key is optional: a table that does not set it is valid.
const plain: ToolConfig = { comms: true };
const keeper: Profile = { model: 'claude-sonnet-5-5', tools };
const definition: MobDefinition = {
  id: 'mob-1',
  profiles: { keeper, clerk: { model: 'claude-sonnet-5-5', tools: plain } },
};

// @ts-expect-error The key is a boolean.
const wrong: ToolConfig = { comms: true, placed_work_orders: 'yes' };

void [tools, plain, keeper, definition, wrong];
