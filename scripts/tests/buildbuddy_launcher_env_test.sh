#!/usr/bin/env bash
# The BuildBuddy launchers must not leak their environment or their remote
# headers to the Bazel/bb client: Bazel records every client environment
# variable as `--client_env=NAME=value` (and its command line) in the build
# event stream it sends to BuildBuddy, and a process argument is readable in
# `ps`. This test needs no BuildBuddy and no network: it points the launcher
# at a fake `bb` that records its own environment and argv, and then does
# with them what the real client and Bazel do:
#
#   - the real client reads every bazelrc it is given and starts Bazel with
#     the options of those files as arguments, so the fake records the Bazel
#     argument list: its own arguments plus every option of every bazelrc
#     other than the repository's;
#   - Bazel runs a credential helper with `get` and a request on stdin that
#     names the endpoint service of the call, and sends the headers it prints,
#     so the fake runs each helper it is given, as for an execution request
#     and as for a cache and a build event request, and records the answers,
#     the host the helper is named for, and the modes of the helper and of the
#     files beside it;
#   - the real client starts a sidecar unless BB_DISABLE_SIDECAR is set and
#     points Bazel's build event backend at it; the sidecar connects for
#     itself and sends none of the credential helper's headers, so the fake
#     records whether it would have started one;
#   - the real client loads the plugins a buildbuddy.yaml names unless
#     IS_BB_PLUGIN is 1 in its environment, and a plugin's hook may rewrite
#     Bazel's arguments, so the fake records whether it would have loaded
#     them.
#
# Every input below is a fake, generated per run, and the launcher runs under
# `env -i` with only these values, so no real secret is ever in play. Values
# are only compared, never printed.
#
# Run: ./scripts/tests/buildbuddy_launcher_env_test.sh

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

pass=0
fail=0
ok()  { printf '  OK:   %s\n' "$*"; pass=$((pass + 1)); }
bad() { printf '  FAIL: %s\n' "$*"; fail=$((fail + 1)); }

work="$(mktemp -d "${TMPDIR:-/tmp}/meerkat-bb-env-test.XXXXXX")"
trap 'rm -rf "${work}"' EXIT
mkdir -p "${work}/home" "${work}/tmp" "${work}/out" "${work}/cache"
: >"${work}/empty-secrets.env"

nonce="$(od -An -N8 -tx1 /dev/urandom | tr -d ' \n')"
canary="meerkat-canary-${nonce}"
fake_openai="fake-openai-${nonce}"
fake_bb_key="fake-bb-key-${nonce}"
fake_explicit="fake-explicit-${nonce}"
fake_base64="$(printf 'EXTRA_KEY=fake-base64-%s' "${nonce}" | base64 | tr -d '\n')"

# The fake client (see the header). It writes under an output directory baked
# in at creation, because the launcher hands the client a sanitized
# environment. It fails the first main run with a corrupt-fetch signature
# when asked to, so the clean --expunge repair path also runs through the
# launcher's client helper.
shim="${work}/bb"
cat >"${shim}" <<EOF
#!/usr/bin/env bash
out="${work}/out"
n=\$(ls "\${out}" | grep -c '^env\.' || true)
n=\$((n + 1))
env >"\${out}/env.\${n}"
printf '%s\n' "\$@" >"\${out}/argv.\${n}"
: >"\${out}/bazelargv.\${n}"
if [[ "\${BB_DISABLE_SIDECAR:-}" != "1" ]]; then
  : >"\${out}/sidecar.\${n}"
fi
if [[ "\${IS_BB_PLUGIN:-}" != "1" ]]; then
  : >"\${out}/plugins.\${n}"
