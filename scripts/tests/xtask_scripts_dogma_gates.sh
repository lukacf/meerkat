#!/usr/bin/env bash
# Gate tests for the xtask-scripts dogma remediation rows (#285, #227, #203,
# #296, #266, #221). These are pure shell/make behaviors that do not require a
# cargo build, so they run as a standalone, self-contained gate.
#
# Run: ./scripts/tests/xtask_scripts_dogma_gates.sh [--lane-rows witness|parts|all]
#
# The rows that run the TLC lane over a stand-in tlc are nearly all of this
# script's time: one run of the whole lane is about two thousand stand-in
# runs with the audit runners' own work around each, and those rows run the
# lane five times over. They are two groups, each selected by --lane-rows:
#   witness  the two rows that run the whole lane under a caller's JVM
#            options (two runs of the lane);
#   parts    the rows from "The lane runs as parts" to the end of the audit
#            shards' rows: the lane whole and by part, the census, the
#            exactly-once rows, the runners' own refusals and the watchdog
#            rows (the lane three times over).
# Without the option, or with `all`, both groups run. Every other row runs
# whatever the option says. CI runs the groups as two jobs
# (`make path-classifier-selftest` and `make tlc-lane-selftest`): the two
# together are more than one hosted runner works off in the time a job that
# runs on every pull request should take.
# Within a group the lane's runs are independent processes and run at once.

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

lane_rows_mode=all
while [ "$#" -gt 0 ]; do
  case "$1" in
    --lane-rows)
      case "${2:-}" in
        witness | parts | all) lane_rows_mode="$2" ;;
        *) echo "usage: $0 [--lane-rows witness|parts|all]" >&2; exit 2 ;;
      esac
      shift 2
      ;;
    *) echo "usage: $0 [--lane-rows witness|parts|all]" >&2; exit 2 ;;
  esac
done
# lane_rows <group>: whether this run runs that group of lane rows.
lane_rows() { [ "$lane_rows_mode" = all ] || [ "$lane_rows_mode" = "$1" ]; }

pass=0
fail=0

ok()  { printf '  OK:   %s\n' "$*"; pass=$((pass + 1)); }
bad() { printf '  FAIL: %s\n' "$*"; fail=$((fail + 1)); }

# The synthetic receipts below exercise wiring, not model reachability. The
# parser's independent negative controls must still reject a wrong observation,
# a missing receipt and an action label that is not the operator invoked.
if python3 specs/machines/meerkat_machine/test_audit_admission_trace.py; then
  ok "admission witness receipt parser refuses missing and mismatched evidence"
else
  bad "admission witness receipt parser controls failed"
fi

# pipe_has ARGS...: `grep -q ARGS` for the end of a pipe. It reads its input
# to the end. A `grep -q` there leaves at the first match while the command
# before it may still be writing; that command then dies of SIGPIPE, and
# under `set -o pipefail` the pipeline fails although grep matched, or
# passes behind a `!`. A grep that reads a file or a here-string has no such
# writer and stays `grep -q`.
pipe_has() { grep -c "$@" >/dev/null; }

# ── #285: schema freshness gate must not mutate artifacts while validating ───
# The emitter receives an explicit temp output directory and the
# committed-vs-fresh diff happens against that directory, so the workspace
# tree is never written.
echo "#285 verify-schema-freshness leaves the workspace clean:"
if grep -Fq -- '-- "$FRESH_DIR"' scripts/verify-schema-freshness.sh; then
  ok "emit-schemas receives an explicit temp output directory"
else
  bad "emit-schemas does not receive an explicit temp output directory"
fi
if grep -Fq 'fresh="$FRESH_DIR/$fname"' scripts/verify-schema-freshness.sh \
  && ! grep -Fq 'git show HEAD:"artifacts/schemas/$fname"' scripts/verify-schema-freshness.sh; then
  ok "diff compares committed vs temp-dir fresh, not git-HEAD vs mutated tree"
else
  bad "stale git-HEAD-vs-working-tree comparison still present"
fi

# ── #227: Bazel CARGO_PKG_VERSION is gated and regenerated ───────────────────
echo "#227 Bazel CARGO_PKG_VERSION is gated + regenerated:"
if grep -Fq 'CARGO_PKG_VERSION' scripts/verify-version-parity.sh \
  && grep -Fq -- '-name BUILD.bazel' scripts/verify-version-parity.sh; then
  ok "verify-version-parity.sh asserts BUILD.bazel CARGO_PKG_VERSION"
else
  bad "verify-version-parity.sh does not assert BUILD.bazel CARGO_PKG_VERSION"
fi
if grep -Fq 'scripts/sync-bazel-package-version.sh' Makefile; then
  ok "regen-schemas wires sync-bazel-package-version.sh"
else
  bad "regen-schemas does not regenerate the Bazel CARGO_PKG_VERSION"
fi
# Behavioral: a workspace-version bump without regen makes the parity check fail.
WS_VER=$(grep -m1 -E '^version = "' Cargo.toml | sed -n 's/.*"\([^"]*\)".*/\1/p')
BAZEL_VERS=$(grep -E '"CARGO_PKG_VERSION":' crates/meerkat-machine-codegen/BUILD.bazel \
  | sed -n 's/.*"CARGO_PKG_VERSION": *"\([^"]*\)".*/\1/p' | sort -u)
mismatch=0
while IFS= read -r bv; do
  [ -n "$bv" ] || continue
  [ "$bv" = "$WS_VER" ] || mismatch=1
done <<EOF
$BAZEL_VERS
EOF
if [ "$mismatch" -eq 0 ]; then
  ok "BUILD.bazel CARGO_PKG_VERSION currently matches workspace $WS_VER (sync would fail-close on drift)"
else
  bad "BUILD.bazel CARGO_PKG_VERSION already drifted from workspace $WS_VER"
fi

# ── #203: governance source routes the machine-authority + edge lanes ────────
echo "#203 governance source escalates change-detection lanes:"
if scripts/machine-authority-changed -- crates/xtask/src/rmat_policy.rs >/dev/null; then
  ok "machine-authority-changed exits 0 (changed) for crates/xtask/src/rmat_policy.rs"
else
  bad "machine-authority-changed did not flag crates/xtask/src/rmat_policy.rs"
fi
# The machine and protocol generators both write through generated_files.rs;
# a change there changes what the drift checks compare.
if scripts/machine-authority-changed -- crates/xtask/src/generated_files.rs >/dev/null; then
  ok "machine-authority-changed exits 0 (changed) for the generators' writer crates/xtask/src/generated_files.rs"
else
  bad "machine-authority-changed did not flag the generators' writer crates/xtask/src/generated_files.rs"
fi
if scripts/machine-authority-changed -- crates/meerkat-mob/src/runtime/actor.rs >/dev/null; then
  ok "machine-authority-changed exits 0 (changed) for mob runtime authority"
else
  bad "machine-authority-changed did not flag mob runtime authority"
fi
if scripts/machine-authority-changed -- docs/reference/machine-authority.mdx >/dev/null; then
  ok "machine-authority-changed exits 0 (changed) for machine-authority docs"
else
  bad "machine-authority-changed did not flag machine-authority docs"
fi
for grant_input in crates/meerkat-authorization/src/grants/mod.rs crates/meerkat-authorization-contracts/src/constraints.rs; do
  if scripts/machine-authority-changed -- "$grant_input" >/dev/null; then
    ok "machine-authority-changed protects grant authority input $grant_input"
  else
    bad "machine-authority-changed ignored grant authority input $grant_input"
  fi
done
# The files package binds the generated upload machine and realizes storage effects.
for file_input in crates/meerkat-files/src/lifecycle.rs crates/meerkat-files/src/storage.rs; do
  if scripts/machine-authority-changed -- "$file_input" >/dev/null; then
    ok "machine-authority-changed protects file authority input $file_input"
  else
    bad "machine-authority-changed ignored file authority input $file_input"
  fi
done
# The scoped tool grant machine's production owner and its service apply the
# generated ToolGrantLifecycleMachine inputs.
for tool_grant_input in crates/meerkat-runtime/src/tool_grant/dsl.rs crates/meerkat-runtime/src/tool_grant/service.rs; do
  if scripts/machine-authority-changed -- "$tool_grant_input" >/dev/null; then
    ok "machine-authority-changed protects tool grant authority input $tool_grant_input"
  else
    bad "machine-authority-changed ignored tool grant authority input $tool_grant_input"
  fi
done
for decision_input in crates/meerkat-runtime/src/decision/dsl.rs crates/meerkat-runtime/src/decision/service.rs; do
  if scripts/machine-authority-changed -- "$decision_input" >/dev/null; then
    ok "machine-authority-changed protects durable decision input $decision_input"
  else
    bad "machine-authority-changed ignored durable decision input $decision_input"
  fi
done
for poster_input in scripts/machine-posters/generate-machine-posters.mjs docs/internal/machine-posters/mob_machine.html crates/xtask/src/machine_alphabet.rs scripts/machine-posters-changed; do
  if scripts/machine-posters-changed -- "$poster_input" >/dev/null; then
    ok "machine-posters-changed routes poster input $poster_input to the poster gate"
  else
    bad "machine-posters-changed ignored poster input $poster_input"
  fi
  if scripts/machine-authority-changed -- "$poster_input" >/dev/null; then
    bad "machine-authority-changed routes poster-only input $poster_input to the machine lanes"
  else
    ok "poster-only input $poster_input stays out of the machine lanes"
  fi
done
if scripts/machine-posters-changed -- crates/meerkat-core/src/lib.rs >/dev/null; then
  bad "machine-posters-changed flagged an unrelated path"
else
  ok "machine-posters-changed ignores unrelated paths"
fi
for gate_owner in .github/workflows/ci.yml .github/workflows/cargo.yml Makefile scripts/machine-authority-changed scripts/tests/xtask_scripts_dogma_gates.sh crates/xtask/tests/ci_gate_requires_rmat.rs; do
  if scripts/machine-authority-changed -- "$gate_owner" >/dev/null; then
    ok "machine-authority-changed protects its gate owner $gate_owner"
  else
    bad "machine-authority-changed ignored its gate owner $gate_owner"
  fi
done
# The one TLC install every TLC lane runs (the JDK and the mirrored TLC jar)
# is a machine-authority input: nightly runs only the lane's machine-verify
# part, so a jar or JDK change reaches the audit shards through ci.yml's
# tlc-audits job alone. Another action stays out of the machine lanes.
if scripts/machine-authority-changed -- .github/actions/setup-tlc-ci/action.yml >/dev/null; then
  ok "machine-authority-changed protects the TLC install .github/actions/setup-tlc-ci/action.yml"
else
  bad "machine-authority-changed ignored the TLC install .github/actions/setup-tlc-ci/action.yml"
fi
if scripts/machine-authority-changed -- .github/actions/setup-rust-ci/action.yml >/dev/null; then
  bad "machine-authority-changed routes an action without TLC to the machine lanes"
else
  ok "an action without TLC (.github/actions/setup-rust-ci/action.yml) stays out of the machine lanes"
fi
edge_out=$(printf 'crates/xtask/src/rmat_policy.rs\n' | scripts/buildbuddy-edge-changes --paths-from-stdin)
if printf '%s' "$edge_out" | pipe_has -F 'changed=true'; then
  ok "buildbuddy-edge-changes marks rmat_policy.rs as changed"
else
  bad "buildbuddy-edge-changes ignored rmat_policy.rs"
fi
edge_dogma=$(printf 'docs/architecture/meerkat-dogma.md\n' | scripts/buildbuddy-edge-changes --paths-from-stdin)
if printf '%s' "$edge_dogma" | pipe_has -F 'wasm_changed=true'; then
  ok "buildbuddy-edge-changes mark_all triggers on a dogma doc"
else
  bad "buildbuddy-edge-changes did not mark_all on a dogma doc"
fi
edge_internal_dogma=$(printf 'docs/internal/dogma-audits/PR759-final-ledger.md\n' | scripts/buildbuddy-edge-changes --paths-from-stdin)
if printf '%s' "$edge_internal_dogma" | pipe_has -F 'wasm_changed=true'; then
  ok "buildbuddy-edge-changes mark_all triggers on internal dogma audit docs"
else
  bad "buildbuddy-edge-changes did not mark_all on internal dogma audit docs"
fi
finite_ledger='docs/internal/archive/public-docs-removed-2026-05-11/architecture/finite-ownership-ledger.md'
if scripts/machine-authority-changed -- "$finite_ledger" >/dev/null; then
  ok "machine-authority-changed exits 0 (changed) for finite ownership ledger"
else
  bad "machine-authority-changed did not flag finite ownership ledger"
fi
edge_finite_ledger=$(printf '%s\n' "$finite_ledger" | scripts/buildbuddy-edge-changes --paths-from-stdin)
if printf '%s' "$edge_finite_ledger" | pipe_has -F 'changed=true'; then
  ok "buildbuddy-edge-changes marks finite ownership ledger as changed"
else
  bad "buildbuddy-edge-changes ignored finite ownership ledger"
fi
# Governance baselines are governance truth: a baseline-TOML-only diff must
# escalate both the machine-authority lane and the edge lanes.
for baseline in crates/xtask/rmat-baseline.toml crates/xtask/ownership-baseline.toml; do
  if scripts/machine-authority-changed -- "$baseline" >/dev/null; then
    ok "machine-authority-changed exits 0 (changed) for $baseline"
  else
    bad "machine-authority-changed did not flag $baseline"
  fi
  edge_baseline=$(printf '%s\n' "$baseline" | scripts/buildbuddy-edge-changes --paths-from-stdin)
  if printf '%s' "$edge_baseline" | pipe_has -F 'changed=true'; then
    ok "buildbuddy-edge-changes marks $baseline as changed"
  else
    bad "buildbuddy-edge-changes ignored $baseline"
  fi
done

# ── #296: governance/spec changes route formal/governance checks ─────────────
echo "#296 agent gates route governance/spec changes:"
if grep -Fq 'is_governance_path' scripts/buildbuddy-agent-gate \
  && grep -Fq 'machine-check-drift machine-authority-docs-gate runtime-authority-bypass seam-inventory rmat-audit' scripts/buildbuddy-agent-gate; then
  ok "buildbuddy-agent-gate has governance allowlist + formal gate routing"
else
  bad "buildbuddy-agent-gate missing governance allowlist or formal gate routing"
fi
# Behavioral: a governance-only change is not reported as "no changes" and is
# routed to the governance gate (dry-run avoids invoking cargo/make work).
docs_gate_out=$(scripts/buildbuddy-agent-gate --dry-run -- docs/reference/machine-authority.mdx 2>&1 || true)
if printf '%s' "$docs_gate_out" | pipe_has -F 'machine-check-drift machine-authority-docs-gate runtime-authority-bypass seam-inventory rmat-audit' \
  && ! printf '%s' "$docs_gate_out" | pipe_has -F 'no build-relevant changes detected.'; then
  ok "buildbuddy-agent-gate dry-run routes machine-authority docs to governance gate"
else
  bad "buildbuddy-agent-gate dry-run did not route machine-authority docs"
fi
generated_buildbuddy_gate_out=$(scripts/buildbuddy-agent-gate --dry-run -- crates/meerkat-core/src/generated/protocol_runtime.rs 2>&1 || true)
if printf '%s' "$generated_buildbuddy_gate_out" | pipe_has -F 'machine-check-drift machine-authority-docs-gate seam-inventory rmat-audit' \
  && ! printf '%s' "$generated_buildbuddy_gate_out" | pipe_has -F 'no build-relevant changes detected.'; then
  ok "buildbuddy-agent-gate dry-run routes generated protocol changes to governance gate"
else
  bad "buildbuddy-agent-gate dry-run did not route generated protocol changes"
fi
if grep -Fq '//crates/meerkat-machine-schema:docs_machine_authority_alignment_test' scripts/buildbuddy-bazel-poc \
  && grep -Fq 'docs_machine_authority_alignment' scripts/buildbuddy-ci-full; then
  ok "BuildBuddy machine-authority lanes include machine-authority docs alignment"
else
  bad "BuildBuddy machine-authority lanes omit machine-authority docs alignment"
fi
sdk_gate_out=$(scripts/buildbuddy-agent-gate --dry-run -- sdks/typescript/src/generated/types.ts sdks/python/meerkat/generated/types.py 2>&1 || true)
if printf '%s' "$sdk_gate_out" | pipe_has -F 'verify-schema-freshness verify-sdk-codegen-freshness verify-sdk-event-inventory verify-rpc-surface-alignment verify-rest-surface-alignment' \
  && ! printf '%s' "$sdk_gate_out" | pipe_has -F 'no build-relevant changes detected.'; then
  ok "buildbuddy-agent-gate dry-run routes SDK generated artifacts to generated contract ratchets"
else
  bad "buildbuddy-agent-gate dry-run did not route SDK generated artifacts"
fi
rest_gate_out=$(scripts/buildbuddy-agent-gate --dry-run -- crates/meerkat-rest/src/lib.rs crates/meerkat-rpc/src/session_runtime.rs 2>&1 || true)
if printf '%s' "$rest_gate_out" | pipe_has -F 'verify-schema-freshness verify-sdk-codegen-freshness verify-sdk-event-inventory verify-rpc-surface-alignment verify-rest-surface-alignment' \
  && ! printf '%s' "$rest_gate_out" | pipe_has -F 'no build-relevant changes detected.'; then
  ok "buildbuddy-agent-gate dry-run routes RPC/REST surface changes to generated contract ratchets"
else
  bad "buildbuddy-agent-gate dry-run did not route RPC/REST surface changes"
fi

# ── #266: dogma doctrine mirror is a CI gate ─────────────────────────────────
echo "#266 dogma skill doctrine mirror is gated in CI:"
if grep -E '^ci:' Makefile | pipe_has -F 'sync-meerkat-dogma-skill-docs' \
  && grep -E '^ci-smoke:' Makefile | pipe_has -F 'sync-meerkat-dogma-skill-docs'; then
  ok "ci and ci-smoke both depend on sync-meerkat-dogma-skill-docs"
else
  bad "ci/ci-smoke do not both depend on sync-meerkat-dogma-skill-docs"
fi
if grep -E '^sync-meerkat-dogma-skill-docs:' Makefile >/dev/null; then
  ok "sync-meerkat-dogma-skill-docs Makefile target exists"
else
  bad "sync-meerkat-dogma-skill-docs Makefile target missing"
fi

# The lane rows' two groups are both run.
# --lane-rows selects one group of the rows that run the TLC lane, and a
# group no target ran would drop its rows with every check green. The
# Makefile runs `witness` in path-classifier-selftest (its gates group) and
# `parts` in tlc-lane-selftest; `make ci` and `make ci-smoke` run both
# targets; and CI runs each target in a job of its own (that the CI gate
# requires both jobs is held by the gate's own self-tests).
echo "lane row groups are both run:"
# make_recipe <target>: the recipe lines of that Makefile target.
make_recipe() {
  awk -v target="$1:" '$0 == target || index($0, target " ") == 1 { on = 1; next } on && /^\t/ { print; next } on { exit }' Makefile
}
if make_recipe path-classifier-selftest-gates | pipe_has -F 'scripts/tests/xtask_scripts_dogma_gates.sh --lane-rows witness' \
  && make_recipe tlc-lane-selftest | pipe_has -F 'scripts/tests/xtask_scripts_dogma_gates.sh --lane-rows parts' \
  && make_recipe path-classifier-selftest | pipe_has -E '(^| )path-classifier-selftest-gates( |$)' \
  && grep -E '^ci:' Makefile | pipe_has -E ' path-classifier-selftest( |$)' \
  && grep -E '^ci:' Makefile | pipe_has -E ' tlc-lane-selftest( |$)' \
  && grep -E '^ci-smoke:' Makefile | pipe_has -E ' path-classifier-selftest( |$)' \
  && grep -E '^ci-smoke:' Makefile | pipe_has -E ' tlc-lane-selftest( |$)' \
  && grep -Fxq '        run: make path-classifier-selftest' .github/workflows/ci.yml \
  && grep -Fxq '        run: make tlc-lane-selftest' .github/workflows/ci.yml; then
  ok "the witness and parts groups of the lane rows each have a Make target, make ci and ci-smoke run both, and CI runs each in a job"
else
  bad "a group of the lane rows has no Make target, is left out of make ci or ci-smoke, or runs in no CI job"
fi

# ── #221: TLC lane fails closed when tlc is absent ───────────────────────────
echo "#221 machine-verify TLC lane fails closed without tlc:"
if grep -Fq 'tlc not on PATH but this lane advertises TLC-backed verification' \
    crates/xtask/tests/machine_verify_all_tlc_test.sh \
  && grep -Fq 'MACHINE_VERIFY_TLC_DRIFT_ONLY' crates/xtask/tests/machine_verify_all_tlc_test.sh \
  && grep -Fq 'JAVA_TOOL_OPTIONS' crates/xtask/tests/machine_verify_all_tlc_test.sh \
  && grep -Fq -- '-Xss256m' crates/xtask/tests/machine_verify_all_tlc_test.sh \
  && grep -Fq -- '-XX:+UseParallelGC' crates/xtask/tests/machine_verify_all_tlc_test.sh; then
  ok "TLC test fails closed unless explicitly downgraded and gives direct witnesses the canonical JVM policy"
else
  bad "TLC test silently downgrades without tlc or omits the canonical JVM policy for direct witnesses"
fi
if grep -Fq 'fails closed when tlc is absent' scripts/buildbuddy-doctor; then
  ok "buildbuddy-doctor no longer blesses the silent no-TLC fallback as TLC"
else
  bad "buildbuddy-doctor still blesses the no-TLC drift fallback as machine-verify/TLC"
fi
# Behavioral: invoke the TLC test with tlc removed from PATH; it must exit 1
# (fail closed) rather than exit 0. We point it at a dummy xtask binary that is
# never reached because the tlc guard fires first.
if ! command -v tlc >/dev/null 2>&1; then
  set +e
  PATH="/usr/bin:/bin" bash crates/xtask/tests/machine_verify_all_tlc_test.sh /bin/true >/dev/null 2>&1
  rc=$?
  set -e
  if [ "$rc" -ne 0 ]; then
    ok "TLC test exits non-zero ($rc) when tlc is absent and drift-only opt-in is unset"
  else
    bad "TLC test exited 0 without tlc (fail-open laundering)"
  fi
else
  ok "tlc present on PATH; fail-closed branch not exercised in this environment"
fi

# Behavioral: the bounded witness is launched directly rather than through
# xtask, so the wrapper itself must preserve caller JVM options while supplying
# the canonical stack/GC defaults. A fake tlc captures the child environment;
# the host `true` binary stands in for the final xtask sweep after the witness
# succeeds.
tlc_env_tmp="$(mktemp -d "${TMPDIR:-/tmp}/machine-verify-java-options.XXXXXX")"
trap 'rm -rf "$tlc_env_tmp"' EXIT

# Keep these expectations independent of the runners. Their real config
# writers still run. The stand-in refuses an unlisted case or a mismatched
# defect, and the shard check below compares every line the runners report.
# joint_contract SHARD MODEL marks|traces "witness ..." defect:invariant ...
export TLC_JOINT_FIXTURES="$tlc_env_tmp/joints"
mkdir "$TLC_JOINT_FIXTURES"
joint_contract() {
  local shard="$1" model="$2" kind="$3" witnesses="$4" item name check cfg label
  local dir="$TLC_JOINT_FIXTURES/$2"
  shift 4
  mkdir "$dir"
  echo "$shard" > "$dir/shard"
  echo "1 states generated ($model safety)" > "$dir/expected"
  if [ "$kind" = marks ]; then
    if [ "$model" = dispatch_joint ]; then
      echo "none $witnesses" > "$dir/safety.cfg"
    else
      echo "safety $witnesses" > "$dir/safety.cfg"
    fi
    for name in $witnesses; do
      echo "$model reached $name" >> "$dir/expected"
    done
  elif [ "$kind" = traces ]; then
    echo "none" > "$dir/safety.cfg"
    for name in $witnesses; do
      cfg="$name" label="$name" check="Never$name"
      case "$model" in
        runtime_admission_joint) cfg="$check" label=none ;;
        instruction_placement_joint) check=Unreached ;;
      esac
      echo "none $check" > "$dir/$cfg.cfg"
      echo "$model $label reached $check" >> "$dir/expected"
    done
  else
    bad "unknown joint witness kind for $model: $kind"
    return 1
  fi
  for item in "$@"; do
    name="${item%%:*}" check="${item#*:}" cfg="${item%%:*}"
    if [ "$model" = runtime_admission_joint ]; then cfg="$check"; fi
    echo "$name $check" > "$dir/$cfg.cfg"
    echo "$model $name reached $check" >> "$dir/expected"
  done
}
joint_contract audits-ax recovery_joint marks \
  "Preview Repaired Held Receipted Unavailable StaleReview LateReceipt StaleRows LostReply Restarted \
   Continue Completed Stopped Absent ArchiveHeld ForeignLease OtherRun LeaseChange Writer LaterReceipt \
   WrongRun Swapped ArchiveIdle ArchiveRetired StoppedWithoutLease NotHeld ReplacedCandidate StaleRuntime \
   MatchesCandidateMissingRow MatchesCandidateIdle MatchesCandidateRetired MatchesCandidateStopped \
   DivergesFromCandidateMissingRow DivergesFromCandidateIdle DivergesFromCandidateRetired DivergesFromCandidateStopped \
   PrefixReplayMissingRow PrefixReplayIdle PrefixReplayRetired PrefixReplayStopped \
   OrdinaryMatchesCandidate OrdinaryDivergesFromCandidate OperatorMatchesCandidate OperatorDivergesFromCandidate \
   AfterCrashMatchesCandidate AfterCrashDivergesFromCandidate CompletedStopped InterruptedRetired CandidateRun \
   ReceiptRace NoWitness WrongSequence WrongIds WrongReceipt WrongTarget WrongHead CompleteRetire AlreadyArchived \
   OrdinaryReplay OperatorReplay" \
  substituteReview:ExactReview staleReceipts:ReceiptFence requeueAfterCommit:OneBoundary \
  staleRows:CurrentVersions forceRetired:PhysicalObservation wrongLease:ArchiveAuthority miskey:ProofIdentity \
  postCommitProbe:RetainsCommitted anyLease:ArchiveAuthority skipAbsence:ReceiptFence \
  acceptMatch:PriorFence acceptDivergence:PriorFence acceptStale:RetainsCommitted reviveOnRestart:ArchiveAuthority
joint_contract audits-an job_recipient_joint marks \
  "EmptyThenOrigin LegacyOrigin DistinctJobs LostInsert LostEffect LostThenRefused LostThenUnavailable HoldBeforeBind RepointBeforeBind RepointAfterLoss ReturnToOriginal PeerFirst OriginFirst Mixed LegacyHeld" \
  inventOrigin:ExactAudience dropLegacy:ExactAudience skipEmpty:EmptyCanAdvance \
  crossAck:AcknowledgedOnlyAfterCommit producerAdvance:OnlyGroupsAdvance retrySuccessor:OneSessionPerEffect \
  movePeer:ExactBoundSession staleRoute:CurrentAtEntry falseReceipt:SettlementHasEvidence \
  creditPrior:SettlementHasEvidence skipPreCheck:ValidatedPreparation allowLegacy:KnownSessionOnly
joint_contract audits-as runtime_admission_joint traces \
  "Recovered DeadlineReplay Misfired KnownReplay StaleRecovery Rejected RenewedInFlight ReclaimedInFlight \
   ResidentReplay ResidentLate LegacyHeld MissingBound \
   LegacyStartedMissing LegacyLateMissing LegacyAcceptedMissing \
   SweepBeforeReceipt SweepOnReplay SweepBeforeAwait SweepWithWaiter SweepAtCommit FastRefusal LateRefusal SweepOnAbsence \
   MaterializedSuccess MaterializedDeleted MaterializedReceiptRace MaterializedWithheld MaterializedReclaimed \
   ReplyBindDeleted ReplyBindSuccess CompetingRecovery" \
  staleReply:CurrentTicket staleClock:NoLateRetry unavailableAsFailure:UnavailableDefers \
  unavailableAsAbsent:ProvenAbsence secondKey:OneAdmission wrongInput:ExactAcknowledgement \
  acceptIsCompletion:NoPrematureTerminal retagCall:OriginalTicket oldExpiry:CurrentLease \
  retargetFresh:NoResidentRetarget retargetLate:NoForeignAbsence rebindLegacy:LegacyUnproven \
  missingIsAbsent:BoundMissingCustody \
  startedNotResident:StartedMissingCustody acceptedNotResident:AcceptedMissingCustody \
  dropAccepted:PendingAdmission dropAwait:AwaitAfterSweep stalePin:PinnedRefusal \
  lateReceipt:SingleTerminalReceipt receiptOnNoop:NoReceiptOnNoop absenceAsFailure:AbsencePreservesSweep \
  splitBind:PairedBinding staleBind:BindClaim requirePublication:BoundWaiter \
  stripPendingGuard:PendingBinding stripClaimedGuard:ClaimedBinding
joint_contract audits-ab dispatch_joint marks \
  "Both LateRevoke Cancelled Family NonOverlap Revoked After Delayed Forward Revision Stale ReplacedGate Due" \
  split:NoSplitEntry staleVersion:CheckedEarlier omitCalled:CalledRequired omitBound:BoundRequired \
  oldClock:BeforeDeadline oldGate:GateAtEntry oldRevision:GateAtEntry phaseOnly:CurrentAtEntry \
  oldRun:CurrentAtEntry endSuccessor:SuccessorIntact
joint_contract audits-ao council_fork_joint marks \
  "FencedRetry BoundJob LostCreate ReplacedAfterCheck PendingReplay ReleaseAfterDebt SealedDebt OriginalDigest \
   LostHostReply LostHostWrite PersistedHost UnavailableHost SuccessorStillAttached MissingReference BothSlots RetiredLocalReplay \
   RegisteredReply CancelledDelivery CancelledClaim ReservedJoin AbsentInsert RecoveredInsert RecoveredClaim \
   LoserExecutes LoserDenied SealDuringClaim InlineReplay" \
  roster:ExactDestroy skipFence:ExactDestroy pendingReplay:ExactRelease wrongRelease:ExactRelease \
  rebindClaim:ClaimFenced ignoreDebt:SettlementHasEvidence earlyTerminal:StableOutcome taskError:StableOutcome \
  otherJob:ExactDelivery resnapshot:ExactDelivery \
  prematureDestroy:StoredBeforeDestroy foreignReservation:ForeignReservationIntact \
  creditSuccessor:SettlementHasEvidence omitSlot:SettlementHasEvidence wrongScope:ExactHostReceipt \
  requireBinding:LocalReplayEnabled \
  earlyPromise:TruthfulPromise afterClaim:TruthfulPromise promiseAmbiguous:TruthfulPromise \
  omitRetryId:ExactAdmission promiseJoin:JoinHasNoJob promiseLoser:JoinHasNoJob \
  waitForSeal:JoinCanAnswer waitRival:JoinCanAnswer waitPublished:CanPublish \
  cancelDrops:CancellationKeepsOwner abandonDelivery:CancellationKeepsOwner
joint_contract audits-au flow_joint marks \
  "Unavailable ForeignFailure ForeignRun MissingRun StaleAbandon Fenced RecoveredFailure LateRun ReplacedAfterEvidence ReplacedBeforeAbandon FreshRetry PolicyRefusal IndependentClose RecoveredClosure \
   FenceWon PendingFailure Compensating Compensated PersistedLate" \
  secondBegin:OneRealizer staleAbandon:ExactFailure missingMeansFailed:ExactFailure \
  foreignFailure:ExactFailure omitRecovery:RecoveryEnabled otherRun:ExactRun missingRun:ExactRun \
  otherEvidence:ExactEvidence staleClose:FreshClose bypassPolicy:GraphOwnsClosure \
  dispatchAbandoned:FailureFenced dropRunFailure:RecoveryEnabled preferRun:ExactFailure
joint_contract audits-ae attention_retry_joint marks \
  "Confirmed Repaired Missed LostReply Readers Fresh Retained OtherSession Memory Legacy Unreadable Moved Absent \
   ReplacedPending ReplacedAtDoor ReopenedAtDoor" \
  sessionOnly:SameHistory storePresent:RetainedOnly bypassWitness:ConfirmedStart newKey:OneInput \
  wrongReceipt:ReplayIsExact followWake:NoRetarget carryApproval:NoBorrowedApproval
joint_contract audits-ay wait_timer_joint traces \
  "TimeoutFirst CloseFirst Recovery Redrive LostOutage Reduced EarlyDenied AgedDenied AgedAbsent DispatchRace GuardedFinish ClaimedDelete Orphan Replacement \
   ReleasedCarrier UnknownCarrier StaleUnpaid StaleSettled DuplicateUnpaid DuplicateSettled" \
  guessGranted:EvidenceRequired guessDenied:EvidenceRequired staleAbsence:EvidenceRequired \
  loseRetry:CanRecover skipLost:CanRecover dropReduced:CanRecover rekey:PaidOnlyOnce \
  dropOwner:WaitDebtProtected staleCensus:NoRunningDeletion \
  ignoreRevision:NoReplacementDeletion guessOrphan:PositiveOrphanEvidence \
  assumeReleased:CarrierRequiresBinding pointerMismatch:CarrierRequiresSettlement
joint_contract audits-ap order_seat_joint marks \
  "Split Refused Rebound Recovered AwaitingAccept AwaitingClose Closed Severed Replaced Joined" \
  idOnly:OfferSound currentHolder:SeatBound retarget:SeatBound guessedClose:ProvenFeedback staleUse:ExactUse \
  staleSeat:ExactUse
joint_contract audits-aq instruction_placement_joint traces \
  "Recorded Replaced Rebound Released Superseded Retry Lost Applied Revoked" \
  Legacy:ExactFeedback OldSeat:ExactFeedback OldBinding:ExactFeedback OldAttempt:ExactFeedback \
  Lower:ExactFeedback Higher:ExactFeedback StampCurrent:ExactFeedback Stale:ExactFeedback Resume:RunBoundary

