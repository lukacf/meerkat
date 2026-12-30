import { createHash } from "node:crypto";
import type {
  InstructionEdit, InstructionOriginLink, InstructionOriginReader, ReserveInstructionOriginOptions,
} from "../../src/index.js";

export const reader: InstructionOriginReader = {
  kind: "human", id: "operator", qualification: { kind: "qualified", trust_domain_id: "example" },
};
export const words = "  Keep the snowman ☃.\n";
const sha = (s: string) => "sha256:" + createHash("sha256").update(s).digest("hex");
export const options: ReserveInstructionOriginOptions = {
  name: "scout", requestId: "req.1", expectedSpecDigest: sha("prior"), words, includeForks: true,
  source: {
    speaker: { ...reader, id: "author" }, channel: "local", message_id: "message",
    message_revision: "revision", authored_at: "2026-01-01T00:00:00Z",
    content_sha256: sha(words), body_bytes: Buffer.byteLength(words),
  },
};
export const edit: InstructionEdit = {
  operation_id: `host.${"a".repeat(32)}.req.1`, request_digest: sha("request"),
  requester: { kind: "host", surface: "rpc" }, previous_spec_revision: 1,
  previous_spec_digest: options.expectedSpecDigest, source: options.source, mob_id: "mob-b",
  incarnation: "00000000-0000-4000-8000-000000000001", member: { identity: "scout", generation: 0 },
  life: "0.0", session_id: "00000000-0000-4000-8000-000000000002", spec_revision: 2,
  spec_digest: sha("spec"), target_generation: 1,
  applied: {
    namespace: "meerkat.identity.instructions", key: "scout", revision: 1,
    content_sha256: sha("applied"), body_bytes: 100,
  },
};
export const link: InstructionOriginLink = { edit, receipt_digest: sha("receipt") };
