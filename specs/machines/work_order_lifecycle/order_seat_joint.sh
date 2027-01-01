#!/usr/bin/env bash
# Run the generated participants together, retaining their local invariants.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$root/../meerkat_machine/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/order-seat.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$root/order_seat_joint.tla" "$root/../mob_machine/model.tla" "$work/"
cd "$work"

# Separate state per instance, including two different order records.
# Only module headers are renamed. A missing generated operator is a SANY error.
python3 - "$root/.." <<'PY'
from pathlib import Path
import re
import sys

root = Path(sys.argv[1])
def configuration(machine):
    cfg = (root / machine / "ci.cfg").read_text()
    constants, invariants = cfg.split("CONSTANTS\n")[1].split("INVARIANTS\n")
    return constants.splitlines(), invariants.split("CONSTRAINTS\n")[0].split()

base, invariants = configuration("mob_machine")
constants = {line.split()[0]: line for line in base}
constants["StringValues"] = '  StringValues = {"alpha"}'
constants["SetOfStringValues"] = '  SetOfStringValues = {{}, {"alpha"}}'
lines = ["---- MODULE OrderSeatFixture ----", "EXTENDS model"]
for instance, machine in [("X", "work_exchange_lifecycle"), ("D", "work_declared_rows_lifecycle"),
                          ("T", "work_responsibility_lifecycle"), ("S", "work_order_lifecycle"),
                          ("R", "work_order_lifecycle")]:
    text = (root / machine / "model.tla").read_text()
    header = "---- MODULE model ----"
    if not text.startswith(header):
        sys.exit(f"missing generated module {machine}")
    Path(machine + ".tla").write_text(text.replace(header, f"---- MODULE {machine} ----", 1))
    settings, properties = configuration(machine)
    aliases = []
    for setting in settings:
        name, op, value = setting.split(maxsplit=2)
        if name in constants:
            if constants[name] != setting:
                sys.exit(f"incompatible domains for {name}")
            continue
        constants[name] = setting
        lines.append("CONSTANT " + name)
        if op == "<-":
            aliases.append(f"{value} == {instance}!{value}")
    variables, = re.findall(r"^VARIABLES (.+)$", text, re.M)
    bindings = {v: instance.lower() + "_" + v for v in variables.split(", ")}
    lines.append("VARIABLES " + ", ".join(bindings.values()))
    lines.append(instance + "Vars == <<" + ", ".join(bindings.values()) + ">>")
    lines.append(f"{instance} == INSTANCE {machine} WITH " +
                 ", ".join(f"{v} <- {alias}" for v, alias in bindings.items()))
    lines.extend(aliases)
    lines.append(instance + "Invariants ==\n" + "\n".join("    /\\ " + instance + "!" + p for p in properties))
    invariants.append(instance + "Invariants")
Path("OrderSeatFixture.tla").write_text("\n".join(lines + ["====", ""]))
invariants.extend("HostReads OfferSound SeatBound ProvenFeedback ExactUse Reachability".split())
Path("base.cfg").write_text("SPECIFICATION JointSpec\nCONSTANTS\n" + "\n".join(constants.values()) +
                            "\nINVARIANTS\n  " + "\n  ".join(invariants) + "\nCHECK_DEADLOCK FALSE\n")
PY

if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss64m${JAVA_TOOL_OPTIONS:+ $JAVA_TOOL_OPTIONS}"
fi
run_case() {
  local name="$1" expected="$2" rc=0 witness
  cp base.cfg "$name.cfg"
  echo "CONSTANT Defect = \"$name\"" >>"$name.cfg"
  tlc_run_capped order_seat_joint "$name" "$name.log" \
    -workers "${TLC_WORKERS:-1}" -noGenerateSpecTE -metadir "$work/$name-states" \
    -config "$name.cfg" order_seat_joint.tla || rc=$?
  if [[ -z "$expected" && "$rc" == 0 ]] &&
      grep -Fq 'Model checking completed. No error has been found.' "$name.log"; then
    grep -E 'states generated|depth of the complete' "$name.log" | tail -2
    for witness in Split Refused Rebound Recovered AwaitingAccept AwaitingClose Closed Severed Replaced Joined; do
      if ! grep -Fxq "\"Reached$witness\"" "$name.log"; then
        echo "error: order_seat_joint did not reach $witness" >&2
        exit 1
      fi
      echo "order_seat_joint reached $witness"
    done
    return
  fi
  if [[ -n "$expected" && "$rc" == 12 ]] &&
      grep -Fq "Error: Invariant $expected is violated." "$name.log" &&
      grep -Eq '^State 2:' "$name.log"; then
    echo "order_seat_joint $name reached $expected"
    return
  fi
  grep -A10 -m1 '^Error:' "$name.log" >&2 || tail -25 "$name.log" >&2
  grep -E '^State ' "$name.log" | tail -32 >&2 || true
  echo "error: unexpected TLC result for $name (exit $rc)" >&2
  exit 1
}
run_case safety ""
run_case idOnly OfferSound
run_case currentHolder SeatBound
run_case retarget SeatBound
run_case guessedClose ProvenFeedback
run_case staleUse ExactUse
run_case staleSeat ExactUse