# The fake reports TLC's success line: the lane's direct audit runners
# (durable_in_turn_steer_audit.sh, live_context_outbox_audit.sh) require it
# before they accept a run. live_context_outbox_audit.sh also requires each of
# its goals to be reported violated, so the fake reports those too.
# durable_in_turn_steer_audit.sh also requires AuditLateNeverJoins reported
# violated once per content input kind, and AuditCapacityRefusalNeverReached
# reported violated under a run contributor bound of one. Its recovery scene
# (--recovery-scene --mutants) requires the success line for three runs,
# AuditLateNeverJoins violated for the row that never left its lane, and
# AuditLateHoldsNoClass or AuditGovernedRecoveredInputHoldsNoClass violated
# for each seeded defect.
# live_unregister_cleanup_audit.sh also walks a TLC state-graph dump
# (-dump dot <base>), so the fake writes a one-state graph whose state is
# unregistered.
# live_media_health_audit.sh also requires a non-empty trace for each goal and
# firing run, so the fake prints one trace state.
# continuity_witness_audit.sh (work_attention_continuity_witness) requires
# the success line and status 0 for its whole-space run, and for each
# witness run and each seeded defect exactly one whole violation line for
# the run's own name and a TLC exit status that is neither 0 nor the cap's 3.
# The list below reports every line on every run with status 0, which cannot
# serve it. So a run of that module is answered before anything else, from
# the run's own config: safety.cfg gets the success line and status 0; any
# other config must name exactly one audit property (a line of its own, two
# spaces and a name that starts with Audit or NotAuditWitness, other than
# the state constraint), and that violation is reported, alone, with TLC's
# status for its kind (13 for an action property, which such a config lists
# under PROPERTIES, 12 for an invariant); a config that names none or more
# than one fails the stand-in. For this runner the stand-in therefore shows
# that each run is made and judged, never which violation TLC would report:
# no name of that audit is listed here, and a witness or property it gains
# needs no entry.
# live_context_causal_tail_batch_audit.sh requires its four goals violated,
# and with --mutants each seeded defect's property violated.
# live_close_replay_audit.sh requires its seven goals and its six firing
# properties violated, each with a non-empty trace, and with --mutants each
# of its six seeded defects' invariant or action property violated.
# run_start_hold_audit.sh requires each of its nine reachability witnesses
# (seven in its main run, two in its reasons run) to be reported violated.
# retained_run_settle_audit.sh requires its fifteen witnesses violated, and
# with --mutants each seeded defect's action property violated.
# requeue_across_stop_audit.sh requires each of its fifteen reachability
# witnesses to be reported violated.
# materialization_rollback_keep_audit.sh requires each of its eleven
# reachability witnesses violated, and with --mutants each seeded defect's
# invariant, the generated keep_unregister_only_without_live_input among them.
# live_delegation_worker_start_after_close_audit.sh requires its two goals to
# be reported violated.
# live_delegation_admitted_start_after_close_audit.sh requires its fifteen
# goals violated, and with --mutants its nine unreachable-goal mutants' runs
# to end without an error (the success line above) and its six other
# mutants' invariants violated.
# live_context_result_barrier_audit.sh requires its four goals violated (a
# result delivered with a replay still queued, a result delivered behind a
# failed summary, a failed bootstrap's forgone prefix, the queued row
# delivered behind a failed summary), and with --mutants its two
# unreachable-goal mutants' runs to end without an error (the success line
# above) and its summary-dropped mutant to violate AuditResultFollowsSummary.
# peer_request_maps_audit.sh requires its six witnesses reported violated,
# and with --mutants each seeded defect's property or invariant violated.
# peer_send_record_audit.sh requires its nineteen witnesses reported
# violated, and with --mutants each seeded defect's property or invariant.
# owner_reload_audit.sh requires all 130 operation and marker combinations.
# Each seeded change must produce its own diagnostic and TLC exit status.
# recovery_discarded_cursor_audit.sh requires its eleven witnesses reported
# violated, and with --mutants each seeded defect's action property.
# mob_operator_grant_audit.sh requires each of its seven reachability
# witnesses violated, and with --mutants each seeded defect's property or
# invariant.
# tool_grant_gate_audit.sh requires each of its ten reachability witnesses
# violated, and with --mutants each of its nine seeded defects' property or
# invariant.
# no_action_declaration_audit.sh requires each of its twenty-one reachability
# witnesses violated, and with --mutants each of its eighteen seeded defects'
# property or invariant.
# generation_highwater_audit.sh requires each of its six reachability
# witnesses violated, the success line for its reset run and its reset
# witness violated, and with --mutants each seeded defect's property or
# invariant (its two reset mutants' target invariants among them); its
# exact-successor mutant needs the success line above.
# member_lifecycle_audit.sh requires a final distinct-state count at or
# above its floor, a coverage block in which each of its covered actions
# generated a state, its five state witnesses and four step witnesses
# violated, and with --mutants its unguarded mutant's property violated, its
# plain-ordering mutant's evaluation error, its two replay mutants' generated
# invariants violated, its two RetireAtScope mutants' invariants violated,
# its mint mutant's action property violated, its three destroyed-runtime
# mutants' action property violated, its two member work cancel mutants'
# action property violated, its two RetireAbsent mutants'
# invariant violated, and its two stale-abandonment mutants' invariant
# violated.
# member_residency_audit.sh requires a final distinct-state count at or above
# each run's floor, a coverage block in which each covered action of its
# twelve runs generated a state and its fifty-four witnesses violated; the lane
# runs it without --mutants, whose refusal lines are listed for a run by hand.
# One of its arms is printed as TLC prints an application with a state-level
# argument, with the location suffix "(L C L C)" before the ">", so the
# runner's coverage parsing stays pinned to that form.
# empty_resume_residency_audit.sh requires its six witnesses violated, and
# with --mutants each seeded defect's invariant or property violated.
# completion_carry_audit.sh requires its seven witnesses violated (each as
# an invariant), and with --mutants each of its nine seeded defects'
# invariant or action property violated.
# starter_continuation_chain_audit.sh requires its twelve witnesses violated,
# and with --mutants each of its twenty-seven seeded defects' invariant or action
# property violated.
# operation_starter_job_audit.sh requires its sixteen witnesses violated (ten
# as action properties, six as invariants), and with --mutants each of its
# forty-one seeded defects' invariant or action property violated.
# switch_turn_withdrawal_audit.sh requires its seven witnesses violated, and
# with --mutants each seeded defect's property or invariant violated.
# durable_tail_classification_audit.sh requires its Ready witness violated,
# and with --mutants each seeded defect's target invariant violated.
# durable_tail_recovery_ownership_audit.sh requires its four witnesses
# violated, and with --mutants each seeded defect's target invariant violated.
# entered_step_audit.sh (approval_lifecycle) requires a final distinct-state
# count at or above its floor, a coverage block in which each of its covered
# actions (of module entered_step_audit) generated a state, its three
# witnesses violated, and with --mutants each seeded defect's invariant or
# property violated.
# source_credential_publication_audit.sh (auth) requires each of its nine
# reachability witnesses violated.
# stored_publication_adoption_audit.sh (auth) requires its two witnesses
# violated, and with --mutants each seeded defect's invariant or action
# property violated.
# tool_grant_expiry_audit.sh (tool_grant_lifecycle) requires its fifteen
# witnesses violated, and with --mutants each seeded defect's invariant or
# action property violated.
# identity_entry_audit.sh (mob_machine) requires a final distinct-state count
# at or above each of its nine runs' floors, a coverage block in which each
# covered action of every run generated a state, its eighty-seven step
# witnesses and six state witnesses violated, and with --mutants its
# reconcile mutant's generated invariant, its probe mutant's invariant, its
# adoption mutant's invariant or property, its unlisted adoption and
# unadopted retirement mutants' target action properties, its replay,
# archive and destroy mutants' generated invariants, its rotation, seat,
# respawn, preserving-archive, takeover and host-adopted archive mutants'
# action properties, its declared apply
# mutants' generated invariants (the in-flight seal mutant's run with its
# target invariant alone), totality invariants and action properties
# (one per declared apply invariant, property and guard; the reset
# mutant's run with its target property alone), and its forced
# destroy mutants' generated invariants violated.
# input_controller_hold_audit.sh requires its nine witnesses violated, and
# with --mutants each seeded defect's property or the generated
# input_controller_holds_are_kept_unstaged_governed_inputs invariant violated.
# durable_decision_audit.sh requires a final distinct-state count at or above
# its floor, a coverage block in which each of its covered actions (of module
# durable_decision_audit) generated a state, its twenty-eight witnesses violated,
# and with --mutants each seeded defect's invariant violated (the generated
# first_presentation_is_a_reading included).
# The joint decision and stopped writer runners require a clean safety run and a trace with
# exit 12 and the expected invariant for each defect. Identity checks
# reachability marks in the safety run. The grant and writer runners check separate
# witness traces with exit 12.
# approval_grant_audit.sh (grant_authority) requires a final distinct-state
# count at or above its floor, a coverage block in which each of its covered
# actions (of module approval_grant_audit) generated a state, its fifteen
# witnesses violated, and with --mutants each seeded defect's invariant
# violated.
# instruction_boundary_audit.sh (session_document) requires its seven
# witnesses violated, and with --mutants each seeded defect's target
# invariant violated.
# created_identity_audit.sh (mob_machine) requires a final distinct-state
# count for each of its eighteen runs (at or above the floor of each
# measured one), a coverage block in which each covered action of every run
# generated a state (an arm a run fires only through a named wrapper read
# under the wrapper's name, by the runner's closed alias table: the
# wrappers print so below, and a check further down drops each wrapper's
# line in turn), its one hundred and twenty-two
# step witnesses violated, and with --mutants each seeded defect's generated
# invariant, audit invariant, totality invariant or action property
# violated and its created_custody_local_kept, recovered_removal_unmarked,
# accepted_ladder_refused, stale_session_spares_no_external and
# stale_session_spares_no_entry mutants' runs to end without an error (the
# success line below).
# activation_body_retirement_audit.sh (session_document) requires its three
# witnesses violated, and with --mutants each seeded defect's target
# invariant violated.
# operator_instruction_delivery_audit.sh (mob_machine) requires a final
# distinct-state count for its write, seat, fork and attempt runs, a
# coverage block in which each covered action of every run generated a state
# (the replay and the end of an identity's life read under their wrappers'
# names, AuditReplay and AuditEndLife, by the runner's closed alias table),
# its nineteen step witnesses and five state witnesses violated, and with
# --mutants each of seventeen seeded defects' target invariant or action
# property violated and its live-only delivery and bound-only release
# mutants' runs to end without an error (the success line above).
# superseded_ack_retention_audit.sh (schedule_lifecycle) requires its three
# witnesses violated, and with --mutants each seeded defect's invariant
# violated.
# writer_fence_audit.sh (host_store_writer_fence) requires its seventeen
# witnesses violated, and with --mutants each seeded defect's invariant or
# action property violated.
# member_dispatch_admission_audit.sh (mob_machine) requires a coverage block
# in which each of its four covered Running arms generated a state, its
# Running witness violated, and with --mutants each seeded defect's target
# invariant violated.
# custody_end_audit.sh (grant_authority) requires its four witnesses
# violated, and with --mutants each seeded defect's target invariant or
# action property violated.
# requester_batch_audit.sh requires the success line for its three requester
# safety runs and its three order safety runs, its four witnesses
# (AuditLateNeverJoins twice, AuditLateNeverRunsAlone,
# AuditEarlyNeverRunsAlone) violated, and with --mutants
# AuditLateNeverInBatchRun or AuditRunsShareOneKey violated for each seeded
# requester defect and the action property AuditSteerLaneFifo violated for
# each seeded order defect.
# durable_multi_steer_audit.sh requires the success line for its two safety
# runs, its six witnesses (AuditEarlyNeverAllRetainedAtFirstBoundary twice,
# AuditHeadNeverRecalledWithOthersRetained,
# AuditMiddleNeverRecalledWithOthersRetained,
# AuditNeverMixedOutcomesAtFirstBoundary,
# AuditAfterNeverJoinsTheNextBoundary) violated, and with --mutants
# AuditJoinNotBeforeItsBoundary, AuditRecalledNeverJoined and the action
# property AuditRecallKeepsTheOthers violated, one for each seeded defect.
# peer_message_supersede_audit.sh requires the success line for its seven
# safety runs and its three controls, its sixteen witnesses
# (AuditEarlyNeverSuperseded six times, AuditLateNeverBesideTakenEarly,
# AuditLateNeverBesideJoinedEarly, AuditLateNeverQueued twice,
# AuditNeverBothLost, AuditChainNeverAllLost and
# AuditLateNeverTakenBesideWaitingEarly four times) violated, and with
# --mutants each of its fourteen seeded defects' invariant or action property
# violated (AuditPlanOnlyForUnreadTracked, AuditNoPlanForTracked,
# AuditTakenNeverSuperseded, AuditSupersedeOnlyPlanned,
# AuditJoinedNeverSuperseded, AuditSupersededOnlyAtAccept,
# AuditGhostNeverTracked, AuditNothingSuperseded, AuditAdmissionRuntimeMatchesPhase).
# operator_notice_audit.sh requires the success line for its safety run, its
# eight witnesses violated, and with --mutants one violation for each of its
# eight seeded defects: AuditNoticeOrigin (a notice admitted whatever its
# origin), the action property AuditAcknowledged (an acknowledgement for an
# input no run took; a recovery that drops the acknowledgement), the action
# property AuditTold (a recovery that re-enters a told notice as pending),
# AuditNoticesBeforeOrdinaryWork or the action property
# AuditNoticeKeepsItsPlace (a deferral, and a staging refusal, that move a
# notice), AuditNotToldNeverForAToldNotice (a "not told" answer for a
# told notice), and AuditNoticeKeepsTheQueueLane (a lane change that takes a
# notice).
# attention_turn_start_audit.sh (work_attention_lifecycle) requires the
# success line and status 0 for its quiet-world run and its three
# whole-space runs, and for each witness run and each seeded defect exactly
# one whole violation line for the run's own name and a TLC exit status
# that is neither 0 nor the cap's 3. The list below reports every line on
# every run with status 0, which cannot serve it. So a run of that module
# is answered before the list, from the run's own config: the runner ends
# the config of a witness or seeded-defect run with a comment line that
# names the violation it expects (TLC reads past it), and that violation
# is reported, alone, with TLC's status for its kind (12 for an invariant,
# 13 for an action property). A config named safety-*.cfg without such a
# line gets the success line and status 0; any other config fails the
# stand-in. For this runner the stand-in therefore shows that each run is
# made and judged, never which violation TLC would report: no name of
# that audit is listed here, and a witness or property it gains needs no
# entry.
# work_order_lifecycle_audit.sh (work_order_lifecycle) requires the success
# line for its whole-space run and each witness of its list violated; the lane
# runs its three parts without --mutants, so no line of its seeded defects is
# listed here.
# guidance_region_audit.sh (session_document) requires the success line for
# its whole-space run, each witness of its list violated, and with --mutants
# each seeded defect's target invariant violated (the generated
# guidance_state_maps_lockstep among them).
printf '%s\n' \
  '#!/bin/sh' \
  'case "$*" in *"tool_grant_joint.tla"|*"approval_joint.tla"|*"identity_joint.tla"|*"stopped_writer_dispatch.tla"|*"dormant_demand.tla")' \
  '  for arg in "$@"; do case "$arg" in *.cfg) cfg="$arg" ;; *.tla) model="${arg%.tla}" ;; esac; done' \
  '  case "$model/$cfg" in' \
  '    */safety.cfg)' \
  '      echo "Model checking completed. No error has been found."; echo "1 states generated ($model safety)"' \
  '      if [ "$model" = identity_joint ]; then' \
  '        for mark in QueuedRead LateWrite LostQueue Recovered PendingLate OtherDigest OtherDecision Policy Expired Refused Replay RestoredCommit RestoredAbsence LostCommit ReplacementMiss ReplacementHit StaleOperation; do' \
  '          printf "\"Reached%s\"\n" "$mark"' \
  '        done' \
  '      fi; exit 0 ;;' \
  '    dormant_demand/substitute.cfg) expected=DemandRespected ;;' \
  '    dormant_demand/assumeRunning.cfg|dormant_demand/pathOnly.cfg) expected=ReadIsCurrent ;;' \
  '    dormant_demand/timeoutBusy.cfg|dormant_demand/ignoreActor.cfg|dormant_demand/ignoreAttempt.cfg) expected=PendingHolds ;;' \
  '    dormant_demand/skipCensus.cfg) expected=ListedBeforeWork ;;' \
  '    dormant_demand/stall.cfg) expected=CanProgress ;;' \
  '    dormant_demand/earlyRetire.cfg) expected=ExitFirst ;;' \
  '    dormant_demand/disableStopped.cfg)' \
  '      grep -FxA1 "RequestLoadDormantStopped(trigger, arg_begin) ==" model.tla | grep -Fxq "    /\\ FALSE" || exit 2' \
  '      expected=AnswersExist ;;' \
  '    tool_grant_joint/idOnly.cfg) expected=ExecutionHasReceipt ;;' \
  '    tool_grant_joint/activeOnly.cfg) expected=ReceiptNeverLost ;;' \
  '    tool_grant_joint/dropPending.cfg) expected=UnreadableKeepsPermit ;;' \
  '    approval_joint/skipDebt.cfg) expected=CleanupPrecedesEffects ;;' \
  '    approval_joint/controllerOnly.cfg|approval_joint/skipSubject.cfg) expected=ExecutionRequiresChild ;;' \
  '    approval_joint/usableOnly.cfg) expected=IssuedChildSurvives ;;' \
  '    approval_joint/earlySettlement.cfg) expected=SettledAfterUndo ;;' \
  '    identity_joint/cachedClock.cfg) expected=PermitAdmittedInTime ;;' \
  '    identity_joint/snapshot.cfg) expected=WriteKeepsPermit ;;' \
  '    identity_joint/skipConsent.cfg|identity_joint/skipDigest.cfg) expected=ExecutionHasExactReceipt ;;' \
  '    identity_joint/dropPending.cfg|identity_joint/loseCommit.cfg|identity_joint/forgetRestored.cfg|identity_joint/acceptReplacement.cfg|identity_joint/releaseReplacement.cfg|identity_joint/relabelOperation.cfg) expected=PendingKeepsPermit ;;' \
  '    stopped_writer_dispatch/firstLostOnly.cfg|stopped_writer_dispatch/eagerGrant.cfg|stopped_writer_dispatch/retryLostOnly.cfg|stopped_writer_dispatch/publishLostOnly.cfg) expected=AuthorizedSend ;;' \
  '    stopped_writer_dispatch/versionOnly.cfg) expected=OnlyLandedAccepted ;;' \
  '    stopped_writer_dispatch/disable*.cfg)' \
  '      case "$cfg" in' \
  '        disableLive.cfg) arm=DispatchBatchLive ;;' \
  '        disableStopped.cfg) arm=DispatchBatchNotLiveStopped ;;' \
  '        disableStale.cfg) arm=DispatchBatchStale ;;' \
  '        *) exit 2 ;;' \
  '      esac' \
  '      grep -FxA1 "$arm(pinned, in_window) ==" model.tla | grep -Fxq "    /\\ FALSE" || exit 2' \
  '      expected=DispatchAnswered ;;' \
  '    stopped_writer_dispatch/ignoreToken.cfg)' \
  '      grep -FxA2 "DispatchBatchLive(pinned, in_window) ==" model.tla | grep -Fxq "    /\\ in_window" || exit 2' \
  '      expected=StaleTokenDenied ;;' \
  '    stopped_writer_dispatch/ignoreClock.cfg)' \
  '      grep -FxA2 "DispatchBatchLive(pinned, in_window) ==" model.tla | grep -Fxq "    /\\ (token = pinned)" || exit 2' \
  '      expected=AuthorizedSend ;;' \
  '    *) expected="Never${cfg%.cfg}"; grep -qx "INVARIANT $expected" "$cfg" || exit 2 ;;' \
  '  esac' \
  '  echo "Error: Invariant $expected is violated."; echo "State 2: witness"; exit 12 ;; esac' \
  'case "$*" in *"_joint.tla")' \
  '  for arg in "$@"; do case "$arg" in *.cfg) cfg="$arg" ;; *.tla) model="${arg%.tla}" ;; esac; done' \
  '  read -r defect expected < "$TLC_JOINT_FIXTURES/$model/$cfg" || exit 2' \
  '  grep -Eq "^(CONSTANT |  )Defect = \"$defect\"$" "$cfg" || exit 2' \
  '  if [ "$cfg" = safety.cfg ]; then' \
  '    echo "Model checking completed. No error has been found."; echo "1 states generated ($model safety)"' \
  '    prefix=Reached' \
  '    if [ "$model" = dispatch_joint ]; then' \
  '      grep -Fxq "INVARIANT ProgressWitnesses" "$cfg" || exit 2' \
  '      prefix="dispatch_joint witness "' \
  '    fi' \
  '    for mark in $expected; do printf "\"%s%s\"\n" "$prefix" "$mark"; done; exit 0' \
  '  fi' \
  '  case "$expected" in' \
  '    Never*|Unreached) grep -Fxq "INVARIANT $expected" "$cfg" || exit 2 ;;' \
  '    "") exit 2 ;;' \
  '  esac' \
  '  if [ "$expected" = Unreached ]; then grep -Fxq "CONSTANT Goal = \"${cfg%.cfg}\"" "$cfg" || exit 2; fi' \
  '  echo "Error: Invariant $expected is violated."; echo "State 2: witness"; exit 12 ;; esac' \
  'case "$*" in *"scheduled_flow_recovery_audit.tla")' \
  '  for arg in "$@"; do case "$arg" in *.cfg) cfg="$arg" ;; esac; done' \
  '  grep -Fxq "  AuditRecoveryTable" "$cfg" || exit 2' \
  '  case "${cfg##*/}" in' \
  '    safety.cfg)' \
  '      echo "Model checking completed. No error has been found."' \
  '      echo "The coverage statistics at 00:00:00"' \
  '      for arm in ObserveExistingScheduledFlowRunning RedriveReplayableScheduledFlowRunning DeferUncertainScheduledFlowRunning; do' \
  '        echo "<$arm line 1, col 1 to line 1, col 2 of module model>: 1:1"' \
  '      done; exit 0 ;;' \
  '    mutant-observe.cfg|mutant-redrive.cfg|mutant-defer.cfg)' \
  '      echo "Error: Invariant AuditRecoveryTable is violated by the initial state:"; exit 12 ;;' \
  '    *) exit 2 ;;' \
  '  esac ;; esac' \
  'case "$*" in *"live_playback_composition.tla")' \
  '  for arg in "$@"; do case "$arg" in *.cfg) cfg="$arg" ;; esac; done' \
  '  case "$cfg" in' \
  '    safety.cfg) echo "Model checking completed. No error has been found."; echo "1 states generated"; exit 0 ;;' \
  '    skipFinal.cfg) expected=RetiredOwnerGone ;;' \
  '    wrongOwner.cfg) expected=ReplacementOwnsSlot ;;' \
  '    skipRecovery.cfg) expected=ReopenAfterRepair ;;' \
  '    forgiveFailure.cfg) expected=FailureKeepsDebt ;;' \
  '    *) expected="Never${cfg%.cfg}" ;;' \
  '  esac' \
  '  echo "Error: Invariant $expected is violated."; echo "State 2: witness"; exit 12 ;; esac' \
  'case "$*" in *"finite_admission_audit.tla")' \
  '  cfg=""; prev=""' \
  '  for arg in "$@"; do if [ "$prev" = "-config" ]; then cfg="$arg"; fi; prev="$arg"; done' \
  '  printf "%s\n" "$JAVA_TOOL_OPTIONS" > "$TLC_JAVA_OPTIONS_CAPTURE"' \
  '  printf "%s\n" "$JDK_JAVA_OPTIONS" > "$TLC_JDK_JAVA_OPTIONS_CAPTURE"' \
  '  case "$cfg" in */*-inputs/audit.cfg) cfg="${cfg%/audit.cfg}"; cfg="${cfg%-inputs}.cfg" ;; esac' \
  '  case "${cfg##*/}" in' \
  '    safety.cfg) echo "Model checking completed. No error has been found."; exit 0 ;;' \
  '    witness-*.cfg) echo "Error: Invariant NotAuditCoexistence is violated."; exit 12 ;;' \
  '    terminal-*.cfg) echo "Error: Action property NotAuditTerminalSettlement is violated."; exit 13 ;;' \
  '    mutant-terminal-*.cfg) echo "Error: Action property AuditTerminalContract is violated."; exit 13 ;;' \
  '    mutant-*.cfg) echo "Error: Invariant finite_pending_switch_excludes_active_turn is violated."; exit 12 ;;' \
  '    *) echo "stand-in tlc: unknown finite admission config $cfg" >&2; exit 2 ;;' \
  '  esac ;;' \
  'esac' \
  'case "$*" in *"/continuity_witness_audit.tla")' \
  '  cfg=""; prev=""' \
  '  for arg in "$@"; do if [ "$prev" = "-config" ]; then cfg="$arg"; fi; prev="$arg"; done' \
  '  case "$cfg" in */safety.cfg) echo "Model checking completed. No error has been found."; exit 0 ;; esac' \
  '  names="$(grep -E "^  (NotAuditWitness|Audit)[A-Za-z]+$" "$cfg" | grep -v -x "  AuditStateConstraint" | sed "s/^  //")"' \
  '  if [ "$(printf "%s" "$names" | grep -c "")" != 1 ]; then' \
  '    echo "stand-in tlc: $cfg is no whole-space config and does not name exactly one audit property" >&2; exit 2' \
  '  fi' \
  '  echo "State 1: <Initial predicate>"' \
  '  if grep -q -x "PROPERTIES" "$cfg"; then echo "Error: Action property $names is violated."; exit 13; fi' \
  '  echo "Error: Invariant $names is violated."' \
  '  exit 12 ;;' \
  'esac' \
  'printf "%s\n" "$JAVA_TOOL_OPTIONS" > "$TLC_JAVA_OPTIONS_CAPTURE"' \
  'printf "%s\n" "$JDK_JAVA_OPTIONS" > "$TLC_JDK_JAVA_OPTIONS_CAPTURE"' \
  'case "$*" in *"owner_reload_audit.tla")' \
  '  case "${PWD##*/}" in' \
  '    absent|completed|skip_retiring|skip_provisioning|skip_running|repeated|swapped_phases)' \
  '      echo "Error: Invariant AuditExactGuard is violated."; exit 12 ;;' \
  '    overwrite_peer|silently_skip|misattribute|change_phase)' \
  '      echo "Error: Action property AuditExactUpdate is violated."; exit 13 ;;' \
  '    meerkat_machine) ;;' \
  '    *) echo "unexpected owner reload control in $PWD" >&2; exit 1 ;;' \
  '  esac' \
  '  for phase in Idle Attached Running Retired Stopped; do' \
  '    for state in Absent Provisioning Running Retiring Completed Failed Aborted Cancelled Retired Terminated; do' \
  '      case "$state" in Provisioning|Running|Retiring) bits="FALSE TRUE" ;; *) bits=FALSE ;; esac' \
  '      for a in $bits; do' \
  '        for b in FALSE TRUE; do' \
  '          echo "<<\"RELOAD\", \"$phase\", \"$state\", $a, $b>>"' \
  '        done' \
  '      done' \
  '    done' \
  '  done' \
  '  echo "Model checking completed. No error has been found."; exit 0 ;;' \
  'esac' \
  'case "$*" in *"/attention_turn_start_audit.tla")' \
  '  cfg=""; prev=""' \
  '  for arg in "$@"; do if [ "$prev" = "-config" ]; then cfg="$arg"; fi; prev="$arg"; done' \
  '  expected="$(sed -n "s/^.[*] expected: //p" "$cfg")"' \
  '  if [ -z "$expected" ]; then' \
  '    case "$cfg" in */safety-*.cfg) echo "Model checking completed. No error has been found."; exit 0 ;; esac' \
  '    echo "stand-in tlc: $cfg names no expected violation and is no whole-space config" >&2; exit 2' \
  '  fi' \
  '  echo "State 1: <Initial predicate>"' \
  '  echo "Error: $expected is violated."' \
  '  case "$expected" in "Action property "*) exit 13 ;; esac' \
  '  exit 12 ;;' \
  'esac' \
  'echo "Model checking completed. No error has been found."' \
  'echo "Error: Action property AuditNeverCloseEndsALeftover is violated."' \
  'echo "Error: Action property AuditNeverRecoveryEndsCarriedRows is violated."' \
  'echo "Error: Invariant AuditReplacementNeverReceivesALaterRow is violated."' \
  'echo "Error: Invariant AuditLateNeverJoins is violated."' \
  'echo "Error: Invariant AuditLateNeverRunsAlone is violated."' \
  'echo "Error: Invariant AuditLateNeverInBatchRun is violated."' \
  'echo "Error: Invariant AuditEarlyNeverRunsAlone is violated."' \
  'echo "Error: Action property AuditSteerLaneFifo is violated."' \
  'echo "Error: Invariant AuditEarlyNeverAllRetainedAtFirstBoundary is violated."' \
  'echo "Error: Invariant AuditHeadNeverRecalledWithOthersRetained is violated."' \
  'echo "Error: Invariant AuditMiddleNeverRecalledWithOthersRetained is violated."' \
  'echo "Error: Invariant AuditNeverMixedOutcomesAtFirstBoundary is violated."' \
  'echo "Error: Invariant AuditAfterNeverJoinsTheNextBoundary is violated."' \
  'echo "Error: Invariant AuditJoinNotBeforeItsBoundary is violated."' \
  'echo "Error: Invariant AuditRecalledNeverJoined is violated."' \
  'echo "Error: Action property AuditRecallKeepsTheOthers is violated."' \
  'echo "Error: Invariant AuditCapacityRefusalNeverReached is violated."' \
  'echo "Error: Invariant AuditLateHoldsNoClass is violated."' \
  'echo "Error: Invariant AuditGovernedRecoveredInputHoldsNoClass is violated."' \
  'echo "Error: Invariant AuditEarlyNeverSuperseded is violated."' \
  'echo "Error: Invariant AuditLateNeverBesideTakenEarly is violated."' \
  'echo "Error: Invariant AuditLateNeverBesideJoinedEarly is violated."' \
  'echo "Error: Invariant AuditLateNeverQueued is violated."' \
  'echo "Error: Invariant AuditNeverBothLost is violated."' \
  'echo "Error: Invariant AuditChainNeverAllLost is violated."' \
  'echo "Error: Invariant AuditLateNeverTakenBesideWaitingEarly is violated."' \
  'echo "Error: Action property AuditPlanOnlyForUnreadTracked is violated."' \
  'echo "Error: Invariant AuditNoPlanForTracked is violated."' \
  'echo "Error: Action property AuditTakenNeverSuperseded is violated."' \
  'echo "Error: Action property AuditSupersedeOnlyPlanned is violated."' \
  'echo "Error: Action property AuditJoinedNeverSuperseded is violated."' \
  'echo "Error: Action property AuditSupersededOnlyAtAccept is violated."' \
  'echo "Error: Invariant AuditGhostNeverTracked is violated."' \
  'echo "Error: Invariant AuditNothingSuperseded is violated."' \
  'echo "Error: Invariant AuditAdmissionRuntimeMatchesPhase is violated."' \
  'echo "Error: Invariant AuditNeverReopensAfterFailedRealization is violated."' \
  'echo "Error: Invariant NotGoalDeliveredConfirmed is violated."' \
  'echo "Error: Invariant NotGoalNotDelivered is violated."' \
  'echo "Error: Invariant NotGoalMaterialConflict is violated."' \
  'echo "Error: Invariant NotGoalMissing is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefused is violated."' \
  'echo "Error: Invariant AuditNeverDeliveredWithQueuedReplay is violated."' \
  'echo "Error: Invariant AuditNeverDeliveredAfterFailedSummary is violated."' \
  'echo "Error: Invariant AuditNeverForgoesFailedPrefix is violated."' \
  'echo "Error: Invariant AuditNeverDeliversRowAfterFailedSummary is violated."' \
  'echo "Error: Invariant AuditResultFollowsSummary is violated."' \
  'echo "Error: Invariant AuditNeverBatchAuthorized is violated."' \
  'echo "Error: Invariant AuditTextChatPairNeverDelivered is violated."' \
  'echo "Error: Invariant AuditNeverBatchDelivered is violated."' \
  'echo "Error: Invariant AuditNeverBatchRejected is violated."' \
  'echo "Error: Invariant AuditNeverRedeliveredAfterReject is violated."' \
  'echo "Error: Action property AuditPendingRunSkipsNoQueuedRow is violated."' \
  'echo "Error: Action property AuditPendingRunCoversOnlyHeardSpeechReplays is violated."' \
  'echo "Error: Action property AuditResolveIsPinned is violated."' \
  'echo "Error: Invariant live_context_outbox_is_above_every_seed is violated."' \
  'echo "Error: Invariant NotAuditWitnessReleasedRuns is violated."' \
  'echo "Error: Invariant NotAuditWitnessRunFinishesThenRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetiredDrainRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessRegisteredHeldRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessStillHeldRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessStoppedHoldSurvivesResume is violated."' \
  'echo "Error: Invariant NotAuditWitnessHostPreparationHeld is violated."' \
  'echo "Error: Invariant NotAuditWitnessHostRecoveryHeld is violated."' \
  'echo "Error: Invariant NotAuditWitnessAcceptedUnderHostHold is violated."' \
  'echo "Error: Invariant NotAuditWitnessSettledUnderHostHold is violated."' \
  'echo "Error: Invariant NotAuditWitnessRepeatAccepted is violated."' \
  'echo "Error: Invariant NotAuditWitnessBusyWithRunCurrent is violated."' \
  'echo "Error: Invariant NotAuditWitnessBusyStaleObservation is violated."' \
  'echo "Error: Invariant NotAuditWitnessBusyWhileDraining is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetryNotRetained is violated."' \
  'echo "Error: Invariant NotAuditWitnessBusyNotServingInitializing is violated."' \
  'echo "Error: Invariant NotAuditWitnessBusyNotServingRetired is violated."' \
  'echo "Error: Invariant NotAuditWitnessBusyNotServingStopped is violated."' \
  'echo "Error: Invariant NotAuditWitnessInertDestroyed is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetiredDrainRefusedWhileMarked is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetainingDrainRefusedWhileMarked is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetiredDrainTaken is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetainingDrainTaken is violated."' \
  'echo "Error: Action property AuditAcceptedSettlesTheRetainedRun is violated."' \
  'echo "Error: Action property AuditSettleNotAcceptedWhileDraining is violated."' \
  'echo "Error: Action property AuditRefusedSettleRecordsNothing is violated."' \
  'echo "Error: Action property AuditSettledRunNeverResumes is violated."' \
  'echo "Error: Action property AuditSettledRunEndsCancelled is violated."' \
  'echo "Error: Action property AuditRetiredDrainOnlyWithNoRunMarked is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetainedRunsAfterGracefulStop is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetainedRunsAfterCrash is violated."' \
  'echo "Error: Invariant NotAuditWitnessExpiredSettled is violated."' \
  'echo "Error: Invariant NotAuditWitnessStagedNotRetained is violated."' \
  'echo "Error: Invariant NotAuditWitnessStopAbandonsEligible is violated."' \
  'echo "Error: Invariant NotAuditWitnessPlainStopAbandons is violated."' \
  'echo "Error: Invariant NotAuditWitnessRequeuedWaitAnswered is violated."' \
  'echo "Error: Invariant NotAuditWitnessSuspendedRunResumes is violated."' \
  'echo "Error: Invariant NotAuditWitnessFenceGapRunResumes is violated."' \
  'echo "Error: Invariant NotAuditWitnessIdleFenceGapRunResumes is violated."' \
  'echo "Error: Invariant NotAuditWitnessStoppedSuspendedRunEnds is violated."' \
  'echo "Error: Invariant NotAuditWitnessStoppedGapRunSettled is violated."' \
  'echo "Error: Invariant NotAuditWitnessAmbientCancelledGapRunSettled is violated."' \
  'echo "Error: Invariant NotAuditWitnessDirectRunStartsAfterSettlement is violated."' \
  'echo "Error: Invariant NotAuditWitnessDirectAppendStartsAfterSettlement is violated."' \
  'echo "Error: Invariant NotAuditWitnessKeptQueuedInputRuns is violated."' \
  'echo "Error: Invariant NotAuditWitnessKeptRequeuedInputRuns is violated."' \
  'echo "Error: Invariant NotAuditWitnessAdmittedInputStoppedUnderKeep is violated."' \
  'echo "Error: Invariant NotAuditWitnessStopRollbackEndsRecoveredInput is violated."' \
  'echo "Error: Invariant AuditKeepEndsNoRecoveredInput is violated."' \
  'echo "Error: Invariant AuditStoppedResumableRunInputNotKept is violated."' \
  'echo "Error: Invariant AuditKeepStopsWhatItAdmitted is violated."' \
  'echo "Error: Invariant AuditRollbackVerdictIsAFunction is violated."' \
  'echo "Error: Invariant AuditKeepOnlyUnderKeep is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecycledAdmittedInputStoppedUnderKeep is violated."' \
  'echo "Error: Invariant NotAuditWitnessDedupedInputStoppedUnderKeep is violated."' \
  'echo "Error: Invariant NotAuditWitnessDrainingLiveWorkStopsRecoveredInput is violated."' \
  'echo "Error: Invariant AuditLiveWorkForfeitsKeep is violated."' \
  'echo "Error: Invariant NotAuditWitnessUnservedAbortKeepsRecoveredInput is violated."' \
  'echo "Error: Invariant NotAuditWitnessUnservedRetireStopsRecoveredInput is violated."' \
  'echo "Error: Invariant NotAuditWitnessUnservedAbortAfterLiveWorkStops is violated."' \
  'echo "Error: Invariant NotAuditWitnessStoppedResumableRunEndsUnderKeep is violated."' \
  'echo "Error: Invariant AuditRetireOverUnservedStops is violated."' \
  'echo "Error: Invariant keep_unregister_only_without_live_input is violated."' \
  'echo "Error: Action property AuditNeverUnregisters is violated."' \
  'echo "Error: Action property AuditNeverUnregistersWithPreparation is violated."' \
  'echo "Error: Invariant AuditNeverCancelsRecovery is violated."' \
  'prev=""; for a in "$@"; do if [ "$prev" = "dot" ]; then printf "%s\n" "1 [label=\"\\n/\\\\ session_id = [tag |-> \\\"none\\\"]\"]" > "$a.dot"; fi; prev="$a"; done' \
  'echo "Error: Invariant NotGoalAudible is violated."' \
  'echo "Error: Invariant AuditNeverResolvedAfterClose is violated."' \
  'echo "Error: Invariant AuditNeverSettledAfterClose is violated."' \
  'echo "Error: Invariant AuditNeverConfirmedAfterClose is violated."' \
  'echo "Error: Invariant AuditNeverUnconfirmedAfterClose is violated."' \
  'echo "Error: Invariant AuditNeverAuthorizedAfterClose is violated."' \
  'echo "Error: Invariant AuditNeverConsequentialAfterClose is violated."' \
  'echo "Error: Invariant AuditNeverRequeuedAfterClose is violated."' \
  'echo "Error: Invariant AuditNeverAbandonedQueuedAfterClose is violated."' \
  'echo "Error: Invariant AuditAbandonedQueuedNeverStarts is violated."' \
  'echo "Error: Invariant AuditStaleBindingNeverServes is violated."' \
  'echo "Error: Invariant AuditClosedChannelHoldsNoWorkerCount is violated."' \
  'echo "Error: Invariant AuditNeverSteerSettledAfterClose is violated."' \
  'echo "Error: Invariant AuditNeverFreshBlockedSettled is violated."' \
  'echo "Error: Invariant AuditNeverCustodyBlockedSettled is violated."' \
  'echo "Error: Invariant AuditRevokedBlockedIsCancelled is violated."' \
  'echo "Error: Invariant AuditNeverIntakeClosedWhileBound is violated."' \
  'echo "Error: Invariant AuditNeverAuthorizedAfterIntakeClose is violated."' \
  'echo "Error: Invariant AuditNeverRestartBlockedSettled is violated."' \
  'echo "Error: Invariant AuditNeverRestartFailedSettled is violated."' \
  'echo "Error: Invariant AuditNeverRestartCancelledSettled is violated."' \
  'echo "Error: Invariant AuditNoAdmissionAfterIntakeClose is violated."' \
  'echo "Error: Invariant NotGoalSilentReopen is violated."' \
  'echo "Error: Invariant NotGoalSilentExhausted is violated."' \
  'echo "Error: Invariant NotGoalFaultedChannelReportsClosed is violated."' \
  'echo "Error: Invariant NotGoalReRegisteredSilentReopen is violated."' \
  'echo "Error: Invariant NotGoalUnregisteredAfterFault is violated."' \
  'echo "Error: Action property NeverRequestAttached is violated."' \
  'echo "Error: Action property NeverRequestRunning is violated."' \
  'echo "Error: Action property NeverAudibleAttached is violated."' \
  'echo "Error: Action property NeverAudibleRunning is violated."' \
  'echo "Error: Action property NeverSilentReopenAttached is violated."' \
  'echo "Error: Action property NeverSilentReopenRunning is violated."' \
  'echo "Error: Action property NeverSilentExhaustedAttached is violated."' \
  'echo "Error: Action property NeverSilentExhaustedRunning is violated."' \
  'echo "Error: Invariant NotAuditWitnessAnswered is violated."' \
  'echo "Error: Invariant NotAuditWitnessProgressThenAnswered is violated."' \
  'echo "Error: Invariant NotAuditWitnessNotAddressee is violated."' \
  'echo "Error: Invariant NotAuditWitnessUnknownAfterAnswer is violated."' \
  'echo "Error: Invariant NotAuditWitnessReplied is violated."' \
  'echo "Error: Invariant NotAuditWitnessNotRequester is violated."' \
  'echo "Error: Action property AuditResponsesOnlyFromAddressee is violated."' \
  'echo "Error: Action property AuditSenderVerdictExact is violated."' \
  'echo "Error: Action property AuditAddresseeVerdictExact is violated."' \
  'echo "Error: Action property AuditRequesterStable is violated."' \
  'echo "Error: Invariant pending_peer_request_addressees_match_requests is violated."' \
  'echo "Error: Invariant inbound_peer_request_requesters_match_requests is violated."' \
  'echo "Error: Invariant NotAuditWitnessEndKept is violated."' \
  'echo "Error: Invariant NotAuditWitnessEndReplaced is violated."' \
  'echo "Error: Invariant NotAuditWitnessQueuedAfterRunning is violated."' \
  'echo "Error: Invariant NotAuditWitnessOtherPeerRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessSecondRecordRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessBothRollovers is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecordedAgain is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecordedAIdle is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecordedAAttached is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecordedARunning is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecordedBIdle is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecordedBAttached is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecordedBRunning is violated."' \
  'echo "Error: Invariant NotAuditWitnessObservedAIdle is violated."' \
  'echo "Error: Invariant NotAuditWitnessObservedAAttached is violated."' \
  'echo "Error: Invariant NotAuditWitnessObservedARunning is violated."' \
  'echo "Error: Invariant NotAuditWitnessObservedBIdle is violated."' \
  'echo "Error: Invariant NotAuditWitnessObservedBAttached is violated."' \
  'echo "Error: Invariant NotAuditWitnessObservedBRunning is violated."' \
  'echo "Error: Action property AuditEndNotWalkedBack is violated."' \
  'echo "Error: Action property AuditStateOnlyFromAddressee is violated."' \
  'echo "Error: Invariant AuditOneGeneration is violated."' \
  'echo "Error: Invariant AuditGenerationsWellFormed is violated."' \
  'echo "Error: Action property AuditDroppedOnlyByRollover is violated."' \
  'echo "Error: Action property AuditObservationWritesItsId is violated."' \
  'echo "Error: Action property AuditPhaseKept is violated."' \
  'echo "Error: Invariant NotAuditWitnessFiredInitializing is violated."' \
  'echo "Error: Invariant NotAuditWitnessFiredIdle is violated."' \
  'echo "Error: Invariant NotAuditWitnessFiredAttached is violated."' \
  'echo "Error: Invariant NotAuditWitnessRepeatedRecord is violated."' \
  'echo "Error: Invariant NotAuditWitnessTwoOnRecord is violated."' \
  'echo "Error: Invariant NotAuditWitnessOtherRunRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessUnmarkedRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessTrackedRefusedIdle is violated."' \
  'echo "Error: Invariant NotAuditWitnessTrackedRefusedAttached is violated."' \
  'echo "Error: Invariant NotAuditWitnessKeptAcrossResume is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecordedThenTracked is violated."' \
  'echo "Error: Action property AuditRecordOnlyForTheMarkedRunAndAnUntrackedInput is violated."' \
  'echo "Error: Action property AuditRecordKeepsItsPhaseAndItsRun is violated."' \
  'echo "Error: Action property AuditRecordAddsItsInput is violated."' \
  'echo "Error: Action property AuditRecordOnlyGrows is violated."' \
  'echo "Error: Invariant NotAuditWitnessRebound is violated."' \
  'echo "Error: Invariant NotAuditWitnessRebindDroppedSpawn is violated."' \
  'echo "Error: Invariant NotAuditWitnessRebindDroppedManage is violated."' \
  'echo "Error: Invariant NotAuditWitnessBothScopes is violated."' \
  'echo "Error: Invariant NotAuditWitnessTwoIncarnations is violated."' \
  'echo "Error: Invariant NotAuditWitnessRestoredBindings is violated."' \
  'echo "Error: Invariant NotAuditWitnessResolveCleared is violated."' \
  'echo "Error: Action property AuditRebindDropsTheOtherScope is violated."' \
  'echo "Error: Invariant mob_operator_scopes_are_bound_to_an_incarnation is violated."' \
  'echo "Error: Invariant NotAuditWitnessGatedServer is violated."' \
  'echo "Error: Invariant NotAuditWitnessIgnoredName is violated."' \
  'echo "Error: Invariant NotAuditWitnessModeWithUngated is violated."' \
  'echo "Error: Invariant NotAuditWitnessExtendChanged is violated."' \
  'echo "Error: Invariant NotAuditWitnessExtendUnchanged is violated."' \
  'echo "Error: Invariant NotAuditWitnessExtendByMode is violated."' \
  'echo "Error: Invariant NotAuditWitnessExtendGatedIgnored is violated."' \
  'echo "Error: Invariant NotAuditWitnessOpenedExtended is violated."' \
  'echo "Error: Invariant NotAuditWitnessStagedNamed is violated."' \
  'echo "Error: Invariant NotAuditWitnessStagedByMode is violated."' \
  'echo "Error: Action property AuditExtendNeverOpens is violated."' \
  'echo "Error: Action property AuditExtendOnlyForGatedServers is violated."' \
  'echo "Error: Action property AuditGatedStageOnlyStagesGatedServers is violated."' \
  'echo "Error: Invariant tool_grant_open_names_are_gated is violated."' \
  'echo "Error: Invariant tool_grant_not_mounted_are_not_gated is violated."' \
  'echo "Error: Invariant tool_grant_ungated_servers_are_not_gated is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecorded is violated."' \
  'echo "Error: Invariant NotAuditWitnessRaised is violated."' \
  'echo "Error: Invariant NotAuditWitnessSealedWithHighwater is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetainedBelowHighwater is violated."' \
  'echo "Error: Invariant NotAuditWitnessFirstRecoveredAboveZero is violated."' \
  'echo "Error: Invariant NotAuditWitnessResetGap is violated."' \
  'echo "Error: Invariant NotAuditWitnessResetFolded is violated."' \
  'echo "Error: Invariant AuditRetainedOnlyThisEpoch is violated."' \
  'echo "Error: Invariant AuditMintAboveEverySeat is violated."' \
  'echo "Error: Invariant next_generation_above_highwater is violated."' \
  'echo "Error: Action property AuditSealClosesRecovery is violated."' \
  'echo "Error: Action property AuditHighwaterNeverLowers is violated."' \
  'echo "Error: Invariant NotAuditWitnessBound is violated."' \
  'echo "Error: Action property NotAuditWitnessObservationAdvances is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetiring is violated."' \
  'echo "Error: Invariant NotAuditWitnessArchived is violated."' \
  'echo "Error: Action property NotAuditWitnessSuccessor is violated."' \
  'echo "Error: Action property NotAuditWitnessStaleIncarnation is violated."' \
  'echo "Error: Action property NotAuditWitnessStaleAbandonment is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetiringScopeCurrent is violated."' \
  'echo "Error: Invariant NotAuditWitnessCurrentRuntimeGone is violated."' \
  'echo "Error: Invariant AuditRetireAtScopeCoherent is violated."' \
  'echo "Error: Invariant AuditRetireAtScopeExactlyOne is violated."' \
  'echo "Error: Invariant AuditRetireAbsentAnsweredInEveryPhase is violated."' \
  'echo "Error: Invariant AuditStaleAbandonmentAnsweredOnce is violated."' \
  'echo "Error: Invariant pending_session_ingress_detach_has_session_correlation is violated."' \
  'echo "Error: Invariant pending_respawn_topology_has_no_current_runtime is violated."' \
  'echo "Error: Action property AuditObservationMonotonic is violated."' \
  'echo "Error: Action property AuditMintClearsExecutionHealth is violated."' \
  'echo "Error: Action property AuditRuntimeDestroyedRemovesOnlyItsRuntime is violated."' \
  'echo "Error: Action property AuditMemberWorkCancelKeepsActiveRuns is violated."' \
  'echo "Error: Invariant NotAuditWitnessReady is violated by the initial state:"' \
  'echo "Error: Invariant AuditClassificationIsTotalAndDisjoint is violated by the initial state:"' \
  'echo "Error: Invariant AuditRewriteClassifiesLikeStrict is violated by the initial state:"' \
  'echo "Error: Invariant AuditRewriteWithoutOneRunIdHolds is violated by the initial state:"' \
  'echo "Error: Invariant AuditRewriteEndTurnCompletes is violated by the initial state:"' \
  'echo "Error: Invariant AuditRewriteToolUseRepairs is violated by the initial state:"' \
  'echo "Error: Invariant AuditRewriteUnattributedHolds is violated by the initial state:"' \
  'echo "Error: Invariant AuditDisagreeingCursorHolds is violated by the initial state:"' \
  'echo "Error: Invariant AuditCursorOnEndTurnHolds is violated by the initial state:"' \
  'echo "Error: Invariant AuditContinuableNeedsAgreeingBoundCursor is violated by the initial state:"' \
  'echo "Error: Invariant NotAuditWitnessApplied is violated."' \
  'echo "Error: Invariant NotAuditWitnessRevokeApplied is violated."' \
  'echo "Error: Invariant NotAuditWitnessMobOwnedEffective is violated."' \
  'echo "Error: Invariant NotAuditWitnessBusyMemberEdit is violated."' \
  'echo "Error: Invariant AuditPendingMatchesMemberSlots is violated."' \
  'echo "Error: Invariant AuditEffectiveChangesOnlyAtRunStart is violated."' \
  'echo "Error: Invariant AuditMidRunFoldKeepsEffective is violated."' \
  'echo "Error: Invariant AuditSessionWriteNeverLowersRevision is violated."' \
  'echo "Error: Invariant AuditNothingAppliesWithoutALowering is violated."' \
  'echo "Error: Invariant AuditFreshRunStartLeavesNothingPending is violated."' \
  'echo "Error: Invariant NotAuditWitnessReboundAfterRelease is violated."' \
  'echo "Error: Invariant AuditMobTargetBoundUntilReleased is violated."' \
  'echo "Error: Invariant AuditTargetWithinBudget is violated."' \
  'echo "Error: Invariant NotAuditWitnessReleasedInstructionsRevoked is violated."' \
  'echo "Error: Invariant AuditUnownedRunStartRevokesWhatIsInEffect is violated."' \
  'echo "Error: Invariant AuditReleaseEmptiesTheTarget is violated."' \
  'echo "Error: Invariant NotAuditWitnessAdopted is violated."' \
  'echo "Error: Invariant AuditMemberSessionTakesNoHostWrite is violated."' \
  'echo "Error: Invariant AuditOnlyAMemberSessionTargetIsTakenOver is violated."' \
  'echo "Error: Invariant AuditEffectiveHoldsOnlyActiveSlots is violated."' \
  'echo "Error: Invariant NotAuditWitnessBodyRetired is violated."' \
  'echo "Error: Invariant NotAuditWitnessCopiedRetiredHeadKept is violated."' \
  'echo "Error: Invariant NotAuditWitnessThreeRowsRetireTwo is violated."' \
  'echo "Error: Invariant AuditOwnHeadKeepsItsBody is violated."' \
  'echo "Error: Invariant AuditSupersededRowsRetired is violated."' \
  'echo "Error: Invariant AuditRetiredChangesOnlyAtTheDecision is violated."' \
  'echo "Error: Invariant AuditDecisionNeverLowersACount is violated."' \
  'echo "Error: Invariant AuditDecisionKeepsRowsAndHeads is violated."' \
  'echo "Error: Invariant activation_body_maps_lockstep is violated."' \
  'echo "Error: Invariant activation_effective_body_live is violated."' \
  'echo "Error: Invariant NotAuditWitnessIdle is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetired is violated."' \
  'echo "Error: Invariant NotAuditWitnessTerminalized is violated."' \
  'echo "Error: Invariant NotAuditWitnessOtherTerminal is violated."' \
  'echo "Error: Invariant AuditRecoveryIsTotalAndDisjoint is violated."' \
  'echo "Error: Invariant AuditUnprovenOwnershipGatesAsBefore is violated."' \
  'echo "Error: Invariant AuditOwnershipNeverAdmitsAnotherRunOrAnUndecodableRow is violated."' \
  'echo "Error: Invariant AuditHostRecoversAsARestartDoes is violated."' \
  'echo "Error: Invariant AuditWriterRecoversAsRetired is violated."' \
  'echo "Error: Invariant AuditWriterNeverContinues is violated."' \
  'echo "Error: Invariant NotAuditWitnessSealedDormant is violated."' \
  'echo "Error: Invariant NotAuditWitnessSealedEndpointPending is violated."' \
  'echo "Error: Invariant NotAuditWitnessStaleInStopped is violated."' \
  'echo "Error: Invariant NotAuditWitnessDrift is violated."' \
  'echo "Error: Invariant NotAuditWitnessBrokenWake is violated."' \
  'echo "Error: Invariant NotAuditWitnessHeldEdge is violated."' \
  'echo "Error: Invariant NotAuditWitnessEdgeRepairOwed is violated."' \
  'echo "Error: Action property NotAuditWitnessUnbornCreated is violated."' \
  'echo "Error: Action property NotAuditWitnessUnbornArchived is violated."' \
  'echo "Error: Invariant NotAuditWitnessSeatUnborn is violated."' \
  'echo "Error: Action property NotAuditWitnessRotatedUnborn is violated."' \
  'echo "Error: Action property NotAuditWitnessReseatCreated is violated."' \
  'echo "Error: Invariant NotAuditWitnessRotationGrant is violated."' \
  'echo "Error: Invariant NotAuditWitnessBothSeated is violated."' \
  'echo "Error: Invariant NotAuditWitnessSeatEndpointPending is violated."' \
  'echo "Error: Action property NotAuditWitnessWokeLive is violated."' \
  'echo "Error: Action property NotAuditWitnessReleased is violated."' \
  'echo "Error: Action property NotAuditWitnessStopCloses is violated."' \
  'echo "Error: Action property NotAuditWitnessRetireCloses is violated."' \
  'echo "Error: Action property NotAuditWitnessResumeJoins is violated."' \
  'echo "Error: Action property NotAuditWitnessResumeReservesLive is violated."' \
  'echo "Error: Action property NotAuditWitnessResumeFinishedLive is violated."' \
  'echo "Error: Action property NotAuditWitnessResumeJoinsAfterReadiness is violated."' \
  'echo "Error: Action property NotAuditWitnessRotated is violated."' \
  'echo "Error: Action property NotAuditWitnessReleasedSpawn is violated."' \
  'echo "Error: Action property NotAuditWitnessArchiveOnlyArchived is violated."' \
  'echo "Error: Action property NotAuditWitnessDestroyBeatsRotation is violated."' \
  'echo "Error: Action property NotAuditWitnessDestroyBeatsHostPending is violated."' \
  'echo "Error: Action property NotAuditWitnessRotatedStopped is violated."' \
  'echo "Error: Action property NotAuditWitnessCrossNotice is violated."' \
  'echo "Error: Action property NotAuditWitnessRetireBesideWaking is violated."' \
  'echo "Error: Action property NotAuditWitnessCommsLessWokeLive is violated."' \
  'echo "Error: Action property NotAuditWitnessExemptArchived is violated."' \
  'echo "Error: Action property NotAuditWitnessExemptRotated is violated."' \
  'echo "Error: Action property NotAuditWitnessSameSessionWokeLive is violated."' \
  'echo "Error: Action property NotAuditWitnessDestroyEndsSameSession is violated."' \
  'echo "Error: Invariant NotAuditWitnessStaleScopeAfterRotation is violated."' \
  'echo "Error: Action property NotAuditWitnessEntryRotatedSameSession is violated."' \
  'echo "Error: Action property NotAuditWitnessHostMarkKept is violated."' \
  'echo "Error: Action property NotAuditWitnessHeldSuccessorRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessRecoveredFreshRotated is violated."' \
  'echo "Error: Action property NotAuditWitnessRecoveredSameRotated is violated."' \
  'echo "Error: Invariant NotAuditWitnessReplayedKeptTopology is violated."' \
  'echo "Error: Action property NotAuditWitnessReplayedSuccessorWokeLive is violated."' \
  'echo "Error: Invariant materialization_domain_is_session_bound_membership is violated."' \
  'echo "Error: Invariant local_session_bound_member_is_live_or_wakeable is violated."' \
  'echo "Error: Invariant broken_member_has_no_phase is violated."' \
  'echo "Error: Invariant dormant_member_has_durable_endpoint is violated."' \
  'echo "Error: Invariant endpoint_pending_member_has_no_endpoint is violated."' \
  'echo "Error: Invariant dormant_member_requests_no_runtime_binding is violated."' \
  'echo "Error: Invariant live_member_records_its_epoch is violated."' \
  'echo "Error: Invariant waking_is_one_attempt is violated."' \
  'echo "Error: Invariant retiring_incarnation_never_waking is violated."' \
  'echo "Error: Invariant candidate_composition_never_wakes is violated."' \
  'echo "Error: Invariant waking_has_an_open_attempt is violated."' \
  'echo "Error: Invariant attempt_and_epoch_follow_the_phase is violated."' \
  'echo "Error: Invariant only_a_running_mob_wakes is violated."' \
  'echo "Error: Invariant AuditWakingClosable is violated."' \
  'echo "Error: Invariant AuditResumeJoinable is violated."' \
  'echo "Error: Invariant AuditResumeStagesHoldNoWork is violated."' \
  'echo "Error: Action property AuditResumeReservesBeforeReadiness is violated."' \
  'echo "Error: Invariant AuditWakeExactlyOne is violated."' \
  'echo "Error: Invariant wiring_edges_connect_seated_members is violated."' \
  'echo "Error: Invariant rotation_intent_is_a_retiring_member is violated."' \
  'echo "Error: Invariant member_peer_id_ownership_is_global_across_generations is violated."' \
  'echo "Error: Action property AuditRecoverKeepsPhase is violated."' \
  'echo "Error: Action property AuditAttemptEndsClosed is violated."' \
  'echo "Error: Action property AuditLifecycleNeverWakes is violated."' \
  'echo "Error: Action property AuditWakeNeverSkipsWaking is violated."' \
  'echo "Error: Action property AuditSucceededLeavesEndpoint is violated."' \
  'echo "Error: Action property AuditReleaseEpochFence is violated."' \
  'echo "Error: Action property AuditRetireRoutesOnlyRegistered is violated."' \
  'echo "Error: Action property AuditDestroyFencesRotation is violated."' \
  'echo "Error: Invariant AuditRetirementArchivable is violated."' \
  'echo "Error: Invariant archive_only_retirement_is_retiring is violated."' \
  'echo "Error: Invariant destroyed_mob_holds_no_member_lifecycle is violated."' \
  'echo "Error: Invariant AuditWakeClosesLiveUnlessEndpointOwed is violated."' \
  'echo "Error: Invariant AuditReleaseVerdictMatchesArm is violated."' \
  'echo "Error: Action property AuditBindingRefusalFenced is violated."' \
  'echo "Error: Action property AuditPlanLeavesSealable is violated."' \
  'echo "Error: Invariant owed_edge_repairs_join_seated_members is violated."' \
  'echo "Error: Invariant seat_session_unborn_is_seated is violated."' \
  'echo "Error: Invariant seat_session_unborn_is_never_bound is violated."' \
  'echo "Error: Action property AuditFreshCreateOnlyUnborn is violated."' \
  'echo "Error: Invariant unborn_seat_session_is_recorded is violated."' \
  'echo "Error: Action property AuditReseatUnbornIffNeverBorn is violated."' \
  'echo "Error: Invariant spawn_profile_authority_is_a_pending_grant is violated."' \
  'echo "Error: Invariant definition_wiring_exempt_member_is_seated is violated."' \
  'echo "Error: Action property AuditRotationDecidesExemptionAnew is violated."' \
  'echo "Error: Action property AuditSealedExemptsOnlyASeat is violated."' \
  'echo "Error: Action property AuditSeatDecidesExemptionFromInput is violated."' \
  'echo "Error: Action property AuditSameSessionTerminalKeepsSession is violated."' \
  'echo "Error: Invariant same_session_rotation_keeps_its_binding is violated."' \
  'echo "Error: Invariant AuditScopedReleaseFenced is violated."' \
  'echo "Error: Action property AuditReplayKeepsKeptTopology is violated."' \
  'echo "Error: Action property AuditSameSessionTerminalKeepsHostMark is violated."' \
  'echo "Error: Invariant AuditKeptRowsReplayable is violated."' \
  'echo "Error: Action property NotAuditWitnessSessionOwnedRetires is violated."' \
  'echo "Error: Action property NotAuditWitnessCompositionKeepsServing is violated."' \
  'echo "Error: Action property NotAuditWitnessQueuedKeepsServing is violated."' \
  'echo "Error: Action property NotAuditWitnessStarterJobKeepsServing is violated."' \
  'echo "Error: Action property NotAuditWitnessCarriedJobEndKeepsServing is violated."' \
  'echo "Error: Action property NotAuditWitnessCompositionClaimed is violated."' \
  'echo "Error: Invariant AuditVerdictExactlyOne is violated."' \
  'echo "Error: Invariant AuditKeepInputsAnswer is violated."' \
  'echo "Error: Action property AuditKeepInputsLeaveOwnerAndPhase is violated."' \
  'echo "Error: Action property AuditPlacementOwnership is violated."' \
  'echo "Error: Invariant NotAuditWitnessTook is violated."' \
  'echo "Error: Invariant NotAuditWitnessTookOver is violated."' \
  'echo "Error: Invariant NotAuditWitnessToldAgain is violated."' \
  'echo "Error: Invariant NotAuditWitnessOtherCommit is violated."' \
  'echo "Error: Invariant NotAuditWitnessAdvancedPast is violated."' \
  'echo "Error: Invariant NotAuditWitnessOwed is violated."' \
  'echo "Error: Invariant NotAuditWitnessOwedThenTaken is violated."' \
  'echo "Error: Action property AuditAppliedRisesOnlyByTakeAdvanceOrRecovery is violated."' \
  'echo "Error: Action property AuditCursorsNeverFall is violated."' \
  'echo "Error: Action property AuditCommitClosesTheCarry is violated."' \
  'echo "Error: Action property AuditCarryTakesNothing is violated."' \
  'echo "Error: Action property AuditOutstandingAnswerMovesNothing is violated."' \
  'echo "Error: Invariant AuditUntakenEndIsListedToEveryOtherRun is violated."' \
  'echo "Error: Invariant AuditOneArmAnswers is violated."' \
  'echo "Error: Invariant AuditOwedExactlyWhileAnEndIsCarriedAndNotTaken is violated."' \
  'echo "Error: Action property NotAuditWitnessChainReachesTheBound is violated."' \
  'echo "Error: Action property NotAuditWitnessReservationReachesTheBound is violated."' \
  'echo "Error: Action property NotAuditWitnessTurnWhileAttached is violated."' \
  'echo "Error: Action property NotAuditWitnessWithheldAtTheBound is violated."' \
  'echo "Error: Action property NotAuditWitnessWithheldWhileRunning is violated."' \
  'echo "Error: Action property NotAuditWitnessResetFromTheBound is violated."' \
  'echo "Error: Action property NotAuditWitnessResetKeptAtTheBound is violated."' \
  'echo "Error: Action property NotAuditWitnessTurnAfterReset is violated."' \
  'echo "Error: Action property NotAuditWitnessNinthReservationWithheld is violated."' \
  'echo "Error: Action property NotAuditWitnessResetRestoresUnsettledPlaces is violated."' \
  'echo "Error: Action property NotAuditWitnessKeptAfterAnUnsettledReservation is violated."' \
  'echo "Error: Action property NotAuditWitnessBoundAgainAfterARelease is violated."' \
  'echo "Error: Invariant AuditChainNeverAboveTheBound is violated."' \
  'echo "Error: Invariant AuditChainNeverBelowZero is violated."' \
  'echo "Error: Invariant AuditChainCountsEveryJobEndTurn is violated."' \
  'echo "Error: Invariant AuditNoNinthJobEndTurnInARow is violated."' \
  'echo "Error: Invariant AuditSettleArmsAnswerExactlyWhenDue is violated."' \
  'echo "Error: Action property AuditReservationWithheldOnlyAtTheBound is violated."' \
  'echo "Error: Action property AuditSettleOnlyTheOpenReservation is violated."' \
  'echo "Error: Action property AuditSettleClosesAndGivesBackOnePlace is violated."' \
  'echo "Error: Action property AuditOnlyAReservationOpensAndASettleCloses is violated."' \
  'echo "Error: Action property AuditResetKeepsTheOpenPlace is violated."' \
  'echo "Error: Invariant AuditJobEndArmsAnswerExactlyWhenDue is violated."' \
  'echo "Error: Invariant AuditResetArmsAnswerExactlyWhenDue is violated."' \
  'echo "Error: Invariant AuditReservationArmsAnswerExactlyWhenDue is violated."' \
  'echo "Error: Action property AuditReservationOnlyBelowTheBoundAndIdle is violated."' \
  'echo "Error: Action property AuditChainCountsJobEndTurns is violated."' \
  'echo "Error: Action property AuditJobEndTurnOnlyBelowTheBound is violated."' \
  'echo "Error: Action property AuditJobEndTurnOnlyWhileNoTurnIsActive is violated."' \
  'echo "Error: Action property AuditWithheldOnlyAtTheBound is violated."' \
  'echo "Error: Action property AuditChainFallsOnlyByAResetOrARelease is violated."' \
  'echo "Error: Action property AuditResetOnlyForAContentInputNotTheSystems is violated."' \
  'echo "Error: Action property NotAuditWitnessFactDeclared is violated."' \
  'echo "Error: Action property NotAuditWitnessFactWithdrawn is violated."' \
  'echo "Error: Action property NotAuditWitnessFactEvicted is violated."' \
  'echo "Error: Action property NotAuditWitnessFactCollected is violated."' \
  'echo "Error: Invariant NotAuditWitnessContinuesForADeclaredEnd is violated."' \
  'echo "Error: Invariant NotAuditWitnessOwedBeforeTheEnd is violated."' \
  'echo "Error: Invariant NotAuditWitnessOwedUntilTheEndIsTaken is violated."' \
  'echo "Error: Invariant NotAuditWitnessSettledOnceTheWakeTookTheEnd is violated."' \
  'echo "Error: Invariant NotAuditWitnessSettledOnceTheBoundaryTookTheEnd is violated."' \
  'echo "Error: Invariant AuditFactNamesAHeldOperation is violated."' \
  'echo "Error: Invariant AuditSettleAnswersExactly is violated."' \
  'echo "Error: Invariant AuditOnlyTheWithdrawArmRemoves is violated."' \
  'echo "Error: Invariant AuditContinuationAnswersExactly is violated."' \
  'echo "Error: Invariant AuditContinuesOnlyForAnEndedOperation is violated."' \
  'echo "Error: Invariant AuditOutstandingAnswersExactly is violated."' \
  'echo "Error: Invariant AuditWorkFollowsTheFact is violated."' \
  'echo "Error: Invariant AuditResumeAnswersExactly is violated."' \
  'echo "Error: Invariant NotAuditWitnessResumeAdmissibleForRetainedWork is violated."' \
  'echo "Error: Action property AuditDeclareOnlyForLiveBackgroundToolOperation is violated."' \
  'echo "Error: Action property AuditOnlyADeclarationWritesAFact is violated."' \
  'echo "Error: Action property AuditFactGoesOnlyWithItsOperation is violated."' \
  'echo "Error: Action property AuditWithdrawRemovesOnlyBeforeTheEnd is violated."' \
  'echo "Error: Action property AuditEvictRemovesTheFact is violated."' \
  'echo "Error: Action property AuditOperationBeginsWithoutAFact is violated."' \
  'echo "Error: Action property NotAuditWitnessEvictionHeldForAnOwedEnd is violated."' \
  'echo "Error: Action property NotAuditWitnessCollectHeldForAnOwedEnd is violated."' \
  'echo "Error: Invariant AuditCollectAnswersExactly is violated."' \
  'echo "Error: Action property AuditNoCollectOfAnOwedEnd is violated."' \
  'echo "Error: Action property NotAuditWitnessRefusalMarked is violated."' \
  'echo "Error: Action property NotAuditWitnessRefusalBeforeTheEndMarksNothing is violated."' \
  'echo "Error: Action property NotAuditWitnessRefusedEndEvicted is violated."' \
  'echo "Error: Action property NotAuditWitnessTakenEndEvicted is violated."' \
  'echo "Error: Invariant AuditEvictionAnswersExactly is violated."' \
  'echo "Error: Invariant AuditARefusedMarkNamesAnEndedStarter is violated."' \
  'echo "Error: Invariant AuditReleaseAnswersForEveryOperation is violated."' \
  'echo "Error: Action property AuditNoEvictionOfAnOwedEnd is violated."' \
  'echo "Error: Action property AuditOnlyTheReleaseMarks is violated."' \
  'echo "Error: Action property AuditTheReleaseOnlyMarks is violated."' \
  'echo "Error: Action property AuditAMarkGoesOnlyWithItsOperation is violated."' \
  'echo "Error: Action property AuditAnOwedEndStaysResumable is violated."' \
  'echo "Error: Action property NotAuditWitnessQueuedInputKept is violated."' \
  'echo "Error: Action property NotAuditWitnessStoppedWithdrawn is violated."' \
  'echo "Error: Action property AuditAbortWithdrawsOnlyTheRequest is violated."' \
  'echo "Error: Action property AuditAbortOnlyForThePendingRequest is violated."' \
  'echo "Error: Action property NotAuditWitnessConflictRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessStoppedCompleted is violated."' \
  'echo "Error: Action property AuditPendingSwitchEndsOnlyWithItsRequest is violated."' \
  'echo "Error: Action property AuditCompleteSettlesTheRequest is violated."' \
  'echo "Error: Action property NotAuditWitnessFiniteConflictRefused is violated."' \
  'echo "Error: Invariant AuditNoDenialUnderThePendingSwitch is violated."' \
  'echo "Error: Action property AuditStagedOnlyOnAdmittingEvidence is violated."' \
  'echo "Error: Action property AuditEffortDenialOnlyOnARefusal is violated."' \
  'echo "Error: Action property NotAuditWitnessEffortRefusedWhilePending is violated."' \
  'echo "Error: Action property NotAuditWitnessUnreadableLevelsStaged is violated."' \
  'echo "Error: Action property NotAuditWitnessBuildPreparationRetryRecorded is violated."' \
  'echo "Error: Action property NotAuditWitnessBuildPreparationRetryRefusedWake is violated."' \
  'echo "Error: Action property NotAuditWitnessBuildPreparationRetryResolved is violated."' \
  'echo "Error: Action property NotAuditWitnessBuildPreparationRetryRetired is violated."' \
  'echo "Error: Invariant NotAuditWitnessReleaseClosing is violated."' \
  'echo "Error: Action property NotAuditWitnessClosedDemoted is violated."' \
  'echo "Error: Action property NotAuditWitnessDriftEndsMark is violated."' \
  'echo "Error: Invariant NotAuditWitnessPlacedBeginRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessPinnedClosing is violated."' \
  'echo "Error: Action property NotAuditWitnessClosedPinnedOwed is violated."' \
  'echo "Error: Assumption line 1, col 1 to line 1, col 2 of module member_residency_audit is false."' \
  'echo "Error: The first argument of <= should be an integer, but instead it is:"' \
  'echo "200000 states generated, 200000 distinct states found, 0 states left on queue."' \
  'echo "The coverage statistics at 2026-01-01 00:00:00"' \
  'for action in Plan StaleObservation CancelAfterPlan CancelledAnswer CancelledDeclaration CancelledExtraction ContinueRound OtherAnswer OtherExtraction; do echo "<$action line 1, col 1 to line 1, col 20 of module turn_boundary_audit>: 0:42"; done' \
  'for action in RecoverRosterMemberRunning RecoverMemberSessionBindingFreshRunning ObserveMemberProgressChangedOpenRunning ObserveMemberProgressChangedIdleRunning ObserveMemberProgressUnchangedIdleRunning ObserveMemberProgressUnchangedOpenHealthyRunning ObserveMemberProgressUnchangedOpenDegradedRunning ObserveMemberProgressUnchangedOpenWedgedRunning ObserveMemberProgressStaleRunning RetireRunningReleasing RetireRunningPreservingBinding RetireRunningNoBinding RetireStoppedReleasing RetireStoppedPreservingBinding RetireStoppedNoBinding RetireAbsentRunning RetireAbsentStopped RetireAbsentCompleted RetireAbsentDestroyed ClassifyMemberBuildDeliveryInactiveStopped ClassifyMemberBuildDeliveryInactiveCompleted ClassifyMemberBuildDeliveryInactiveDestroyed RetireMember SessionIngressDetachedForMobDestroyRunning ObserveRuntimeRetired ObserveRuntimeRetiredStopped ObserveMemberRetirementArchivedLive ObserveMemberRetirementArchivedRetired ObserveMemberRetirementArchivedLiveStopped ObserveMemberRetirementArchivedRetiredStopped ObserveMemberRetirementArchivedAlreadyCleared ObserveMemberRetirementArchivedStaleRuntimeAlreadyCleared ObserveMemberRetirementArchivedAlreadyClearedStopped ObserveMemberRetirementArchivedStaleRuntimeAlreadyClearedStopped BeginPlacedCompletionLifecycleQuiesceFreshStop StopRunning ResumeStopped BeginPlacedCompletionLifecycleQuiesceFresh MarkCompleted DestroyMob RetireAtScopeCurrentRunning RetireAtScopeCurrentStopped RetireAtScopeNoCurrentIncarnationRunning RetireAtScopeNoCurrentIncarnationStopped RetireAtScopeStaleFenceTokenRunning RetireAtScopeStaleFenceTokenStopped RetireAtScopeStaleSessionBindingRunning RetireAtScopeStaleSessionBindingStopped RetireAtScopeMobNotRunningCompleted RetireAtScopeMobNotRunningDestroyed RecoverRosterMemberResetRunning RecoverMemberSessionBindingReplacingRunning RecoverMemberSessionBindingAlreadyCurrentRunning RetireMemberPeerOnly SessionIngressDetachedForMobDestroyStopped RecoverRosterMemberRetiringRunning RecoverRosterMemberRetiringReplay RecoverRosterMemberRetiredRunning RecoverRosterMemberRetiredCurrentAlreadyAbsent RecoverRosterMemberRetiredStaleGeneration RecoverRosterMemberRetiredStaleIncarnation RecoverRosterMemberRetirementStartedReleasing RecoverRosterMemberRetirementStartedReleasingAlreadyApplied RecoverRosterMemberRetirementStartedPreservingBinding RecoverRosterMemberRetirementStartedPeerOnly RecoverRosterMemberAddressabilityRunning ObserveRespawnTopologyAbandonedStaleEndedSuccessor ObserveMemberRetirementArchivedLivePreservingTopology ObserveMemberRetirementArchivedRetiredPreservingTopology ObserveRuntimeDestroyed ObserveRuntimeDestroyedStopped ObserveRuntimeDestroyedCompleted AdmitDestroyCleanup AuditStartRun FinishRunRunning ForceCancelRunning ForceCancelRunningRuntimeNotLive ForceCancelRunningAlreadyRetiring CancelAllWorkRunning; do echo "<$action line 1, col 1 to line 1, col 2 of module model>: 1:1"; done' \
  'for action in RecoverRosterMemberRunning RecoverMemberSessionBindingFreshRunning RecoverMemberSessionBindingAlreadyCurrentRunning RecoverMemberPeerEndpointFreshRunning RegisterMemberPeerRunning RecoverRosterMemberRetiredRunning RecoverMemberRestoreFailureRunning RecoverMemberRestoreHostRefusedRunning SeedMemberResidencyRunning SeedMemberResidencyStopped SeedMemberResidencyCompleted ResolveMemberHostPreparationRunning ResolveMemberHostPreparationStopped ResolveMemberHostPreparationCompleted PlanBootMaterializationWake PlanBootMaterializationVerify PlanBootMaterializationStayDormant SealBootMaterializationPlan WakeMemberAuthorizedRunning WakeMemberJoinedRunning WakeMemberAlreadyLiveRunning WakeMemberRefusedRunning WakeMemberRefusedStopped WakeMemberRefusedCompleted WakeMemberRefusedDestroyed ResolveMemberRevivalBoundRunning ResolveMemberRevivalSucceededRunningLocal ResolveMemberRevivalFailedRunning ResolveMemberRevivalHostRefusedRunning ResolveMemberRevivalRetryableRunning ResolveMemberRevivalRetryableBuildPreparationRunning ResolveMemberBuildPreparationRunning ResolveMemberBuildPreparationStopped ResolveMemberBuildPreparationCompleted AbandonMemberWakeDormantRunning AbandonMemberWakeBrokenRunning ResolveRecreatedMemberSessionSucceededRunningLocal ResolveMemberRevivalBoundStaleStopped ResolveMemberRevivalBoundStaleCompleted ResolveMemberRevivalBoundStaleDestroyed ResolveMemberRevivalSucceededStaleRunning ResolveMemberRevivalSucceededStaleStopped ResolveMemberRevivalSucceededStaleCompleted ResolveMemberRevivalSucceededStaleDestroyed ResolveMemberRevivalFailedStaleRunning ResolveMemberRevivalFailedStaleStopped ResolveMemberRevivalFailedStaleCompleted ResolveMemberRevivalFailedStaleDestroyed ResolveMemberRevivalHostRefusedStaleRunning ResolveMemberRevivalHostRefusedStaleStopped ResolveMemberRevivalHostRefusedStaleCompleted ResolveMemberRevivalHostRefusedStaleDestroyed ResolveMemberRevivalRetryableStaleRunning ResolveMemberRevivalRetryableStaleStopped ResolveMemberRevivalRetryableStaleCompleted ResolveMemberRevivalRetryableStaleDestroyed AbandonMemberWakeStaleRunning AbandonMemberWakeStaleStopped AbandonMemberWakeStaleCompleted AbandonMemberWakeStaleDestroyed ResolveRecreatedMemberSessionSucceededStaleRunning ResolveRecreatedMemberSessionSucceededStaleStopped ResolveRecreatedMemberSessionSucceededStaleCompleted ResolveRecreatedMemberSessionSucceededStaleDestroyed ResolveMemberRevivalSessionCreatedRunning ResolveMemberRevivalSessionCreatedStaleRunning ResolveMemberRevivalSessionCreatedStaleStopped ResolveMemberRevivalSessionCreatedStaleCompleted ResolveMemberRevivalSessionCreatedStaleDestroyed RecoverMemberSeatSessionUnbornRunning RecoverMemberSeatSessionBornRunning AuthorizeSpawnProfileSeatedRunning ObserveRuntimeReady ReleaseMemberMaterializationReleasedRunning ReleaseMemberMaterializationReleasedStopped ReleaseMemberMaterializationReleasedCompleted ReleaseMemberMaterializationStaleRunning ReleaseMemberMaterializationStaleStopped ReleaseMemberMaterializationStaleCompleted ReleaseMemberMaterializationStaleDestroyed BeginMemberReleaseCloseRunning BeginMemberReleaseCloseStopped BeginMemberReleaseCloseCompleted ResolveMemberReleaseClosedRunning ResolveMemberReleaseClosedStopped ResolveMemberReleaseClosedCompleted ResolveMemberReleaseClosedStaleRunning ResolveMemberReleaseClosedStaleStopped ResolveMemberReleaseClosedStaleCompleted ResolveMemberReleaseClosedStaleDestroyed EndMemberReleaseCloseRunning EndMemberReleaseCloseStopped EndMemberReleaseCloseCompleted EndMemberReleaseCloseDestroyed ClassifyMemberLiveMaterializationRevivable ClassifyMemberLiveMaterializationTerminal ClassifyMemberLiveMaterializationTerminalDormant ClassifyPeerNoticeRunning ClassifyPeerNoticeStopped ClassifyPeerNoticeCompleted ClassifyPeerNoticeDestroyed BeginPlacedCompletionLifecycleQuiesceFreshStop StopRunning ResumeStopped BeginPlacedCompletionLifecycleQuiesceFresh CompleteRunning MarkCompleted AdmitDestroyCleanup DestroyMob ShutdownRunning RetireRunningReleasing RetireRunningPreservingBinding RetireStoppedReleasing SessionIngressDetachedForMobDestroyRunning SessionIngressDetachedForMobDestroyStopped ObserveRuntimeRetired ObserveRuntimeRetiredStopped ObserveMemberRetirementArchivedLive ObserveMemberRetirementArchivedRetired ObserveMemberRetirementArchivedLiveStopped ObserveMemberRetirementArchivedRetiredStopped RecoverMemberSessionBindingReplacingRunning BeginExplicitResumeStopped SettleExplicitResumePreparationStopped BeginExplicitResumeReadinessStopped SettleExplicitResumeReadinessStopped AuthorizeExplicitResumeMemberRunning AuthorizeExplicitResumeMemberLiveRunning AuthorizeExplicitResumeMemberJoinRunning ClassifyExplicitResumeMemberLiveRevivable ClassifyExplicitResumeMemberLiveMissing SettleExplicitResumeMemberRunning SettleExplicitResumeMemberReplacedRunning BeginExplicitResumeReadinessRunning SettleExplicitResumeReadinessRunning BeginExplicitResumeTopologyRunning SettleExplicitResumeTopologyRunning FinishExplicitResumeRunning RecoverRosterWiringRunning WireMembersRunning ObserveMemberRetirementArchivedLivePreservingTopology ResolveWiringEdgeRealizationRealizedRunning ResolveWiringEdgeRealizationOwedRunning ResolveWiringEdgeRealizationStaleRunning AuthorizeSpawnProfileRunning BeginSpawnExecFresh CommitDormantSeatRunning CommitSpawnMembershipFresh BeginMemberRotationRunning CommitMemberRotationLiveRunning CommitMemberRotationRetiredRunning RetireRunningReleasingArchiveOnly RetireRunningPreservingBindingArchiveOnly RetireStoppedReleasingArchiveOnly RetireStoppedPreservingBindingArchiveOnly RetireMemberArchiveOnly RetireStoppedPreservingBinding RetireMember RetryRuntimeRetireRunning RetryRuntimeRetireStopped RecoverRosterMemberRetirementStartedReleasing RecoverRosterMemberRetirementStartedPreservingBinding CommitMemberRotationLiveStopped CommitMemberRotationRetiredStopped AdmitDestroyMemberRetireLiveRunning AdmitDestroyMemberRetireArchiveOnlyRunning AdmitDestroyMemberRetireAlreadyRetiringSessionRunning AdmitDestroyMemberRetireAlreadyRetiringReleasedSessionRunning ObserveDestroyMemberRetirementArchivedLiveRunning ObserveDestroyMemberRetirementArchivedRetiredRunning ClassifyMemberBuildDeliveryPending ClassifyMemberBuildDeliveryClear ClassifyMemberReleaseRunning ClassifyMemberReleaseStopped ClassifyMemberReleaseCompleted ClassifyMemberReleaseDestroyed RecoverSpawnedMemberPeerEndpointFreshRunning ResolveRuntimeBindingRefusalRunning ResolveRuntimeBindingRefusalStaleRunning ResolveRuntimeBindingRefusalStaleStopped ResolveRuntimeBindingRefusalStaleCompleted ResolveRuntimeBindingRefusalStaleDestroyed ExemptMemberFromDefinitionWiringSeatedRunning ExemptMemberFromDefinitionWiringSeatedStopped CommitMemberRotationLiveKickoffRunning CommitMemberRotationRetiredKickoffRunning CommitMemberRotationLiveKickoffStopped CommitMemberRotationRetiredKickoffStopped ClassifyMemberReleaseStaleRunning ClassifyMemberReleaseStaleStopped ClassifyMemberReleaseStaleCompleted ClassifyMemberReleaseStaleDestroyed BeginMemberRotationSameSessionRunning CommitMemberRotationSameSessionRunning CommitMemberRotationSameSessionStopped CommitMemberRotationSameSessionKickoffRunning CommitMemberRotationSameSessionKickoffStopped RecoverMemberRotationIntentFreshSessionRunning RecoverMemberRotationIntentSameSessionRunning RecoverMemberRotationIntentDestroyingRunning RecoverRosterWiringAlreadyRecovered RecoverExternalPeerWiringRunning RecoverExternalPeerWiringAlreadyRecovered ConvergeRecoveredRosterTopologyPrune ConvergeRecoveredRosterTopologyRetain RespawnRunning RespawnIdentityEntryRefusedRunning RespawnIdentityEntryRefusedStopped TakeOverIdentityEntryAdopting TakeOverIdentityEntryEnded TakeOverIdentityEntryDeferred TakeOverIdentityEntryNotADeclaredEntry TakeOverIdentityEntryMobNotRunningStopped TakeOverIdentityEntryMobNotRunningDestroyed TakeOverIdentityEntryNonAuthoritative ObserveMemberRetirementArchivedLiveHostAdopted ObserveMemberRetirementArchivedRetiredHostAdopted RecoverIdentityEntryAdoptingMarkedRunning RecoverIdentityEntryAdoptingStaleRunning ObserveMemberRetirementArchivedRetiredPreservingTopology RecordMemberCustodyUnrestoredSeatedRunning RecordMemberCustodyUnrestoredSeatedStopped ResolveMemberCustodyRestoredRecordedRunning ResolveMemberCustodyRestoredRecordedStopped RecoverOwnerBridgeSessionRunning RecoverHostBindingRunning RecoverCommittedPlacedSpawnRunning WireMembersPlacedPeerWakeFirstEnd UnwireMembersRunning; do echo "<$action line 1, col 1 to line 1, col 2 of module model>: 1:1"; done' \
  'echo "<ResolveMemberRevivalBoundStaleRunning line 1, col 1 to line 1, col 62 of module model (210 8 210 78)>: 0:490"' \
  'for action in AuditConsumeReviewForEntry AuditConsumeConsentForEntry AuditConsumeReviewRejectedUsed AuditConsumeConsentRejectedAlreadyConsumed AuditAdmitEnteredStep AuditAdmitEnteredStepRejectedMissing AuditAdmitEnteredStepRejectedConsentLinked AuditAdmitEnteredStepRejectedRetired AuditAdmitEnteredStepRejectedNotEntered AuditAdmitEnteredStepRejectedClosing AuditFinishEnteredStepOpen AuditFinishEnteredStepClosing AuditFinishEnteredStepReleases AuditFinishEnteredStepRejectedMissing AuditFinishEnteredStepRejectedNotInFlight AuditReleaseReviewUsed AuditReleaseReviewUsedClosing AuditReleaseReviewRejectedClosing AuditReleaseReviewRejectedMissing AuditRetireReviewRejectedSettled AuditWithdrawConsentRejectedMismatch; do echo "<$action line 1, col 1 to line 1, col 2 of module entered_step_audit>: 1:1"; done' \
  'echo "Error: Invariant NotAuditWitnessCancelWhileStepInFlight is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedAfterRelease is violated."' \
  'echo "Error: Invariant NotAuditWitnessGraphAndTwoChildrenAfterConsent is violated."' \
  'echo "Error: Invariant entered_state_covers_exactly_the_used_attempts is violated."' \
  'echo "Error: Invariant closing_entered_effect_has_a_step_in_flight is violated."' \
  'echo "Error: Invariant AuditOneSpendPerAttempt is violated."' \
  'echo "Error: Invariant AuditStepOnlyAfterSpend is violated."' \
  'echo "Error: Invariant AuditNoStepAfterDispatchEnd is violated."' \
  'echo "Error: Invariant AuditFinishesNeverExceedAdmissions is violated."' \
  'echo "Error: Invariant AuditReleaseWaitsForSteps is violated."' \
  'echo "Error: Invariant AuditEnteredStateMatchesHistory is violated."' \
  'echo "Error: Action property AuditStepsNeverSpendOrSettle is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusalHealed is violated."' \
  'echo "Error: Invariant NotAuditWitnessLogoutHealed is violated."' \
  'echo "Error: Invariant NotAuditWitnessWindowRenewed is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedValueBlocked is violated."' \
  'echo "Error: Invariant NotAuditWitnessLoggedOutValueBlocked is violated."' \
  'echo "Error: Invariant NotAuditWitnessLateRefusalLeavesNewer is violated."' \
  'echo "Error: Invariant NotAuditWitnessCurrentRefusalWithdraws is violated."' \
  'echo "Error: Invariant NotAuditWitnessAdoptedBelowLease is violated."' \
  'echo "Error: Invariant NotAuditWitnessReleasedBound is violated."' \
  'echo "Error: Action property AuditGenerationNeverDecreases is violated."' \
  'echo "Error: Invariant released_publication_only_without_credential is violated."' \
  'echo "Error: Invariant NotAuditWitnessLaterRecordTaken is violated."' \
  'echo "Error: Invariant NotAuditWitnessTakenRecordRefused is violated."' \
  'echo "Error: Invariant AuditRecordTakenAtMostOnce is violated."' \
  'echo "Error: Invariant AuditAdoptionVerdict is violated."' \
  'echo "Error: Action property AuditRestoreSetsOwnTime is violated."' \
  'echo "Error: Action property AuditRefusalKeepsPublication is violated."' \
  'echo "Error: Action property AuditReplacingRestoreAdvancesGeneration is violated."' \
  'echo "Error: Invariant NotAuditWitnessExpiredByTimer is violated."' \
  'echo "Error: Invariant NotAuditWitnessExpiredAtDispatch is violated."' \
  'echo "Error: Invariant NotAuditWitnessExpiredWhileDownSettledOnRead is violated."' \
  'echo "Error: Invariant NotAuditWitnessAdmittedOneTickBeforeDeadline is violated."' \
  'echo "Error: Invariant NotAuditWitnessRollbackAfterExpiryStillRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessRevokedThenRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessEndedWithSubjectThenRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessRevokeAfterDeadlineRecordsExpiry is violated."' \
  'echo "Error: Invariant NotAuditWitnessSubjectEndAfterDeadlineRecordsExpiry is violated."' \
  'echo "Error: Invariant NotAuditWitnessUnpersistedRefusalThenAdmitted is violated."' \
  'echo "Error: Invariant NotAuditWitnessRunEndedThenRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessLaterRunEndsStaleGrant is violated."' \
  'echo "Error: Invariant NotAuditWitnessHostCallOutsideRunRefusedWithoutEnding is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecoveryEndsInterruptedRun is violated."' \
  'echo "Error: Invariant NotAuditWitnessSubjectEndOfRunEndedGrantChangesNothing is violated."' \
  'echo "Error: Invariant AuditExpiryNotEarly is violated."' \
  'echo "Error: Invariant AuditNoAdmitAtOrAfterDeadline is violated."' \
  'echo "Error: Action property AuditTerminalLatched is violated."' \
  'echo "Error: Invariant AuditTerminalNeverAdmits is violated."' \
  'echo "Error: Invariant AuditVisibleOnlyWhileLive is violated."' \
  'echo "Error: Invariant AuditRunScopedUseInItsRun is violated."' \
  'echo "Error: Invariant AuditRunEndOnlyAfterItsRun is violated."' \
  'for action in AbortSpawnExecActiveRunning RecoverIdentityEntrySeatedRunning RecoverIdentityEntrySeatedStopped AdoptLegacyIdentityEntryAdopted AdoptLegacyIdentityEntryAdoptedUnlisted AdoptLegacyIdentityEntryNameHeldByWorker AdoptLegacyIdentityEntryRetireUnadopted AdoptLegacyIdentityEntryNotAdoptable AdoptLegacyIdentityEntryStaleObservation AdoptLegacyIdentityEntryNotSeated AdoptLegacyIdentityEntryAlreadyAnEntry AdoptLegacyIdentityEntryNonAuthoritative AdoptLegacyIdentityEntryMobNotRunningStopped ProbeMemberAdmissionDuplicateRunning ProbeMemberAdmissionAdmittedRunning ProbeMemberAdmissionIdentityMemberRunning ProbeMemberAdmissionDuplicateStopped ProbeMemberAdmissionAdmittedStopped ProbeMemberAdmissionIdentityMemberStopped ResolveAgentLaneMemberAdmissionAdmittedRunning ResolveAgentLaneMemberAdmissionIdentityMemberRunning ResolveAgentLaneMemberAdmissionAdmittedStopped ResolveAgentLaneMemberAdmissionIdentityMemberStopped ReconcileRunning EnsureMemberRunningExisting EnsureMemberRunningMissing DestroyFromAny ResetToRunning DeclareIdentityEntryKept DeclareIdentityEntrySeatOwed DeclareIdentityEntryLifecycleInFlight DeclareIdentityEntryRefusedNameHeldByWorker DeclareIdentityEntryRefusedHostAdopted DeclareIdentityEntryRefusedNonAuthoritative DeclareIdentityEntryMobNotRunningDestroyed SealDeclaredRosterSealed SealDeclaredRosterRefused SealDeclaredRosterNonAuthoritative SealDeclaredRosterMobNotRunningDestroyed UnlistIdentityEntryRemoved RecoverIdentityEntryRetiringMarkedRunning ForgetArchivedSession DeclareIdentityEntryRuntimeModeRestamp DeclareIdentityEntryRoleMigrate DeclareIdentityEntryRoleRotate DeclareIdentityEntryRoleMigrationHeld DeclareIdentityEntryHostedOnFirstUse DeclareIdentityEntryAwaitHeldCreation DeclareIdentityEntryMobNotRunningStopped DeclareIdentityEntryMobNotRunningCompleted SealDeclaredRosterMobNotRunningStopped SealDeclaredRosterMobNotRunningCompleted BeginSpawnExecRemote AbortSpawnExecMaterializePendingRunning BindOwnerBridgeSessionRunning BeginHostBindFreshUnplaced CommitHostBind RecoverIdentityEntryRetiringStaleRunning OpenDeclaredApplyOpened OpenDeclaredApplyBusy OpenDeclaredApplyMobNotRunningStopped OpenDeclaredApplyMobNotRunningCompleted CloseDeclaredApplyRunning CloseDeclaredApplyStopped CloseDeclaredApplyCompleted CommitSpawnMembershipRemote ObserveMemberRetirementArchivedPlacedLiveRunning RetireRemoteReleasingRunning AuthorizeExplicitResumeMemberHeldRunning AdmitResetRunning AdmitResetStopped AdmitResetCompleted BeginPlacedCompletionLifecycleQuiesceStoppedReplay BeginPlacedCompletionLifecycleQuiesceCompletedReplay AuthorizeExplicitResumeMemberHeldStopped OpenDeclaredApplyMobNotRunningDestroyed CloseDeclaredApplyDestroyed; do echo "<$action line 1, col 1 to line 1, col 2 of module model>: 1:1"; done' \
  'echo "Error: Action property NotAuditWitnessCustodyCommit is violated."' \
  'echo "Error: Action property NotAuditWitnessCustodyAborted is violated."' \
  'echo "Error: Action property NotAuditWitnessReplayed is violated."' \
  'echo "Error: Action property NotAuditWitnessReplayedStopped is violated."' \
  'echo "Error: Action property NotAuditWitnessAdopted is violated."' \
  'echo "Error: Action property NotAuditWitnessReconcileSparesEntry is violated."' \
  'echo "Error: Action property NotAuditWitnessReconcileSpawnsWorkerOnly is violated."' \
  'echo "Error: Action property NotAuditWitnessUnseated is violated."' \
  'echo "Error: Invariant NotAuditWitnessProbeRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessLaneRefusedStopped is violated."' \
  'echo "Error: Invariant NotAuditWitnessTwoEntries is violated."' \
  'echo "Error: Action property NotAuditWitnessEntrySeated is violated."' \
  'echo "Error: Invariant NotAuditWitnessEntryLive is violated."' \
  'echo "Error: Action property NotAuditWitnessEntryRetiredLive is violated."' \
  'echo "Error: Action property NotAuditWitnessEntryArchived is violated."' \
  'echo "Error: Action property NotAuditWitnessEntryRotated is violated."' \
  'echo "Error: Action property NotAuditWitnessEntryDestroyArchived is violated."' \
  'echo "Error: Action property NotAuditWitnessEntryDestroyedMob is violated."' \
  'echo "Error: Action property NotAuditWitnessEntryDestroyedForced is violated."' \
  'echo "Error: Action property NotAuditWitnessCustodyDestroyed is violated."' \
  'echo "Error: Action property NotAuditWitnessEntryRespawnRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessWorkerRespawnAdmitted is violated."' \
  'echo "Error: Action property NotAuditWitnessEntryRespawnRefusedStopped is violated."' \
  'echo "Error: Action property NotAuditWitnessWorkerPreservingArchive is violated."' \
  'echo "Error: Action property NotAuditWitnessEntryHostAdopted is violated."' \
  'echo "Error: Action property NotAuditWitnessHostMemberStands is violated."' \
  'echo "Error: Action property NotAuditWitnessTakeOverEndsUnseated is violated."' \
  'echo "Error: Action property NotAuditWitnessTakeOverDeferred is violated."' \
  'echo "Error: Action property NotAuditWitnessEntryReseatedOnRecord is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptedThenUnlisted is violated."' \
  'echo "Error: Action property NotAuditWitnessRelistedAfterUnlist is violated."' \
  'echo "Error: Action property NotAuditWitnessRevived is violated."' \
  'echo "Error: Action property NotAuditWitnessRetiredEntryKept is violated."' \
  'echo "Error: Action property NotAuditWitnessFreshAfterForget is violated."' \
  'echo "Error: Action property NotAuditWitnessSealRefusesUnseated is violated."' \
  'echo "Error: Action property NotAuditWitnessUnlistEndsUnseated is violated."' \
  'echo "Error: Action property NotAuditWitnessReplayMarked is violated."' \
  'echo "Error: Action property NotAuditWitnessDeclareOverAdopting is violated."' \
  'echo "Error: Action property NotAuditWitnessSealSparesAdopting is violated."' \
  'echo "Error: Action property NotAuditWitnessTakeOverDeferredBySeal is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptedEntryEnds is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptionMarkReplayed is violated."' \
  'echo "Error: Action property NotAuditWitnessSealSparesIntentNamed is violated."' \
  'echo "Error: Action property NotAuditWitnessSealSparesUnseatedIntentNamed is violated."' \
  'echo "Error: Action property NotAuditWitnessCandidateRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessNameHeldByWorker is violated."' \
  'echo "Error: Action property NotAuditWitnessHostAdopted is violated."' \
  'echo "Error: Action property NotAuditWitnessInFlight is violated."' \
  'echo "Error: Action property NotAuditWitnessResetEndsEntries is violated."' \
  'echo "Error: Action property NotAuditWitnessDestroyEndsEntries is violated."' \
  'echo "Error: Action property NotAuditWitnessRoleHoldRefusesPeerWake is violated."' \
  'echo "Error: Action property NotAuditWitnessMigrationVerdict is violated."' \
  'echo "Error: Action property NotAuditWitnessMigrationRestamped is violated."' \
  'echo "Error: Action property NotAuditWitnessRestampVerdict is violated."' \
  'echo "Error: Action property NotAuditWitnessRotateVerdict is violated."' \
  'echo "Error: Action property NotAuditWitnessRoleHoldEnded is violated."' \
  'echo "Error: Action property NotAuditWitnessFirstBootKeptOverRoleHold is violated."' \
  'echo "Error: Action property NotAuditWitnessRoleHoldDroppedAtArchive is violated."' \
  'echo "Error: Action property NotAuditWitnessRoleMoveTakesNewName is violated."' \
  'echo "Error: Action property NotAuditWitnessRoleMoveOwesEndpoint is violated."' \
  'echo "Error: Invariant NotAuditWitnessHeldWaiting is violated."' \
  'echo "Error: Action property NotAuditWitnessHeldSpawnSeats is violated."' \
  'echo "Error: Invariant NotAuditWitnessHosted is violated."' \
  'echo "Error: Action property NotAuditWitnessEverCreatedOwedSeat is violated."' \
  'echo "Error: Action property NotAuditWitnessPlacedCustody is violated."' \
  'echo "Error: Action property NotAuditWitnessPlacedWorker is violated."' \
  'echo "Error: Action property NotAuditWitnessPlacedCustodyAborted is violated."' \
  'echo "Error: Action property NotAuditWitnessListedAgainUnmarked is violated."' \
  'echo "Error: Action property NotAuditWitnessResumeRoleHeld is violated."' \
  'echo "Error: Action property NotAuditWitnessResumeRoleMigrationOwed is violated."' \
  'echo "Error: Action property NotAuditWitnessSeatKeepsRoleHold is violated."' \
  'echo "Error: Action property NotAuditWitnessUnlistedEndStopped is violated."' \
  'echo "Error: Action property NotAuditWitnessUnlistedEndRetired is violated."' \
  'echo "Error: Action property NotAuditWitnessUnlistedReplayEnd is violated."' \
  'echo "Error: Action property NotAuditWitnessReplayKeepsUnarchived is violated."' \
  'echo "Error: Action property NotAuditWitnessHostedReplayKept is violated."' \
  'echo "Error: Action property NotAuditWitnessStaleMarkIgnored is violated."' \
  'echo "Error: Action property NotAuditWitnessPreflightAdmitsMembers is violated."' \
  'echo "Error: Action property NotAuditWitnessResetEndsRetiredEntry is violated."' \
  'echo "Error: Action property NotAuditWitnessUnlistEndsRoleHold is violated."' \
  'echo "Error: Action property NotAuditWitnessResetEndsRoleHold is violated."' \
  'echo "Error: Action property NotAuditWitnessReplayEndsRoleHold is violated."' \
  'echo "Error: Action property NotAuditWitnessApplyBusy is violated."' \
  'echo "Error: Action property NotAuditWitnessDestroyEndsCommittedLadder is violated."' \
  'echo "Error: Action property NotAuditWitnessSealDefersInFlightSpawn is violated."' \
  'echo "Error: Action property NotAuditWitnessPlacedEntrySeated is violated."' \
  'echo "Error: Action property NotAuditWitnessPlacedEndHosted is violated."' \
  'echo "Error: Action property NotAuditWitnessMigrateKeepsHold is violated."' \
  'echo "Error: Action property NotAuditWitnessHoldEndsAtSameSessionCommit is violated."' \
  'echo "Error: Action property NotAuditWitnessHoldEndsAtFreshCommit is violated."' \
  'echo "Error: Action property NotAuditWitnessHoldKeptOnSameRole is violated."' \
  'echo "Error: Action property NotAuditWitnessSeatedResumeRevealsHold is violated."' \
  'echo "Error: Action property NotAuditWitnessResumeAnswersHeld is violated."' \
  'echo "Error: Action property NotAuditWitnessResumeAuthorizesSettled is violated."' \
  'echo "Error: Action property AuditRotationKeepsEntry is violated."' \
  'echo "Error: Action property AuditSeatRecordsEntryFromCustody is violated."' \
  'echo "Error: Action property AuditFreshLifeRespawnNeverAnEntry is violated."' \
  'echo "Error: Action property AuditPreservingArchiveNeverAnEntry is violated."' \
  'echo "Error: Invariant worker_reconcile_spares_entries is violated."' \
  'echo "Error: Invariant AuditProbeExactlyOne is violated."' \
  'echo "Error: Invariant AuditAdoptionExactlyOne is violated."' \
  'echo "Error: Action property AuditAdoptionNeedsObservation is violated."' \
  'echo "Error: Action property AuditRetireUnadoptedQualifies is violated."' \
  'echo "Error: Invariant entry_is_seated_or_has_an_unseated_cause is violated."' \
  'echo "Error: Invariant NotAuditWitnessHeldWhileRunCurrent is violated."' \
  'echo "Error: Invariant NotAuditWitnessReleasedThenStaged is violated."' \
  'echo "Error: Invariant NotAuditWitnessHeldEndsRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessHeldRunWaits is violated."' \
  'echo "Error: Invariant NotAuditWitnessReleasedRunResumes is violated."' \
  'echo "Error: Invariant NotAuditWitnessSettledDropsHold is violated."' \
  'echo "Error: Invariant NotAuditWitnessReleasedRunRequeues is violated."' \
  'echo "Error: Invariant NotAuditWitnessResumeWaitsForDestination is violated."' \
  'echo "Error: Invariant NotAuditWitnessResumedUnderItsDestination is violated."' \
  'echo "Error: Action property AuditHeldWorkNeverAdvances is violated."' \
  'echo "Error: Action property AuditHoldAndReleaseTouchOnlyHolds is violated."' \
  'echo "Error: Action property AuditResumedRunWaitsForDestination is violated."' \
  'echo "Error: Action property AuditResumedRunBindsItsDestination is violated."' \
  'echo "Error: Invariant input_controller_holds_are_kept_unstaged_governed_inputs is violated."' \
  'for action in AuditHoldHuman AuditHoldReview AuditHoldRefusedWindow AuditHoldRefusedSelfReview AuditHoldReplayed AuditHoldConflict AuditPresentAtDeadline AuditPresentRefusedSubjectChanged AuditPresentRefusedIncomplete AuditPresentToApprover AuditPresentRefusedUntimed AuditPresentRefusedWrongApproverAudience AuditPresentToReviewer AuditPresentRefusedWrongReviewerAudience AuditPresentRefusedNotOpen AuditDecideAtDeadline AuditDecideRefusedReviewStage AuditDecideRefusedEvidenceRequired AuditDecideRefusedSubjectChanged AuditDecideRefusedNotEligible AuditDecideRefusedSelfApproval AuditDecideRefusedPresentationIncomplete AuditDecideRefusedDecidedBeforePresentation AuditDecideApproved AuditDecideRejected AuditDecideRefusedNotOpen AuditReviewAtDeadline AuditReviewRefusedHumanStage AuditReviewRefusedWrongReviewer AuditReviewRefusedEvidenceRequired AuditReviewRefusedSubjectChanged AuditReviewRefusedPresentationIncomplete AuditReviewAllowed AuditReviewDenied AuditReviewEscalated AuditReviewRefusedNotOpen AuditWithdrawAtDeadline AuditWithdrawByHost AuditWithdrawByRequester AuditWithdrawRefusedNotRequester AuditWithdrawRefusedNotOpen AuditExpireOpenDue AuditExpireOpenNotDue AuditExpireApprovedDue AuditExpireApprovedSettlementOwed AuditExpireApprovedNotDue AuditExpireSettled AuditPlanInspectReceipt AuditPlanSeekAuthorization AuditPlanDeliverNotice AuditPlanIdle AuditAuthorizeExecution AuditAuthorizeExecutionAtDeadline AuditAuthorizeExecutionRefusedSettlementOwed AuditAuthorizeExecutionRefusedBinding AuditAuthorizeExecutionRefusedNotApproved AuditAuthorizeExecutionRefusedApproverRevoked AuditAuthorizeExecutionRefusedRevokedSettlementOwed AuditAwaitExecutionReceipt AuditObservationRefusedNotAuthorized AuditObservationRefusedNotApproved AuditExecutionObservationMismatch AuditReleaseExecution AuditReleaseExecutionAtDeadline AuditReleaseExecutionRefusedNotAuthorized AuditReleaseExecutionRefusedNotApproved AuditRecordExecuted AuditRecordExecutedRefusedNotAuthorized AuditRecordExecutedRefusedBinding AuditRecordExecutedReplayed AuditRecordExecutedReplayRefusedBinding AuditRecordExecutedRefusedNotApproved AuditCloseRefused AuditCloseRefusedWithPermit AuditCloseRefusedAtDeadline AuditCloseRefusedNotApproved AuditSettleNoticeDelivered AuditSettleNoticeFailed AuditSettleNoticeReplayed AuditSettleNoticeRefused AuditSettleNoticeRefusedNotEnded AuditOweCleanup AuditOweCleanupReplayed AuditOweCleanupRefusedNotAuthorized AuditOweCleanupRefusedNotApproved AuditSettleCleanup AuditSettleCleanupRefusedNotOwed AuditSettleCleanupRefusedNotEnded AuditSettleReply AuditSettleReplyReplayed AuditSettleReplyRefusedOther AuditSettleReplyRefusedNotExecuted AuditCommit; do echo "<$action line 1, col 1 to line 1, col 2 of module durable_decision_audit>: 1:1"; done' \
  'echo "Error: Invariant NotAuditWitnessHumanApprovalExecutedAndNoticed is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetriedAfterRelease is violated."' \
  'echo "Error: Invariant NotAuditWitnessExecutionRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessEscalatedThenHumanApproved is violated."' \
  'echo "Error: Invariant NotAuditWitnessStaleDigestThenApproved is violated."' \
  'echo "Error: Invariant NotAuditWitnessDecideAtDeadlineExpires is violated."' \
  'echo "Error: Invariant NotAuditWitnessWithdrawnThenDecideRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessSelfApprovalThenAnotherApproves is violated."' \
  'echo "Error: Invariant NotAuditWitnessCommitThenRecordReplayed is violated."' \
  'echo "Error: Invariant NotAuditWitnessHoldReplayedAndConflicting is violated."' \
  'echo "Error: Invariant NotAuditWitnessPermitAcrossDeadlineExecuted is violated."' \
  'echo "Error: Invariant NotAuditWitnessReleaseAfterDeadlineExpires is violated."' \
  'echo "Error: Invariant NotAuditWitnessAuthorizeAtDeadlineRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessDecidedBeforePresentationRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessApprovedAtThePresentation is violated."' \
  'echo "Error: Invariant NotAuditWitnessApproverRevokedEndsRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessRevokedPermitSettledExecuted is violated."' \
  'echo "Error: Invariant NotAuditWitnessCleanupSettledAfterExecution is violated."' \
  'echo "Error: Invariant NotAuditWitnessCleanupSettledAfterExpiry is violated."' \
  'echo "Error: Invariant NotAuditWitnessReplySettledThenAnotherRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessLinkedPresentationThenApproved is violated."' \
  'echo "Error: Invariant NotAuditWitnessUncountedCarriedThenApproved is violated."' \
  'echo "Error: Invariant NotAuditWitnessReleasedPlansAuthorization is violated."' \
  'echo "Error: Invariant NotAuditWitnessCommittedPlansInspectionAcrossDeadline is violated."' \
  'echo "Error: Invariant NotAuditWitnessExecutedPlansNotice is violated."' \
  'echo "Error: Invariant NotAuditWitnessDeliveredPlansIdle is violated."' \
  'echo "Error: Invariant NotAuditWitnessUnreadableBeforeCommit is violated."' \
  'echo "Error: Invariant NotAuditWitnessUnreadableAfterCommitAtDeadline is violated."' \
  'echo "Error: Invariant AuditTerminalsLatch is violated."' \
  'echo "Error: Invariant AuditApprovalIsAttested is violated."' \
  'echo "Error: Invariant AuditRejectionIsAttested is violated."' \
  'echo "Error: Invariant AuditExecutedOnlyFromApprovedWithHeldBinding is violated."' \
  'echo "Error: Invariant AuditExpiryOnlyAtTheDeadline is violated."' \
  'echo "Error: Invariant AuditApprovedExpiresOnlyWithoutPermit is violated."' \
  'echo "Error: Invariant AuditWithdrawOnlyOpenByRequesterOrHost is violated."' \
  'echo "Error: Invariant AuditSealedFieldsNeverChange is violated."' \
  'echo "Error: Invariant AuditNoticeOwedOnceAtTheEnd is violated."' \
  'echo "Error: Invariant AuditNoPermitAtOrAfterDeadline is violated."' \
  'echo "Error: Invariant AuditReleaseClearsPermit is violated."' \
  'echo "Error: Invariant AuditDecisionFollowsPresentation is violated."' \
  'echo "Error: Invariant AuditPermitOnlyForCurrentApprover is violated."' \
  'echo "Error: Invariant AuditCommittedIsSettleable is violated."' \
  'echo "Error: Invariant AuditFirstPresentationIsTheEarliest is violated."' \
  'echo "Error: Invariant AuditCleanupOwedUnderPermit is violated."' \
  'echo "Error: Invariant AuditCleanupSettledAfterTheEnd is violated."' \
  'echo "Error: Invariant AuditReplySettledOnce is violated."' \
  'echo "Error: Invariant AuditPlanMatchesDecision is violated."' \
  'echo "Error: Invariant AuditPlanIsReadOnly is violated."' \
  'echo "Error: Invariant AuditUnknownReceiptPreservesDecision is violated."' \
  'echo "Error: Invariant AuditOutstandingPermitBlocksRetry is violated."' \
  'echo "Error: Invariant first_presentation_is_a_reading is violated."' \
  'for action in AuditConfigure AuditIssueRoot AuditIssueChild AuditRevoke AuditResolve AuditSpend AuditSpendRefusedApproverRevoked AuditSpendUncertain AuditReleaseUncertain AuditRetry AuditRestart AuditPrepare AuditEnter AuditEnterStale; do echo "<$action line 1, col 1 to line 1, col 2 of module approval_grant_audit>: 1:1"; done' \
  'echo "Error: Invariant NotAuditWitnessApprovalChildIssued is violated."' \
  'echo "Error: Invariant NotAuditWitnessUsedOnce is violated."' \
  'echo "Error: Invariant NotAuditWitnessSecondUseRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessOtherDigestRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessOtherRequesterRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessOtherWorkRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessWindowElapsedRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessParentRevokedBeforeUseRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessApproverRevokedBeforeUseRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessDeviceTrustRefusedUnderRule is violated."' \
  'echo "Error: Invariant NotAuditWitnessSpentThenCrashStillSpent is violated."' \
  'echo "Error: Invariant NotAuditWitnessRacingSecondAttemptRefused is violated."' \
  'echo "Error: Invariant NotAuditWitnessPlainChildRefusedUnderRule is violated."' \
  'echo "Error: Invariant NotAuditWitnessUncertainSpendNotEntered is violated."' \
  'echo "Error: Invariant NotAuditWitnessUnlandedSpendRetried is violated."' \
  'echo "Error: Invariant AuditNoUseBeyondUses is violated."' \
  'echo "Error: Invariant AuditUseOnlyExactOperation is violated."' \
  'echo "Error: Invariant AuditUseOnlyBoundRequesterAndWork is violated."' \
  'echo "Error: Invariant AuditNoChildWithoutApprovalUnderRule is violated."' \
  'echo "Error: Invariant AuditNoApprovalChildWithoutRule is violated."' \
  'echo "Error: Invariant AuditRuleAssuranceHolds is violated."' \
  'echo "Error: Invariant AuditIssuedTermsAreApproved is violated."' \
  'echo "Error: Invariant AuditNoSpendAfterApproverRevoked is violated."' \
  'echo "Error: Invariant AuditOneGrantPerDecision is violated."' \
  'echo "Error: Invariant AuditSpendAdvancesPublication is violated."' \
  'echo "Error: Invariant AuditSpentSurvivesRestart is violated."' \
  'echo "Error: Invariant AuditUncertainOwnerUnchanged is violated."' \
  'echo "Error: Invariant AuditRetryNeedsRecovery is violated."' \
  'echo "Error: Invariant AuditLandedSpendRetained is violated."' \
  'echo "Error: Invariant unseated_entry_is_not_a_member is violated."' \
  'echo "Error: Invariant retiring_entry_is_a_declared_entry is violated."' \
  'echo "Error: Invariant marked_entry_has_no_spawn_in_flight is violated."' \
  'echo "Error: Invariant archived_session_record_is_unseated is violated."' \
  'echo "Error: Action property AuditEntryLeavesBySealDestroyOrReset is violated."' \
  'echo "Error: Action property AuditCandidateChangesNothing is violated."' \
  'echo "Error: Action property AuditHostAdoptedArchiveTakesOnlyAnAdoptingEntry is violated."' \
  'echo "Error: Action property AuditTakeOverEndsOnlyUnseated is violated."' \
  'echo "Error: Action property AuditApplyLeavesAdoptingEntryAlone is violated."' \
  'echo "Error: Action property AuditSealSparesIntentNamed is violated."' \
  'echo "Error: Action property AuditSeatTakesArchivedSession is violated."' \
  'echo "Error: Action property AuditHostPreparationNeverWoken is violated."' \
  'echo "Error: Action property AuditHostStepKeepsRoleHold is violated."' \
  'echo "Error: Action property AuditRoleHoldKeepsFirstBootRow is violated."' \
  'echo "Error: Invariant held_creation_entry_was_never_created is violated."' \
  'echo "Error: Action property AuditDormantSeatTakesOnlyOwedEntries is violated."' \
  'echo "Error: Invariant placed_entry_custody_is_hosted_on_first_use is violated."' \
  'echo "Error: Action property AuditLadderReservesEntryName is violated."' \
  'echo "Error: Action property AuditResumeRoleMoveNeedsMigration is violated."' \
  'echo "Error: Action property AuditSeatBindsArchivedOnlyAsRecord is violated."' \
  'echo "Error: Action property AuditForgetNamesRecord is violated."' \
  'echo "Error: Action property AuditListingUnmarks is violated."' \
  'echo "Error: Action property AuditSeatKeepsRoleHold is violated."' \
  'echo "Error: Invariant AuditDeclareExactlyOne is violated."' \
  'echo "Error: Invariant AuditSealExactlyOne is violated."' \
  'echo "Error: Action property AuditReplayRecordsOnlyArchived is violated."' \
  'echo "Error: Action property AuditHostedReplayKeepsHosted is violated."' \
  'echo "Error: Invariant AuditMarkReplayExactlyOne is violated."' \
  'echo "Error: Action property AuditResetOnEmptyRoster is violated."' \
  'echo "Error: Action property AuditResetPreflightChangesNothing is violated."' \
  'echo "Error: Invariant AuditResetPreflightAgrees is violated."' \
  'echo "Error: Invariant role_hold_belongs_to_an_entry is violated."' \
  'echo "Error: Action property AuditResumeHeldOnlyWhenOwed is violated."' \
  'echo "Error: Action property NotAuditWitnessResumeAnswersHeldStopped is violated."' \
  'echo "Error: Invariant spawn_exec_membership_commit_requires_runtime is violated."' \
  'echo "Error: Invariant AuditRolesDeclareExactlyOne is violated."' \
  'echo "Error: Action property AuditRoleMoveKeepsRoleHold is violated."' \
  'echo "Error: Action property AuditRoleMoveTakesItsEndpoint is violated."' \
  'echo "Error: Action property AuditSameSessionSeatsTheStartedRole is violated."' \
  'echo "Error: Invariant rotation_started_role_is_a_same_session_rotations is violated."' \
  'echo "Error: Action property AuditRoleHoldEndsAtNewRole is violated."' \
  'echo "Error: Action property AuditSeatedResumeWritesRoleHold is violated."' \
  'echo "Error: Invariant AuditHoldDeclareExactlyOne is violated."' \
  'echo "Error: Action property AuditResumeNeverRebuildsHeldMember is violated."' \
  'echo "Error: Action property AuditResumeHeldChangesNothing is violated."' \
  'echo "Error: Invariant AuditHeldDeclareExactlyOne is violated."' \
  'echo "Error: Invariant AuditApplyOpenExactlyOne is violated."' \
  'echo "Error: Invariant AuditPlacedDeclareExactlyOne is violated."' \
  'echo "Error: Action property AuditRemoteCommitSeatsEntry is violated."' \
  'for action in RecoverCreatedIdentityEntrySeatedRunning RecoverCreatedIdentityEntrySeatedStopped RecoverCreatedIdentityEntryRetiredRunning RecoverCreatedIdentityEntryRetiredStopped RecoverCreatedIdentityEntryPendingRunning RecoverCreatedIdentityEntryPendingStopped RecoverCreatedIdentityEntryTombstoneRunning RecoverCreatedIdentityEntryTombstoneStopped RecoverCreatedIdentityEntryUnreadableRunning RecoverCreatedIdentityEntryUnreadableStopped DeclareIdentityEntryRefusedNameOwnedByCreated DeclareIdentityEntryRefusedNameTombstoned DeclareIdentityEntryRefusedNameUnreadable AdoptLegacyIdentityEntryOtherCustody ResolveAgentLaneMemberAdmissionUnreadableNameRunning ResolveAgentLaneMemberAdmissionUnreadableNameStopped ProbeMemberAdmissionIdentityMemberOfAnotherOriginRunning ProbeMemberAdmissionIdentityMemberOfAnotherOriginStopped ProbeMemberAdmissionIdentityNameReservedRunning ProbeMemberAdmissionIdentityNameReservedStopped CommitSpawnActivationFinalRunning; do echo "<$action line 1, col 1 to line 1, col 2 of module model>: 1:1"; done' \
  'echo "Error: Action property NotAuditWitnessScanSeated is violated."' \
  'echo "Error: Action property NotAuditWitnessScanRetired is violated."' \
  'echo "Error: Action property NotAuditWitnessScanPending is violated."' \
  'echo "Error: Action property NotAuditWitnessScanTombstone is violated."' \
  'echo "Error: Action property NotAuditWitnessScanUnreadable is violated."' \
  'echo "Error: Action property NotAuditWitnessScanContradictedDeclared is violated."' \
  'echo "Error: Action property NotAuditWitnessScanContradictedMember is violated."' \
  'echo "Error: Action property NotAuditWitnessScanEntryTombstoned is violated."' \
  'echo "Error: Action property NotAuditWitnessReseatOnRecord is violated."' \
  'echo "Error: Action property NotAuditWitnessCreatedCustodyAborted is violated."' \
  'echo "Error: Action property NotAuditWitnessScanContradictedLadder is violated."' \
  'echo "Error: Action property NotAuditWitnessReconcileSparesReserved is violated."' \
  'echo "Error: Action property NotAuditWitnessEnsureSparesReserved is violated."' \
  'echo "Error: Action property NotAuditWitnessDestroyClearsReserved is violated."' \
  'echo "Error: Action property NotAuditWitnessSealKeepsCreated is violated."' \
  'echo "Error: Action property NotAuditWitnessSealSkipsUnreadable is violated."' \
  'echo "Error: Action property NotAuditWitnessProbeOtherOrigin is violated."' \
  'echo "Error: Action property NotAuditWitnessScanContradictedPlaced is violated."' \
  'echo "Error: Action property NotAuditWitnessReservedLadderAborted is violated."' \
  'echo "Error: Invariant AuditRecoverExactlyOne is violated."' \
  'echo "Error: Invariant AuditScanUnseatedCauses is violated."' \
  'echo "Error: Invariant tombstone_is_never_an_entry is violated."' \
  'echo "Error: Action property AuditNoLadderForReservedName is violated."' \
  'echo "Error: Action property AuditLadderCustodyMatchesOrigin is violated."' \
  'echo "Error: Invariant entry_custodies_are_disjoint is violated."' \
  'echo "Error: Action property AuditCreatedSeatTakesRecord is violated."' \
  'echo "Error: Invariant AuditReseatProbeExactlyOne is violated."' \
  'echo "Error: Invariant AuditNamesDeclareExactlyOne is violated."' \
  'echo "Error: Action property AuditSealNeverTouchesCreated is violated."' \
  'echo "Error: Invariant AuditNamesAdoptionExactlyOne is violated."' \
  'echo "Error: Invariant AuditNamesLaneExactlyOne is violated."' \
  'echo "Error: Action property AuditNoSeatUnderReservedName is violated."' \
  'for action in RecoverCreatedIdentityEntryRemovingRunning RecoverCreatedIdentityEntryRemovingStopped RecoverCreatedIdentityEntryArchivingRunning RecoverCreatedIdentityEntryArchivingStopped RecoverCreatedIdentityEntryArchivedRunning RecoverCreatedIdentityEntryArchivedStopped SetIdentityChangesHeldRunning SetIdentityChangesHeldStopped AdmitIdentityChangeAdmitted AdmitIdentityChangeReplayed AdmitIdentityChangeOperationReused AdmitIdentityChangeNonAuthoritative AdmitIdentityChangeChangesHeld AdmitIdentityChangeDecisionUnbound AdmitIdentityChangeDecisionExpired AdmitIdentityChangeImportedNotHostOperator AdmitIdentityChangeGrantRevoked AdmitIdentityChangeStaleSpec AdmitIdentityChangeMobNotRunningStopped RecordCreatedIdentityEntryRecorded RecordCreatedIdentityEntryNameHeldByIdentity RecordCreatedIdentityEntryNameHeldByWorker RecordCreatedIdentityEntryNameTombstoned RecordCreatedIdentityEntryNameUnreadable RecordCreatedIdentityEntryNonAuthoritative RecordCreatedIdentityEntryChangesHeld RecordCreatedIdentityEntryMobNotRunningStopped ArchiveIdentityEntryArchived RemoveIdentityEntryRetiring RemoveIdentityEntryRemoved RemoveIdentityEntryAlreadyRemoved RemoveIdentityEntryUnknown RemoveIdentityEntryInFlight RemoveIdentityEntryNameUnreadable RemoveIdentityEntryNonAuthoritative RemoveIdentityEntryChangesHeld RemoveIdentityEntryMobNotRunningStopped ArchiveIdentityEntryArchiving ArchiveIdentityEntryAlreadyArchived ArchiveIdentityEntryOwnedByRoster ArchiveIdentityEntryUnknown ArchiveIdentityEntryInFlight ArchiveIdentityEntryNameUnreadable ArchiveIdentityEntryNonAuthoritative ArchiveIdentityEntryChangesHeld ArchiveIdentityEntryMobNotRunningStopped UnarchiveIdentityEntryRestored UnarchiveIdentityEntryNotArchived UnarchiveIdentityEntryOwnedByRoster UnarchiveIdentityEntryUnknown UnarchiveIdentityEntryInFlight UnarchiveIdentityEntryNameUnreadable UnarchiveIdentityEntryNonAuthoritative UnarchiveIdentityEntryChangesHeld UnarchiveIdentityEntryMobNotRunningStopped DeclareIdentityEntryPreparationPending BeginPreparationConstructionHeld BeginPreparationConstructionNotPending BeginPreparationConstructionNotConstructed BeginPreparationConstructionConstructionOpen BeginPreparationConstructionNonAuthoritative BeginPreparationConstructionMobNotRunningStopped SettleHostPreparationSeat SettleHostPreparationActivationAccepted SettleHostPreparationNotPending SettleHostPreparationConstructionRequired SettleHostPreparationConstructionOpen SettleHostPreparationStaleAttempt SettleHostPreparationExpired SettleHostPreparationMismatch SettleHostPreparationActivationPending SettleHostPreparationNonAuthoritative SettleHostPreparationMobNotRunningStopped EndPreparationConstructionEndedRunning EndPreparationConstructionEndedStopped EndPreparationConstructionNotOpenRunning EndPreparationConstructionNotOpenStopped EndPreparationConstructionActivationPendingRunning EndPreparationConstructionActivationPendingStopped CommitSpawnMembershipFresh ObserveMemberRetirementArchivedLiveStopped BeginPlacedCompletionLifecycleQuiesceFresh AdmitDestroyCleanup AdmitDestroyMemberRetireArchiveOnlyRunning SessionIngressDetachedForMobDestroyRunning ObserveDestroyMemberRetirementArchivedLiveRunning ArchiveIdentityEntryPreparationPending DeclareIdentityEntryKept DeclareIdentityEntryLifecycleInFlight DeclareIdentityEntryRecordOnly DeclareIdentityEntrySeatOwed BeginSpawnExecFreshPeerOnly CommitSpawnMembershipFreshPeerOnly AbortSpawnExecActiveRunning RetireRunningReleasingArchiveOnly ObserveMemberRetirementArchivedLive SeedMemberResidencyRunning AuthorizeSpawnProfileRunning BeginSpawnExecFresh CommitDormantSeatRunning RecoverRosterMemberRunning RecoverMemberSessionBindingFreshRunning RecoverCreatedIdentityEntrySeatedRunning RecoverCreatedIdentityEntryUnreadableRunning SealBootMaterializationPlan UnlistIdentityEntryRetiring UnlistIdentityEntryRemoved UnlistIdentityEntryDeferred UnlistIdentityEntryNotADeclaredEntry UnlistIdentityEntryNonAuthoritative UnlistIdentityEntryMobNotRunningStopped; do echo "<$action line 1, col 1 to line 1, col 2 of module model>: 1:1"; done' \
  'echo "Error: Action property NotAuditWitnessCommitRecordedPending is violated."' \
  'echo "Error: Action property NotAuditWitnessCommitRecordedHosted is violated."' \
  'echo "Error: Action property NotAuditWitnessCommitRecordedHeld is violated."' \
  'echo "Error: Action property NotAuditWitnessCommitStaleSpec is violated."' \
  'echo "Error: Action property NotAuditWitnessCommitHeldRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessCommitWorkerRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessCommitCreatedSeat is violated."' \
  'echo "Error: Action property NotAuditWitnessCommitHeldCreated is violated."' \
  'echo "Error: Action property NotAuditWitnessUpdateMigrates is violated."' \
  'echo "Error: Action property NotAuditWitnessUpdateRestamps is violated."' \
  'echo "Error: Action property NotAuditWitnessUpdateOfUnseated is violated."' \
  'echo "Error: Action property NotAuditWitnessUpdateLive is violated."' \
  'echo "Error: Action property NotAuditWitnessUpdateRebuild is violated."' \
  'echo "Error: Action property NotAuditWitnessRemovalRetiring is violated."' \
  'echo "Error: Action property NotAuditWitnessRemovalEndsAtTerminal is violated."' \
  'echo "Error: Action property NotAuditWitnessRemovalEndsAtStoppedTerminal is violated."' \
  'echo "Error: Action property NotAuditWitnessRemovalStoreOwnedEndsAtTerminal is violated."' \
  'echo "Error: Action property NotAuditWitnessRemovalDestroyClearsMark is violated."' \
  'echo "Error: Action property NotAuditWitnessRemovalAtOnce is violated."' \
  'echo "Error: Action property NotAuditWitnessRemovalOfArchived is violated."' \
  'echo "Error: Action property NotAuditWitnessRemovalAlreadyRemoved is violated."' \
  'echo "Error: Action property NotAuditWitnessRemovalRefusesDeclaration is violated."' \
  'echo "Error: Action property NotAuditWitnessArchiveRetires is violated."' \
  'echo "Error: Action property NotAuditWitnessArchiveAtTerminal is violated."' \
  'echo "Error: Action property NotAuditWitnessArchiveRestored is violated."' \
  'echo "Error: Action property NotAuditWitnessArchiveReseated is violated."' \
  'echo "Error: Action property NotAuditWitnessArchiveOwnedByRoster is violated."' \
  'echo "Error: Action property NotAuditWitnessArchivePendingRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessArchiveUpdateRecordOnly is violated."' \
  'echo "Error: Action property NotAuditWitnessArchiveRemovalWaits is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepRosterPending is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepRosterSettledByDeclaration is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepStoreSettleSeats is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepAccepted is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepPublished is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepRosterPublished is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepAbortRefusedWhileActivating is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepExpired is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepRemovalEndsHeld is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepRemovalWaits is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepArchiveRefusedWhileHeld is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepUpdateRecordOnly is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepLadderOpensAfterAcceptance is violated."' \
  'echo "Error: Action property NotAuditWitnessPrepRosterLadderOpensAfterAcceptance is violated."' \
  'echo "Error: Action property NotAuditWitnessPlacedCreated is violated."' \
  'echo "Error: Action property NotAuditWitnessPeerOnlyCreated is violated."' \
  'echo "Error: Action property NotAuditWitnessUnlistMarksSeated is violated."' \
  'echo "Error: Action property NotAuditWitnessUnlistRemovesUnseated is violated."' \
  'echo "Error: Action property NotAuditWitnessUnlistDefersLadder is violated."' \
  'echo "Error: Action property NotAuditWitnessUnlistEndsAtTerminal is violated."' \
  'echo "Error: Action property NotAuditWitnessUnlistedNameRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessUnlistLeavesCreated is violated."' \
  'echo "Error: Action property NotAuditWitnessRecoveredRemovalEnds is violated."' \
  'echo "Error: Action property NotAuditWitnessRecoveredArchiveEnds is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeDeclared is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeToUnseatedDeclared is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeSecondDeclaration is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgePeerUnknown is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeEndedByOwner is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeEndedByPolicy is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeNotOwner is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeEndedByPeerRemoval is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeEndedByOwnerRemoval is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeKeptByThirdRemoval is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeKeptByArchive is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeUnwireRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeRecovered is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeOutOfForce is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeOutOfForceUnwire is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeRealized is violated."' \
  'echo "Error: Action property NotAuditWitnessEdgeRestoredToNoEntry is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptRosterSeated is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptRosterOwedSeat is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptWorker is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptStaleGeneration is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptUnlistingRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptRetiringRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptApplyOpen is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptStoreOwned is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptNotAMember is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptTombstoned is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptUnreadable is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptHeld is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptCandidate is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptStopped is violated."' \
  'echo "Error: Action property NotAuditWitnessAdoptOverrideRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessCycleReserved is violated."' \
  'echo "Error: Action property NotAuditWitnessCycleDeclaredKept is violated."' \
  'echo "Error: Action property NotAuditWitnessCycleInPlace is violated."' \
  'echo "Error: Action property NotAuditWitnessCycleOwedSeat is violated."' \
  'echo "Error: Action property NotAuditWitnessCycleTombstone is violated."' \
  'echo "Error: Action property NotAuditWitnessCycleNameTaken is violated."' \
  'echo "Error: Action property NotAuditWitnessCycleReleased is violated."' \
  'echo "Error: Action property NotAuditWitnessCyclePurgeNothing is violated."' \
  'echo "Error: Action property NotAuditWitnessCyclePlainInPlace is violated."' \
  'echo "Error: Action property NotAuditWitnessCyclePlainOtherSession is violated."' \
  'echo "Error: Invariant AuditUpdateExactlyOne is violated."' \
  'echo "Error: Action property AuditRemovalTombstones is violated."' \
  'echo "Error: Action property AuditArchivedKeepsItsName is violated."' \
  'echo "Error: Action property AuditArchivedNeverSeated is violated."' \
  'echo "Error: Action property AuditPendingSeatedOnlyByItsActivation is violated."' \
  'echo "Error: Invariant AuditAcceptedActivationIsFinal is violated."' \
  'echo "Error: Invariant AuditConstructionAwaitsPreparation is violated."' \
  'echo "Error: Action property AuditConstructedNeverSettledWithoutAttempt is violated."' \
  'echo "Error: Action property AuditRecordCauseFollowsFacts is violated."' \
  'echo "Error: Invariant AuditRecordExactlyOne is violated."' \
  'echo "Error: Invariant AuditAdmitExactlyOne is violated."' \
  'echo "Error: Invariant AuditReviewedEditCurrent is violated."' \
  'echo "Error: Invariant AuditEditKeepsMember is violated."' \
  'echo "Error: Invariant AuditBuildDeliveryCurrent is violated."' \
  'echo "Error: Action property AuditHeldNeverSeatedDormant is violated."' \
  'echo "Error: Invariant AuditUpdateParity is violated."' \
  'echo "Error: Invariant AuditRemovalExactlyOne is violated."' \
  'echo "Error: Action property AuditPendingNeverArchived is violated."' \
  'echo "Error: Invariant AuditArchiveExactlyOne is violated."' \
  'echo "Error: Invariant AuditPrepExactlyOne is violated."' \
  'echo "Error: Action property AuditUnlistDecidesItsIdentityAlone is violated."' \
  'echo "Error: Action property AuditRecordTakesFreeNames is violated."' \
  'echo "Error: Invariant AuditUnlistExactlyOne is violated."' \
  'echo "Error: Invariant construction_is_held_or_activating is violated."' \
  'echo "Error: Invariant entry_ending_marks_are_seated_and_disjoint is violated."' \
  'echo "Error: Invariant archived_entry_is_store_owned is violated."' \
  'echo "Error: Action property AuditStoreUpdateKeepsStanding is violated."' \
  'echo "Error: Action property AuditCreatedEntryNeverDeclared is violated."' \
  'echo "Error: Invariant AuditEdgesExactlyOne is violated."' \
  'echo "Error: Action property AuditOnlyTheOwnerEndsItsEdge is violated."' \
  'echo "Error: Action property AuditOwnedEdgeEndsOnlyByItsOwnerOrAnEnd is violated."' \
  'echo "Error: Action property AuditOwnedEdgeKeepsItsOwner is violated."' \
  'echo "Error: Action property AuditOwnedEdgeBindsIdentitiesOnly is violated."' \
  'echo "Error: Action property AuditRestoreIsTheRecovery is violated."' \
  'echo "Error: Invariant AuditAdoptExactlyOne is violated."' \
  'echo "Error: Action property AuditAdoptionKeepsTheIncarnation is violated."' \
  'echo "Error: Action property AuditAdoptionTakesASettledMember is violated."' \
  'echo "Error: Action property AuditAdoptionTakesNoOverriddenWorker is violated."' \
  'echo "Error: Invariant AuditCycleExactlyOne is violated."' \
  'echo "Error: Action property AuditPurgeTouchesNothingElse is violated."' \
  'echo "Error: Invariant AuditImportRestoresOverNoRow is violated."' \
  'echo "Error: Action property AuditImportKeepsTheIncarnation is violated."' \
  'echo "Error: Action property AuditPurgeNeedsRows is violated."' \
  'echo "Error: Action property AuditImportBindsOnTheRecordsSession is violated."' \
  'echo "Error: Invariant created_origin_without_row_is_unreadable is violated."' \
  'for action in PurgeIdentityRowsPurged PurgeIdentityRowsNonAuthoritative PurgeIdentityRowsReplayed PurgeIdentityRowsOperationReused PurgeIdentityRowsRowsPurged PurgeIdentityRowsNotHostOperator PurgeIdentityRowsChangesNotHeld PurgeIdentityRowsNothingToPurge PurgeIdentityRowsMobNotRunningStopped RecoverRowlessCreatedEntryReservedRunning RecoverRowlessCreatedEntryReservedStopped RecoverRowlessCreatedEntryKeptRunning RecoverRowlessCreatedEntryKeptStopped ImportIdentityRecordRestoredInPlace ImportIdentityRecordRestoredOwedSeat ImportIdentityRecordRestoredPending ImportIdentityRecordRestoredArchived ImportIdentityRecordRestoredTombstone ImportIdentityRecordRestoredByAdoption ImportIdentityRecordUnchanged ImportIdentityRecordNameTakenMeanwhile ImportIdentityRecordUnsettled ImportIdentityRecordNonAuthoritative ImportIdentityRecordChangesHeld ImportIdentityRecordRowsPurged ImportIdentityRecordMobNotRunningStopped AdmitIdentityChangeRowsPurged; do echo "<$action line 1, col 1 to line 1, col 2 of module model>: 1:1"; done' \
  'for action in AdoptIdentityIntoStoreAdopted AdoptIdentityIntoStoreNotAdoptable AdoptIdentityIntoStorePredecessorMismatch AdoptIdentityIntoStoreAdmissionUnsettled AdoptIdentityIntoStoreDeclaredApplyOpen AdoptIdentityIntoStoreNameUnreadable AdoptIdentityIntoStoreNameTombstoned AdoptIdentityIntoStoreNonAuthoritative AdoptIdentityIntoStoreChangesHeld AdoptIdentityIntoStoreMobNotRunningStopped UnlistIdentityEntryRetiring OpenDeclaredApplyOpened CloseDeclaredApplyRunning; do echo "<$action line 1, col 1 to line 1, col 2 of module model>: 1:1"; done' \
  'echo "Error: Invariant owned_edge_joins_no_tombstone is violated."' \
  'echo "Error: Invariant owned_edge_owner_is_a_store_owned_end is violated."' \
  'for action in DeclareOwnedIdentityEdgeDeclared DeclareOwnedIdentityEdgeAlreadyOwned DeclareOwnedIdentityEdgePeerUnknown DeclareOwnedIdentityEdgeOwnerInvalid DeclareOwnedIdentityEdgeMobNotRunningStopped EndOwnedIdentityEdgeEnded EndOwnedIdentityEdgeNotOwner EndOwnedIdentityEdgeAbsent EndOwnedIdentityEdgeNonAuthoritative EndOwnedIdentityEdgeChangesHeld EndOwnedIdentityEdgeMobNotRunningStopped AdmitMemberUnwireAdmittedRunning AdmitMemberUnwireAdmittedStopped AdmitMemberUnwireOwnedEdgeRunning AdmitMemberUnwireOwnedEdgeStopped RecoverOwnedIdentityEdgeRecoveredRunning RecoverOwnedIdentityEdgeRecoveredStopped RecoverOwnedIdentityEdgeSkippedRunning RecoverOwnedIdentityEdgeSkippedStopped AdmitOwnedEdgeRealizationRealizeRunning AdmitOwnedEdgeRealizationRealizeStopped AdmitOwnedEdgeRealizationNotOwnedRunning AdmitOwnedEdgeRealizationNotOwnedStopped AdmitOwnedEdgeRealizationEndNotAnIdentityRunning RestoreOwnedIdentityEdgeRestored RestoreOwnedIdentityEdgeSkipped RestoreOwnedIdentityEdgeMobNotRunningStopped; do echo "<$action line 1, col 1 to line 1, col 2 of module model>: 1:1"; done' \
  'echo "<C1RecoverInBootOrder line 1, col 1 to line 1, col 2 of module created_identity_audit>: 1:1"' \
  'echo "<ArchiveRetireReleasing line 1, col 1 to line 1, col 2 of module created_identity_audit>: 1:1"' \
  'echo "<RecoveredRetireReleasing line 1, col 1 to line 1, col 2 of module created_identity_audit>: 1:1"' \
  'echo "<C1OneRowRemoving line 1, col 1 to line 1, col 2 of module created_identity_audit>: 1:1"' \
  'echo "<C1OneRowArchiving line 1, col 1 to line 1, col 2 of module created_identity_audit>: 1:1"' \
  'echo "<C1OneRowUnreadable line 1, col 1 to line 1, col 2 of module created_identity_audit>: 1:1"' \
  'echo "<CycleRestoresInPlace line 1, col 1 to line 1, col 2 of module created_identity_audit>: 1:1"' \
  'echo "<CycleRestoresOwedSeat line 1, col 1 to line 1, col 2 of module created_identity_audit>: 1:1"' \
  'echo "<CycleRestoresPending line 1, col 1 to line 1, col 2 of module created_identity_audit>: 1:1"' \
  'echo "<CycleRestoresArchived line 1, col 1 to line 1, col 2 of module created_identity_audit>: 1:1"' \
  'echo "<CycleRestoresTombstone line 1, col 1 to line 1, col 2 of module created_identity_audit>: 1:1"' \
  'echo "<CycleRestoresByAdoption line 1, col 1 to line 1, col 2 of module created_identity_audit>: 1:1"' \
  'for action in SubmitWorkRunningExternal SubmitWorkRunningExternalPeerOnly SubmitWorkRunningInternal SubmitWorkRunningInternalPeerOnly ResolveSubmitWorkRejectionMemberNotFound ResolveSubmitWorkRejectionStaleFenceToken ResolveSubmitWorkRejectionIdentityMember ResolveSubmitWorkRejectionIdentityMemberUnreadableName ResolveSubmitWorkRejectionNotExternallyAddressable ResolveSubmitWorkRejectionPeerOnlyNotExternallyAddressable ResolveSubmitWorkRejectionStaleSessionBinding; do echo "<$action line 1, col 1 to line 1, col 2 of module model>: 1:1"; done' \
  'echo "Error: Action property NotAuditWitnessDoorsExternalWorkerAdmitted is violated."' \
  'echo "Error: Action property NotAuditWitnessDoorsInternalEntryAdmitted is violated."' \
  'echo "Error: Action property NotAuditWitnessDoorsExternalEntryRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessDoorsExternalCreatedRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessDoorsExternalEntryMovedSessionRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessDoorsExternalWorkerMovedSessionRefused is violated."' \
  'echo "Error: Action property NotAuditWitnessDoorsInternalEntryMovedSessionRefused is violated."' \
  'echo "Error: Invariant AuditDoorsNoExternalEntryAdmission is violated."' \
  'echo "Error: Invariant AuditDoorsAtMostOne is violated."' \
  'echo "Error: Invariant AuditDoorsEntryExactlyOne is violated."' \
  'for action in SetOperatorInstructionNewRunning SetOperatorInstructionAdvanceRunning SetOperatorInstructionDuplicateRunning SetOperatorInstructionStaleRunning SetOperatorInstructionConflictRunning RevokeOperatorInstructionUnknownSlotRunning RevokeOperatorInstructionStaleRunning RevokeOperatorInstructionDuplicateRunning RevokeOperatorInstructionConflictRunning RevokeOperatorInstructionAdvanceRunning PrepareMemberInstructionDeliveryNotOwedRunning PrepareMemberInstructionDeliveryDeliverRunning PrepareMemberInstructionDeliveryUnbornRunning PrepareMemberInstructionDeliveryUnboundRunning RecordMemberInstructionTargetNotOwedRunning RecordMemberInstructionTargetStaleSessionRunning RecordMemberInstructionTargetSupersededRunning RecordMemberInstructionTargetCurrentRunning RecordMemberInstructionTargetUnmintedRunning RefuseMemberInstructionTargetNotOwedRunning RefuseMemberInstructionTargetStaleSessionRunning RefuseMemberInstructionTargetSupersededRunning RefuseMemberInstructionTargetBlockedRunning PrepareMemberInstructionDeliveryRetiringRunning RetireRunningReleasingArchiveOnly ResolveMemberInstructionReleaseAuthorizedRunning ResolveMemberInstructionReleaseNotNeededRunning RecordMemberInstructionLineageRunning; do echo "<$action line 1, col 1 to line 1, col 2 of module model>: 1:1"; done' \
  'for action in BindMemberInstructionAttemptRunning BindMemberInstructionAttemptStopped; do echo "<$action line 1, col 1 to line 1, col 2 of module model>: 1:1"; done' \
  'echo "<AuditReplay line 1, col 1 to line 1, col 2 of module operator_instruction_delivery_audit>: 1:1"' \
  'echo "<AuditEndLife line 1, col 1 to line 1, col 2 of module operator_instruction_delivery_audit>: 1:1"' \
  'echo "Error: Action property NotAuditWitnessProfileWriteOwesOne is violated."' \
  'echo "Error: Action property NotAuditWitnessRetargetOwesLeaver is violated."' \
  'echo "Error: Action property NotAuditWitnessMemberRetargetOwesBoth is violated."' \
  'echo "Error: Action property NotAuditWitnessRecordedReowed is violated."' \
  'echo "Error: Action property NotAuditWitnessBlockedThenUnblocked is violated."' \
  'echo "Error: Action property NotAuditWitnessRecordCloses is violated."' \
  'echo "Error: Action property NotAuditWitnessForkWriteOwesFork is violated."' \
  'echo "Error: Action property NotAuditWitnessMemberWriteSkipsFork is violated."' \
  'echo "Error: Action property NotAuditWitnessLineageRecordOwes is violated."' \
  'echo "Error: Action property NotAuditWitnessSeatAfterWriteOwed is violated."' \
  'echo "Error: Action property NotAuditWitnessUnseatDropsFacts is violated."' \
  'echo "Error: Action property NotAuditWitnessIdentityEndDropsLineage is violated."' \
  'echo "Error: Action property NotAuditWitnessForkOwedWithoutSeatedRoot is violated."' \
  'echo "Error: Action property NotAuditWitnessForkOfForkFollowsTheFirstMember is violated."' \
  'echo "Error: Action property NotAuditWitnessForkRecordSkipsSiblingFork is violated."' \
  'echo "Error: Action property NotAuditWitnessReseatKeepsLineage is violated."' \
  'echo "Error: Action property NotAuditWitnessReseatedForkOwedByRootRecord is violated."' \
  'echo "Error: Action property NotAuditWitnessLineageRecordRepeated is violated."' \
  'echo "Error: Action property NotAuditWitnessForkWriteSkipsBystander is violated."' \
  'echo "Error: Invariant NotAuditWitnessRootHoldsAnEntry is violated."' \
  'echo "Error: Invariant NotAuditWitnessDormantDeliverable is violated."' \
  'echo "Error: Invariant NotAuditWitnessUnbornOwedDeferred is violated."' \
  'echo "Error: Invariant NotAuditWitnessUnboundOwedDeferred is violated."' \
  'echo "Error: Invariant NotAuditWitnessRetiringReleasable is violated."' \
  'echo "Error: Action property AuditWriteOwesExactlyTheSelected is violated."' \
  'echo "Error: Invariant AuditOwedIsSeatedAndUnblocked is violated."' \
  'echo "Error: Action property AuditLineageRecordOwesTheGeneration is violated."' \
  'echo "Error: Invariant AuditLineageOnlyBeforeASnapshot is violated."' \
  'echo "Error: Invariant member_instruction_lineage_names_another_member is violated."' \
  'echo "Error: Action property AuditLineageRecordWritesTheGivenRoot is violated."' \
  'echo "Error: Action property AuditLineageKeptUnlessRecordedOrEnded is violated."' \
  'echo "Error: Action property AuditIdentityEndLeavesNoLineage is violated."' \
  'echo "Error: Invariant AuditDeliversOnlyToBoundBornMembers is violated."' \
  'echo "Error: Action property AuditSeatOwesTheGeneration is violated."' \
  'echo "Error: Action property AuditUnseatLeavesNoFact is violated."' \
  'echo "Error: Invariant NotAuditWitnessReviseDropsEarlierAck is violated."' \
  'echo "Error: Invariant NotAuditWitnessLateAckAccepted is violated."' \
  'echo "Error: Invariant NotAuditWitnessDeleteDropsEarlierAck is violated."' \
  'echo "Error: Invariant AuditAckSetAnswersTheLatestSupersession is violated."' \
  'echo "Error: Invariant AuditLatestSupersessionAcksAreKept is violated."' \
  'echo "Error: Invariant NotAuditWitnessResumedAfterStop is violated."' \
  'echo "Error: Invariant NotAuditWitnessWaitedOutOwnGrantResumed is violated."' \
  'echo "Error: Invariant NotAuditWitnessHolderRenewed is violated."' \
  'echo "Error: Invariant NotAuditWitnessForeignAfterWait is violated."' \
  'echo "Error: Invariant NotAuditWitnessListingFailedResumed is violated."' \
  'echo "Error: Invariant NotAuditWitnessResidual is violated."' \
  'echo "Error: Invariant NotAuditWitnessWaitedOutAgainResumed is violated."' \
  'echo "Error: Invariant NotAuditWitnessQuarantineKeptAcrossReacquire is violated."' \
  'echo "Error: Invariant NotAuditWitnessPoisonKeptAcrossReacquire is violated."' \
  'echo "Error: Invariant NotAuditWitnessFailedOpenRefusesReacquire is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecoveredAfterReacquire is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecoveredTwice is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecoveredThenQuarantined is violated."' \
  'echo "Error: Invariant NotAuditWitnessWaitingOutRefusal is violated."' \
  'echo "Error: Invariant NotAuditWitnessLostRefusal is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecoveredSubjectOnly is violated."' \
  'echo "Error: Invariant FrameExactAnswer is violated."' \
  'echo "Error: Action property RecoveryFrame is violated."' \
  'echo "Error: Invariant NotAuditWitnessChunkOwnerQuarantined is violated."' \
  'echo "Error: Invariant AuditNoFalseLoss is violated."' \
  'echo "Error: Invariant AuditWaitsAgainOnlyUnrenewed is violated."' \
  'echo "Error: Invariant AuditNoResumeWithoutProof is violated."' \
  'echo "Error: Invariant AuditNoResumeOverForeignBatch is violated."' \
  'echo "Error: Action property AuditClassificationsMonotone is violated."' \
  'echo "Error: Action property AuditRecoveryRule is violated."' \
  'echo "Error: Action property AuditScopeGenerations is violated."' \
  'echo "Error: Action property AuditPoisonTokens is violated."' \
  'echo "Error: Invariant AuditRecoveryAnswered is violated."' \
  'echo "Error: Invariant no_scope_is_quarantined_and_poisoned is violated."' \
  'echo "Error: Invariant AuditNoReacquireAfterFailedOpen is violated."' \
  'for action in ResolveMemberDispatchAdmissionAskHostRunning ResolveMemberDispatchAdmissionInheritRunning ResolveMemberDispatchAdmissionRefusedRunning ResolveMemberDispatchAdmissionNoneRequiredRunning; do echo "<$action line 1, col 1 to line 1, col 2 of module model>: 1:1"; done' \
  'echo "Error: Invariant NotAuditWitnessRunning is violated by the initial state:"' \
  'echo "Error: Invariant AuditHostAskedOnlyForGatedOrUnknownLineage is violated by the initial state:"' \
  'echo "Error: Invariant AuditInheritNeedsDerived is violated by the initial state:"' \
  'echo "Error: Invariant AuditVerdictTable is violated by the initial state:"' \
  'echo "Error: Invariant AuditGatedLineageNeverBuiltUngated is violated by the initial state:"' \
  'echo "Error: Invariant AuditUnknownLineageUngatedOnlyWhenTheHostDerivedNone is violated by the initial state:"' \
  'echo "Error: Invariant AuditRefusedOnlyForGatedNoneDerived is violated by the initial state:"' \
  'echo "Error: Invariant AuditStaleRecordNeverMatches is violated by the initial state:"' \
  'echo "Error: Invariant AuditRecordOnlyTheCurrentLocalIncarnation is violated by the initial state:"' \
  'echo "Error: Invariant NotAuditWitnessReleasedAfterIssuance is violated."' \
  'echo "Error: Invariant NotAuditWitnessUncertainThenReleased is violated."' \
  'echo "Error: Invariant NotAuditWitnessReleasedTwice is violated."' \
  'echo "Error: Invariant NotAuditWitnessUncertainAfterRevocation is violated."' \
  'echo "Error: Invariant AuditReleaseEndsInReleased is violated."' \
  'echo "Error: Invariant AuditUncertainAppendEndsCustody is violated."' \
  'echo "Error: Invariant AuditEndedOwnerAcceptsNothing is violated."' \
  'echo "Error: Action property AuditCustodyEndLatches is violated."' \
  'echo "Error: Action property AuditCustodyEndKeepsTheFacts is violated."' \
  'echo "Error: Invariant NotGoalRunningAfterTheClose is violated."' \
  'echo "Error: Invariant NotGoalEndedClean is violated."' \
  'echo "Error: Invariant NotGoalEndedRowsUnrecorded is violated."' \
  'echo "Error: Invariant NotGoalEndedInterrupted is violated."' \
  'echo "Error: Invariant NotGoalNoneBegun is violated."' \
  'echo "Error: Invariant NotGoalEarlierOutcomeStaysWithItsChannel is violated."' \
  'echo "Error: Invariant NotGoalEarlierReplayRunsBesideALaterChannel is violated."' \
  'echo "Error: Action property NeverBeginAttached is violated."' \
  'echo "Error: Action property NeverBeginRunning is violated."' \
  'echo "Error: Action property NeverEndGoneAttached is violated."' \
  'echo "Error: Action property NeverEndGoneRunning is violated."' \
  'echo "Error: Action property NeverEndStillBoundAttached is violated."' \
  'echo "Error: Action property NeverEndStillBoundRunning is violated."' \
  'echo "Error: Invariant live_close_replay_running_channel_is_bound_or_revoked is violated."' \
  'echo "Error: Invariant live_close_replay_outcome_is_of_a_gone_channel_whose_replay_ended is violated."' \
  'echo "Error: Action property AuditNewOutcomeRequiresRunningReplay is violated."' \
  'echo "Error: Action property AuditEndKeepsAnOutcomeOnlyForAGoneChannel is violated."' \
  'echo "Error: Action property AuditSubjectIsTheChannelAdmittedLast is violated."' \
  'echo "Error: Invariant NotAuditWitnessToldAndAcknowledged is violated."' \
  'echo "Error: Invariant NotAuditWitnessToldNotAcknowledged is violated."' \
  'echo "Error: Invariant NotAuditWitnessTwoNoticesInSendOrder is violated."' \
  'echo "Error: Invariant NotAuditWitnessOrdinaryInputAcknowledged is violated."' \
  'echo "Error: Invariant NotAuditWitnessNoticeDeferred is violated."' \
  'echo "Error: Invariant NotAuditWitnessNoticeRefusedAtStaging is violated."' \
  'echo "Error: Invariant NotAuditWitnessToldNoticeWaitsAgainAcknowledged is violated."' \
  'echo "Error: Invariant NotAuditWitnessClosedAfterDestroy is violated."' \
  'echo "Error: Invariant AuditNoticeOrigin is violated."' \
  'echo "Error: Action property AuditAcknowledged is violated."' \
  'echo "Error: Action property AuditTold is violated."' \
  'echo "Error: Invariant AuditNoticesBeforeOrdinaryWork is violated."' \
  'echo "Error: Invariant AuditNotToldNeverForAToldNotice is violated."' \
  'echo "Error: Invariant AuditNoticeKeepsTheQueueLane is violated."' \
  'echo "Error: Invariant custody_unrestored_members_are_seated is violated."' \
  'echo "Error: Action property AuditBuildPreparationRetryRefusesWakes is violated."' \
  'echo "Error: Action property AuditBuildPreparationRetryEndsOnlyItsCause is violated."' \
  'echo "Error: Invariant build_preparation_retry_belongs_to_a_member is violated."' \
  'echo "Error: Action property NotAuditWitnessDeclared is violated."' \
  'echo "Error: Action property NotAuditWitnessResumed is violated."' \
  'echo "Error: Action property NotAuditWitnessDeclaredCompleted is violated."' \
  'echo "Error: Action property NotAuditWitnessDeclaredCommitted is violated."' \
  'echo "Error: Action property NotAuditWitnessCancelWins is violated."' \
  'echo "Error: Action property NotAuditWitnessReplaced is violated."' \
  'echo "Error: Action property NotAuditWitnessNextRunStarted is violated."' \
  'echo "Error: Action property NotAuditWitnessDeclaredBehindBarrier is violated."' \
  'echo "Error: Action property NotAuditWitnessBarrierDeclaredCompleted is violated."' \
  'echo "Error: Action property NotAuditWitnessLoopOrderCompleted is violated."' \
  'echo "Error: Action property NotAuditWitnessLoopOrderBarrierCompleted is violated."' \
  'echo "Error: Action property NotAuditWitnessFailedInTheDeclaringRound is violated."' \
  'echo "Error: Action property NotAuditWitnessFailedAfterCompleted is violated."' \
  'echo "Error: Action property NotAuditWitnessRunCompletedKeeps is violated."' \
  'echo "Error: Action property NotAuditWitnessBindingClears is violated."' \
  'echo "Error: Action property NotAuditWitnessLaterRunCompleted is violated."' \
  'echo "Error: Action property NotAuditWitnessLaterRunFailed is violated."' \
  'echo "Error: Action property NotAuditWitnessDrainClears is violated."' \
  'echo "Error: Action property NotAuditWitnessDrainedRunCompleted is violated."' \
  'echo "Error: Action property NotAuditWitnessRetainingBindingClears is violated."' \
  'echo "Error: Action property NotAuditWitnessRetainingDrainClears is violated."' \
  'echo "Error: Invariant no_action_reason_stands_only_at_a_round_end is violated."' \
  'echo "Error: Invariant AuditReasonNamesItsDeclaringRun is violated."' \
  'echo "Error: Action property AuditResumeGoesToTheBoundary is violated."' \
  'echo "Error: Action property AuditReasonEndsOnlyWithTheTurn is violated."' \
  'echo "Error: Invariant AuditCompletedReasonNamesItsRun is violated."' \
  'echo "Error: Invariant release_closing_follows_the_phase is violated."' \
  'echo "Error: Action property AuditClosingRoutesNoRetire is violated."' \
  'echo "Error: Action property AuditClosedReportDemotes is violated."' \
  'echo "Error: Invariant dormant_is_local is violated."' \
  'echo "Error: Action property AuditClosedPinnedOwesWake is violated."' \
  'echo "Error: Invariant NotAuditWitnessOffered is violated."' \
  'echo "Error: Invariant NotAuditWitnessAccepted is violated."' \
  'echo "Error: Invariant NotAuditWitnessDeclined is violated."' \
  'echo "Error: Invariant NotAuditWitnessWithdrawn is violated."' \
  'echo "Error: Invariant NotAuditWitnessSuperseded is violated."' \
  'echo "Error: Invariant NotAuditWitnessExpiredAtAnAccept is violated."' \
  'echo "Error: Invariant NotAuditWitnessExpiredAtADecline is violated."' \
  'echo "Error: Invariant NotAuditWitnessExpiredAtAWithdrawal is violated."' \
  'echo "Error: Invariant NotAuditWitnessExpiredByReport is violated."' \
  'echo "Error: Invariant NotAuditWitnessClosedByItsHolder is violated."' \
  'echo "Error: Invariant NotAuditWitnessClosedByTheOtherSide is violated."' \
  'echo "Error: Invariant NotAuditWitnessHandedOver is violated."' \
  'echo "Error: Invariant NotAuditWitnessLapsedAtAClosure is violated."' \
  'echo "Error: Invariant NotAuditWitnessLapsedAtASever is violated."' \
  'echo "Error: Invariant NotAuditWitnessLapsedByReport is violated."' \
  'echo "Error: Invariant NotAuditWitnessSeveredByTheOfferer is violated."' \
  'echo "Error: Invariant NotAuditWitnessSeveredByAnOperator is violated."' \
  'echo "Error: Invariant NotAuditWitnessSeveredAcrossAPair is violated."' \
  'echo "Error: Invariant NotAuditWitnessSeveredByTheHostFromOffered is violated."' \
  'echo "Error: Invariant NotAuditWitnessSeveredByTheHostFromAccepted is violated."' \
  'echo "Error: Invariant NotAuditWitnessSeveredByTheOtherSide is violated."' \
  'echo "Error: Invariant NotAuditWitnessAskedToTakeBack is violated."' \
  'echo "Error: Invariant NotAuditWitnessAskedToTakeBackPastTheStatedTime is violated."' \
  'echo "Error: Invariant NotAuditWitnessWithdrawnByTheOtherSide is violated."' \
  'echo "Error: Invariant NotAuditWitnessWithdrawnByTheOtherSidePastTheStatedTime is violated."' \
  'echo "Error: Invariant NotAuditWitnessAcceptedAfterARequest is violated."' \
  'echo "Error: Invariant NotAuditWitnessDeclinedAfterARequest is violated."' \
  'echo "Error: Invariant NotAuditWitnessSeveredByTheHostAfterARequest is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedASecondRequest is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedTheOtherSidesWithdrawOfADecidedHalf is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedAnUnaskedWithdrawOfTheOtherSide is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedNoHalfOfTheExchange is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedTheHostsSeverOfAnEndedOrder is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedTheOtherSidesSeverOfAHalfNotAccepted is violated."' \
  'echo "Error: Invariant NotAuditWitnessInvalidNotTheHostsWithdrawal is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedActorRequired is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedOrderNotFound is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedNotIntendedAcceptor is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedNotOfferer is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedStaleOrderVersion is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedOrderStateMismatch is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedByAnEndedOrder is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedALiveHolder is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedWhereTheHostCannotTell is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedAuthorityNotLive is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedAuthorityFenceUnsupported is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedCounterpartDecides is violated."' \
  'echo "Error: Invariant NotAuditWitnessRefusedCustodyStaysLocal is violated."' \
  'echo "Error: Invariant NotAuditWitnessInvalidOffererIsAcceptor is violated."' \
  'echo "Error: Invariant NotAuditWitnessInvalidOfferTimeAlreadyOut is violated."' \
  'echo "Error: Invariant NotAuditWitnessInvalidOrderAlreadyOffered is violated."' \
  'echo "Error: Invariant NotAuditWitnessInvalidOfferStillStands is violated."' \
  'echo "Error: Invariant NotAuditWitnessInvalidHolderStillHolds is violated."' \
  'echo "Error: Invariant NotAuditWitnessInvalidSuccessorNotOfferedByHolder is violated."' \
  'echo "Error: Invariant NotAuditWitnessInvalidNoPartyOfThisGraph is violated."' \
  'echo "Error: Invariant NotAuditWitnessNeedsOffererStanding is violated."' \
  'echo "Error: Invariant NotAuditWitnessNeedsAcceptorAnswers is violated."' \
  'echo "Error: Invariant NotAuditWitnessNeedsAcceptorStanding is violated."' \
  'echo "Error: Invariant NotAuditWitnessNeedsOffererStandingAtAccept is violated."' \
  'echo "Error: Invariant NotAuditWitnessNeedsSubjectHold is violated."' \
  'echo "Error: Invariant NotAuditWitnessNeedsHolderSeatEnd is violated."' \
  'echo "Error: Invariant NotAuditWitnessNeedsAskerStanding is violated."' \
  'echo "Error: Invariant NotAuditWitnessNeedsItemPreconditions is violated."' \
  'echo "Error: Invariant NotAuditWitnessStandsOfferExpiredUnobserved is violated."' \
  'echo "Error: Invariant NotAuditWitnessStandsHolderLapsedUnobserved is violated."' \
  'echo "Error: Invariant NotAuditWitnessStandsItemEndedUnobserved is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecoveredLegacyGiven is violated."' \
  'echo "Error: Invariant NotAuditWitnessRecoveredTwoRenderings is violated."' \
  'echo "Error: Invariant NotAuditWitnessBornWithTheText is violated."' \
  'echo "Error: Invariant NotAuditWitnessGivenAtARunStart is violated."' \
  'echo "Error: Invariant NotAuditWitnessGivenAgainAfterAFold is violated."' \
  'echo "Error: Invariant NotAuditWitnessNewTextDueAgain is violated."' \
  'echo "Error: Invariant NotAuditWitnessKeptOnAClosedRoad is violated."' \
  'echo "Error: Invariant NotAuditWitnessFoldKeptAcrossABuild is violated."' \
  'echo "Error: Invariant NotAuditWitnessGovernedHostUnavailable is violated."' \
  'echo "Error: Invariant NotAuditWitnessSkillsUnavailable is violated."' \
  'echo "Error: Invariant NotAuditWitnessNotApplicable is violated."' \
  'echo "Error: Invariant NotAuditWitnessUnresolved is violated."' \
  'echo "Error: Invariant NotAuditWitnessResumedRunGivenNothing is violated."' \
  'echo "Error: Invariant NotAuditWitnessFolded is violated."' \
  'echo "Error: Invariant NotAuditWitnessBirthGivenNotFolded is violated."' \
  'echo "Error: Invariant NotAuditWitnessForkOwedOnce is violated."' \
  'echo "Error: Invariant NotAuditWitnessForkKeptGiven is violated."' \
  'echo "Error: Invariant NotAuditWitnessReplacedBirthTextOwedOnce is violated."' \
  'echo "Error: Invariant NotAuditWitnessRunStartGivenKeptAcrossAReplacement is violated."' \
  'echo "Error: Invariant NotAuditWitnessCreatedOwedAtFirstRunOnAGovernedRoad is violated."' \
  'echo "Error: Invariant NotAuditWitnessFirstRunKeptAcrossAGovernedBuild is violated."' \
  'echo "Error: Invariant NotAuditWitnessFirstRunGivenOnAGovernedRoad is violated."' \
  'echo "Error: Invariant NotAuditWitnessClosedOnAGovernedRoad is violated."' \
  'echo "Error: Invariant NotAuditWitnessFirstRunKeptOnAGovernedRoad is violated."' \
  'echo "Error: Invariant AuditGivenAtARunStartOnlyByAFreshResolvedRunStart is violated."' \
  'echo "Error: Invariant AuditARunStartRecordsItsRendering is violated."' \
  'echo "Error: Invariant AuditARecoveryKeepsItsRecords is violated."' \
  'echo "Error: Invariant AuditAFoldTouchesOnlyARunStartGiven is violated."' \
  'echo "Error: Invariant AuditANewTextIsDueOnTheOpenRoad is violated."' \
  'echo "Error: Invariant AuditAClosedRoadNeverDefers is violated."' \
  'echo "Error: Invariant AuditAGivenTextIsKept is violated."' \
  'echo "Error: Invariant guidance_state_maps_lockstep is violated."' \
  'echo "Error: Invariant AuditARecoveryHoldsTheStatedCount is violated."' \
  'echo "Error: Invariant AuditAForkKeepsWhatItsRowsHold is violated."' \
  'echo "Error: Invariant AuditAForkIsOwedOnceWhatItsRowsDropped is violated."' \
  'echo "Error: Invariant AuditAReplacementKeepsWhatThePromptDidNotHold is violated."' \
  'echo "Error: Invariant AuditAReplacedBirthTextIsOwedOnce is violated."' \
  'echo "Error: Invariant AuditAClosedRoadGivesAnOldSessionNothing is violated."' \
  'echo "Error: Invariant AuditAClosedRoadClosesWhatIsDueToAnOldSession is violated."' \
  'echo "Error: Invariant AuditACloseKeepsEverythingElse is violated."' \
  'echo "Error: Invariant AuditACreatedSessionIsOwedAtItsFirstRun is violated."' \
  'echo "Error: Invariant AuditFirstRunIsOwedOnlyToACreatedSession is violated."' \
  'echo "State 1: <Initial predicate>"' \
  'case "$*" in *peer_message_supersede_audit.tla|*starter_continuation_chain_audit*.tla)' \
  '  echo '\''/\ phase = "Idle"'\''' \
  '  echo '\''/\ audit_admission = [tag |-> "none", value |-> "none"]'\''' \
  '  echo "State 2: <Synthetic admission receipt for the harness contract only>"' \
  '  echo '\''/\ phase = "Idle"'\''' \
  '  echo '\''/\ audit_admission = [arm |-> "ResolveAdmissionPlanDefaultQueueKindIdle", phase |-> "Idle", running |-> FALSE, boundary |-> FALSE]'\''' \
  '  ;;' \
  'esac' \
  > "$tlc_env_tmp/tlc"