fi
helpers=0
for arg in "\$@"; do
  case "\${arg}" in
    --bazelrc=*)
      rc="\${arg#--bazelrc=}"
      if [[ "\${rc}" == "${ROOT}/.bazelrc" ]]; then continue; fi
      printf '%s\n' "\${rc}" >>"\${out}/rcpaths.\${n}"
      while IFS= read -r line || [[ -n "\${line}" ]]; do
        case "\${line}" in
          "" | "#"*) continue ;;
        esac
        read -r -a tokens <<<"\${line}"
        if [[ "\${#tokens[@]}" -gt 1 ]]; then
          printf '%s\n' "\${tokens[@]:1}" >>"\${out}/bazelargv.\${n}"
        fi
      done <"\${rc}"
      ;;
    --credential_helper=*)
      printf '%s\n' "\${arg}" >>"\${out}/bazelargv.\${n}"
      helpers=\$((helpers + 1))
      spec="\${arg#--credential_helper=}"
      helper="\${spec#*=}"
      host=""
      if [[ "\${spec}" == *=* ]]; then host="\${spec%%=*}"; fi
      printf '%s\n' "\${host}" >"\${out}/helperhost.\${n}.\${helpers}"
      printf '%s\n' "\${helper}" >"\${out}/helperpath.\${n}.\${helpers}"
      printf '{"uri":"https://%s/build.bazel.remote.execution.v2.Execution"}' "\${host}" |
        "\${helper}" get >"\${out}/helperanswer.\${n}.\${helpers}" 2>/dev/null
      printf '%s\n' "\$?" >"\${out}/helperstatus.\${n}.\${helpers}"
      for service in build.bazel.remote.execution.v2.ActionCache google.devtools.build.v1.PublishBuildEvent; do
        printf '{"uri":"https://%s/%s"}' "\${host}" "\${service}" | "\${helper}" get 2>/dev/null
        printf '%s\n' "\$?" >>"\${out}/helperstatus.\${n}.\${helpers}"
      done >"\${out}/helperotheranswers.\${n}.\${helpers}"
      stat -c '%a' "\${helper}" >"\${out}/helpermode.\${n}.\${helpers}"
      stat -c '%a' "\$(dirname "\${helper}")" >"\${out}/helperdirmode.\${n}.\${helpers}"
      find "\$(dirname "\${helper}")" -mindepth 1 -maxdepth 1 ! -name "\$(basename "\${helper}")" \\
        -exec stat -c '%a' {} + | sort -u >"\${out}/helperfilemodes.\${n}.\${helpers}"
      ;;
    *)
      printf '%s\n' "\${arg}" >>"\${out}/bazelargv.\${n}"
      ;;
  esac
done
if [[ -f "${work}/fail-once" ]] && ! printf '%s\n' "\$@" | grep -qx clean; then
  rm -f "${work}/fail-once"
  echo "ERROR: No MODULE.bazel file found in /fake/contents" >&2
  exit 1
fi
exit 0
EOF
chmod 700 "${shim}"

# A client from before the sidecar switch: it would run, and its sidecar with
# it, whatever the launcher put in its environment.
shim_without_switch="${work}/bb-without-switch"
cat >"${shim_without_switch}" <<EOF
#!/usr/bin/env bash
env >"${work}/out/env.1"
: >"${work}/out/sidecar.1"
exit 0
EOF
chmod 700 "${shim_without_switch}"

# Run a launcher under env -i with only fake inputs plus the given extras.
run_launcher() {
  env -i \
    PATH="/usr/local/bin:/usr/bin:/bin" \
    HOME="${work}/home" \
    TMPDIR="${work}/tmp" \
    XDG_CACHE_HOME="${work}/cache" \
    LANG="C.UTF-8" \
    LC_CTYPE="C.UTF-8" \
    TERM="dumb" \
    TEST="probe-test-name" \
    SMOKE_MODEL="probe-smoke-model" \
    CI="true" \
    GITHUB_SHA="probe-sha" \
    MEERKAT_SECRETS_ENV="${work}/empty-secrets.env" \
    MEERKAT_IMPORT_LOGIN_ZSH_ENV=0 \
    BUILDBUDDY_BB="${shim}" \
    BUILDBUDDY_API_KEY="${fake_bb_key}" \
    MEERKAT_CANARY_SECRET="${canary}" \
    OPENAI_API_KEY="${fake_openai}" \
    GITHUB_TOKEN="${canary}" \
    "$@"
}

contains() { grep -Fq -- "$2" "$1"; }

