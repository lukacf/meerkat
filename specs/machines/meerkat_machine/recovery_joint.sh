#!/usr/bin/env bash
# Run the generated document and run owners together. Check all positive
# witnesses in the exhaustive run, then require each defect to violate its
# own invariant after at least one real transition.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
source "$root/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/recovery-joint.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$root/recovery_joint.tla" "$work/"
cd "$work"

# Use the complete generated state and invariant lists. Keep every document
# constant in its own namespace, including domains shared by name only.
python3 - "$root" <<'PY'
from pathlib import Path
import re
import sys

run = Path(sys.argv[1])
doc = run.parent / "session_document"
source = (doc / "model.tla").read_text()
header = "---- MODULE model ----"
if not source.startswith(header):
    sys.exit("expected generated SessionDocument module")
Path("Document.tla").write_text(source.replace(header, "---- MODULE Document ----", 1))
cfg = (run / "ci.cfg").read_text().split("CONSTRAINTS\n")[0]
cfg = cfg.replace("SPECIFICATION Spec", "SPECIFICATION JointSpec")

# The full dispatch table does not fit a small TLC heap. Link only the
# transitive closure used here. Keep the full state, Init, generated frames,
# all CI invariants, constants and every referenced definition verbatim.
machine = (run / "model.tla").read_text()
chunks = re.split(r"(?m)(?=^[A-Za-z])", machine)
def head(chunk):
    return chunk.split()[0].split("(")[0]
definitions = {head(c): c for c in chunks if re.match(r"^\w+([(]| ==)", c)}
def referenced(text):
    return set(re.findall(r"\b\w+\b", text)) & definitions.keys()
needed = {"vars", "Init"} | referenced(cfg + Path("recovery_joint.tla").read_text())
pending = list(needed)
while pending:
    found = referenced(definitions[pending.pop()]) - needed
    needed.update(found)
    pending.extend(found)
def keep(chunk):
    if chunk.startswith("RECURSIVE "):
        return chunk.split()[1].split("(")[0] in needed
    return head(chunk) in needed or head(chunk) in {"EXTENDS", "CONSTANTS", "VARIABLES"}
Path("linked").write_text(chunks[0] + "".join(c for c in chunks[1:] if keep(c)) + "====\n")

constants, invariants = (doc / "ci.cfg").read_text().split("CONSTANTS\n")[1].split("INVARIANTS\n")
invariants = invariants.split("CONSTRAINTS\n")[0].split()
names, = re.findall(r"^VARIABLES (.+)$", source, re.M)
names = [dict(phase="docPhase", model_step_count="docSteps").get(n, n)
         for n in names.split(", ")]
domains = re.findall(r"^  (\w+) = ", constants, re.M)
if set(domains) != set(re.search(r"^CONSTANTS (.+)$", source, re.M).group(1).split(", ")):
    sys.exit("expected a CI value for every SessionDocument constant")
bindings = ["phase <- docPhase", "model_step_count <- docSteps"] + [
    f"{k} <- Doc_{k}" for k in domains]
lines = ["---- MODULE RecoveryFixture ----", "EXTENDS model",
         "VARIABLES " + ", ".join(names), "document == <<" + ", ".join(names) + ">>",
         "CONSTANTS " + ", ".join(f"Doc_{k}" for k in domains),
         "D == INSTANCE Document WITH " + ", ".join(bindings),
         "DocumentInvariants =="]
lines.extend("    /\\ D!" + n for n in invariants)
# A lost reply drops all volatile authority. Prime every assignment of
# each generated initial state. No unlisted field survives the restart.
lines.append("ResetOwners ==")
for model in (machine, source):
    variables = re.search(r"^VARIABLES (.+)$", model, re.M).group(1).split(", ")
    init = model.split("\nInit ==\n")[1].split("\n\n")[0]
    fields = re.findall(r"^    /\\ (\w+) = ", init, re.M)
    if sorted(fields) != sorted(variables) or len(fields) != len(init.splitlines()):
        sys.exit("expected one assignment per initial state variable")
    if model is source:
        init = re.sub(r"\bphase\b", "docPhase", init)
        init = re.sub(r"\bmodel_step_count\b", "docSteps", init)
    lines.append(re.sub(r"^    /\\ (\w+) = ", r"    /\\ \1' = ", init, flags=re.M))