chmod +x "$tlc_env_tmp/tlc"

capture="$tlc_env_tmp/captured"
jdk_capture="$tlc_env_tmp/captured-jdk"
true_bin="$(type -P true)"
# show_tail <label> <output>: the end of a failed run's output, so a failure
# names its cause in the log.
show_tail() { printf '%s\n' "$2" | tail -n 12 | sed "s/^/    $1| /"; }
# The witness rows (--lane-rows witness). Each row is one whole run of the
# lane over the stand-in tlc under a caller's JAVA_TOOL_OPTIONS, judged by
# the run's status and by the JVM options the lane's last tlc saw. The two
# runs are independent, so they run at once, each with its own output and
# its own two capture files, and are judged in turn when both have ended.
# witness_run <name> <the caller's JAVA_TOOL_OPTIONS>: the run's output in
# $witness_runs/<name>.out, its status in <name>.rc, what its last tlc saw
# in <name>.captured and <name>.captured-jdk.
witness_run() {
  local name="$1" options="$2" rc=0
  # Exercise finite admission under witness-runs. Only the config basename
  # may select the witness outcome, even when its parent matches witness-*.
  PATH="$tlc_env_tmp:$PATH" TMPDIR="$witness_runs" \
    TLC_JAVA_OPTIONS_CAPTURE="$witness_runs/$name.captured" \
    TLC_JDK_JAVA_OPTIONS_CAPTURE="$witness_runs/$name.captured-jdk" \
    JAVA_TOOL_OPTIONS="$options" \
    bash crates/xtask/tests/machine_verify_all_tlc_test.sh "$true_bin" > "$witness_runs/$name.out" 2>&1 || rc=$?
  echo "$rc" > "$witness_runs/$name.rc"
}
if lane_rows witness; then
  witness_runs="$tlc_env_tmp/witness-runs"
  mkdir "$witness_runs"
  witness_run caller '-Dmeerkat.sentinel=true' &
  witness_caller_pid=$!
  witness_run explicit '-Dmeerkat.sentinel=true -Xss8m -XX:+UseParallelGC' &
  witness_explicit_pid=$!
  wait "$witness_caller_pid" || true
  wait "$witness_explicit_pid" || true

  witness_capture="$witness_runs/caller.captured"
  witness_jdk_capture="$witness_runs/caller.captured-jdk"
  if [ "$(cat "$witness_runs/caller.rc" 2>/dev/null)" = 0 ] \
    && grep -Fqw -- '-Dmeerkat.sentinel=true' "$witness_capture" \
    && [ "$(tr ' ' '\n' < "$witness_capture" | grep -Fxc -- '-Xss256m')" -eq 1 ] \
    && [ "$(tr ' ' '\n' < "$witness_capture" | grep -Fxc -- '-XX:+UseParallelGC')" -eq 1 ]; then
    ok "direct TLC witness preserves caller JVM options and adds canonical stack/GC defaults"
  else
    bad "direct TLC witness did not merge caller JVM options with canonical stack/GC defaults"
    show_tail witness "$(tail -n 12 "$witness_runs/caller.out" 2>/dev/null || true)"
  fi

  # The launcher sizes TLC's main thread (module parse, initial states) from
  # JDK_JAVA_OPTIONS only; -Xss in JAVA_TOOL_OPTIONS reaches JVM-created threads.
  # The witness must hand the same stack flag to the launcher layer.
  if [ "$(tr ' ' '\n' < "$witness_jdk_capture" | grep -Fxc -- '-Xss256m')" -eq 1 ]; then
    ok "direct TLC witness gives the launcher main thread the canonical stack through JDK_JAVA_OPTIONS"
  else
    bad "direct TLC witness leaves the launcher main thread on the default stack (JDK_JAVA_OPTIONS lacks -Xss256m)"
  fi

  witness_capture="$witness_runs/explicit.captured"
  witness_jdk_capture="$witness_runs/explicit.captured-jdk"
  if [ "$(cat "$witness_runs/explicit.rc" 2>/dev/null)" = 0 ] \
    && [ "$(tr ' ' '\n' < "$witness_capture" | grep -Fxc -- '-Xss8m')" -eq 1 ] \
    && ! grep -Fqw -- '-Xss256m' "$witness_capture" \
    && [ "$(tr ' ' '\n' < "$witness_capture" | grep -Fxc -- '-XX:+UseParallelGC')" -eq 1 ] \
    && [ "$(tr ' ' '\n' < "$witness_jdk_capture" | grep -Fxc -- '-Xss8m')" -eq 1 ] \
    && ! grep -Fqw -- '-Xss256m' "$witness_jdk_capture"; then
    ok "direct TLC witness preserves explicit stack policy on both JVM layers without duplicating defaults"
  else
    bad "direct TLC witness replaced explicit stack policy, duplicated JVM defaults, or left the launcher layer inconsistent"
    show_tail witness "$(tail -n 12 "$witness_runs/explicit.out" 2>/dev/null || true)"
  fi
  rm -rf "$witness_runs"