# pipe_has ARGS...: `grep -q ARGS` for the end of a pipe. It reads its input
# to the end. A `grep -q` there leaves at the first match while the command
# before it may still be writing; that command then dies of SIGPIPE, and
# under `set -o pipefail` the pipeline fails although grep matched.
pipe_has() { grep -c "$@" >/dev/null; }

check_client_env() {
  local label="$1" n="$2"
  local env_file="${work}/out/env.${n}" argv_file="${work}/out/argv.${n}"
  local bazel_argv_file="${work}/out/bazelargv.${n}"
  if [[ ! -f "${env_file}" ]]; then
    bad "${label}: the fake client was not invoked"
    return
  fi
  for secret in "${canary}" "${fake_openai}" "${fake_bb_key}" "${fake_explicit}" "${fake_base64}"; do
    if contains "${env_file}" "${secret}" || contains "${argv_file}" "${secret}"; then
      bad "${label}: a secret value reached the client env or argv"
      return
    fi
    if contains "${bazel_argv_file}" "${secret}"; then
      bad "${label}: a secret value reached the Bazel argument list (an option of a bazelrc handed to the client)"
      return
    fi
  done
  ok "${label}: no canary, provider key, API key or explicit override in client env/argv or the Bazel argument list"
  for name in MEERKAT_CANARY_SECRET OPENAI_API_KEY BUILDBUDDY_API_KEY GITHUB_TOKEN MEERKAT_SECRETS_ENV; do
    if grep -q "^${name}=" "${env_file}"; then
      bad "${label}: ${name} is present in the client env"
      return
    fi
  done
  ok "${label}: secret-bearing names absent from the client env"
  local expected
  for expected in "PATH=/usr/local/bin:/usr/bin:/bin" "HOME=${work}/home" "TMPDIR=${work}/tmp" \
    "TEST=probe-test-name" "SMOKE_MODEL=probe-smoke-model" "LC_CTYPE=C.UTF-8" "CI=true" "GITHUB_SHA=probe-sha"; do
    if ! grep -qxF -- "${expected}" "${env_file}"; then
      bad "${label}: allowlisted ${expected%%=*} did not reach the client"
      return
    fi
  done
  ok "${label}: allowlisted PATH, HOME, TMPDIR, TEST, SMOKE_MODEL, LC_*, CI metadata reach the client"
  if [[ -e "${work}/out/sidecar.${n}" ]]; then
    bad "${label}: the client's sidecar is on (the build events would go through it, without the credential helper's headers)"
  else
    ok "${label}: the client's sidecar is off, so Bazel makes every remote call itself"
  fi
  if [[ -e "${work}/out/plugins.${n}" ]]; then
    bad "${label}: the client's plugins are on (a plugin's hook could change Bazel's arguments after the endpoint check)"
  else
    ok "${label}: the client's plugins are off, so no hook changes Bazel's arguments after the endpoint check"
  fi
}

