import type { RpcMethodParams } from "../src/generated/rpc_contracts.js";

type Create = RpcMethodParams<"session/create">;
type Turn = RpcMethodParams<"turn/start">;
const key = { source_uuid: "12345678-1234-4234-8234-123456789abc", skill_name: "review" };
const base = { session_id: "s", prompt: "go" };

const create: Create = { prompt: "go", preload_skills: [key], skill_refs: [{ ...key, kind: "structured" }] };
const turn: Turn = { ...base, max_tokens: null, skill_refs: [{ ...key, kind: "structured" }] };
// @ts-expect-error skill_refs requires a tag even though preload_skills does not
const invalidCreate: Create = { prompt: "go", skill_refs: [key] };
// @ts-expect-error a turn also needs the structured tag
const invalidTurn: Turn = { ...base, skill_refs: [key] };
// @ts-expect-error max_tokens is fixed at creation
const buildOverride: Turn = { ...base, max_tokens: 64 };