fi

# The lane parts rows (--lane-rows parts), down to the audit shards' last
# row ("TLC lane: audit shards run without an xtask argument"). The lines
# of this group are not indented under its condition.
if lane_rows parts; then
# The lane runs as parts (Bazel runs each as its own target). Every part
# runs here over the stand-in tlc and keeps its output whatever the others
# do: a failed part fails this check by name, and no later check reads an
# output its failure left unset (one such read ended in "a_out: unbound
# variable").
lane_part_output() {
  PATH="$tlc_env_tmp:$PATH" \
    TLC_JAVA_OPTIONS_CAPTURE="$capture" \
    TLC_JDK_JAVA_OPTIONS_CAPTURE="$jdk_capture" \
    bash crates/xtask/tests/machine_verify_all_tlc_test.sh "$true_bin" "$@" 2>&1
}
audit_shards="audits-a audits-b audits-c audits-d audits-e audits-f audits-g audits-h audits-i audits-j audits-k audits-l audits-m audits-n audits-o audits-q audits-r audits-s audits-t audits-u audits-v audits-w audits-x audits-y audits-z audits-aa audits-ab audits-ac audits-ad audits-ae audits-af audits-ag audits-ah audits-ai audits-aj audits-ak audits-al audits-am audits-an audits-ao audits-ap audits-aq audits-as audits-at audits-au audits-av audits-ax audits-ay audits-az audits-ba audits-bb audits-bc audits-bd"
shard_outputs="$(mktemp -d)"
# Kept runs. A run over the stand-in tlc whose output a row reads is run
# once and kept: its output in a file, its exit status beside it in
# <file>.rc. The runs are independent processes, so most of them run ahead
# of the rows, in background streams (lane_streams_start, once the census
# has named them): every stream works off the same list, and a run belongs
# to the process that claims it first (a directory <file>.claim, which only
# one process can make). A row asks for a run when it reads it: a run
# nobody claimed is run there and then, as every run was before; a run a
# stream has is waited for; and a run whose stream is gone without a status
# is run there after all. So the streams change when a run happens, never
# whether it happens or with what: with no stream
# (DOGMA_GATES_LANE_STREAMS=0) every run happens at its row, one after
# another.
# lane_kept now|ahead <file> <command...>: `now` for a row, `ahead` for a
# stream, which leaves a claimed run alone.
lane_stream_pids=""
lane_streams_alive() {
  local pid
  for pid in $lane_stream_pids; do
    if kill -0 "$pid" 2>/dev/null; then return 0; fi
  done
  return 1
}
lane_kept() {
  local mode="$1" file="$2" rc=0
  shift 2
  [ ! -e "$file.rc" ] || return 0
  if ! mkdir "$file.claim" 2>/dev/null; then
    [ "$mode" = now ] || return 0
    while [ ! -e "$file.rc" ] && lane_streams_alive; do sleep 0.1; done
    [ ! -e "$file.rc" ] || return 0
  fi
  "$@" > "$file" 2>&1 || rc=$?
  echo "$rc" > "$file.rc.tmp"
  mv "$file.rc.tmp" "$file.rc"
}
# lane_part_command <part>: the lane's <part> ("all": the whole lane).
lane_part_command() {
  if [ "$1" = all ]; then lane_part_output; else lane_part_output --part "$1"; fi
}
# lane_part_run <part>: the part's kept run, its output in
# $shard_outputs/<part>; the part's exit status.
lane_part_run() {
  lane_kept now "$shard_outputs/$1" lane_part_command "$1"
  return "$(cat "$shard_outputs/$1.rc")"
}