# The remote headers of client invocation N reach Bazel only as the answers of
# a credential helper: one named for the hosted endpoint, private to this
# user, and gone after the run. The API key is in its answer for every
# endpoint service, a platform header only in its answer to an execution
# request.
check_remote_headers() {
  local label="$1" n="$2" want_provider="$3"
  local out="${work}/out"
  if [[ -e "${out}/rcpaths.${n}" ]]; then
    bad "${label}: a private bazelrc was handed to the client"
  else
    ok "${label}: no private bazelrc is handed to the client"
  fi
  if [[ ! -f "${out}/helperanswer.${n}.1" ]]; then
    bad "${label}: no credential helper was handed to the client"
    return
  fi
  local answer others index helper_path
  local key_header="\"x-buildbuddy-api-key\":[\"${fake_bb_key}\"]"
  local scoped=1 private=1 answered=1 keyed=1 provided=1 forwarded=0 widened=0 removed=1
  for answer in "${out}/helperanswer.${n}".*; do
    index="${answer##*.}"
    others="${out}/helperotheranswers.${n}.${index}"
    [[ "$(cat "${out}/helperhost.${n}.${index}")" == "remote.buildbuddy.io" ]] || scoped=0
    [[ "$(cat "${out}/helpermode.${n}.${index}")" == "700" &&
      "$(cat "${out}/helperdirmode.${n}.${index}")" == "700" &&
      "$(cat "${out}/helperfilemodes.${n}.${index}")" == "600" ]] || private=0
    [[ "$(tr '\n' ' ' <"${out}/helperstatus.${n}.${index}")" == "0 0 0 " ]] || answered=0
    contains "${answer}" "${key_header}" || keyed=0
    [[ "$(grep -cF -- "${key_header}" "${others}")" == "2" ]] || keyed=0
    if ! contains "${answer}" "\"x-buildbuddy-platform.secret-env-overrides\":[\"" ||
      ! contains "${answer}" "OPENAI_API_KEY=${fake_openai}"; then
      provided=0
    fi
    if contains "${answer}" "${fake_openai}" || contains "${others}" "${fake_openai}"; then
      forwarded=1
    fi
    if contains "${others}" "x-buildbuddy-platform."; then
      widened=1
    fi
    helper_path="$(cat "${out}/helperpath.${n}.${index}")"
    if [[ -e "${helper_path}" || -e "$(dirname "${helper_path}")" ]]; then
      removed=0
    fi
  done
  if [[ "${scoped}" == "1" ]]; then
    ok "${label}: every credential helper is named for the hosted endpoint's host"
  else
    bad "${label}: a credential helper is not named for the hosted endpoint's host"
  fi
  if [[ "${private}" == "1" ]]; then
    ok "${label}: the helper and its directory are mode 0700 and the files beside it 0600"
  else
    bad "${label}: the helper, its directory or a file beside it is not private to the user"
  fi
  if [[ "${answered}" == "1" && "${keyed}" == "1" ]]; then
    ok "${label}: the API key travels only in the credential helper's answers, for every endpoint service"
  else
    bad "${label}: the credential helper does not answer every endpoint service with the API key header"
  fi
  if [[ "${want_provider}" == "1" ]]; then
    if [[ "${provided}" == "1" ]]; then
      ok "${label}: the provider key travels only as secret-env-overrides in the helper's answer to an execution request"
    else
      bad "${label}: the provider key is not in the secret-env-overrides header of an execution request"
    fi
  elif [[ "${forwarded}" == "1" ]]; then
    bad "${label}: a non-live lane forwarded the provider key"
  else
    ok "${label}: a non-live lane forwards no provider key"
  fi
  if [[ "${widened}" == "1" ]]; then
    bad "${label}: the helper gives a platform header to a cache or build event request"
  else
    ok "${label}: the helper gives a cache or build event request no platform header"
  fi
  if [[ "${removed}" == "1" ]]; then
    ok "${label}: the helper and its directory are removed after the run"
  else
    bad "${label}: the helper or its directory was not removed after the run"
  fi
  # Bazel keeps a helper's answer in its server across commands, for 30
  # minutes unless told otherwise, whatever helper a later command names.
  if [[ "$(grep -cxF -- "--credential_helper_cache_duration=1s" "${out}/bazelargv.${n}")" == "1" ]]; then
    ok "${label}: Bazel is told to keep the helper's answer for one second"
  else
    bad "${label}: Bazel is not told to keep the helper's answer for one second only (a later command of the same server would send this run's headers)"
  fi
}

reset_out() { rm -f "${work}/out/"*; }

echo "buildbuddy-bazel-poc, live lane (e2e-live-rbe):"
reset_out
if run_launcher BUILDBUDDY_BAZEL_COMMAND=e2e-live-rbe BUILDBUDDY_NO_CACHE_REPAIR=1 \
  scripts/buildbuddy-bazel-poc >"${work}/run.log" 2>&1; then
  check_client_env "poc live" 1
  check_remote_headers "poc live" 1 1
else
  bad "poc live: launcher exited non-zero (log withheld: it may echo inputs)"
fi