Path("RecoveryFixture.tla").write_text("\n".join(lines + ["====", ""]))
constants = re.sub(r"^  (\w+) = ", r"  Doc_\1 = ", constants, flags=re.M)
cfg = cfg.replace("INVARIANTS\n", constants + "INVARIANTS\n")
Path("base.cfg").write_text(cfg + """  DocumentInvariants
  PhysicalObservation
  PriorFence
  ArchiveAuthority
  RetainsCommitted
  ProofIdentity
  ExactReview
  ReceiptFence
  OneBoundary
  CurrentVersions
  Reachability
CHECK_DEADLOCK TRUE
""")
PY

if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss512m${JAVA_TOOL_OPTIONS:+ $JAVA_TOOL_OPTIONS}"
fi
run_case() {
  local name="$1" expected="$2" rc=0 witness
  # Mutate only disposable copies of generated operators, with exact
  # anchors. All other controls perturb the handoff or the store.
  python3 - "$name" <<'PYMUT'
from pathlib import Path
import sys
text = Path("linked").read_text()
mutants = {
    "skipAbsence": ("tail_row_action", "receipt_empty = Some(TRUE)", "receipt_empty # None"),
    "anyLease": ("archive_tail_admissible", "lease_session = Some(arg_session_id)", "lease_session # None"),
}
for defect, prior in [("acceptMatch", "MatchesCandidate"), ("acceptDivergence", "DivergesFromCandidate")]:
    anchor = '(prior_commit = "PrecedesCandidate")'
    mutants[defect] = ("archive_tail_admissible", anchor,
                       f'({anchor} \\/ (prior_commit = "{prior}"))')
if sys.argv[1] in mutants:
    function, old, new = mutants[sys.argv[1]]
    line, = [s for s in text.splitlines() if s.startswith(function + "(")]
    if line.count(old) != (2 if sys.argv[1] == "anyLease" else 1):
        sys.exit("missing generated mutation anchor: " + function)
    text = text.replace(line, line.replace(old, new))
Path("model.tla").write_text(text)
PYMUT
  cp base.cfg "$name.cfg"
  echo "CONSTANT Defect = \"$name\"" >>"$name.cfg"
  tlc_run_capped recovery_joint "$name" "$name.log" \
    -workers "${TLC_WORKERS:-2}" -noGenerateSpecTE -metadir "$work/$name-states" \
    -config "$name.cfg" recovery_joint.tla || rc=$?
  if [[ -z "$expected" && "$rc" == 0 ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep -E 'states generated|depth of the complete state graph search' "$name.log"
    for witness in Preview Repaired Held Receipted Unavailable StaleReview LateReceipt \
                   StaleRows LostReply Restarted Continue Completed Stopped Absent \
                   ArchiveHeld ForeignLease OtherRun LeaseChange Writer LaterReceipt \
                   WrongRun Swapped ArchiveIdle ArchiveRetired StoppedWithoutLease \
                   NotHeld ReplacedCandidate StaleRuntime \
                   {MatchesCandidate,DivergesFromCandidate,PrefixReplay}{MissingRow,Idle,Retired,Stopped} \
                   {Ordinary,Operator,AfterCrash}{MatchesCandidate,DivergesFromCandidate} \
                   CompletedStopped InterruptedRetired CandidateRun ReceiptRace \
                   NoWitness WrongSequence WrongIds WrongReceipt WrongTarget WrongHead \
                   CompleteRetire AlreadyArchived OrdinaryReplay OperatorReplay; do
      grep -Fxq "\"Reached$witness\"" "$name.log" || {
        echo "error: recovery_joint did not reach $witness" >&2
        exit 1
      }
      echo "recovery_joint reached $witness"
    done
    return
  fi
  if [[ -n "$expected" && "$rc" == 12 ]] &&
      grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "recovery_joint $name reached $expected"
    return
  fi
  grep -A15 -m1 '^Error:' "$name.log" >&2 || tail -35 "$name.log" >&2
  grep -A14 -m1 '^Error: The error occurred' "$name.log" >&2 || true
  grep -E '^State | (stage|boundary|observed|probe|purpose) = ' "$name.log" | tail -30 >&2 || true
  echo "error: unexpected TLC result for $name (exit $rc)" >&2
  exit 1
}
run_case safety ""
run_case substituteReview ExactReview
run_case staleReceipts ReceiptFence
run_case requeueAfterCommit OneBoundary
run_case staleRows CurrentVersions
run_case forceRetired PhysicalObservation
run_case wrongLease ArchiveAuthority
run_case miskey ProofIdentity
run_case postCommitProbe RetainsCommitted
run_case anyLease ArchiveAuthority
run_case skipAbsence ReceiptFence
run_case acceptMatch PriorFence
run_case acceptDivergence PriorFence
run_case acceptStale RetainsCommitted
run_case reviveOnRestart ArchiveAuthority