# The rows from here to the exactly-once rows are a function, called where
# those rows' helpers are defined (before the exactly-once rows): the
# streams start in it, after the census, and take those rows' runs too.
lane_first_rows() {

# The census of the lane: what a part runs is learned by running it, not by
# reading the lines it prints (a pattern over those lines once left an audit
# uncounted). The lane, unchanged, runs every part against a stand-in
# workspace, reached through the runfiles variables the lane already
# resolves its workspace from, in which each shell file under specs/ is a
# stand-in that records its own path and arguments. One hand audit is one
# execution of a file with its arguments (a runner split over shards is one
# per argument list). The census holds:
#   - every hand audit runs once, in one audit shard;
#   - every audit shard runs at least one;
#   - the machine-verify part runs none;
#   - the shards together run exactly the hand audits the whole lane runs;
#   - a part prints a "running " line directly before each hand audit it
#     runs and no such line that no hand audit follows (hosted logs are
#     timed between those lines); the machine-verify part and the whole
#     lane print one more, for the adaptive witness, which the xtask
#     stand-in leaves without a run;
#   - the lane refuses as unknown every name of a shard's form that
#     audit_shards above lacks (audits-<letter>, audits-a<letter>,
#     audits-b<letter>): a name
#     it runs to its end is a shard this list lacks, and a name it neither
#     refuses nor completes stops the probe with the lane's last line.
# What the census does not see:
#   - a shell file under specs/ that no part runs: nothing here compares
#     the lane with the tree, so a runner that arrives in the tree and is
#     run by no shard leaves the census as it was;
#   - what the xtask binary runs: the stand-in for it is `true`, so the
#     adaptive witness and `machine-verify --all` of the machine-verify part
#     are outside it;
#   - an audit that is not a shell file under specs/ (a tlc call written in
#     the lane itself, a script elsewhere in the tree);
#   - one of a runner's several runs dropped from every part while its file
#     still runs under other arguments (the whole lane is the same gates as
#     its parts): the exactly-once rows below hold that, one row for every
#     runner the shards run more than once;
#   - a change in the arguments of a runner that runs once (its --mutants
#     dropped, say);
#   - a shard the lane accepts under a name of another form;
#   - whether any CI job or Bazel target runs a shard: the lists of
#     .github/workflows/ci.yml and crates/xtask/BUILD.bazel are pinned by
#     crates/xtask/tests/ci_gate_requires_rmat.rs and
#     crates/xtask/tests/buildbuddy_static_lanes.rs, each against a list
#     of its own, and nothing compares audit_shards with them.

# shard_form_names: every name of a shard's form, one per line, in the
# order the probe takes them.
shard_form_names() {
  local letter
  for letter in a b c d e f g h i j k l m n o p q r s t u v w x y z; do
    printf '%s\n' "audits-$letter" "audits-a$letter" "audits-b$letter"
  done
}
# lane_arm_shard_names <lane script>: the audit shards the lane names in the
# one arm of its audit_shard function (a line of names joined by "|" that
# ends ") return 0 ;;", at any indent), one per line, in the arm's order.
lane_arm_shard_names() {
  sed -n 's/^[[:space:]]*\(audits-[^)]*\)) return 0 ;;$/\1/p' "$1" | tr '|' '\n'
}
# lane_census_run <work dir> <lane script> <tree files>: run every part of
# <lane script> against a stand-in workspace holding the shell files
# <tree files> lists; a part's record is <work dir>/rec/<part>, its output
# <work dir>/out/<part> (a stand-in also prints "census-ran: <record>" there,
# so that the output shows where each run stands among the lane's lines),
# the parts that failed are in <work dir>/failed, the shard names the lane
# accepts beyond audit_shards in <work dir>/unlisted-parts, and a probed
# name the lane neither refused nor completed in <work dir>/probe-stopped.
lane_census_run() {
  local work="$1" lane="$2" tree_files="$3"
  local shadow="$work/src/tree" rel part rc
  local -a part_args
  mkdir -p "$shadow/specs/compositions/adaptive_mob_bundle" "$work/rec" "$work/out"
  : > "$shadow/specs/compositions/adaptive_mob_bundle/model.tla"
  : > "$shadow/specs/compositions/adaptive_mob_bundle/witness-layer_terminal_feedback.cfg"
  printf '%s\n' \
    '#!/usr/bin/env bash' \
    'line="${0#"${LANE_CENSUS_ROOT}/"}"' \
    'for arg in "$@"; do line="${line} ${arg}"; done' \
    'printf "%s\n" "${line}" >> "${LANE_CENSUS_RECORD}"' \
    'printf "census-ran: %s\n" "${line}"' \
    > "$work/stand-in"
  chmod +x "$work/stand-in"
  while IFS= read -r rel; do
    mkdir -p "$shadow/$(dirname "$rel")"
    cp "$work/stand-in" "$shadow/$rel"
  done < "$tree_files"
  : > "$work/failed"
  for part in all machine-verify $audit_shards; do
    part_args=()
    [ "$part" = all ] || part_args=(--part "$part")
    : > "$work/rec/$part"
    PATH="$tlc_env_tmp:$PATH" \
      TEST_SRCDIR="$work/src" TEST_WORKSPACE=tree \
      LANE_CENSUS_ROOT="$shadow" LANE_CENSUS_RECORD="$work/rec/$part" \
      bash "$lane" "$true_bin" ${part_args[@]+"${part_args[@]}"} > "$work/out/$part" 2>&1 \
      || echo "$part" >> "$work/failed"
  done
  # A name of a shard's form that audit_shards lacks: the lane must refuse
  # it as an unknown part (exit 2, in its own words). A name it runs to
  # its end (exit 0 and its closing line) is a part the lane has. Anything
  # else says nothing about the name (a lane that fails first would fail
  # so for every name): the probe stops there and says how it ended.
  : > "$work/unlisted-parts"
  : > "$work/probe-stopped"
  for part in $(shard_form_names); do
    case " $audit_shards " in *" $part "*) continue ;; esac
    [ ! -s "$work/probe-stopped" ] || continue
    rc=0
    PATH="$tlc_env_tmp:$PATH" \
      TEST_SRCDIR="$work/src" TEST_WORKSPACE=tree \
      LANE_CENSUS_ROOT="$shadow" LANE_CENSUS_RECORD="$work/rec-unlisted" \
      bash "$lane" "$true_bin" --part "$part" > "$work/out-unlisted" 2>&1 || rc=$?
    if [ "$rc" = 2 ] && grep -Fq "unknown lane part '$part'" "$work/out-unlisted"; then
      continue
    elif [ "$rc" = 0 ] && grep -Fxq "machine-verify lane part $part passed" "$work/out-unlisted"; then
      echo "$part" >> "$work/unlisted-parts"
    else
      echo "$part (rc $rc: $(tail -n 1 "$work/out-unlisted"))" > "$work/probe-stopped"
    fi
  done
}
# lane_census_findings <work dir>: judge the records of lane_census_run.
# One line per finding in <work dir>/findings (empty when the census
# holds); the counts in <work dir>/counts.
lane_census_findings() {
  local work="$1"
  local part shard run runs stopped pairing unannounced unfollowed allowed
  local -a shards
  # shellcheck disable=SC2206
  shards=($audit_shards)
  for shard in $audit_shards; do
    sed "s|^|$shard |" "$work/rec/$shard"
  done > "$work/by-shard"
  cut -d' ' -f2- "$work/by-shard" | LC_ALL=C sort > "$work/shard-runs"
  LC_ALL=C uniq -d "$work/shard-runs" > "$work/repeated"
  LC_ALL=C sort -u "$work/shard-runs" > "$work/shard-set"
  LC_ALL=C sort -u "$work/rec/all" > "$work/all-set"
  LC_ALL=C comm -13 "$work/shard-set" "$work/all-set" > "$work/only-all"
  LC_ALL=C comm -23 "$work/shard-set" "$work/all-set" > "$work/only-shards"
  cut -d' ' -f1 "$work/shard-runs" | LC_ALL=C sort -u > "$work/run-files"
  {
    while IFS= read -r part; do
      echo "part $part failed: $(tail -n 1 "$work/out/$part")"
    done < "$work/failed"
    while IFS= read -r part; do
      echo "the lane accepts part $part, which this script's list of shards lacks"
    done < "$work/unlisted-parts"
    while IFS= read -r stopped; do
      echo "the lane neither refuses as unknown nor completes part $stopped; the names after it were not probed"
    done < "$work/probe-stopped"
    while IFS= read -r run; do
      echo "the machine-verify part runs $run"
    done < "$work/rec/machine-verify"
    for shard in $audit_shards; do
      [ -s "$work/rec/$shard" ] || echo "shard $shard runs no hand audit"
    done
    while IFS= read -r run; do
      runs="$(grep -cFx "$run" "$work/shard-runs" || true)"
      echo "$run runs $runs times (in$(awk -v run="$run" '{ shard = $1; sub(/^[^ ]+ /, ""); if ($0 == run) printf " %s", shard }' "$work/by-shard"))"
    done < "$work/repeated"
    while IFS= read -r run; do
      echo "$run is run by the whole lane and by no shard"
    done < "$work/only-all"
    while IFS= read -r run; do
      echo "$run is run by a shard and not by the whole lane"
    done < "$work/only-shards"
    # Each run stands directly after a "running " line of its own: a run
    # with no such line since the run before it is unannounced, a line
    # with no run before the next line (or the end) is unfollowed.
    for part in all machine-verify $audit_shards; do
      pairing="$(awk '
        /^running / { if (pending) unfollowed++; pending = 1; next }
        /^census-ran: / { if (pending) pending = 0; else unannounced++; next }
        END { if (pending) unfollowed++; print unannounced + 0, unfollowed + 0 }
      ' "$work/out/$part")"
      unannounced="${pairing% *}"
      unfollowed="${pairing#* }"
      allowed=0
      case "$part" in all | machine-verify) allowed=1 ;; esac
      if [ "$unannounced" != 0 ]; then
        echo "part $part: hand audits run without a \"running \" line of their own before them: $unannounced"
      fi
      if [ "$unfollowed" != "$allowed" ]; then
        echo "part $part: \"running \" lines that no hand audit follows: $unfollowed (expected $allowed)"
      fi
    done
  } > "$work/findings"
  echo "$(grep -c . "$work/shard-runs" || true) hand audits of $(grep -c . "$work/run-files" || true) files over ${#shards[@]} shards" > "$work/counts"
}
lane_script=crates/xtask/tests/machine_verify_all_tlc_test.sh
census_tmp="$(mktemp -d)"
find specs -type f -name '*.sh' | LC_ALL=C sort > "$census_tmp/tree-files"
lane_census_run "$census_tmp/main" "$lane_script" "$census_tmp/tree-files"
lane_census_findings "$census_tmp/main"
# The census sees invocations, so separately check that each joint runner
# in the tree is scheduled. Preflight must also reject an unexecutable
# runner even when the selected part does not call it.
joint_failures=""
while IFS= read -r joint; do
  case "$joint" in
    specs/machines/*/*_joint.sh|specs/machines/*/dormant_demand.sh) joint_run="$joint" ;;
    specs/machines/mob_machine/scheduled_flow_recovery_audit.sh) joint_run="$joint --mutants" ;;
    *) continue ;;
  esac
  runner="$census_tmp/main/src/tree/$joint"
  chmod -x "$runner"
  rc=0
  PATH="$tlc_env_tmp:$PATH" TEST_SRCDIR="$census_tmp/main/src" TEST_WORKSPACE=tree \
    LANE_CENSUS_ROOT="$census_tmp/main/src/tree" LANE_CENSUS_RECORD=/dev/null \
    bash "$lane_script" --part audits-bd > "$census_tmp/refusal" 2>&1 || rc=$?
  chmod +x "$runner"
  if [ "$rc" != 1 ] || ! grep -Fq "$runner" "$census_tmp/refusal" \
    || ! grep -Fxq "$joint_run" "$census_tmp/main/shard-runs"; then
    joint_failures+=" $joint"
  fi