echo "buildbuddy-bazel-poc, explicit overrides stay out of argv:"
reset_out
if run_launcher BUILDBUDDY_BAZEL_COMMAND=e2e-live-rbe BUILDBUDDY_NO_CACHE_REPAIR=1 \
  MEERKAT_BUILDBUDDY_SECRET_ENV_OVERRIDES="EXTRA_KEY=${fake_explicit}" \
  scripts/buildbuddy-bazel-poc >"${work}/run.log" 2>&1; then
  check_client_env "poc explicit overrides" 1
  if [[ -f "${work}/out/helperanswer.1.1" ]] &&
    contains "${work}/out/helperanswer.1.1" "EXTRA_KEY=${fake_explicit}" &&
    contains "${work}/out/helperanswer.1.1" "OPENAI_API_KEY=${fake_openai}"; then
    ok "poc explicit overrides: explicit and auto entries are both in the helper's answer to an execution request"
  else
    bad "poc explicit overrides: the merged overrides are missing from the helper's answer to an execution request"
  fi
  if [[ -f "${work}/out/helperotheranswers.1.1" ]] &&
    ! contains "${work}/out/helperotheranswers.1.1" "${fake_explicit}" &&
    ! contains "${work}/out/helperotheranswers.1.1" "${fake_openai}"; then
    ok "poc explicit overrides: neither entry is in the helper's answer to a cache or build event request"
  else
    bad "poc explicit overrides: an override is in the helper's answer to a cache or build event request"
  fi
else
  bad "poc explicit overrides: launcher exited non-zero"
fi

echo "buildbuddy-bazel-poc, base64 overrides stay out of argv:"
reset_out
if run_launcher BUILDBUDDY_BAZEL_COMMAND=e2e-live-rbe BUILDBUDDY_NO_CACHE_REPAIR=1 \
  MEERKAT_BUILDBUDDY_SECRET_ENV_OVERRIDES_BASE64="${fake_base64}" \
  scripts/buildbuddy-bazel-poc >"${work}/run.log" 2>&1; then
  check_client_env "poc base64 overrides" 1
  if [[ -f "${work}/out/helperanswer.1.1" ]] &&
    contains "${work}/out/helperanswer.1.1" "\"x-buildbuddy-platform.secret-env-overrides-base64\":[\"${fake_base64}\"]" &&
    contains "${work}/out/helperanswer.1.1" "OPENAI_API_KEY=${fake_openai}"; then
    ok "poc base64 overrides: the base64 and the auto entries are both in the helper's answer to an execution request"
  else
    bad "poc base64 overrides: the base64 overrides are missing from the helper's answer to an execution request"
  fi
  if [[ -f "${work}/out/helperotheranswers.1.1" ]] &&
    ! contains "${work}/out/helperotheranswers.1.1" "${fake_base64}" &&
    ! contains "${work}/out/helperotheranswers.1.1" "${fake_openai}"; then
    ok "poc base64 overrides: neither entry is in the helper's answer to a cache or build event request"
  else
    bad "poc base64 overrides: an override is in the helper's answer to a cache or build event request"
  fi
else
  bad "poc base64 overrides: launcher exited non-zero"
fi

echo "buildbuddy-bazel-poc, non-live lane (build):"
reset_out
if run_launcher BUILDBUDDY_BAZEL_COMMAND=build BUILDBUDDY_NO_CACHE_REPAIR=1 \
  scripts/buildbuddy-bazel-poc //crates/meerkat-core:meerkat_core >"${work}/run.log" 2>&1; then
  check_client_env "poc build" 1
  check_remote_headers "poc build" 1 0
else
  bad "poc build: launcher exited non-zero"
fi

echo "buildbuddy-bazel-poc, clean --expunge repair path:"
reset_out
: >"${work}/fail-once"
if run_launcher BUILDBUDDY_BAZEL_COMMAND=e2e-live-rbe \
  scripts/buildbuddy-bazel-poc >"${work}/run.log" 2>&1; then
  if [[ -f "${work}/out/env.3" ]] && grep -qx clean "${work}/out/argv.2"; then
    ok "repair: the launcher ran failed run, clean --expunge, retry"
    check_client_env "repair clean --expunge" 2
    check_client_env "repair retry" 3
    check_remote_headers "repair retry" 3 1
  else
    bad "repair: expected three client invocations with clean in the second"
  fi
