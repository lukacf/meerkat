/**
 * Compile-only rows of the typed decision presentation: what the public
 * types accept and what they refuse. `npm run typecheck:tests` compiles this
 * file; nothing runs it. The run-time rows are in
 * `decision-presentations.test.ts`.
 */
import {
  DecisionPresentation,
  type DecisionApproverAudience,
  type DecisionAttestation,
  type DecisionAudience,
  type DecisionCanonicalPart,
  type DecisionPresentationLink,
  type DecisionPresentationOptions,
  type DecisionRenderingShown,
  type DecisionReviewerAudience,
  type MobHandle,
} from "../src/index.js";

const approver: DecisionApproverAudience = { kind: "approver", approverId: "owners" };
const reviewer: DecisionReviewerAudience = { kind: "reviewer", reviewer: "principal:reviewer" };
const audiences: DecisionAudience[] = [approver, reviewer];
const part: DecisionCanonicalPart = { index: 0, count: 1, partDigest: "digest" };
const link: DecisionPresentationLink = { reference: "document", servedDigest: "digest" };
const options: DecisionPresentationOptions = {
  audience: audiences[0],
  subjectDigest: "digest",
  partsShown: [part],
  channelRef: "chat",
  messageRef: "message",
  atMs: 0,
  maxPartBytes: null,
  link,
};
const typed: DecisionPresentation = new DecisionPresentation(options);
const wire: Record<string, unknown> = typed.toDict();

// Without the two options.
new DecisionPresentation({
  audience: reviewer,
  subjectDigest: "digest",
  partsShown: [],
  channelRef: "chat",
  messageRef: "message",
  atMs: 1,
});
// Either option may be given as null: it is left out of the request.
new DecisionPresentation({ ...options, maxPartBytes: null, link: null });

// From the answer of a rendering read, which the SDK returns untyped.
const shown: DecisionRenderingShown = {
  audience: approver,
  channelRef: "chat",
  messageRef: "message",
  atMs: 1,
};
const rendering: Record<string, unknown> = { subject_digest: "digest", parts: [] };
const fromRendering: DecisionPresentation = DecisionPresentation.fromRendering(rendering, shown);
DecisionPresentation.fromRendering(rendering, { ...shown, link });

// @ts-expect-error An approver audience must identify its approver.
const missingAudience: DecisionAudience = { kind: "approver" };
// @ts-expect-error A reviewer cannot carry the approver variant's member.
const mixedAudience: DecisionAudience = { kind: "reviewer", reviewer: "r", approverId: "a" };
// @ts-expect-error A canonical part requires its digest.
const missingPart: DecisionCanonicalPart = { index: 0, count: 1 };
// @ts-expect-error A canonical part's index is a number.
const wrongPart: DecisionCanonicalPart = { index: "0", count: 1, partDigest: "d" };
// @ts-expect-error A summary link requires the served digest.
const missingLink: DecisionPresentationLink = { reference: "document" };
// @ts-expect-error A typed presentation requires the audience and what was shown.
new DecisionPresentation({ atMs: 0 });
// @ts-expect-error A nested member of the wrong type does not enter the typed constructor.
new DecisionPresentation({ ...options, audience: { kind: "approver", approverId: 7 } });
// @ts-expect-error The typed members are camelCase: the wire's names are not theirs.
new DecisionPresentation({ ...options, subject_digest: "digest" });
// @ts-expect-error The digest and the parts come from the rendering, not from beside it.
DecisionPresentation.fromRendering(rendering, { ...shown, subjectDigest: "digest" });

async function acceptsTypedAndRecord(handle: MobHandle) {
  const attestation: DecisionAttestation = {
    ingress: "chat",
    subject: "person",
    scope: "session",
    eventRef: "event",
    observedAtMs: 1,
    presentation: typed,
  };
  await handle.decisionsPresent("decision", typed);
  await handle.decisionsPresent("decision", fromRendering);
  await handle.decisionsDecide("decision", { approve: true, presentedDigest: "d", attestation });
  const record: Record<string, unknown> = { future: "the gateway reads a record" };
  await handle.decisionsPresent("decision", record);
  await handle.decisionsDecide("decision", {
    approve: true,
    presentedDigest: "d",
    attestation: { ...attestation, presentation: record },
  });
  // A caller that reads the member back from an attestation it built narrows
  // the union first.
  // @ts-expect-error The member is the typed value or a record: it is no longer a record as it stands.
  const unnarrowed: Record<string, unknown> | undefined = attestation.presentation;
  void unnarrowed;
  const carried = attestation.presentation;
  if (carried instanceof DecisionPresentation) {
    void carried.toDict();
  } else if (carried !== undefined) {
    void carried["audience"];
  }
}

void acceptsTypedAndRecord;
void [wire, missingAudience, mixedAudience, missingPart, wrongPart, missingLink];