done < "$census_tmp/tree-files"
if [ -z "$joint_failures" ]; then
  ok "TLC joint audits are registered and refuse non-executable runners"
else
  bad "TLC joint audit missing from shards or missing its preflight:$joint_failures"
fi
# The shard runs of the lane itself, kept for the exactly-once rows below
# (the census cases judge other records).
cp "$census_tmp/main/shard-runs" "$census_tmp/lane-shard-runs"
# The lane's own runs over the stand-in tlc. The streams take the audit
# shards, the machine-verify part and the exactly-once rows' runs; this
# process runs the whole lane, the longest run, and then reads the others.
lane_streams_start "$census_tmp/lane-shard-runs"
failed_parts=""
lane_part_run all || failed_parts+=" all"
for shard in $audit_shards; do
  lane_part_run "$shard" || failed_parts+=" $shard"
done
lane_part_run machine-verify || failed_parts+=" machine-verify"
mv_out="$(cat "$shard_outputs/machine-verify")"
if [ -z "$failed_parts" ] && [ ! -s "$census_tmp/main/findings" ] \
  && printf '%s\n' "$mv_out" | pipe_has -F 'running bounded adaptive_mob_bundle layer_terminal_feedback TLC witness' \
  && ! (for shard in $audit_shards; do cat "$shard_outputs/$shard"; done) | pipe_has -F 'running bounded adaptive_mob_bundle'; then
  ok "TLC lane parts: each hand audit runs in exactly one shard, every shard runs one, machine-verify runs none, and the shards cover the whole lane ($(cat "$census_tmp/main/counts"))"
else
  bad "TLC lane parts drop, duplicate, or misplace a hand audit, leave a shard without one, or the machine-verify part runs one${failed_parts:+ (failed parts over the stand-in tlc:${failed_parts})}"
  sed 's/^/    census| /' "$census_tmp/main/findings"
  for part in $failed_parts; do
    case "$part" in
      all) show_tail all "$(tail -n 12 "$shard_outputs/all")" ;;
      machine-verify) show_tail machine-verify "$mv_out" ;;
      *) show_tail "$part" "$(cat "$shard_outputs/$part")" ;;
    esac
  done
  while IFS= read -r part; do
    show_tail "census-$part" "$(cat "$census_tmp/main/out/$part")"
  done < "$census_tmp/main/failed"
fi

# The census refuses each case it exists for, by its own finding. A lane
# case runs a copy of the lane with one gate changed (the superseded-ack
# retention audit's, unless the case says otherwise); the tree case runs
# the lane against a stand-in workspace with one file fewer.
# census_case <name> <expected findings> <work dir>: the records in
# <work dir>, judged, must hold every line of <expected findings> (one
# finding per line). A case whose lane copy has two edits expects one
# finding that only each of them can cause. A case whose own change
# changed nothing (its copy is the lane, its tree is the tree) is not set
# up: it would judge the lane's own state, and is listed apart.
census_case_failures=""
census_cases_not_set_up=""
# A case that computes a shard name and could read none is not set up
# either, and says so in its own words.
census_cases_no_name=""
census_case() {
  local name="$1" expected="$2" work="$3"
  local finding missing=""
  lane_census_findings "$work"
  while IFS= read -r finding; do
    grep -qFx "$finding" "$work/findings" || missing=yes
  done <<< "$expected"
  if [ -n "$missing" ]; then
    census_case_failures+=" $name"
    sed "s/^/    census-case-$name| /" "$work/findings"
  fi
}
# census_lane_case <name> <expected finding> <sed script>: the census of a
# copy of the lane under <sed script>, which must change the lane.
census_lane_case() {
  local name="$1" expected="$2" script="$3"
  mkdir -p "$census_tmp/lanes"
  sed -e "$script" "$lane_script" > "$census_tmp/lanes/$name.sh"
  if cmp -s "$census_tmp/lanes/$name.sh" "$lane_script"; then
    census_cases_not_set_up+=" $name"
    return 0
  fi
  lane_census_run "$census_tmp/$name" "$census_tmp/lanes/$name.sh" "$census_tmp/tree-files"
  census_case "$name" "$expected" "$census_tmp/$name"
}
# ack_gate <gate line>: the sed script that replaces the gate of the
# superseded-ack retention audit's block.
ack_gate() {
  printf '%s' "/^superseded_ack_retention_audit=/,/^if run_part audits-h; then\$/ s/^if run_part audits-h; then\$/$1/"
}
ack_runner=specs/machines/schedule_lifecycle/superseded_ack_retention_audit.sh
# Its run as the lane records it (the lane reads its step bound from the
# environment, so the bound is not written here).
ack_run="$(grep -F -- "$ack_runner " "$census_tmp/lane-shard-runs" || true)"
census_lane_case run-in-two-shards \
  "$ack_run runs 2 times (in audits-h audits-q)" \
  "$(ack_gate 'if run_part audits-h || run_part audits-q; then')"
census_lane_case run-by-machine-verify \
  "the machine-verify part runs $ack_run" \
  "$(ack_gate 'if run_part audits-h || run_part machine-verify; then')"
census_lane_case run-by-the-whole-lane-only \
  "$ack_run is run by the whole lane and by no shard" \
  "$(ack_gate 'if [[ "${lane_part}" == "all" ]]; then')"
# audits-g's one audit runs in audits-i instead.
census_lane_case shard-without-an-audit \
  "shard audits-g runs no hand audit" \
  's/^if run_part audits-g; then$/if run_part audits-i; then/'
# The lane accepts a shard this script's list lacks and runs the audit
# there. The name is read from the lane, not written here: the first name
# of a shard's form that neither the lane nor this script's list has, put
# into the lane's own arm of shard names after its last one, whatever
# shards the arm has (one name or many). The first finding is the accepted
# name's, which only the edit of the lane's arm can cause; the second is
# the audit's, which only the gate's edit can cause.
lane_last_shard="$(lane_arm_shard_names "$lane_script" | tail -n 1)"
lane_free_shard=""
while IFS= read -r shard_name; do
  case " $audit_shards $(lane_arm_shard_names "$lane_script" | tr '\n' ' ')" in *" $shard_name "*) continue ;; esac
  lane_free_shard="$shard_name"
  break
done < <(shard_form_names)
if [ -z "$lane_last_shard" ] || [ -z "$lane_free_shard" ]; then
  census_cases_no_name+=" shard-missing-from-the-list"
else
  census_lane_case shard-missing-from-the-list \
    "the lane accepts part $lane_free_shard, which this script's list of shards lacks
$ack_run is run by the whole lane and by no shard" \
    "s/$lane_last_shard) return 0 ;;\$/$lane_last_shard|$lane_free_shard) return 0 ;;/;$(ack_gate "if run_part $lane_free_shard; then")"
fi
# The audit runs under no "running " line.
census_lane_case run-without-its-line \
  'part audits-h: hand audits run without a "running " line of their own before them: 1' \
  '/^  echo "running bounded superseded-ack retention TLC audit"$/d'
# The audit runs under no "running " line and another audit of the same
# shard prints its line twice: the shard's lines and runs are equal in
# number. The first finding is the deleted line's, the second the
# repeated line's.
census_lane_case lines-and-runs-equal-in-number-only \
  'part audits-h: hand audits run without a "running " line of their own before them: 1
part audits-h: "running " lines that no hand audit follows: 1 (expected 0)' \
  '/^  echo "running bounded superseded-ack retention TLC audit"$/d;/^  echo "running bounded instruction boundary TLC audit"$/p'
# The lane fails before it reads its part: no name is refused as unknown
# and none completes. The probe must say so of the first name and stop,
# not report every name as a part the lane accepts. The first name the
# probe takes is the first of a shard's form that this script's list lacks.
first_probed_shard=""
while IFS= read -r shard_name; do
  case " $audit_shards " in *" $shard_name "*) continue ;; esac
  first_probed_shard="$shard_name"
  break
done < <(shard_form_names)
if [ -z "$first_probed_shard" ]; then
  census_cases_no_name+=" lane-fails-before-its-part"
else
  census_lane_case lane-fails-before-its-part \
    "the lane neither refuses as unknown nor completes part $first_probed_shard (rc 1: error: this copy of the lane fails first); the names after it were not probed" \
    '2s/^set -euo pipefail$/set -euo pipefail; echo "error: this copy of the lane fails first" >\&2; exit 1/'
fi
# A runner the lane names is gone from the tree: every part fails, and the
# finding carries the lane's own last line, which names the missing runner.
grep -vFx "$ack_runner" "$census_tmp/tree-files" > "$census_tmp/tree-files-gone"
if cmp -s "$census_tmp/tree-files-gone" "$census_tmp/tree-files"; then
  census_cases_not_set_up+=" runner-gone-from-the-tree"
else
  lane_census_run "$census_tmp/runner-gone-from-the-tree" "$lane_script" "$census_tmp/tree-files-gone"
  census_case runner-gone-from-the-tree \
    "part audits-a failed: error: superseded-ack retention audit runner is missing from workspace runfiles: $census_tmp/runner-gone-from-the-tree/src/tree/$ack_runner" \
    "$census_tmp/runner-gone-from-the-tree"
fi
if [ -z "$census_case_failures" ] && [ -z "$census_cases_not_set_up" ] && [ -z "$census_cases_no_name" ]; then
  ok "TLC lane census refuses, each by its own finding: an audit run in two shards, by the machine-verify part or by the whole lane only, a shard without an audit, a shard missing from this script's list, an audit run without its line, lines and runs equal in number only, a lane that fails before its part and a runner gone from the tree"
else
  bad "TLC lane census: a refusal case did not get its own finding${census_case_failures:+ (not refused, or refused by another finding:${census_case_failures})}${census_cases_not_set_up:+ (not set up, its own change changed nothing on this lane:${census_cases_not_set_up})}${census_cases_no_name:+ (not set up, no shard name could be read for it:${census_cases_no_name})}"
fi

# The durable decision runner's runs reach three shards by its --part names,
# under one "running bounded" line per part, so a run dropped from every
# part would leave the lines above unchanged: by the runner's own per-run
# lines, the shards together must run its whole-space run, each witness and
# each seeded defect the runner checks whole (--mutants, no --part) exactly
# once, each defect refused by the same invariant. A shard's lines are read
# from the runner's own section of its output: other runners print witness
# and mutant lines of the same form.
durable_decision_section() {
  awk '/^running bounded durable decision [a-z-]+ TLC audit$/ { on = 1; next }
       /^durable decision audit [a-z]+ part passed at / { on = 0 }
       on'
}
durable_decision_runs() {
  sed -nE \
    -e 's/^(safety) distinct states: [0-9]+ .*$/\1/p' \
    -e 's/^(witness [A-Za-z]+) reached in [0-9]+ states$/\1/p' \
    -e 's/^(mutant [a-z_]+ refused by [A-Za-z_]+) in [0-9]+ states$/\1/p' | sort
}
decision_whole_rc=0
decision_whole_out="$(PATH="$tlc_env_tmp:$PATH" \
  TLC_JAVA_OPTIONS_CAPTURE="$capture" \
  TLC_JDK_JAVA_OPTIONS_CAPTURE="$jdk_capture" \
  TLC_WORKERS=1 bash specs/machines/durable_decision/durable_decision_audit.sh 6 --mutants 2>&1)" || decision_whole_rc=$?
decision_whole_runs="$(printf '%s\n' "$decision_whole_out" | durable_decision_runs || true)"
decision_shard_runs="$(for shard in $audit_shards; do
  durable_decision_section < "$shard_outputs/$shard" | durable_decision_runs || true
done | sort)"
decision_unknown_part_rc=0
PATH="$tlc_env_tmp:$PATH" \
  TLC_JAVA_OPTIONS_CAPTURE="$capture" \
  TLC_JDK_JAVA_OPTIONS_CAPTURE="$jdk_capture" \
  bash specs/machines/durable_decision/durable_decision_audit.sh 6 --part everything >/dev/null 2>&1 \
  || decision_unknown_part_rc=$?
if [ "$decision_whole_rc" = 0 ] \
  && [ "$(printf '%s\n' "$decision_whole_runs" | grep -cx 'safety')" -eq 1 ] \
  && [ "$(printf '%s\n' "$decision_whole_runs" | grep -c '^witness ')" -eq 28 ] \
  && [ "$(printf '%s\n' "$decision_whole_runs" | grep -c '^mutant ')" -eq 45 ] \
  && [ -z "$(printf '%s\n' "$decision_shard_runs" | uniq -d)" ] \
  && [ "$decision_shard_runs" = "$decision_whole_runs" ] \
  && [ "$decision_unknown_part_rc" = 2 ]; then
  ok "TLC lane parts: the audit shards run the durable decision runner's whole-space run, each witness and each seeded defect exactly once, and the runner refuses an unknown part"