else
  bad "repair: launcher exited non-zero"
fi
rm -f "${work}/fail-once"

echo "buildbuddy-bazel-poc, gcp-local refuses a live lane with provider keys:"
reset_out
if run_launcher MEERKAT_BAZEL_BACKEND=gcp-local BUILDBUDDY_BAZEL_COMMAND=e2e-live-rbe \
  BUILDBUDDY_NO_CACHE_REPAIR=1 scripts/buildbuddy-bazel-poc >"${work}/run.log" 2>&1; then
  bad "gcp-local: a live lane with provider keys ran"
elif ls "${work}/out" | pipe_has '^env\.'; then
  bad "gcp-local: the client was invoked before the refusal"
elif grep -q "refusing to forward them through the Bazel client environment" "${work}/run.log" \
  && ! contains "${work}/run.log" "${fake_openai}"; then
  ok "gcp-local: typed refusal naming the keys, without their values, and no client run"
else
  bad "gcp-local: refused without the expected error"
fi

echo "buildbuddy-bazel-poc, a provider value the header cannot carry is refused:"
reset_out
if run_launcher BUILDBUDDY_BAZEL_COMMAND=e2e-live-rbe BUILDBUDDY_NO_CACHE_REPAIR=1 \
  GOOGLE_APPLICATION_CREDENTIALS_JSON="{\"a\":1,\"b\":2}" \
  scripts/buildbuddy-bazel-poc >"${work}/run.log" 2>&1; then
  bad "unencodable: a value with a comma was forwarded"
elif ls "${work}/out" | pipe_has '^env\.'; then
  bad "unencodable: the client was invoked"
elif grep -q "GOOGLE_APPLICATION_CREDENTIALS_JSON contains characters the secret-env-overrides header cannot carry" "${work}/run.log"; then
  ok "unencodable: typed refusal before any client run"
else
  bad "unencodable: refused without the expected error"
fi

echo "buildbuddy-bazel-poc, an API key a header cannot carry is refused:"
reset_out
if run_launcher BUILDBUDDY_BAZEL_COMMAND=build BUILDBUDDY_NO_CACHE_REPAIR=1 \
  BUILDBUDDY_API_KEY="fake \"quoted\" ${nonce}" \
  scripts/buildbuddy-bazel-poc //crates/meerkat-core:meerkat_core >"${work}/run.log" 2>&1; then
  bad "unencodable API key: a value with a space and quotes was forwarded"
elif ls "${work}/out" | grep -q '^env\.'; then
  bad "unencodable API key: the client was invoked"
elif grep -q "the x-buildbuddy-api-key remote header value is empty or contains" "${work}/run.log" \
  && ! contains "${work}/run.log" "${nonce}"; then
  ok "unencodable API key: typed refusal naming the header, without its value, and no client run"
else
  bad "unencodable API key: refused without the expected error"
fi
if ls "${work}/tmp" | grep -q 'meerkat-buildbuddy-auth'; then
  bad "unencodable API key: the private directory was left behind"
else
  ok "unencodable API key: nothing private is left behind"
fi

# The helper's answer carries a value as a JSON string written without
# escapes, so a quote or a backslash alone is refused as well: neither value
# below holds whitespace.
for unencodable in "quote:fake\"quoted${nonce}" "backslash:fake\\back${nonce}"; do
  reset_out
  if run_launcher BUILDBUDDY_BAZEL_COMMAND=build BUILDBUDDY_NO_CACHE_REPAIR=1 \
    BUILDBUDDY_API_KEY="${unencodable#*:}" \
    scripts/buildbuddy-bazel-poc //crates/meerkat-core:meerkat_core >"${work}/run.log" 2>&1; then
    bad "unencodable API key: a value with a ${unencodable%%:*} was forwarded"
  elif compgen -G "${work}/out/env.*" >/dev/null; then
    bad "unencodable API key: the client was invoked for a value with a ${unencodable%%:*}"
  elif grep -q "the x-buildbuddy-api-key remote header value is empty or contains" "${work}/run.log" \
    && ! contains "${work}/run.log" "${nonce}"; then
    ok "unencodable API key: a value with a ${unencodable%%:*} and no whitespace is refused, without its value, and no client run"
  else
    bad "unencodable API key: a value with a ${unencodable%%:*} was refused without the expected error"
  fi
