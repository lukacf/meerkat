#!/usr/bin/env bash
# Exercise the generated lifecycle without editing or regenerating it.
set -euo pipefail
spec_dir="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "$spec_dir/../meerkat_machine/tlc_run_cap.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/manual-hold.XXXXXXXX")"
trap 'tlc_run_cap_reap; rm -rf "$work"' EXIT
cp "$spec_dir"/{model,ManualHold}.tla "$work/"
cd "$work"

# Keep the generated Deep input domains and all of its invariants. This
# finite journey has its own end condition. Truncating it at a state bound
# could suppress an unfinished path in the temporal check.
python3 - "$spec_dir/deep.cfg" <<'PY'
from pathlib import Path
import sys

model = Path("model.tla").read_text().splitlines()
variables, = (s for s in model if s.startswith("VARIABLES "))
frame, = (s for s in model if s.startswith("vars =="))
if not variables.startswith("VARIABLES phase, model_step_count, revision, ") or (
    frame != "vars == << " + variables.removeprefix("VARIABLES ") + " >>"
):
    sys.exit("Review the frame preserved by ManualHold.Intact")
config = Path(sys.argv[1]).read_text()
if not (config.startswith("SPECIFICATION Spec\nCONSTANTS\n")
        and config.count("\nINVARIANTS\n") == 1
        and config.count("\nCONSTRAINTS\n") == 1
        and config.endswith("CONSTRAINTS\n  DeepStateConstraint\n")):
    sys.exit("Review the WorkGraph Deep configuration before composing ManualHold")
body = config.removeprefix("SPECIFICATION Spec\n").removesuffix("CONSTRAINTS\n  DeepStateConstraint\n")
Path("hold.cfg").write_text("SPECIFICATION RecoverySpec\n" + body + """  CanResume
  NoBypass
  Entries
  ClaimGates
PROPERTIES
  UsesGeneratedSteps
  EventuallyWorking
""")
PY
# TLC temporal checking uses a single worker for this small graph.
status=0
tlc_run_capped manual_hold_audit recovery "$work/hold.log" \
  -workers 1 -metadir "$work/states" -noGenerateSpecTE \
  -config "$work/hold.cfg" "$work/ManualHold.tla" || status=$?
cat "$work/hold.log"
if [[ "$status" != 0 ]] || ! grep -Fqx 'Model checking completed. No error has been found.' "$work/hold.log"; then
  echo "WorkGraph manual hold recovery did not complete successfully" >&2
  exit 1
fi