else
  bad "TLC lane parts drop or repeat a durable decision run, or the runner accepts an unknown part (whole runner rc=$decision_whole_rc, unknown part rc=$decision_unknown_part_rc; runs only the whole runner has:$(comm -23 <(printf '%s\n' "$decision_whole_runs") <(printf '%s\n' "$decision_shard_runs") | tr '\n' ';'); runs only the shards have or repeat:$(comm -13 <(printf '%s\n' "$decision_whole_runs" | sort -u) <(printf '%s\n' "$decision_shard_runs") | tr '\n' ';'))"
  [ "$decision_whole_rc" = 0 ] || show_tail durable-decision-whole "$decision_whole_out"
fi

# The census counts each joint runner as one invocation. Check the individual
# cases too, including the invariant that must catch each receipt defect.
joint_expected="$({
  echo "1 states generated (tool_grant_joint safety)"
  for witness in Retry Late Revoked Conflict Other Withheld Expired Renotify; do
    echo "tool_grant_joint $witness reached Never$witness"
  done
  echo "tool_grant_joint idOnly reached ExecutionHasReceipt"
  echo "tool_grant_joint activeOnly reached ReceiptNeverLost"
  echo "tool_grant_joint dropPending reached UnreadableKeepsPermit"
  echo "1 states generated (approval_joint safety)"
  for witness in Branch Controller Exact Revoked Late Other Legacy Undo; do
    echo "approval_joint $witness reached Never$witness"
  done
  echo "approval_joint skipDebt reached CleanupPrecedesEffects"
  echo "approval_joint controllerOnly reached ExecutionRequiresChild"
  echo "approval_joint skipSubject reached ExecutionRequiresChild"
  echo "approval_joint usableOnly reached IssuedChildSurvives"
  echo "approval_joint earlySettlement reached SettledAfterUndo"
  echo "1 states generated (identity_joint safety)"
  for mark in QueuedRead LateWrite LostQueue Recovered PendingLate OtherDigest OtherDecision Policy Expired Refused Replay RestoredCommit RestoredAbsence LostCommit ReplacementMiss ReplacementHit StaleOperation; do
    echo "identity_joint reached $mark"
  done
  echo "identity_joint cachedClock reached PermitAdmittedInTime"
  echo "identity_joint snapshot reached WriteKeepsPermit"
  echo "identity_joint skipConsent reached ExecutionHasExactReceipt"
  echo "identity_joint skipDigest reached ExecutionHasExactReceipt"
  for defect in dropPending loseCommit forgetRestored acceptReplacement releaseReplacement relabelOperation; do
    echo "identity_joint $defect reached PendingKeepsPermit"
  done
} | LC_ALL=C sort)"
joint_runs="$(for shard in $audit_shards; do
  grep -E '^(1 states generated \()?(tool_grant|approval|identity)_joint ' "$shard_outputs/$shard" || true
done | LC_ALL=C sort)"
if [ "$joint_runs" = "$joint_expected" ]; then
  ok "TLC lane parts: three joint decision safety runs, sixteen witness traces, seventeen reachability marks and eighteen seeded defects checked exactly once"
else
  bad "TLC lane parts: unexpected joint decision runs"
  diff -u <(printf '%s\n' "$joint_expected") <(printf '%s\n' "$joint_runs") || true
fi

recovery_expected="$({
  for arm in ObserveExistingScheduledFlowRunning RedriveReplayableScheduledFlowRunning DeferUncertainScheduledFlowRunning; do
    echo "covered $arm: 1 successor states"
  done
  for mutant in observe redrive defer; do
    echo "rejected mutant-$mutant by AuditRecoveryTable"
  done
} | LC_ALL=C sort)"
recovery_runs="$(grep -E '^covered .*ScheduledFlowRunning:|^rejected .* by AuditRecoveryTable$' "$shard_outputs/audits-e" | LC_ALL=C sort || true)"
if [ "$recovery_runs" = "$recovery_expected" ]; then
  ok "TLC audits-e checks each scheduled flow recovery arm and rejects each mutant once"
else
  bad "TLC audits-e scheduled flow recovery coverage or mutants changed"
  diff -u <(printf '%s\n' "$recovery_expected") <(printf '%s\n' "$recovery_runs") || true
fi

# Each new joint runner belongs to one part. The census checks invocation
# counts, while these comparisons check the individual TLC cases within it.
for joint_dir in "$TLC_JOINT_FIXTURES"/*; do
  joint_model="${joint_dir##*/}"
  joint_shard="$(cat "$joint_dir/shard")"
  grep -E "^(1 states generated \\()?$joint_model " "$shard_outputs/$joint_shard" > "$joint_dir/actual" || true
  if diff -u <(LC_ALL=C sort "$joint_dir/expected") <(LC_ALL=C sort "$joint_dir/actual"); then
    ok "TLC $joint_shard runs every $joint_model check exactly once"
  else
    bad "TLC $joint_shard omits or repeats $joint_model checks"
  fi
done

# The dispatch runner shares audits-u with the generated writer fence.
# Check its per-case output and the shard so moving it cannot silently
# remove the check from the fence's affected-tests selection.
dispatch_expected="$({
  echo "1 states generated (stopped_writer_dispatch safety)"
  for witness in First Retry Inflight Publish Receipt Missed PreTakeover Extended LiveRetry Fenced Recovery Stale ClosedClock SuspendedHead; do
    echo "stopped_writer_dispatch $witness reached Never$witness"
  done
  for defect in firstLostOnly eagerGrant retryLostOnly publishLostOnly; do
    echo "stopped_writer_dispatch $defect reached AuthorizedSend"
  done
  echo "stopped_writer_dispatch versionOnly reached OnlyLandedAccepted"
  for defect in disableLive disableStopped disableStale; do
    echo "stopped_writer_dispatch $defect reached DispatchAnswered"
  done
  echo "stopped_writer_dispatch ignoreToken reached StaleTokenDenied"
  echo "stopped_writer_dispatch ignoreClock reached AuthorizedSend"
} | LC_ALL=C sort)"
dispatch_runs="$(grep -E '^(1 states generated \()?stopped_writer_dispatch ' "$shard_outputs/audits-u" | LC_ALL=C sort || true)"
if [ "$dispatch_runs" = "$dispatch_expected" ]; then
  ok "TLC audits-u runs the stopped writer safety check, fourteen witnesses and ten seeded defects exactly once"
else
  bad "TLC audits-u omits or repeats stopped writer checks"
  diff -u <(printf '%s\n' "$dispatch_expected") <(printf '%s\n' "$dispatch_runs") || true
fi
demand_expected="$({
  echo "1 states generated (dormant_demand safety)"
  for witness in Unknown Retry Stopped Lookup Race Lost Recovered Served Retired Discarded OldActor OldAttempt Relisted; do
    echo "dormant_demand $witness reached Never$witness"
  done
  echo "dormant_demand substitute reached DemandRespected"
  for defect in assumeRunning pathOnly; do
    echo "dormant_demand $defect reached ReadIsCurrent"
  done
  for defect in timeoutBusy ignoreActor ignoreAttempt; do
    echo "dormant_demand $defect reached PendingHolds"
  done
  echo "dormant_demand skipCensus reached ListedBeforeWork"
  echo "dormant_demand stall reached CanProgress"
  echo "dormant_demand earlyRetire reached ExitFirst"
  echo "dormant_demand disableStopped reached AnswersExist"
} | LC_ALL=C sort)"
demand_runs="$(grep -E '^(1 states generated \()?dormant_demand ' "$shard_outputs/audits-u" | LC_ALL=C sort || true)"
if [ "$demand_runs" = "$demand_expected" ]; then
  ok "TLC audits-u runs dormant demand safety, thirteen witnesses and ten seeded defects exactly once"
else
  bad "TLC audits-u omits or repeats dormant demand checks"
  diff -u <(printf '%s\n' "$demand_expected") <(printf '%s\n' "$demand_runs") || true
fi
}

# The exactly-once rows. Where the shards run one runner more than once
# (under --part, or in two modes), each of the runner's runs is run exactly
# once across them, and the census above cannot see it: a run dropped from
# every part leaves the runner's file run under its other arguments. The
# durable decision runner has its row above, which reads the shards' own
# outputs; this block passes that runner over only while that row has run
# in this script. The created identity, identity entry, member residency and
# work order lifecycle runners (split by --part) and the durable in-turn
# steer runner (its main runs in four parts, a shard each, its recovery scene
# in a fifth shard) have theirs here; a
# runner the census sees more than once, or with --part, and without a row
# fails, and so does a row whose runner the shards run once under its
# reference arguments (the row would compare the runner with itself).
# The attention turn start runner (nine parts over eight shards, every part
# under --mutants) has its row here too.
#
# No row here reads the lane run's output. What a shard gives a runner is
# taken from the census's record, and the row runs the runner itself over
# the stand-in tlc: under its reference arguments, and once per recorded
# argument list. The per-run lines of the recorded lists together must be
# exactly those of the reference, none dropped and none repeated:
# whole-space runs, witnesses and seeded defects, and the reference must
# print at least one line of each kind the row names (the counts in the
# row's line are printed, not asserted: they change with every audit). The
# lines are read from the runner's own output, so another audit in the same
# shard cannot blur them.
#
# The reference is not the same thing for every row:
#   - a runner split by --part runs whole without it, so its row compares
#     the parts with an independent run of the whole runner;
#   - the steer runner has no form that runs both of its modes, so its
#     reference is the two modes this row names, under the bound the lane
#     gives it: its main runs whole (no --part), and its recovery scene with
#     the scene's seeded defects. The shards run the main runs as four parts,
#     so the row compares the parts with an independent run of the whole
#     main mode, and the scene's output with itself: what it holds for the
#     scene is that the shards run it once, with its seeded defects, under
#     the bound of the parts.
# What the rows do not see:
#   - a run that prints no line of a form its row reads under the stand-in
#     tlc: it is in neither side;
#   - the work order lifecycle runner's seeded defects, as a class: the
#     lane gives that runner no --mutants, so neither side runs them;
#   - for the steer runner, a third mode of the runner, or a run it drops
#     in both modes;
#   - an argument given to every part of a runner alike: a row's reference
#     is derived from the argument lists it judges (the parts' common other
#     arguments; for the steer runner the recorded bound), so it moves with
#     them. A row sees such a change only when a whole kind of line goes
#     with it (--mutants dropped from every part leaves the reference
#     without a seeded defect line). The durable decision row above pins
#     its reference.
created_identity_runner=specs/machines/mob_machine/created_identity_audit.sh
identity_entry_runner=specs/machines/mob_machine/identity_entry_audit.sh
member_residency_runner=specs/machines/mob_machine/member_residency_audit.sh
durable_steer_runner=specs/machines/meerkat_machine/durable_in_turn_steer_audit.sh
attention_runner=specs/machines/work_attention_lifecycle/attention_turn_start_audit.sh
work_order_lifecycle_runner=specs/machines/work_order_lifecycle/work_order_lifecycle_audit.sh
created_identity_run_lines() {
  sed -nE \
    -e 's/^created identity audit ([A-Za-z0-9_-]+) run: [0-9]+ distinct states .*$/space \1/p' \
    -e 's/^(witness [A-Za-z0-9_-]+) reached in [0-9]+ states$/\1/p' \
    -e 's/^(mutant [A-Za-z0-9_-]+) refused( by|:) .*$/\1/p'
}
identity_entry_run_lines() {
  sed -nE \
    -e 's/^identity entry audit ([A-Za-z0-9_-]+) run: [0-9]+ distinct states .*$/space \1/p' \
    -e 's/^(witness [A-Za-z0-9_-]+) reached in [0-9]+ states$/\1/p' \
    -e 's/^(mutant [A-Za-z0-9_-]+) refused by .*$/\1/p'
}
member_residency_run_lines() {
  sed -nE \
    -e 's/^([A-Za-z0-9_-]+) distinct states: [0-9]+ \(floor [0-9]+\)$/space \1/p' \
    -e 's/^(witness [A-Za-z0-9_-]+) reached in [0-9]+ states$/\1/p' \
    -e 's/^(mutant [A-Za-z0-9_-]+) refused by .*$/\1/p'
}
# The attention runner prints one "run <name> | ..." line for every TLC
# run it makes and judges: the quiet-world run and the three whole-space
# runs (safety-*), the witnesses (state and step) and the seeded defects.
attention_run_lines() {
  sed -nE \
    -e 's/^run (safety-[a-z]+) \| .*$/space \1/p' \
    -e 's/^run ((step-)?witness-[A-Za-z0-9_]+) \| .*$/witness \1/p' \
    -e 's/^run (mutant-[A-Za-z0-9_]+) \| .*$/mutant \1/p'
}
work_order_lifecycle_run_lines() {
  sed -nE \
    -e 's/^work order lifecycle audit (whole-space) run passed$/space \1/p' \
    -e 's/^(witness [A-Za-z0-9_-]+) reached in [0-9]+ states$/\1/p' \
    -e 's/^(mutant [A-Za-z0-9_-]+) refused by .*$/\1/p'
}
# The steer runner prefixes every line of a TLC run with the run's name.
durable_steer_run_lines() {
  sed -nE 's/^\[([A-Za-z0-9_-]+)\] .*$/run \1/p' | LC_ALL=C sort -u
}
# A reference function reads a runner's recorded argument lists and prints
# the argument lists that run every run of the runner, or one line
# "error: <what is wrong with the recorded lists>".
# The runners split by --part run whole without it.
part_reference_arguments() {
  local wholes
  wholes="$(sed -E 's/(^| )--part [^ ]+//; s/^ //' | LC_ALL=C sort -u)"
  if [ "$(printf '%s\n' "$wholes" | grep -c '')" != 1 ]; then
    echo "error: its parts differ in their other arguments ($(printf '%s\n' "$wholes" | sed 's/^$/(none)/' | tr '\n' ';'))"
  else
    printf '%s\n' "$wholes"
  fi
}
# The steer runner (usage: <max-steps> [--part safety|safety-a|safety-b|
# capacity|capacity-a|capacity-b |
# --recovery-scene [--mutants]]): its main runs whole, and its recovery
# scene with the scene's seeded defects, under the lane's step bound.
durable_steer_reference_arguments() {
  local steps
  steps="$(cut -d' ' -f1 | LC_ALL=C sort -u)"
  if [ "$(printf '%s\n' "$steps" | grep -c '')" != 1 ]; then
    echo "error: its modes run under different step bounds ($(printf '%s\n' "$steps" | tr '\n' ';'))"
  else
    printf '%s\n' "$steps" "$steps --recovery-scene --mutants"
  fi
}
split_tmp="$(mktemp -d)"
# split_runner_output <runner> <arguments>: the runner's output over the
# stand-in tlc under <arguments> (run once, then kept), in the file named
# on stdout; its exit status beside it in <file>.rc. A runner's temporary
# directories go under the rows' own directory (the attention runner
# keeps every config and model copy it makes and removes nothing).
# It is a kept run (see "Kept runs" above): split_runner_file names its
# file, split_runner_command is the run.
split_runner_file() {
  local name="${1##*/}" arguments="${2:-whole}" LC_ALL=C
  printf '%s\n' "$split_tmp/${name%.sh}/${arguments//[!A-Za-z0-9,_-]/_}"
}
split_runner_command() {
  # shellcheck disable=SC2086
  PATH="$tlc_env_tmp:$PATH" \
    TLC_JAVA_OPTIONS_CAPTURE="$capture" \
    TLC_JDK_JAVA_OPTIONS_CAPTURE="$jdk_capture" \
    TMPDIR="$split_tmp" TLC_WORKERS=1 bash "$1" $2
}
split_runner_output() {
  local runner="$1" arguments="$2"
  local file
  file="$(split_runner_file "$runner" "$arguments")"
  [ -d "${file%/*}" ] || mkdir -p "${file%/*}"
  lane_kept now "$file" split_runner_command "$runner" "$arguments"
  printf '%s\n' "$file"
}
# The runner output is immutable once lane_kept has returned. Keep its
# extracted lines beside it, separately for each reader (including the
# spaces-only negative control). Recheck the status and append once per
# occurrence, so a repeated argument list still repeats its runs.
split_collect_runs() {
  local runner="$1" run_lines="$2" output="$3" arguments file rc lines
  : > "$output"
  while IFS= read -r arguments; do
    file="$(split_runner_output "$runner" "$arguments")"
    rc="$(< "$file.rc")"
    [ "$rc" = 0 ] || echo "$runner ${arguments:-(no arguments)} failed over the stand-in tlc (rc=$rc)"
    lines="$file.$run_lines.lines"
    if [ ! -f "$lines" ]; then
      if ! "$run_lines" < "$file" > "$lines.tmp" || ! mv "$lines.tmp" "$lines"; then
        echo "$runner: $run_lines failed for ${arguments:-(no arguments)}"
        continue
      fi
    fi
    cat "$lines" >> "$output" || echo "$runner: cannot collect $run_lines for ${arguments:-(no arguments)}"
  done
}
# split_runner_findings <runner> <run lines function> <reference function>
# <kinds> <shard runs>: one line per finding on stdout (none when each run
# of <runner> is run exactly once by the argument lists <shard runs>
# records for it). <kinds> are the first words of the run lines the
# reference must print at least once each.
split_runner_findings() {
  local runner="$1" run_lines="$2" reference="$3" kinds="$4" shard_runs="$5"
  local name work kind
  name="$(basename "$runner" .sh)"
  work="$split_tmp/$name-judged"
  mkdir -p "$work"
  awk -v runner="$runner" '$1 == runner { sub(/^[^ ]+ ?/, ""); print }' "$shard_runs" > "$work/lists"
  "$reference" < "$work/lists" > "$work/reference"
  if grep -q '^error: ' "$work/reference"; then
    sed "s|^error: |$runner: |" "$work/reference"
    return 0
  fi
  if [ "$(grep -c '' "$work/lists")" = 1 ] && cmp -s "$work/reference" "$work/lists"; then
    echo "$runner has an exactly-once row and the shards run it once, under its reference arguments"
    return 0
  fi
  if [ "${split_units_only:-}" = 1 ]; then
    # Asked for its runs only (lane_split_units): one line for each kept
    # run the row reads below, and nothing run.
    cat "$work/reference" "$work/lists" | while IFS= read -r arguments; do
      printf 'split\t%s\t%s\n' "$runner" "$arguments"
    done
    return 0
  fi
  split_collect_runs "$runner" "$run_lines" "$work/reference-runs.unsorted" < "$work/reference"
  LC_ALL=C sort "$work/reference-runs.unsorted" > "$work/reference-runs"
  for kind in $kinds; do
    grep -q "^$kind " "$work/reference-runs" || echo "$runner: its reference prints no $kind line"
  done
  split_collect_runs "$runner" "$run_lines" "$work/shard-runs.unsorted" < "$work/lists"
  LC_ALL=C sort "$work/shard-runs.unsorted" > "$work/shard-runs"
  LC_ALL=C comm -23 "$work/reference-runs" "$work/shard-runs" > "$work/dropped"
  LC_ALL=C comm -13 "$work/reference-runs" "$work/shard-runs" > "$work/repeated"
  [ ! -s "$work/dropped" ] || echo "$runner: runs no shard runs: $(tr '\n' ';' < "$work/dropped")"
  [ ! -s "$work/repeated" ] || echo "$runner: runs the shards repeat or add: $(tr '\n' ';' < "$work/repeated")"
  echo "$(grep -c '' "$work/reference-runs") runs under $(grep -c '' "$work/lists") argument lists" > "$work/counts"
}
# lane_split_findings <shard runs>: every runner <shard runs> records more
# than once or with --part, judged by its row or refused for having none.
lane_split_findings() {
  local shard_runs="$1" runner
  {
    cut -d' ' -f1 "$shard_runs" | LC_ALL=C sort | LC_ALL=C uniq -d
    grep -F -- ' --part ' "$shard_runs" | cut -d' ' -f1 || true
  } | LC_ALL=C sort -u > "$split_tmp/split-runners"
  while IFS= read -r runner; do
    case "$runner" in
      # Held by the durable decision row above, not by this block: the arm
      # stands only while that row has run in this script (it sets
      # decision_shard_runs).
      specs/machines/durable_decision/durable_decision_audit.sh)
        [ -n "${decision_shard_runs+set}" ] \
          || echo "$runner is run more than once by the shards, or with --part, and the durable decision row that holds it has not run in this script"
        ;;
      "$created_identity_runner" | "$identity_entry_runner" | "$member_residency_runner" | "$durable_steer_runner" | "$attention_runner" | "$work_order_lifecycle_runner") ;;
      *) echo "$runner is run more than once by the shards, or with --part, and has no exactly-once row" ;;
    esac
  done < "$split_tmp/split-runners"
  split_runner_findings "$created_identity_runner" created_identity_run_lines part_reference_arguments "space witness mutant" "$shard_runs"
  split_runner_findings "$identity_entry_runner" identity_entry_run_lines part_reference_arguments "space witness mutant" "$shard_runs"
  split_runner_findings "$member_residency_runner" member_residency_run_lines part_reference_arguments "space witness mutant" "$shard_runs"
  split_runner_findings "$durable_steer_runner" durable_steer_run_lines durable_steer_reference_arguments "run" "$shard_runs"
  split_runner_findings "$attention_runner" attention_run_lines part_reference_arguments "space witness mutant" "$shard_runs"
  split_runner_findings "$work_order_lifecycle_runner" work_order_lifecycle_run_lines part_reference_arguments "space witness" "$shard_runs"
}
# The streams (see "Kept runs" above).
# lane_split_units <shard runs>: the kept runs the exactly-once rows read
# for those shard runs, one line each, as the rows' own code names them
# when it is asked for its runs only.
lane_split_units() {
  (split_units_only=1; lane_split_findings "$1") | grep "^split$(printf '\t')" || true
}
# lane_stream <list>: the runs of the list that no other process has.
lane_stream() {
  local kind first rest file
  while IFS="$(printf '\t')" read -r kind first rest; do
    case "$kind" in
      part) lane_kept ahead "$shard_outputs/$first" lane_part_command "$first" ;;
      split)
        file="$(split_runner_file "$first" "$rest")"
        [ -d "${file%/*}" ] || mkdir -p "${file%/*}"
        lane_kept ahead "$file" split_runner_command "$first" "$rest"
        ;;
    esac
  done < "$1"
}
# lane_streams_start <shard runs>: the list (the audit shards, the
# machine-verify part, the exactly-once rows' runs) and the streams: one for
# each CPU beside the one this process uses, at most seven.
# DOGMA_GATES_LANE_STREAMS sets the number; 0 starts none.
lane_streams_start() {
  local cpus streams started=0
  cpus="$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 1)"
  streams="${DOGMA_GATES_LANE_STREAMS:-$((cpus > 8 ? 7 : cpus - 1))}"
  case "$streams" in
    '' | *[!0-9]*) echo "DOGMA_GATES_LANE_STREAMS must be a number of streams, not '$streams'" >&2; exit 2 ;;
  esac
  {
    for shard in $audit_shards; do printf 'part\t%s\n' "$shard"; done
    printf 'part\tmachine-verify\n'
    lane_split_units "$1"
  } > "$shard_outputs/kept-runs"
  while [ "$started" -lt "$streams" ]; do
    lane_stream "$shard_outputs/kept-runs" &
    lane_stream_pids+=" $!"
    started=$((started + 1))
  done
}
lane_first_rows
split_findings="$(lane_split_findings "$census_tmp/lane-shard-runs")"
if [ -z "$split_findings" ]; then
  ok "TLC lane parts: the audit shards run exactly once each run of the created identity runner ($(cat "$split_tmp/created_identity_audit-judged/counts")), of the identity entry runner ($(cat "$split_tmp/identity_entry_audit-judged/counts")), of the member residency runner ($(cat "$split_tmp/member_residency_audit-judged/counts")), of the durable in-turn steer runner ($(cat "$split_tmp/durable_in_turn_steer_audit-judged/counts")), of the attention turn start runner ($(cat "$split_tmp/attention_turn_start_audit-judged/counts")) and of the work order lifecycle runner ($(cat "$split_tmp/work_order_lifecycle_audit-judged/counts")), and every runner the shards run more than once has such a row"
else
  bad "TLC lane parts drop or repeat a run of a runner the shards run more than once, run such a runner that has no exactly-once row, or keep a row for a runner run once"
  printf '%s\n' "$split_findings" | cut -c1-600 | sed 's/^/    split| /'
fi
# The attention runner checks its audit invariants and action properties
# over the whole space in three runs, each with a config of its own
# (safety-a.cfg, safety-b.cfg, safety-c.cfg; "Three runs" in the audit
# module's head). Each run explores the same space, so a name left out of
# all three would be checked nowhere at the bound, and a name in two is paid
# for twice. By the configs the runner writes for `--part space` (kept in
# the directory it names), every name of its two lists (audit_invariants,
# audit_action_properties) must stand in exactly one of the three, and no
# other audit name in any. A config without one name is refused by that
# name: the row judges a copy of the three with one invariant taken out of
# its config, and one with an action property put into a second.
# attention_three_runs_findings <runner> <directory of the three configs>:
# one line per finding.
attention_three_runs_findings() {
  local runner="$1" dir="$2" name cfg found
  for cfg in safety-a.cfg safety-b.cfg safety-c.cfg; do
    [ -s "$dir/$cfg" ] || echo "the runner wrote no $cfg"
  done
  {
    awk '/^audit_invariants=\($/ || /^audit_action_properties=\($/ { on = 1; next } /^\)$/ { on = 0 } on { print $1 }' "$runner"
  } | LC_ALL=C sort > "$dir/listed"
  [ -s "$dir/listed" ] || echo "the runner's two lists were not read"
  for cfg in safety-a.cfg safety-b.cfg safety-c.cfg; do
    [ -s "$dir/$cfg" ] || continue
    awk -v cfg="$cfg" '/^PROPERTIES$/ || /^INVARIANTS$/ { on = 1; next } /^[A-Z_]+( |$)/ { on = 0 } on && $1 ~ /^Audit/ { print $1, cfg }' "$dir/$cfg"
  done > "$dir/checked"
  while IFS= read -r name; do
    found="$(awk -v name="$name" '$1 == name { printf " %s", $2 }' "$dir/checked")"
    case "$(printf '%s\n' $found | grep -c .)" in
      1) ;;
      0) echo "$name is checked in no whole-space run" ;;
      *) echo "$name is checked in more than one whole-space run:$found" ;;
    esac
  done < "$dir/listed"
  cut -d' ' -f1 "$dir/checked" | LC_ALL=C sort -u | LC_ALL=C comm -13 "$dir/listed" - | sed 's/$/ is checked in a whole-space run and stands on neither list/'
}
attention_space_dir="$split_tmp/attention-three-runs"
attention_space_rc=0
PATH="$tlc_env_tmp:$PATH" \
  TLC_JAVA_OPTIONS_CAPTURE="$capture" \
  TLC_JDK_JAVA_OPTIONS_CAPTURE="$jdk_capture" \
  ATTENTION_TURN_START_AUDIT_OUT="$attention_space_dir" \
  TLC_WORKERS=1 bash "$attention_runner" 6 --part space > "$split_tmp/attention-three-runs.out" 2>&1 || attention_space_rc=$?
attention_three_runs="$(attention_three_runs_findings "$attention_runner" "$attention_space_dir")"
# The two controls, on copies of the three configs.
attention_dropped_name="$(awk '/^audit_invariants=\($/ { on = 1; next } /^\)$/ { on = 0 } on { print $1; exit }' "$attention_runner")"
attention_doubled_name="$(awk '/^audit_action_properties=\($/ { on = 1; next } /^\)$/ { on = 0 } on { print $1; exit }' "$attention_runner")"
mkdir -p "$split_tmp/attention-three-runs-dropped" "$split_tmp/attention-three-runs-doubled"
for cfg in safety-a.cfg safety-b.cfg safety-c.cfg; do
  [ -s "$attention_space_dir/$cfg" ] || continue
  grep -vx "  $attention_dropped_name" "$attention_space_dir/$cfg" > "$split_tmp/attention-three-runs-dropped/$cfg" || true
  cp "$attention_space_dir/$cfg" "$split_tmp/attention-three-runs-doubled/$cfg"
done
if [ -s "$split_tmp/attention-three-runs-doubled/safety-c.cfg" ]; then
  awk -v name="$attention_doubled_name" '{ print } /^INVARIANTS$/ { print "  " name }' \
    "$attention_space_dir/safety-c.cfg" > "$split_tmp/attention-three-runs-doubled/safety-c.cfg"
fi
attention_dropped_findings="$(attention_three_runs_findings "$attention_runner" "$split_tmp/attention-three-runs-dropped")"
attention_doubled_findings="$(attention_three_runs_findings "$attention_runner" "$split_tmp/attention-three-runs-doubled")"
if [ "$attention_space_rc" = 0 ] && [ -z "$attention_three_runs" ] \
  && [ -n "$attention_dropped_name" ] && [ -n "$attention_doubled_name" ] \
  && [ "$attention_dropped_findings" = "$attention_dropped_name is checked in no whole-space run" ] \
  && [ "$attention_doubled_findings" = "$attention_doubled_name is checked in more than one whole-space run: safety-a.cfg safety-c.cfg" ]; then
  ok "TLC lane parts: the attention turn start runner's three whole-space configs check each of its $(grep -c '' "$attention_space_dir/listed") audit invariants and action properties in exactly one run and no other audit name, and a config without one name or with a name of another run's is refused by that name"
else
  bad "TLC lane parts: the attention turn start runner's three whole-space runs leave an audit invariant or action property unchecked or check one twice, or the row does not refuse a config that does (runner rc=$attention_space_rc)"
  printf '%s\n' "$attention_three_runs" | cut -c1-300 | sed 's/^/    three-runs| /'
  printf '%s\n' "$attention_dropped_findings" | cut -c1-300 | sed 's/^/    three-runs-dropped| /'
  printf '%s\n' "$attention_doubled_findings" | cut -c1-300 | sed 's/^/    three-runs-doubled| /'
  [ "$attention_space_rc" = 0 ] || show_tail attention-space "$(cat "$split_tmp/attention-three-runs.out")"
fi
# The rows refuse what they exist for, each by its own finding with the run
# it is about: a part dropped (the created identity runner's cycle run, the
# identity entry runner's legacy-end, the member residency runner's
# witnesses and, apart, its seeded defects, the work order lifecycle
# runner's last part, the steer runner's first capacity part and, apart, its
# second safety part, the attention runner's second whole-space run and,
# apart, its third group of seeded defects), a mode dropped (the steer
# runner's recovery scene) or run
# without its seeded defects, a run repeated through a second part (the
# held run beside the hosted part that holds it, the steer runner's whole
# main mode beside its four parts), parts that differ in
# their other arguments, a runner run twice without a row, a row whose
# runner the shards run once and whole, a row that reads no line of one of
# its kinds, and the durable decision runner passed over without its row.
#
# A case judges the lane's own shard runs with its change: some of the
# lane's lines taken out, some put in. It is set up only when the lane's
# runs hold each line it takes out and lack each line it puts in; otherwise
# it would judge the lane's own state, not its change, and it is listed
# apart as not set up. The lines are the lane's own, read from its record
# (the lane reads the steer runner's step bound from the environment).
split_case_failures=""
split_cases_not_set_up=""
# changed_shard_runs <file> <lines to take out> <lines to put in>: the
# lane's own shard runs with that change, in <file>; fails when the lane's
# runs lack a line to take out or hold a line to put in. One line per line.
changed_shard_runs() {
  local file="$1" take_out="$2" put_in="$3" line
  cp "$census_tmp/lane-shard-runs" "$file"
  while IFS= read -r line; do
    [ -n "$line" ] || continue
    grep -qFx -- "$line" "$file" || return 1
    grep -vFx -- "$line" "$file" > "$file.next" || true
    mv "$file.next" "$file"
  done <<< "$take_out"
  while IFS= read -r line; do
    [ -n "$line" ] || continue
    ! grep -qFx -- "$line" "$file" || return 1
    printf '%s\n' "$line" >> "$file"
  done <<< "$put_in"
}
# split_case <name> <expected finding's start> <expected run in it>
# <lines to take out> <lines to put in>: one finding must start with
# <expected finding's start> and name <expected run in it> (empty: the
# start alone).
split_case() {
  local name="$1" expected="$2" run="$3" take_out="$4" put_in="$5" found
  if ! changed_shard_runs "$split_tmp/runs-$name" "$take_out" "$put_in"; then
    split_cases_not_set_up+=" $name"
    return 0
  fi
  found="$(lane_split_findings "$split_tmp/runs-$name")"
  if ! printf '%s\n' "$found" | grep -F -- "$expected" | pipe_has -F -- "$run"; then
    split_case_failures+=" $name"
    printf '%s\n' "$found" | cut -c1-600 | sed "s/^/    split-case-$name| /"
  fi
}
# The steer runner's runs as the lane records them: its recovery scene with
# the scene's seeded defects, and its main runs as four parts (the lane reads
# the step bound from the environment, so it is read from the scene's line).
steer_scene_run="$(awk -v runner="$durable_steer_runner" '$1 == runner && $3 == "--recovery-scene"' "$census_tmp/lane-shard-runs")"
steer_main_run="$(printf '%s\n' "$steer_scene_run" | cut -d' ' -f1-2)"
split_case created-identity-part-dropped \
  "$created_identity_runner: runs no shard runs: " "space cycle;" \
  "$created_identity_runner --mutants --part cycle" ""
split_case identity-entry-part-dropped \
  "$identity_entry_runner: runs no shard runs: " "witness AdoptedThenUnlisted;" \
  "$identity_entry_runner --mutants --part legacy-end" ""
split_case identity-entry-run-repeated \
  "$identity_entry_runner: runs the shards repeat or add: " "space held;" \
  "" "$identity_entry_runner --mutants --part held"
split_case member-residency-part-dropped \
  "$member_residency_runner: runs no shard runs: " "witness SealedDormant;" \
  "$member_residency_runner --mutants --part witnesses" ""
split_case member-residency-defects-dropped \
  "$member_residency_runner: runs no shard runs: " "mutant replay_unseat_keeps_phase;" \
  "$member_residency_runner --mutants --part mutants" ""
# The work order lifecycle runner's last part as the lane records it (the
# lane reads its step bound from the environment).
work_order_last_part_run="$(awk -v runner="$work_order_lifecycle_runner" '$1 == runner && $NF == "3/3"' "$census_tmp/lane-shard-runs")"
split_case work-order-lifecycle-part-dropped \
  "$work_order_lifecycle_runner: runs no shard runs: " "witness StandsItemEndedUnobserved;" \
  "$work_order_last_part_run" ""
split_case steer-recovery-scene-dropped \
  "$durable_steer_runner: runs no shard runs: " "run recovery-governed;" \
  "$steer_scene_run" ""
split_case steer-recovery-defects-dropped \
  "$durable_steer_runner: runs no shard runs: " "run mutant-recovery_ignores_run;" \
  "$steer_scene_run" "$steer_main_run --recovery-scene"
split_case steer-part-dropped \
  "$durable_steer_runner: runs no shard runs: " "run capacity-one-refusal;" \
  "$steer_main_run --part capacity-a" ""
split_case steer-safety-part-dropped \
  "$durable_steer_runner: runs no shard runs: " "run safety-b;" \
  "$steer_main_run --part safety-b" ""
split_case steer-main-runs-repeated \
  "$durable_steer_runner: runs the shards repeat or add: " "run safety-a;" \
  "" "$steer_main_run"
# The attention runner's parts as the lane records them (the lane reads
# its step bound from the environment). Its groups of seeded defects
# deal the defects by their place in the runner's list, so the run the
# second case names is read from that part's own output over the
# stand-in: the first seeded defect the part makes.
attention_part_run() {
  awk -v runner="$attention_runner" -v part="$1" '$1 == runner && $NF == part' "$census_tmp/lane-shard-runs"
}
attention_space_b_run="$(attention_part_run space-b)"
attention_mutants_c_run="$(attention_part_run mutants-c)"
attention_mutants_c_first=""
if [ -n "$attention_mutants_c_run" ]; then
  attention_mutants_c_first="$(attention_run_lines < "$(split_runner_output "$attention_runner" "${attention_mutants_c_run#"$attention_runner "}")" | sed -n '1p')"
fi
split_case attention-whole-space-run-dropped \
  "$attention_runner: runs no shard runs: " "space safety-b;" \
  "$attention_space_b_run" ""
split_case attention-defect-group-dropped \
  "$attention_runner: runs no shard runs: " "${attention_mutants_c_first:-no seeded defect was read from the part};" \
  "$attention_mutants_c_run" ""
split_case parts-differ-in-other-arguments \
  "$member_residency_runner: its parts differ in their other arguments ((none);--mutants;)" "" \
  "$member_residency_runner --mutants --part witnesses" "$member_residency_runner --part witnesses"
split_case runner-run-twice-without-a-row \
  "specs/machines/mob_machine/arrived_audit.sh is run more than once by the shards, or with --part, and has no exactly-once row" "" \
  "" "specs/machines/mob_machine/arrived_audit.sh 4
specs/machines/mob_machine/arrived_audit.sh 4 --scene"
split_case row-of-a-runner-run-once-and-whole \
  "$member_residency_runner has an exactly-once row and the shards run it once, under its reference arguments" "" \
  "$member_residency_runner --mutants --part spaces
$member_residency_runner --mutants --part witnesses
$member_residency_runner --mutants --part mutants" "$member_residency_runner"
# A row that reads no line of one of its kinds: the member residency
# runner's row with a function that reads its whole-space runs only.
spaces_only_run_lines() {
  member_residency_run_lines | grep '^space ' || true
}
kind_unread_findings="$(split_runner_findings "$member_residency_runner" spaces_only_run_lines part_reference_arguments "space witness mutant" "$census_tmp/lane-shard-runs")"
if ! grep -qFx "$member_residency_runner: its reference prints no witness line" <<< "$kind_unread_findings"; then
  split_case_failures+=" a-kind-of-run-line-unread"
fi
# The durable decision runner's arm without its row: the block judged where
# that row has not run (its variable unset).
row_gone_findings="$(unset decision_shard_runs; lane_split_findings "$census_tmp/lane-shard-runs")"
if ! grep -qFx "specs/machines/durable_decision/durable_decision_audit.sh is run more than once by the shards, or with --part, and the durable decision row that holds it has not run in this script" <<< "$row_gone_findings"; then
  split_case_failures+=" durable-decision-row-gone"
fi
if [ -z "$split_case_failures" ] && [ -z "$split_cases_not_set_up" ]; then
  ok "TLC lane parts: the exactly-once rows refuse, each by its own finding: a part dropped, a mode dropped or run without its seeded defects, a run repeated through a second part, parts that differ in their other arguments, a runner run twice without a row, a row whose runner the shards run once and whole, a row that reads no line of one of its kinds, and the durable decision runner passed over without its row"
else
  bad "TLC lane parts: an exactly-once case did not get its own finding${split_case_failures:+ (not refused, or refused by another finding:${split_case_failures})}${split_cases_not_set_up:+ (not set up, the runs of the lane already differ where the case changes them:${split_cases_not_set_up})}"
fi
# Every kept run has been read by now, so the streams have nothing left.
for lane_stream_pid in $lane_stream_pids; do wait "$lane_stream_pid" || true; done
lane_stream_pids=""
rm -rf "$split_tmp" "$census_tmp"

# A guard evaluation with zero successors is not a cancellation witness.
boundary_tlc_tmp="$(mktemp -d)"
sed 's/of module turn_boundary_audit>: 0:42/of module turn_boundary_audit>: 42:0/' \
  "$tlc_env_tmp/tlc" > "$boundary_tlc_tmp/tlc"