done

# A caller's `--` ends the options: a helper option after it would be read as
# a target, and Bazel would have no credentials for the run.
echo "buildbuddy-bazel-poc, the helper options stay before a caller's --:"
reset_out
if run_launcher BUILDBUDDY_BAZEL_COMMAND=build BUILDBUDDY_NO_CACHE_REPAIR=1 \
  scripts/buildbuddy-bazel-poc -- //crates/meerkat-core:meerkat_core >"${work}/run.log" 2>&1; then
  separator_at="$(grep -nxF -- "--" "${work}/out/argv.1" | head -n 1 | cut -d: -f1)"
  last_helper_option_at="$(grep -nE -- '^--credential_helper(=|_cache_duration=)' "${work}/out/argv.1" | tail -n 1 | cut -d: -f1)"
  helper_options="$(grep -cE -- '^--credential_helper(=|_cache_duration=)' "${work}/out/argv.1")"
  if [[ -z "${separator_at}" ]]; then
    bad "helper options before --: the caller's -- did not reach the client"
  elif [[ "${helper_options}" -ge 2 && "${last_helper_option_at}" -lt "${separator_at}" ]]; then
    ok "helper options before --: the helper and its cache duration are among the command's options, before the caller's --"
  else
    bad "helper options before --: a credential helper option is missing or follows the caller's -- (Bazel would read it as a target)"
  fi
else
  bad "helper options before --: launcher exited non-zero"
fi

echo "buildbuddy-bazel-poc, a client without the sidecar switch is refused:"
reset_out
if run_launcher BUILDBUDDY_BB="${shim_without_switch}" BUILDBUDDY_BAZEL_COMMAND=build BUILDBUDDY_NO_CACHE_REPAIR=1 \
  scripts/buildbuddy-bazel-poc //crates/meerkat-core:meerkat_core >"${work}/run.log" 2>&1; then
  bad "client without the switch: the run went ahead"
elif ls "${work}/out" | grep -q '^env\.'; then
  bad "client without the switch: the client was invoked"
elif grep -q "does not name BB_DISABLE_SIDECAR" "${work}/run.log"; then
  ok "client without the switch: typed refusal before any client run"
else
  bad "client without the switch: refused without the expected error"
fi
if ls "${work}/tmp" | grep -q 'meerkat-buildbuddy-auth'; then
  bad "client without the switch: the private directory was left behind"
else
  ok "client without the switch: nothing private is left behind"
fi

echo "buildbuddy-dev, live lane through the developer facade:"
reset_out
if run_launcher scripts/buildbuddy-dev e2e-live >"${work}/run.log" 2>&1; then
  check_client_env "buildbuddy-dev e2e-live" 1
  check_remote_headers "buildbuddy-dev e2e-live" 1 1
else
  bad "buildbuddy-dev e2e-live: launcher exited non-zero"
fi

