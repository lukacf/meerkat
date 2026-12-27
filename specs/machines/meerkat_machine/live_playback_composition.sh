#!/usr/bin/env bash
# Run the two generated authorities together. No generated artifact is edited.
set -euo pipefail
if (( $# > 1 )) || [[ -n "${1:-}" && "$1" != --mutants ]]; then
  echo "usage: live_playback_composition.sh [--mutants]" >&2
  exit 2
fi
root="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/live-playback.XXXXXXXX")"
# shellcheck source=tlc_run_cap.sh
source "$root/tlc_run_cap.sh"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cd "$work"
cp "$root"/{model,live_playback_composition}.tla .
# Both generators emit MODULE model. Give the document a distinct module
# name and bind its full variable and constant lists by name. In particular
# its phase and step count must never alias the runtime's.
python3 - "$root" <<'PY'
from pathlib import Path
import re
import sys

root = Path(sys.argv[1])
doc = root.parent / "session_document"
# TLC cannot enumerate next states from a primed predicate Init'.
# Derive a reset action from each generated initial assignment instead.
def with_reset(text):
    variables, = re.findall(r"^VARIABLES (.+)$", text, re.M)
    body = text.split("\nInit ==\n")[1].split("\n\n")[0]
    names = re.findall(r"^    /\\ (\w+) = ", body, re.M)
    if sorted(names) != sorted(variables.split(", ")) or len(names) != len(body.splitlines()):
        sys.exit("expected one generated initial assignment per variable")
    reset = re.sub(r"^    /\\ (\w+) = ", r"    /\\ \1' = ", body, flags=re.M)
    return text.replace("\nInit ==\n", "\nResetVolatile ==\n" + reset + "\n\nInit ==\n")

runtime_model = Path("model.tla")
runtime_model.write_text(with_reset(runtime_model.read_text()))
source = with_reset((doc / "model.tla").read_text())
header = "---- MODULE model ----"
if not source.startswith(header):
    sys.exit("unexpected generated document header")
Path("PlaybackDocument.tla").write_text(source.replace(header, "---- MODULE PlaybackDocument ----", 1))
cfg = (doc / "ci.cfg").read_text()
constants, invariants = cfg.split("CONSTANTS\n")[1].split("INVARIANTS\n")
invariants = invariants.split("CONSTRAINTS\n")[0].split()
lines = ["---- MODULE PlaybackAuthorities ----", "EXTENDS model"]
bindings = []
for kind in ("CONSTANTS", "VARIABLES"):
    names, = re.findall("^" + kind + r" (.+)$", source, re.M)
    names = names.split(", ")
    lines.append(kind + " " + ", ".join("doc_" + name for name in names))
    if kind == "VARIABLES":
        lines.append("DocumentVars == << " + ", ".join("doc_" + name for name in names) + " >>")
    bindings.extend(name + " <- doc_" + name for name in names)
lines.append("Doc == INSTANCE PlaybackDocument WITH " + ",\n    ".join(bindings))
lines.append("DocumentInvariants ==")
lines.extend("    /\\ Doc!" + name for name in invariants)
Path("PlaybackAuthorities.tla").write_text("\n".join(lines + ["====", ""]))

runtime = (root / "ci.cfg").read_text().split("CONSTRAINTS\n")[0]
for old, new in {
    "SPECIFICATION Spec": "SPECIFICATION PlaybackSpec",
    "  SessionIdValues = {}": '  SessionIdValues = {"session_1"}',
    "  AgentRuntimeIdValues = {}": '  AgentRuntimeIdValues = {"runtime_1"}',
    "  SessionLlmIdentityValues <- SessionLlmIdentityValuesCi": "  SessionLlmIdentityValues <- PlaybackIdentities",
    "  StringValues = {}": '  StringValues = {"session_1", "A", "B"}',
}.items():
    if runtime.splitlines().count(old) != 1:
        sys.exit("changed runtime configuration " + old)
    runtime = runtime.replace(old + "\n", new + "\n")
constants = re.sub(r"^  (\w+) =", r"  doc_\1 =", constants, flags=re.M)
runtime = runtime.replace("INVARIANTS\n", constants + "INVARIANTS\n")
Path("base.cfg").write_text(runtime + "  DocumentInvariants\n  ReplacementOwnsSlot\n  RetiredOwnerGone\n  FailureKeepsDebt\n  ReopenAfterRepair\n  CommittedImageMatches\n")
PY

if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss256m -XX:+UseParallelGC ${JAVA_TOOL_OPTIONS:-}"
fi
run_case() {
  local name="$1" defect="$2" expected="$3" rc=0
  cp base.cfg "$name.cfg"
  if [[ "$expected" == Never* ]]; then
    echo "  $expected" >> "$name.cfg"
  fi
  echo "CONSTANT Defect = \"$defect\"" >> "$name.cfg"
  echo 'CHECK_DEADLOCK FALSE' >> "$name.cfg"
  tlc_run_capped live_playback_composition "$name" "$name.log" \
    -workers "${TLC_WORKERS:-auto}" -noGenerateSpecTE -metadir "$work/$name-states" -config "$name.cfg" live_playback_composition.tla || rc=$?
  if [[ -z "$expected" ]]; then
    if [[ "$rc" == 0 ]] && grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
      grep 'states generated' "$name.log"
      return
    fi
  elif [[ "$rc" == 12 ]] && grep -Fq "Error: Invariant $expected is violated." "$name.log" && grep -Eq '^State 2:' "$name.log"; then
    echo "live playback $name reached $expected"
    return
  fi
  grep -A10 -m1 "^Error:" "$name.log" >&2 || tail -20 "$name.log" >&2
  grep -E "^State | (stage|writer|saved|lost|restarted|bAdmitted) = " "$name.log" | tail -28 >&2 || true
  echo "error: unexpected TLC result for live playback $name (exit $rc)" >&2
  exit 1
}
run_case safety none ""
for witness in CloseFirst ReplacementFirst Overlap Reload FailedReload Interrupted; do
  run_case "$witness" none "Never$witness"
done
if [[ "${1:-}" == --mutants ]]; then
  run_case skipFinal skipFinal RetiredOwnerGone
  run_case wrongOwner wrongOwner ReplacementOwnsSlot
  run_case skipRecovery skipRecovery ReopenAfterRepair
  run_case forgiveFailure forgiveFailure FailureKeepsDebt
fi