chmod +x "$boundary_tlc_tmp/tlc"
boundary_rc=0
boundary_out="$(PATH="$boundary_tlc_tmp:$PATH" \
  TLC_JAVA_OPTIONS_CAPTURE="$boundary_tlc_tmp/capture" \
  TLC_JDK_JAVA_OPTIONS_CAPTURE="$boundary_tlc_tmp/capture-jdk" \
  TLC_WORKERS=1 bash specs/machines/meerkat_machine/turn_boundary_audit.sh 11 2>&1)" || boundary_rc=$?
if [ "$boundary_rc" != 0 ] \
  && printf '%s\n' "$boundary_out" | pipe_has -F "turn boundary audit: Plan never fired"; then
  ok "turn boundary audit refuses a planning action with zero generated states"
else
  bad "turn boundary audit missed zero generated states (rc=$boundary_rc)"
  show_tail boundary-no-generated "$boundary_out"
fi
rm -rf "$boundary_tlc_tmp"

# The three Mob identity audits extend the generated invariants. TLC reports
# the first violation, so putting the audit's invariants first can change
# which defect a mutant appears to detect.
identity_cfg_tmp="$(mktemp -d)"
identity_cfg() {
  awk -f specs/machines/mob_machine/identity_audit_config.awk "$1" \
    AuditSpec $'\n  AuditProperty' '  AuditInvariant' \
    '  Values = {}' '  Values = {1, 2}' > "$identity_cfg_tmp/out" 2> "$identity_cfg_tmp/err"
}
cat > "$identity_cfg_tmp/base" <<'CFG'
SPECIFICATION Spec
CONSTANTS
  Values = {}
INVARIANTS
  GeneratedInvariant
CONSTRAINTS
  CiStateConstraint
CFG
cat > "$identity_cfg_tmp/expected" <<'CFG'
SPECIFICATION AuditSpec
CONSTANTS
  Values = {1, 2}
PROPERTIES
  AuditProperty
INVARIANTS
  GeneratedInvariant
  AuditInvariant
VIEW AuditView
CONSTRAINTS
  AuditStateConstraint
CHECK_DEADLOCK FALSE
CFG
sed '/^  Values = {}/d' "$identity_cfg_tmp/base" > "$identity_cfg_tmp/missing"
sed '/^  Values = {}/p' "$identity_cfg_tmp/base" > "$identity_cfg_tmp/duplicate"
sed 's/^CONSTRAINTS$/PROPERTIES\
CONSTRAINTS/' "$identity_cfg_tmp/base" > "$identity_cfg_tmp/misplaced"
sed '/^CONSTRAINTS$/d' "$identity_cfg_tmp/base" > "$identity_cfg_tmp/no-constraints"
if identity_cfg "$identity_cfg_tmp/base" && cmp -s "$identity_cfg_tmp/expected" "$identity_cfg_tmp/out" \
  && ! identity_cfg "$identity_cfg_tmp/missing" && grep -Fq 'found 0' "$identity_cfg_tmp/err" \
  && ! identity_cfg "$identity_cfg_tmp/duplicate" && grep -Fq 'found 2' "$identity_cfg_tmp/err" \
  && ! identity_cfg "$identity_cfg_tmp/no-constraints" && grep -Fq "expected the CONSTRAINTS section" "$identity_cfg_tmp/err" \
  && ! identity_cfg "$identity_cfg_tmp/misplaced" && grep -Fq "found 'PROPERTIES'" "$identity_cfg_tmp/err"; then
  ok "Mob identity configs keep generated invariants first and reject missing, duplicate or misplaced lines"
else
  bad "Mob identity config output or rejection reason changed"
  cat "$identity_cfg_tmp/err"
fi
rm -rf "$identity_cfg_tmp"

# The member residency runner counts an arm printed with TLC's location
# suffix (the fake above prints one so; the lane parts run it), and still
# refuses a covered arm that is absent from the coverage block: a copy of the
# fake without that arm's line must fail the runner on exactly that arm.
absent_tlc_tmp="$(mktemp -d)"
grep -vF 'ResolveMemberRevivalBoundStaleRunning line 1, col 1 to line 1, col 62 of module model (210 8 210 78)' \
  "$tlc_env_tmp/tlc" > "$absent_tlc_tmp/tlc"
chmod +x "$absent_tlc_tmp/tlc"
absent_rc=0
absent_out="$(PATH="$absent_tlc_tmp:$PATH" \
  TLC_JAVA_OPTIONS_CAPTURE="$absent_tlc_tmp/capture" \
  TLC_JDK_JAVA_OPTIONS_CAPTURE="$absent_tlc_tmp/capture-jdk" \
  TLC_WORKERS=1 bash specs/machines/mob_machine/member_residency_audit.sh 2>&1)" || absent_rc=$?
if [ "$absent_rc" != 0 ] \
  && printf '%s\n' "$absent_out" \
    | pipe_has -F "wake run: ResolveMemberRevivalBoundStaleRunning never fired (coverage 'absent')"; then
  ok "member residency audit refuses a covered arm absent from TLC's coverage block"
else
  bad "member residency audit accepted a coverage block without one of its covered arms (rc=$absent_rc)"
  show_tail residency-absent "$absent_out"
fi
rm -rf "$absent_tlc_tmp"

# The created identity runner reads an arm a run fires only through a named
# wrapper under the wrapper's name, by its closed alias table (TLC names an
# action whose body is a conjunction after its operator), never by a
# location: a copy of the fake without the wrapper's line must fail that
# run on exactly that arm and wrapper, though the fake still prints the
# arm's own line.
alias_tlc_tmp="$(mktemp -d)"
alias_failures=""
for alias_case in "scan:C1RecoverInBootOrder:RecoverRosterMemberRunning" \
  "names:C1RecoverInBootOrder:RecoverRosterMemberRunning" \
  "archive:ArchiveRetireReleasing:RetireRunningReleasingArchiveOnly" \
  "recovered:RecoveredRetireReleasing:RetireRunningReleasingArchiveOnly" \
  "recovered:C1OneRowRemoving:RecoverCreatedIdentityEntryRemovingRunning" \
  "recovered:C1OneRowArchiving:RecoverCreatedIdentityEntryArchivingRunning" \
  "recovered:C1OneRowUnreadable:RecoverCreatedIdentityEntryUnreadableRunning" \
  "cycle:CycleRestoresInPlace:ImportIdentityRecordRestoredInPlace" \
  "cycle:CycleRestoresOwedSeat:ImportIdentityRecordRestoredOwedSeat" \
  "cycle:CycleRestoresPending:ImportIdentityRecordRestoredPending" \
  "cycle:CycleRestoresArchived:ImportIdentityRecordRestoredArchived" \
  "cycle:CycleRestoresTombstone:ImportIdentityRecordRestoredTombstone" \
  "cycle:CycleRestoresByAdoption:ImportIdentityRecordRestoredByAdoption"; do
  alias_run="${alias_case%%:*}"
  alias_wrapper="${alias_case#*:}"
  alias_wrapper="${alias_wrapper%%:*}"
  alias_arm="${alias_case##*:}"
  grep -vF "<${alias_wrapper} line 1, col 1 to line 1, col 2 of module created_identity_audit>" \
    "$tlc_env_tmp/tlc" > "$alias_tlc_tmp/tlc"
  chmod +x "$alias_tlc_tmp/tlc"
  alias_rc=0
  alias_out="$(PATH="$alias_tlc_tmp:$PATH" \
    TLC_JAVA_OPTIONS_CAPTURE="$alias_tlc_tmp/capture" \
    TLC_JDK_JAVA_OPTIONS_CAPTURE="$alias_tlc_tmp/capture-jdk" \
    TLC_WORKERS=1 bash specs/machines/mob_machine/created_identity_audit.sh --part "$alias_run" 2>&1)" || alias_rc=$?
  if [ "$alias_rc" = 0 ] \
    || ! printf '%s\n' "$alias_out" \
      | pipe_has -F "${alias_run} run: ${alias_arm} never fired (coverage of ${alias_wrapper}: 'absent')"; then
    alias_failures+=" ${alias_run}"
    show_tail "created-identity-alias-${alias_run}" "$alias_out"
  fi
done
if [ -z "$alias_failures" ]; then
  ok "created identity audit reads a wrapped arm under its wrapper's name and refuses it when the wrapper's line is absent"
else
  bad "created identity audit accepted a coverage block without a wrapper its alias table names (runs:${alias_failures})"
fi
rm -rf "$alias_tlc_tmp"

# The steer runner holds its premise that the audit module names
# input_is_prompt in comments only by reading the module's text (the rows
# above run it over the module as it is, which names the flag in a comment,
# and it makes its runs). A copy of the runner beside a copy of the module
# that names the flag in a definition near its start must stop on exactly
# that finding and start no TLC run, and the module's length after the
# definition must not change that: the copy is longer there than a pipe
# holds. A reader that leaves at its first match ends the command that is
# still writing such a module to it, and under pipefail the runner then
# takes the module for one that does not name the flag.
steer_flag_tmp="$(mktemp -d)"
mkdir "$steer_flag_tmp/spec" "$steer_flag_tmp/bin"
cp "$durable_steer_runner" "$steer_flag_tmp/spec/"
for steer_flag_input in ci.cfg model.tla tlc_run_cap.sh; do
  ln -s "$ROOT/specs/machines/meerkat_machine/$steer_flag_input" "$steer_flag_tmp/spec/$steer_flag_input"
done
awk 'NR == 2 { print "FlagNamedOutsideAComment == input_is_prompt"; for (i = 0; i < 12000; i++) print "FillerDefinition" i " == TRUE" } { print }' \
  specs/machines/meerkat_machine/durable_in_turn_steer_audit.tla > "$steer_flag_tmp/spec/durable_in_turn_steer_audit.tla"
printf '#!/bin/sh\n: > "%s/tlc-ran"\nexit 1\n' "$steer_flag_tmp" > "$steer_flag_tmp/bin/tlc"
chmod +x "$steer_flag_tmp/bin/tlc"
steer_flag_rc=0
steer_flag_out="$(PATH="$steer_flag_tmp/bin:$PATH" TMPDIR="$steer_flag_tmp" TLC_WORKERS=1 \
  bash "$steer_flag_tmp/spec/durable_in_turn_steer_audit.sh" 9 2>&1)" || steer_flag_rc=$?
if [ "$steer_flag_rc" = 1 ] && [ ! -e "$steer_flag_tmp/tlc-ran" ] \
  && printf '%s\n' "$steer_flag_out" \
    | pipe_has -F "error: the audit module now names input_is_prompt outside a comment"; then
  ok "durable in-turn steer audit refuses an audit module that names input_is_prompt outside a comment before any TLC run, however much of the module follows the naming"
else
  bad "durable in-turn steer audit took an audit module that names input_is_prompt outside a comment, with more of the module after the naming than a pipe holds, for one that does not name it (rc=$steer_flag_rc, $([ -e "$steer_flag_tmp/tlc-ran" ] && echo "a TLC run was started" || echo "no TLC run was started"))"
  show_tail steer-flag-guard "$steer_flag_out"
fi
rm -rf "$steer_flag_tmp"

# tlc_run_cap.sh: the per-run watchdog must never outlive a run that ended
# first, or hold a caller's `$(...)` capture open. A sleep orphaned between
# its start and the recording of its pid used to block such a capture for
# the whole cap (900 s). The watchdog is its own process group, killed as a
# group, with its stdio on /dev/null. Each probe runs an instant TLC inside
# a capture, in a child bounded by `timeout` that writes to a file, so a
# regression fails here in seconds instead of hanging this script.
# cap_probe <tlc_run_cap.sh>: succeeds when the capture returned rc=0
# within 5 s.
cap_fake_bin="$(mktemp -d)"
printf '#!/bin/sh\nexit 0\n' > "$cap_fake_bin/tlc"
chmod +x "$cap_fake_bin/tlc"
cap_probe() {
  local start_s rc
  start_s="$(date +%s)"
  rc=0
  PATH="$cap_fake_bin:$PATH" TLC_RUN_CAP_SECS=120 timeout 20 bash -c \
    'out="$(source "$1"; tlc_run_capped selftest cfg "$2/log"; echo "rc=$?")"; printf "%s" "$out"' \
    _ "$1" "$cap_fake_bin" > "$cap_fake_bin/out" 2>/dev/null || rc=$?
  [ "$rc" = 0 ] && [ "$(cat "$cap_fake_bin/out")" = "rc=0" ] \
    && [ $(( $(date +%s) - start_s )) -le 5 ]
}
cap_runs_ok=true
for _ in $(seq 1 30); do
  cap_probe specs/machines/meerkat_machine/tlc_run_cap.sh || { cap_runs_ok=false; break; }
done
# Force the ordering that used to orphan the sleep: a copy of the script
# whose watchdog pauses before starting its sleep, so the caller's kill
# always lands while the sleep is not yet running.
cap_window_ok=false
if python3 - specs/machines/meerkat_machine/tlc_run_cap.sh "$cap_fake_bin/tlc_run_cap.sh" <<'PY'
import sys
src, dst = sys.argv[1], sys.argv[2]
text = open(src).read()
anchor = '  (\n    sleep "${tlc_run_cap_secs}"\n'
assert text.count(anchor) == 1, "watchdog sleep anchor not found exactly once"
open(dst, "w").write(text.replace(anchor, '  (\n    /bin/sleep 1\n    sleep "${tlc_run_cap_secs}"\n'))
PY
then
  cap_window_ok=true
  for _ in 1 2 3; do
    cap_probe "$cap_fake_bin/tlc_run_cap.sh" || { cap_window_ok=false; break; }
  done
fi
rm -rf "$cap_fake_bin"
cap_script=specs/machines/meerkat_machine/tlc_run_cap.sh
if [ "$cap_runs_ok" = true ] && [ "$cap_window_ok" = true ] \
  && grep -Fq 'set -m' "$cap_script" \
  && grep -Fq ') </dev/null >/dev/null 2>&1 &' "$cap_script" \
  && grep -Fq 'kill -KILL -- "-${watchdog_pgid}"' "$cap_script" \
  && grep -Fq 'kill -KILL -- "-${tlc_run_cap_watchdog_pgid}"' "$cap_script" \
  && ! grep -Eq 'kill -TERM -- "-\$' "$cap_script"; then
  ok "tlc_run_cap: the watchdog is a process group with null stdio, ended with SIGKILL; instant runs inside captures return at once, even when the kill lands before its sleep starts"
else
  bad "tlc_run_cap: an instant run inside a capture hung or failed (or did when the kill landed before the sleep), or the watchdog is no longer an isolated process group ended with SIGKILL"
fi

# The watchdog is a forked copy of the caller's shell, ended by the caller
# as soon as TLC exits. Until bash resets the traps the fork inherited, a
# TERM runs the caller's EXIT trap in it, and an audit's trap removes its
# work directory: a TERM sent right after an instant run deleted the log the
# audit was about to read, so the lane failed now and then (more often under
# load). Here a watchdog-shaped subshell, launched as the script launches
# its watchdog, is ended at once with the signal the script uses, 300 times,
# inside a shell whose EXIT trap removes its work directory; the directory
# must survive every time (TERM loses it in a few percent of runs, SIGKILL
# never). The probe reads the signal from exactly one kill line, and each
# run is bounded: a signal this shell cannot send would otherwise leave the
# run waiting out the subshell's sleep, 300 times.
watchdog_signals="$(sed -n 's/^  kill -\([A-Z]*\) -- "-\${watchdog_pgid}".*/\1/p' "$cap_script")"
watchdog_signal_lines="$(printf '%s' "$watchdog_signals" | grep -c . || true)"
watchdog_signal=""
if [ "$watchdog_signal_lines" = 1 ]; then
  watchdog_signal="$watchdog_signals"
fi
trap_probe_dir="$(mktemp -d)"
trap_runs_ok=true
if [ -z "$watchdog_signal" ]; then
  trap_runs_ok=false
else
  for _ in $(seq 1 300); do
    trap_work="$(mktemp -d "$trap_probe_dir/work.XXXXXX")"
    if ! timeout 10 bash -c '
        trap "rm -rf \"$1\"" EXIT
        set -m
        ( sleep 120 ) </dev/null >/dev/null 2>&1 &
        pgid=$!
        set +m
        kill -"$2" -- "-${pgid}" 2>/dev/null || true
        wait "${pgid}" 2>/dev/null || true
        [ -d "$1" ]
      ' _ "$trap_work" "$watchdog_signal"; then
      trap_runs_ok=false
      break
    fi
  done
fi
rm -rf "$trap_probe_dir"
if [ "$trap_runs_ok" = true ]; then
  ok "tlc_run_cap: ending the watchdog with SIG${watchdog_signal} never runs the caller's EXIT trap (an audit's work directory survives 300 immediate ends)"
elif [ "$watchdog_signal_lines" != 1 ]; then
  bad "tlc_run_cap: the trap probe reads the watchdog's signal from exactly one kill line; tlc_run_cap.sh has ${watchdog_signal_lines}"
else
  bad "tlc_run_cap: ending the watchdog with SIG${watchdog_signal} ran the caller's EXIT trap and deleted an audit's work directory, or a run did not finish within 10 s"
fi

# The audit shards never execute xtask, so the PR lane runs them without an
# xtask argument; every other part still requires one.
if noxtask_a="$(PATH="$tlc_env_tmp:$PATH" \
      TLC_JAVA_OPTIONS_CAPTURE="$capture" \
      TLC_JDK_JAVA_OPTIONS_CAPTURE="$jdk_capture" \
      bash crates/xtask/tests/machine_verify_all_tlc_test.sh --part audits-a 2>&1)" \
  && [ -n "$(printf '%s\n' "$noxtask_a" | grep '^running ')" ] \
  && [ "$(printf '%s\n' "$noxtask_a" | grep '^running ')" = "$(grep '^running ' "$shard_outputs/audits-a")" ] \
  && ! PATH="$tlc_env_tmp:$PATH" bash crates/xtask/tests/machine_verify_all_tlc_test.sh --part machine-verify >/dev/null 2>&1; then
  ok "TLC lane: audit shards run without an xtask argument; machine-verify still requires one"
else
  bad "TLC lane: an audit shard needs an xtask argument, or machine-verify runs without one"
fi
rm -rf "$shard_outputs"
fi

# Three places list the audit shards in prose: the Makefile's comment at the
# machine-verify target, the tlc-audits row of docs/reference/build-and-ci.mdx
# and the tlc-audits entry of CLAUDE.md. This check reads the lane file
# (crates/xtask/tests/machine_verify_all_tlc_test.sh) for every line of the
# form "<names joined by |>) return 0 ;;" whose names each begin with
# "audits-", at any indentation: today that is the one arm of audit_shard().
# The read is not tied to that function, so a second line of that form would
# add its names to the list. A name is whatever that line writes between two
# "|", whatever its characters. In a place, a name is what stands from
# "audits-" to the place's next separator (a blank, a backtick, a quote, a
# comma, a semicolon, a parenthesis or ".."), without a full stop or colon
# at its end. The check requires of each place that the set of names in it
# is exactly the set of the two ends of every run of consecutive shard
# names, and of the docs row and the CLAUDE.md entry also the fixed phrase
# "the <count in words> hand-written TLC".
#
# What it catches: a place whose named run ends are not the lane's and, in
# the docs row and CLAUDE.md, a count that is not the lane's. What it does
# not: it reads no word between two names ("through", ".."), so it cannot
# tell a run from its two ends given as single shards; and a change of the
# lane that leaves every run end where it was (the middle name of a run of
# exactly three taken away, or the one name between two single shards added)
# changes only the count, which the docs row and CLAUDE.md then fail and the
# Makefile comment, which gives no count, does not. A lane name that itself
# holds one of a place's separators, or ends in a full stop or colon, cannot
# be read back from a place and fails as a name the place lacks.
#
# A shard name follows another when the two differ only in the last
# character, both are lower-case letters and the second is one step on
# (audits-o, then audits-q, starts a new run). A name that ends in anything
# else (a digit, say) follows nothing and nothing follows it, so it is a run
# of one, and each place must name it like any other run end.
lane_shard_names() {
  sed -nE 's/^[[:space:]]*((audits-[^|)[:space:]]+\|)*audits-[^|)[:space:]]+)\) return 0 ;;$/\1/p' "$1" | tr '|' '\n' || true
}
lane_shard_run_ends() {
  awk '
    function follows(before, name) {
      return length(before) == length(name) && substr(before, 1, length(before) - 1) == substr(name, 1, length(name) - 1) && index(letters, substr(before, length(before))) > 0 && index(letters, substr(name, length(name))) == index(letters, substr(before, length(before))) + 1
    }
    BEGIN { letters = "abcdefghijklmnopqrstuvwxyz" }
    NR == 1 { first = $0 }
    NR > 1 && !follows(before, $0) { print first; if (before != first) print before; first = $0 }
    { before = $0 }
    END { if (NR > 0) { print first; if (before != first) print before } }'
}
place_shard_names() {
  awk '{
    line = $0
    gsub(/\.\./, " ", line)
    gsub(/[`,;()"\047]/, " ", line)
    words = split(line, word, /[ \t]+/)
    for (i = 1; i <= words; i++) {
      at = index(word[i], "audits-")
      if (at == 0) continue
      name = substr(word[i], at)
      sub(/[.:]+$/, "", name)
      if (name != "audits-") print name
    }
  }' | sort -u
}
# count_in_words <count>: twenty to ninety-nine as the places write it (the
# tens, then a hyphen and the units when there are any); "none" for every
# other number.
count_in_words() {
  local tens ones
  case "$1" in
    2[0-9]) tens=twenty ;;
    3[0-9]) tens=thirty ;;
    4[0-9]) tens=forty ;;
    5[0-9]) tens=fifty ;;
    6[0-9]) tens=sixty ;;
    7[0-9]) tens=seventy ;;
    8[0-9]) tens=eighty ;;
    9[0-9]) tens=ninety ;;
    *) echo none; return ;;
  esac
  case "${1#?}" in
    0) ones="" ;;
    1) ones=-one ;;
    2) ones=-two ;;
    3) ones=-three ;;
    4) ones=-four ;;
    5) ones=-five ;;
    6) ones=-six ;;
    7) ones=-seven ;;
    8) ones=-eight ;;
    9) ones=-nine ;;
  esac
  echo "${tens}${ones}"
}
# on_one_line: the lines of its input, joined by one blank.
on_one_line() { paste -sd ' ' -; }
# shard_list_disagreement <place> <its text> <counted: yes|no> <run ends>
# <count in words> <count>: what the place says that the lane's list does
# not; nothing when they agree.
shard_list_disagreement() {
  local place="$1" text="$2" counted="$3" ends="$4" word="$5" count="$6" named
  named="$(printf '%s\n' "$text" | place_shard_names)"
  if [ "$named" != "$(printf '%s\n' "$ends" | sort -u)" ]; then
    echo "${place} names the shards $(printf '%s\n' "${named:-none}" | on_one_line), the lane's runs end at $(printf '%s\n' "$ends" | on_one_line);"
  fi
  if [ "$counted" = yes ] && ! printf '%s\n' "$text" | pipe_has -F "the ${word} hand-written TLC"; then
    echo "${place} does not say \"the ${word} hand-written TLC\" audit shards, the lane has ${count};"
  fi
}
# shard_lists_refusal <lane file> <Makefile> <build-and-ci page> <CLAUDE.md>:
# why the lane's list or one of the three places is refused, on one line;
# nothing when all agree.
shard_lists_refusal() {
  local lane_file="$1" makefile="$2" docs_page="$3" claude_file="$4" shards count word ends
  shards="$(lane_shard_names "$lane_file")"
  count="$(printf '%s\n' "$shards" | grep -c 'audits-' || true)"
  if [ "$count" -eq 0 ]; then
    echo "no line of shard names was read from ${lane_file} (names that begin with audits-, joined by |, on one line that ends in ') return 0 ;;')"
    return
  fi
  word="$(count_in_words "$count")"
  if [ "$word" = none ]; then
    echo "the lane has ${count} audit shards, a number this check has no word for (it knows twenty to ninety-nine)"
    return
  fi
  ends="$(printf '%s\n' "$shards" | lane_shard_run_ends)"
  {
    shard_list_disagreement "the Makefile comment at machine-verify" \
      "$(awk '/MACHINE_VERIFY_PART runs one part of/ { on = 1 } /^machine-verify:/ { on = 0 } on' "$makefile" || true)" no "$ends" "$word" "$count"
    shard_list_disagreement "the tlc-audits row of docs/reference/build-and-ci.mdx" \
      "$(grep -E '^\| `tlc-audits`:' "$docs_page" || true)" yes "$ends" "$word" "$count"
    shard_list_disagreement "the tlc-audits entry of CLAUDE.md" \
      "$(awk '/^- `tlc-audits`:/ { on = 1; print; next } on && /^- `/ { on = 0 } on' "$claude_file" || true)" yes "$ends" "$word" "$count"
  } | tr '\n' ' '
}
tlc_lane_file=crates/xtask/tests/machine_verify_all_tlc_test.sh
shard_lists_refused="$(shard_lists_refusal "$tlc_lane_file" Makefile docs/reference/build-and-ci.mdx CLAUDE.md)"
if [ -z "$shard_lists_refused" ]; then
  lane_shard_count="$(lane_shard_names "$tlc_lane_file" | grep -c 'audits-' || true)"
  ok "TLC lane shard lists: the Makefile comment, the build-and-ci table row and CLAUDE.md name the lane's ${lane_shard_count} audit shards (in words $(count_in_words "$lane_shard_count"); runs end at $(lane_shard_names "$tlc_lane_file" | lane_shard_run_ends | on_one_line))"
else
  bad "TLC lane shard lists: ${shard_lists_refused}"
fi

# A name with a digit, or with any other character the lane writes, is
# compared like any other. On a made-up lane and made-up places
# (twenty-three names: audits-a to audits-s, then audits-s2, audits-sa and
# audits-sb, where audits-sa must not be taken to follow audits-s2, and
# audits-z_Z-9): places that carry every run end pass, and each place in
# turn without audits-s2 fails with the ordinary line that names that place
# and no other. A step of this setup that fails leaves made-up files missing
# or empty: the rows below then fail, and the script still reaches its
# summary.
made_up="$tlc_env_tmp/shard-lists-made-up"
write_made_up_shard_lists() {
  mkdir "$made_up" \
    && printf '%s\n' \
      'audit_shard() {' \
      '  case "$1" in' \
      '    audits-a|audits-b|audits-c|audits-d|audits-e|audits-f|audits-g|audits-h|audits-i|audits-j|audits-k|audits-l|audits-m|audits-n|audits-o|audits-p|audits-q|audits-r|audits-s|audits-s2|audits-sa|audits-sb|audits-z_Z-9) return 0 ;;' \
      '    *) return 1 ;;' \
      '  esac' \
      '}' \
      > "$made_up/lane.sh" \
    && printf '%s\n' \
      '# MACHINE_VERIFY_PART runs one part of the lane: one audit shard' \
      '# (audits-a..audits-s, audits-s2, audits-sa, audits-sb, audits-z_Z-9).' \
      'machine-verify: xtask-build' \
      > "$made_up/Makefile" \
    && printf '%s\n' \
      '# MACHINE_VERIFY_PART runs one part of the lane: one audit shard' \
      '# (audits-a..audits-s, audits-sa, audits-sb, audits-z_Z-9).' \
      'machine-verify: xtask-build' \
      > "$made_up/Makefile-without" \
    && printf '%s\n' \
      '| `tlc-audits`: the twenty-three hand-written TLC audit shards (`audits-a` through `audits-s`, `audits-s2`, `audits-sa`, `audits-sb` and `audits-z_Z-9`) | yes |' \
      > "$made_up/build-and-ci.mdx" \
    && printf '%s\n' \
      '| `tlc-audits`: the twenty-three hand-written TLC audit shards (`audits-a` through `audits-s`, `audits-sa`, `audits-sb` and `audits-z_Z-9`) | yes |' \
      > "$made_up/build-and-ci-without.mdx" \
    && printf '%s\n' \
      '- `tlc-audits`: the twenty-three hand-written TLC' \
      '  audit shards (`--part audits-a` through `audits-s`, `audits-s2`, `audits-sa`, `audits-sb` and `audits-z_Z-9`) in parallel' \
      '- `clippy`: one lane per shard' \
      > "$made_up/CLAUDE.md" \
    && printf '%s\n' \
      '- `tlc-audits`: the twenty-three hand-written TLC' \
      '  audit shards (`--part audits-a` through `audits-s`, `audits-sa`, `audits-sb` and `audits-z_Z-9`) in parallel' \
      '- `clippy`: one lane per shard' \
      > "$made_up/CLAUDE-without.md"
}
write_made_up_shard_lists || true
made_up_carried="$(shard_lists_refusal "$made_up/lane.sh" "$made_up/Makefile" "$made_up/build-and-ci.mdx" "$made_up/CLAUDE.md")"
if [ -z "$made_up_carried" ]; then
  ok "TLC lane shard lists: shard names with a digit and with other characters that the three places carry pass"
else
  bad "TLC lane shard lists: shard names with a digit and with other characters that the three places carry were refused (answer: ${made_up_carried})"
fi
# made_up_lacking_row <what lacks the name> <Makefile> <page> <CLAUDE.md>
# <the place as its finding names it>
made_up_lacking_row() {
  local answer
  answer="$(shard_lists_refusal "$made_up/lane.sh" "$2" "$3" "$4")"
  if [ "$answer" = "$5 names the shards audits-a audits-s audits-sa audits-sb audits-z_Z-9, the lane's runs end at audits-a audits-s audits-s2 audits-sa audits-sb audits-z_Z-9; " ]; then
    ok "TLC lane shard lists: a shard name with a digit that $1 lacks fails with the line that names that place alone"
  else
    bad "TLC lane shard lists: $1 without the lane's name with a digit did not fail with its own line alone (answer: ${answer:-none})"
  fi
}
made_up_lacking_row "the Makefile comment" "$made_up/Makefile-without" "$made_up/build-and-ci.mdx" "$made_up/CLAUDE.md" \
  "the Makefile comment at machine-verify"
made_up_lacking_row "the build-and-ci table row" "$made_up/Makefile" "$made_up/build-and-ci-without.mdx" "$made_up/CLAUDE.md" \
  "the tlc-audits row of docs/reference/build-and-ci.mdx"
made_up_lacking_row "the CLAUDE.md entry" "$made_up/Makefile" "$made_up/build-and-ci.mdx" "$made_up/CLAUDE-without.md" \
  "the tlc-audits entry of CLAUDE.md"

# The count's word is composed of tens and units, twenty to ninety-nine. On
# made-up lanes of forty-nine, fifty, fifty-one and ninety-nine shards
# (audits-a to audits-z, then audits-aa to audits-az, audits-ba to audits-bz
# and audits-ca on, as many as the lane has), places that carry every run end
# and the count in words pass; a lane of fifty whose places still say
# forty-nine fails in the two places that give a count, each with its own
# line; and a lane of a hundred shards is refused as a number the check has
# no word for.
counted_lanes="$tlc_env_tmp/shard-lists-counted"
counted_lane_names() {
  awk -v shards="$1" 'BEGIN {
    letters = "abcdefghijklmnopqrstuvwxyz"
    for (i = 0; i < shards; i++) {
      if (i < 26) print "audits-" substr(letters, i + 1, 1)
      else print "audits-" substr(letters, int((i - 26) / 26) + 1, 1) substr(letters, (i - 26) % 26 + 1, 1)
    }
  }'
}
# write_counted_lane <directory> <shards> <the count in words its places say>
write_counted_lane() {
  local dir="$1" shards="$2" word="$3" ends
  ends="$(counted_lane_names "$shards" | lane_shard_run_ends | paste -sd ',' - | sed 's/,/, /g')"
  mkdir -p "$dir" \
    && printf '%s\n' \
      'audit_shard() {' \
      '  case "$1" in' \
      "    $(counted_lane_names "$shards" | paste -sd '|' -)) return 0 ;;" \
      '    *) return 1 ;;' \
      '  esac' \
      '}' \
      > "$dir/lane.sh" \
    && printf '%s\n' \
      '# MACHINE_VERIFY_PART runs one part of the lane: one audit shard' \
      "# (${ends})." \
      'machine-verify: xtask-build' \
      > "$dir/Makefile" \
    && printf '%s\n' \
      "| \`tlc-audits\`: the ${word} hand-written TLC audit shards (${ends}) | yes |" \
      > "$dir/build-and-ci.mdx" \
    && printf '%s\n' \
      "- \`tlc-audits\`: the ${word} hand-written TLC" \
      "  audit shards (${ends}) in parallel" \
      '- `clippy`: one lane per shard' \
      > "$dir/CLAUDE.md"
}
# counted_lane_answer <directory>: what the check says of that made-up lane.
counted_lane_answer() {
  shard_lists_refusal "$1/lane.sh" "$1/Makefile" "$1/build-and-ci.mdx" "$1/CLAUDE.md"
}
for counted in "49 forty-nine" "50 fifty" "51 fifty-one" "99 ninety-nine"; do
  counted_shards="${counted%% *}"
  counted_word="${counted#* }"
  write_counted_lane "$counted_lanes/$counted_shards" "$counted_shards" "$counted_word" || true
  counted_answer="$(counted_lane_answer "$counted_lanes/$counted_shards")"
  if [ -s "$counted_lanes/$counted_shards/CLAUDE.md" ] && [ -z "$counted_answer" ]; then
    ok "TLC lane shard lists: a lane of ${counted_shards} shards passes where the places say \"the ${counted_word} hand-written TLC\""
  else
    bad "TLC lane shard lists: a lane of ${counted_shards} shards whose places say \"the ${counted_word} hand-written TLC\" was refused (answer: ${counted_answer:-none; the made-up places were not written})"
  fi
done
write_counted_lane "$counted_lanes/50-as-49" 50 forty-nine || true
counted_answer="$(counted_lane_answer "$counted_lanes/50-as-49")"
if [ "$counted_answer" = 'the tlc-audits row of docs/reference/build-and-ci.mdx does not say "the fifty hand-written TLC" audit shards, the lane has 50; the tlc-audits entry of CLAUDE.md does not say "the fifty hand-written TLC" audit shards, the lane has 50; ' ]; then
  ok "TLC lane shard lists: a lane of 50 shards whose places still say forty-nine fails in the two places that give a count, each with its own line"
else
  bad "TLC lane shard lists: a lane of 50 shards whose places say forty-nine did not fail with the two count lines alone (answer: ${counted_answer:-none})"
fi
write_counted_lane "$counted_lanes/100" 100 "one hundred" || true
counted_answer="$(counted_lane_answer "$counted_lanes/100")"
if [ "$counted_answer" = "the lane has 100 audit shards, a number this check has no word for (it knows twenty to ninety-nine)" ]; then
  ok "TLC lane shard lists: a lane of 100 shards is refused as a number the check has no word for"
else
  bad "TLC lane shard lists: a lane of 100 shards was not refused as a number without a word (answer: ${counted_answer:-none})"
fi
if [ "$(count_in_words 20) $(count_in_words 43) $(count_in_words 60) $(count_in_words 78) $(count_in_words 90) $(count_in_words 19) $(count_in_words 100) $(count_in_words 7)" = "twenty forty-three sixty seventy-eight ninety none none none" ]; then
  ok "TLC lane shard lists: the count's word is tens and units from twenty to ninety-nine, and no word outside"
else
  bad "TLC lane shard lists: the count's words are not tens and units from twenty to ninety-nine (20, 43, 60, 78, 90, 19, 100, 7 read: $(count_in_words 20) $(count_in_words 43) $(count_in_words 60) $(count_in_words 78) $(count_in_words 90) $(count_in_words 19) $(count_in_words 100) $(count_in_words 7))"
fi

# setup-tlc-ci is the one TLC install: the repository's immutable mirror of
# the tlaplus v1.8.0 build (tlaplus rebuilds that pre-release in place),
# pinned by sha256, with no fallback. Every workflow and action installs TLC
# through it, so PR, nightly and BuildBuddy lanes run one build.
tlc_action=.github/actions/setup-tlc-ci/action.yml
tlc_mirror='https://github.com/lukacf/meerkat/releases/download/tlc-tla2tools-v1.8.0-20261004/tla2tools.jar'
tlc_sha256='c2fe4e56e43bde19f213b4a7e441d037297fda733e503579623e859b79348239'
if [ -f "$tlc_action" ] \
  && grep -Fq "default: ${tlc_mirror}" "$tlc_action" \
  && grep -Fq "default: ${tlc_sha256}" "$tlc_action" \
  && grep -Fq 'distribution: temurin' "$tlc_action" \
  && grep -Fq 'sha256sum' "$tlc_action" \
  && grep -Fq 'needs a sha256 pin' "$tlc_action" \
  && grep -Fq 'does not match the pinned' "$tlc_action" \
  && grep -Fq 'GITHUB_PATH' "$tlc_action"; then
  ok "setup-tlc-ci installs the mirrored TLC jar pinned by sha256 and reports its digest"
else
  bad "setup-tlc-ci is missing, unpinned, off the mirror, or no longer reports the jar digest"
fi
if [ -z "$(grep -rlF 'tlaplus/tlaplus/releases' .github)" ] \
  && [ "$(grep -rlF 'uses: ./.github/actions/setup-tlc-ci' .github | sort | tr '\n' ' ')" = ".github/actions/setup-buildbuddy-ci/action.yml .github/workflows/cargo.yml .github/workflows/ci.yml .github/workflows/meta-ci.yml .github/workflows/nightly.yml " ]; then
  ok "every TLC install goes through setup-tlc-ci; no workflow downloads the rolling tlaplus jar"
else
  bad "a workflow or action installs TLC outside setup-tlc-ci, or downloads the rolling tlaplus jar"
fi

# The MobMachine arm-coverage gate reads the generated Next relation, the
# audit runners' covered_actions arrays and the not-covered list. On a
# synthetic spec directory it must pass a complete classification and refuse
# an unlisted arm, a stale entry, an exact entry for a covered arm and an
# entry without a reason.
arm_gate_tmp="$(mktemp -d)"
cp specs/machines/mob_machine/arm_coverage_gate.sh "$arm_gate_tmp/"
printf '%s\n' \
  'Next ==' \
  '    \/ (phase = "Running") /\ \E agent_identity \in AgentIdentityValues : ArmCoveredRunning(agent_identity)' \
  '    \/ ArmListedRunning' \
  '    \/ (phase = "Stopped") /\ ArmFamilyOneStopped' \
  '    \/ ArmFamilyTwoStopped' \
  '    \/ TerminalStutter' \
  '' \
  'Spec == Init /\ [][Next]_vars' \
  > "$arm_gate_tmp/model.tla"
printf '%s\n' '#!/usr/bin/env bash' 'covered_actions=(' '  ArmCoveredRunning' '  AuditWrapper' ')' \
  > "$arm_gate_tmp/probe_audit.sh"
arm_gate_run() {
  printf '%s\n' "$@" > "$arm_gate_tmp/arm_coverage_not_covered.txt"
  bash "$arm_gate_tmp/arm_coverage_gate.sh" >/dev/null 2>&1
}
if arm_gate_run '# header' 'ArmListedRunning listed with a reason' 'ArmFamily* a family with a reason' \
  && ! arm_gate_run 'ArmFamily* a family with a reason' \
  && ! arm_gate_run 'ArmListedRunning listed' 'ArmFamily* family' 'ArmGone stale entry' \
  && ! arm_gate_run 'ArmListedRunning listed' 'ArmFamily* family' 'ArmCoveredRunning contradicts the audit' \
  && ! arm_gate_run 'ArmListedRunning' 'ArmFamily* family'; then
  ok "MobMachine arm-coverage gate passes a complete classification and refuses unlisted, stale, contradictory and reasonless entries"
else
  bad "MobMachine arm-coverage gate accepts an unclassified arm or a bad not-covered entry, or refuses a complete one"
fi
rm -rf "$arm_gate_tmp"

echo ""
echo "gate summary: ${pass} passed, ${fail} failed"
if [ "$fail" -ne 0 ]; then
  exit 1
fi