# The Live gate (.github/workflows/live-gate.yml) shape: BUILDBUDDY_API_KEY is
# job env, the provider key is unset and passed only as an explicit
# secret-env override, and the turbo-s cohort runs through the facade.
echo "buildbuddy-dev, turbo-s with explicit overrides only (Live gate shape):"
reset_out
if run_launcher env -u OPENAI_API_KEY \
  MEERKAT_CLEAN_E2E_SCENARIO_TARGETS=1 \
  MEERKAT_BUILDBUDDY_SECRET_ENV_OVERRIDES="OPENAI_API_KEY=${fake_openai}" \
  scripts/buildbuddy-dev e2e-smoke-turbo-s //:e2e_smoke_turbo_s_s97 >"${work}/run.log" 2>&1; then
  check_client_env "live gate turbo-s" 1
  check_remote_headers "live gate turbo-s" 1 1
  if grep -qxF -- "//:e2e_smoke_turbo_s_s97" "${work}/out/argv.1"; then
    ok "live gate turbo-s: the caller's shard label reaches the client"
  else
    bad "live gate turbo-s: the caller's shard label is missing from argv"
  fi
  if grep -qxF -- "MEERKAT_CLEAN_E2E_SCENARIO_TARGETS=1" "${work}/out/env.1" \
    && grep -qxF -- "--test_env=MEERKAT_CLEAN_E2E_SCENARIO_TARGETS" "${work}/out/argv.1"; then
    ok "live gate turbo-s: MEERKAT_CLEAN_E2E_SCENARIO_TARGETS reaches the client for --test_env"
  else
    bad "live gate turbo-s: MEERKAT_CLEAN_E2E_SCENARIO_TARGETS did not reach the client"
  fi
else
  bad "live gate turbo-s: launcher exited non-zero"
fi

echo
# The Live gate builds the same cohort before starting its scenario budget.
# Compare actual client arguments, not just facade spellings: only the Bazel
# command, build-only launcher target, scenario freshness guard and ephemeral
# credential-helper paths may differ. Test-only .bazelrc options must also be
# present in the build phase (the run-under launcher is the current one).
echo "buildbuddy-dev, Live gate build/test action-configuration handoff:"
reset_out
cohort=()
for scenario in 97 98 99 100 101 102 103 104 105 106 107; do
  cohort+=("//:e2e_smoke_turbo_s_s${scenario}")
done
normalize_handoff() {
  sed -E '/^(build|test|--check_up_to_date|\/\/tools\/bazel:test_launcher)$/d; /^--credential_helper=/d' "$1"
}
if run_launcher env -u OPENAI_API_KEY \
  BUILDBUDDY_OUTPUT_BASE="$work/live-gate-bazel" MEERKAT_CLEAN_E2E_SCENARIO_TARGETS=1 \
  scripts/buildbuddy-dev e2e-smoke-turbo-s-build "${cohort[@]}" > "$work/build.log" 2>&1 \
  && run_launcher env -u OPENAI_API_KEY \
  BUILDBUDDY_OUTPUT_BASE="$work/live-gate-bazel" MEERKAT_CLEAN_E2E_SCENARIO_TARGETS=1 \
  MEERKAT_BUILDBUDDY_SECRET_ENV_OVERRIDES="OPENAI_API_KEY=${fake_openai}" \
  scripts/buildbuddy-dev e2e-smoke-turbo-s "${cohort[@]}" --check_up_to_date > "$work/test.log" 2>&1; then
  check_client_env "live gate prebuild" 1
  check_remote_headers "live gate prebuild" 1 0
  check_client_env "live gate scenarios" 2
  check_remote_headers "live gate scenarios" 2 1
  normalize_handoff "$work/out/argv.1" > "$work/build-options"
  normalize_handoff "$work/out/argv.2" > "$work/test-options"
  if cmp -s "$work/build-options" "$work/test-options" \
    && grep -qx build "$work/out/argv.1" && grep -qx test "$work/out/argv.2" \
    && grep -qxF -- --check_up_to_date "$work/out/argv.2" \
    && grep -qxF -- "--output_base=$work/live-gate-bazel" "$work/build-options" \
    && grep -qxF -- //tools/bazel:test_launcher "$work/out/argv.1" \
    && grep -qxF -- --run_under=//tools/bazel:test_launcher "$work/build-options" \
    && grep -qxF 'test --run_under=//tools/bazel:test_launcher' "$ROOT/.bazelrc"; then
    ok "live gate handoff: same cohort/configuration/output base, explicit run-under closure, build then guarded test"
  else
    bad "live gate handoff: build and scenario action inputs differ"
  fi
else
  bad "live gate handoff: launcher exited non-zero"
fi

echo "buildbuddy launcher env: ${pass} passed, ${fail} failed"
[[ "${fail}" -eq 0 ]]
