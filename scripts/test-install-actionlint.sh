#!/usr/bin/env bash
# Contract test for the workflow lint's tool chain, run as written against
# stand-in archives, a stub gh, curl and uname, and a stub actionlint. No
# network, no real actionlint, and nothing is installed on the host.
#
# scripts/install-actionlint.sh (only its four pinned sha256 values are
# swapped for the digests of the stand-in archives):
# - takes the pinned release archive for the machine (Linux or macOS, x86_64
#   or arm64) through the GitHub API with the job's token first, and from the
#   anonymous release URL when there is no token or that fails; the token is
#   unset before the unpacked binary runs;
# - unpacks only the binary, into <dir>/bin (a directory named for the
#   version under the user's cache directory by default), runs it once for
#   its version, and prints its path last;
# - refuses an archive whose sha256 does not match the pin: both digests are
#   named, nothing is unpacked or run, the other route is not tried, and an
#   earlier install stays as it was;
# - refuses a binary that reports another version or does not run;
# - fails when the download fails both ways, and on a machine with no pinned
#   build without downloading anything;
# - leaves no directory behind when it fails where there was none;
# - `--print-path` prints the binary's path and does nothing else.
#
# scripts/workflow-lint.sh (in a scratch repository, with a stub actionlint):
# - refuses with exit 2, and says the files were not checked, when there is no
#   binary, when the binary reports another version, when the configuration
#   file is missing, when the tree has no workflow file or a named file does
#   not exist, and when the linter itself does not lint;
# - takes ACTIONLINT first, then the binary in the installer's directory,
#   then PATH;
# - gives the linter the configuration file, switches its shellcheck and
#   pyflakes integrations off and its debug output on, and gives it each
#   workflow file of the tree, or each file it was given, on stdin under the
#   file's name, one file to a run;
# - removes the release tooling checkout prefix (`./.release-tooling/`) from
#   each `uses:` of what the linter reads, and changes nothing else, so that
#   the linter reads those steps against the tree's own actions;
# - takes what a step uses from the linter's debug output, not from the
#   file's lines: a local action the linter looked up and did not find is a
#   finding at the step (the linter skips such a step without a word), one
#   it answered from its cache too, and a step that takes the tooling
#   checkout in a form the lint did not rewrite is a finding of its own;
# - counts a local action as used when the linter read its metadata: one no
#   workflow uses is a finding, and a line of a script that names it is no
#   use;
# - exits 1 on findings, and prints none of the linter's debug output;
# - exits 1 when the configuration holds `paths` or `ignore`: the lint
#   ignores no finding;
# - exits 1 on a workflow whose top-level `on:` names `pull_request_target`
#   (GitHub starts no workflow for it in a public repository without an
#   Actions policy that allows it), however YAML writes the event there, in
#   the tree and in named files; the event's name anywhere else is no
#   finding; the one workflow the lint names as its known exception is a
#   note, and a finding once it no longer names the event;
# - exits 1 on what its own line readers do not read: an `on:` whose events
#   are not plain names or that is not in the file's first YAML document, a
#   configuration line that is not a plain key or item;
# - takes only the linter's exit 1 for findings.
#
# The wiring:
# - ci.yml's always-run Format + governance job installs the linter with the
#   job's own token and then runs `make workflow-lint`, neither step with a
#   condition or continue-on-error;
# - so does the `format` job of builder-check.yml, the check a pull request
#   needs: its gate job, `Builder check`, requires `format` to succeed, and
#   the job reads no secret, so a fork's pull request runs it too;
# - `make workflow-lint` runs the fixture test and then the lint, and
#   `make ci` and `make ci-smoke` depend on it;
# - no workflow or action fetches actionlint another way;
# - the lint's known exception names a workflow of the tree that the blocked
#   event still starts.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PYTHON="${PYTHON:-python3}"
TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/install-actionlint.XXXXXX")"
trap '[[ -n "${KEEP_TEST_ROOT:-}" ]] || rm -rf "$TEST_ROOT"' EXIT
INSTALLER="$REPO_ROOT/scripts/install-actionlint.sh"
LINT="$REPO_ROOT/scripts/workflow-lint.sh"

for script in "$INSTALLER" "$LINT"; do
  if [[ ! -f "$script" ]]; then
    echo "${script#"$REPO_ROOT"/} does not exist" >&2
    exit 1
  fi
done
version="$(sed -n 's/^ACTIONLINT_VERSION="\(.*\)"$/\1/p' "$INSTALLER")"
if [[ -z "$version" ]]; then
  echo "scripts/install-actionlint.sh no longer pins ACTIONLINT_VERSION on a line of its own" >&2
  exit 1
fi
PINS=(ACTIONLINT_SHA256_LINUX_AMD64 ACTIONLINT_SHA256_LINUX_ARM64 ACTIONLINT_SHA256_DARWIN_AMD64 ACTIONLINT_SHA256_DARWIN_ARM64)
for pin in "${PINS[@]}"; do
  if ! grep -Eq "^${pin}=\"[0-9a-f]{64}\"\$" "$INSTALLER"; then
    echo "scripts/install-actionlint.sh no longer pins ${pin} as a 64-digit sha256 on a line of its own" >&2
    exit 1
  fi
done
release_base="https://github.com/rhysd/actionlint/releases/download/v${version}"
asset_of() { echo "actionlint_${version}_$1.tar.gz"; }

# Stand-in release archives laid out like the real ones: the binary beside
# the license, the readme, docs/ and man/. The stand-in binary records each
# call and whether it saw a GH_TOKEN; asked for its version it prints
# <reported version> (or exits <version status>); asked to lint it records
# its arguments, prints STUB_ACTIONLINT_OUTPUT and exits STUB_ACTIONLINT_EXIT.
# When its last argument is `-` it also records what it read from stdin, and
# exits STUB_ACTIONLINT_STDIN_EXIT when that is set. Asked to lint, it prints
# to stderr what the real linter's debug output would hold: the directory it
# takes for the project (its working directory, or STUB_ACTIONLINT_PROJECT,
# or none when that is `-`), then, for the file it is given under
# `-stdin-filename NAME`, the text the scratch repository has in
# .stub-debug/NAME (%ROOT% in it stands for the repository's directory), and
# then STUB_ACTIONLINT_STDERR.
make_standin() {
  local label="$1" reported="$2" version_status="${3:-0}" path="$4"
  cat > "$path" <<EOF
#!/usr/bin/env bash
echo "$label \$* token=\${GH_TOKEN:+set}" >> "\$ACTIONLINT_TEST_RAN"
if [[ "\${1:-}" == "-version" ]]; then
  if [[ "$version_status" != 0 ]]; then exit "$version_status"; fi
  echo "$reported"
  echo "installed by downloading from release page"
  exit 0
fi
status="\${STUB_ACTIONLINT_EXIT:-0}"
name=""
last=""
for argument in "\$@"; do
  if [[ "\$last" == "-stdin-filename" ]]; then name="\$argument"; fi
  last="\$argument"
done
if [[ "\$last" == "-" ]]; then
  cat >> "\$ACTIONLINT_TEST_RAN.stdin"
  status="\${STUB_ACTIONLINT_STDIN_EXIT:-\$status}"
fi
project="\${STUB_ACTIONLINT_PROJECT:-\$PWD}"
if [[ "\$project" != "-" ]]; then echo "verbose: Using project at \$project" >&2; fi
if [[ -n "\$name" && -f ".stub-debug/\$name" ]]; then
  sed "s#%ROOT%#\$PWD#g" ".stub-debug/\$name" >&2
fi
if [[ -n "\${STUB_ACTIONLINT_STDERR:-}" ]]; then echo "\$STUB_ACTIONLINT_STDERR" >&2; fi
if [[ -n "\${STUB_ACTIONLINT_OUTPUT:-}" ]]; then echo "\$STUB_ACTIONLINT_OUTPUT"; fi
exit "\$status"
EOF
  chmod +x "$path"
}
make_archive() {
  local label="$1" reported="$2" version_status="${3:-0}" src="$TEST_ROOT/src-$1"
  mkdir -p "$src/docs" "$src/man"
  make_standin "$label" "$reported" "$version_status" "$src/actionlint"
  echo "stand-in" > "$src/LICENSE.txt"
  echo "stand-in" > "$src/README.md"
  echo "stand-in" > "$src/docs/usage.md"
  echo "stand-in" > "$src/man/actionlint.1"
  tar -czf "$TEST_ROOT/$label.tar.gz" -C "$src" LICENSE.txt README.md docs man actionlint
}
digest_of() { sha256sum "$TEST_ROOT/$1.tar.gz" | cut -d' ' -f1; }
make_archive linux-amd64 "$version"
make_archive linux-arm64 "$version"
make_archive darwin-amd64 "$version"
make_archive darwin-arm64 "$version"
make_archive tampered "$version"
make_archive other-version "0.0.1"
make_archive broken "$version" 3
amd64_pin="$(digest_of linux-amd64)"
tampered_sha="$(digest_of tampered)"

# The installer as written, beside the helper it calls, with only its four
# pins swapped: for the stand-ins' digests, or with another archive's digest
# as the Linux x86_64 pin.
make_scripts() {
  local dir="$TEST_ROOT/scripts-$1" linux_amd64="$2"
  mkdir -p "$dir"
  cp "$REPO_ROOT/scripts/ci-release-asset-download" "$dir/ci-release-asset-download"
  sed -e "s/^ACTIONLINT_SHA256_LINUX_AMD64=.*/ACTIONLINT_SHA256_LINUX_AMD64=\"${linux_amd64}\"/" \
    -e "s/^ACTIONLINT_SHA256_LINUX_ARM64=.*/ACTIONLINT_SHA256_LINUX_ARM64=\"$(digest_of linux-arm64)\"/" \
    -e "s/^ACTIONLINT_SHA256_DARWIN_AMD64=.*/ACTIONLINT_SHA256_DARWIN_AMD64=\"$(digest_of darwin-amd64)\"/" \
    -e "s/^ACTIONLINT_SHA256_DARWIN_ARM64=.*/ACTIONLINT_SHA256_DARWIN_ARM64=\"$(digest_of darwin-arm64)\"/" \
    "$INSTALLER" > "$dir/install-actionlint.sh"
  local changed_lines
  changed_lines="$(diff "$INSTALLER" "$dir/install-actionlint.sh" | grep -c '^>' || true)"
  if [[ "$changed_lines" != 4 ]]; then
    echo "the test copy of scripts/install-actionlint.sh differs in ${changed_lines} lines, not in its four pins" >&2
    exit 1
  fi
}
make_scripts standin "$amd64_pin"
make_scripts other-version "$(digest_of other-version)"
make_scripts broken "$(digest_of broken)"

# The tools the scripts need, and no actionlint: the host's own must not be
# found. A second set has shasum in place of sha256sum, as macOS does.
TOOLS="$TEST_ROOT/tools"
TOOLS_SHASUM="$TEST_ROOT/tools-shasum"
mkdir -p "$TOOLS" "$TOOLS_SHASUM"
for tool in bash env cat cut dirname mkdir rm rmdir sha256sum tar gzip mv cp chmod grep sed find sort tail; do
  ln -s "$(command -v "$tool")" "$TOOLS/$tool"
  if [[ "$tool" != sha256sum ]]; then ln -s "$(command -v "$tool")" "$TOOLS_SHASUM/$tool"; fi
done
REAL_SHASUM="$(command -v shasum)"
cat > "$TOOLS_SHASUM/shasum" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >> "\$STUB_LOG_DIR/shasum.log"
exec "$REAL_SHASUM" "\$@"
EOF
chmod +x "$TOOLS_SHASUM/shasum"

# Stand-ins. Each records how it was called. gh and curl serve
# STUB_<TOOL>_SERVE to their output path or fail the way an unreachable host
# does; sleep returns at once.
STUB_BIN="$TEST_ROOT/stub-bin"
mkdir -p "$STUB_BIN"
cat > "$STUB_BIN/uname" <<'EOF'
#!/usr/bin/env bash
case "$1" in
  -s) echo "${STUB_UNAME_S:-Linux}" ;;
  -m) echo "${STUB_UNAME_M:-x86_64}" ;;
esac
EOF
cat > "$STUB_BIN/sleep" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
cat > "$STUB_BIN/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s token=%s\n' "$*" "${GH_TOKEN:+set}" >> "$STUB_LOG_DIR/gh.log"
out=""
args=("$@")
for ((i = 0; i < ${#args[@]}; i++)); do
  if [[ "${args[i]}" == "--output" ]]; then out="${args[i + 1]}"; fi
done
case "${STUB_GH_MODE:-fail}" in
  serve) cp "$STUB_GH_SERVE" "$out" ;;
  *)
    echo "HTTP 504: Gateway Timeout (https://api.github.com/repos/rhysd/actionlint/releases/tags/${args[2]})" >&2
    exit 1
    ;;
esac
EOF
cat > "$STUB_BIN/curl" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
out=""
args=("$@")
for ((i = 0; i < ${#args[@]}; i++)); do
  if [[ "${args[i]}" == "-o" ]]; then out="${args[i + 1]}"; fi
done
printf '%s token=%s\n' "${args[${#args[@]} - 1]}" "${GH_TOKEN:+set}" >> "$STUB_LOG_DIR/curl.log"
case "${STUB_CURL_MODE:-fail}" in
  serve) cp "$STUB_CURL_SERVE" "$out" ;;
  *)
    echo "curl: (6) Could not resolve host: github.com" >&2
    exit 6
    ;;
esac
EOF
chmod +x "$STUB_BIN"/*

failures=0
case_dir=""
install_dir=""
bin=""

# run_install <label> [VAR=value...] [-- <installer argument>...]
# runs the installer the way a workflow step runs it: the step's env plus a
# home directory of the case's own. SCRIPTS names the copy (default: the
# stand-in pins), CASE_TOOLS the tool set. Without --dir the directory is the
# default one under that home.
SCRIPTS=standin
CASE_TOOLS="$TOOLS"
run_install() {
  local label="$1"
  shift
  case_dir="$TEST_ROOT/case-$label"
  mkdir -p "$case_dir/home"
  local assignments=() arguments=()
  while [[ $# -gt 0 && "$1" != "--" ]]; do
    assignments+=("$1")
    shift
  done
  if [[ $# -gt 0 ]]; then
    shift
    arguments=("$@")
  fi
  install_dir="$case_dir/home/.cache/meerkat/actionlint/${version}"
  local index
  for ((index = 0; index < ${#arguments[@]}; index++)); do
    if [[ "${arguments[index]}" == "--dir" ]]; then install_dir="${arguments[index + 1]}"; fi
  done
  for assignment in "${assignments[@]}"; do
    if [[ "$assignment" == XDG_CACHE_HOME=* ]]; then
      install_dir="${assignment#XDG_CACHE_HOME=}/meerkat/actionlint/${version}"
    fi
  done
  bin="$install_dir/bin/actionlint"
  local rc=0
  env -i PATH="$STUB_BIN:$CASE_TOOLS" HOME="$case_dir/home" \
    STUB_LOG_DIR="$case_dir" ACTIONLINT_TEST_RAN="$case_dir/ran" "${assignments[@]}" \
    bash --noprofile --norc "$TEST_ROOT/scripts-$SCRIPTS/install-actionlint.sh" "${arguments[@]}" \
    > "$case_dir/stdout" 2> "$case_dir/stderr" || rc=$?
  echo "$rc" > "$case_dir/rc"
}

check() {
  local label="$1"
  shift
  if "$@"; then
    printf 'PASS %s\n' "$label"
  else
    printf 'FAIL %s\n' "$label" >&2
    failures=$((failures + 1))
    printf '  exit %s; stdout tail:\n' "$(cat "$case_dir/rc")" >&2
    tail -n 5 "$case_dir/stdout" | sed 's/^/    /' >&2
    printf '  stderr tail:\n' >&2
    tail -n 5 "$case_dir/stderr" | sed 's/^/    /' >&2
  fi
}

exit_is() { [[ "$(cat "$case_dir/rc")" == "$1" ]]; }
has_line() { grep -Fxq -- "$2" "$case_dir/$1"; }
last_line_is() { [[ "$(tail -n 1 "$case_dir/$1")" == "$2" ]]; }
is_empty() { [[ ! -s "$case_dir/$1" ]]; }
not_called() { [[ ! -e "$case_dir/$1.log" ]]; }
log_is() { [[ "$(cat "$case_dir/$1.log" 2> /dev/null)" == "$2" ]]; }
ran_is() { [[ "$(cat "$case_dir/ran" 2> /dev/null)" == "$1" ]]; }
never_ran() { [[ ! -e "$case_dir/ran" ]]; }
no_binary() { [[ ! -e "$bin" ]]; }
only_the_binary() { [[ "$(cd "$install_dir" && find . -type f | LC_ALL=C sort)" == "./bin/actionlint" ]]; }
no_staging() { [[ ! -e "$install_dir/staging" ]]; }
nothing_created() { [[ ! -e "$install_dir" ]]; }
asked_gh_for() {
  log_is gh "release download v${version} --repo rhysd/actionlint --pattern $1 --output $install_dir/staging/$1 --clobber token=set"
}
asked_gh_three_times() { [[ "$(grep -c . "$case_dir/gh.log")" == 3 ]]; }
asked_curl_for() { log_is curl "${release_base}/$1 token="; }
errors_with() { has_line stderr "::error::install-actionlint: $1"; }
installed() {
  local label="$1" route="$2" standin="$3" platform="$4" pin="$5"
  check "$label: the install succeeds" exit_is 0
  check "$label: the binary is installed and executable" test -x "$bin"
  check "$label: the verified binary ran once, for its version, without the token" ran_is "$standin -version token="
  check "$label: it names the release, the digest and the route" has_line stdout \
    "install-actionlint: actionlint ${version} (${platform}, sha256 ${pin}, release ${route}) installed"
  check "$label: the last line is the binary's path" last_line_is stdout "$bin"
  check "$label: only the binary is unpacked, and no archive is left" only_the_binary
}
no_install_reported() { ! grep -Eq '^install-actionlint: .* installed$' "$case_dir/stdout" && ! grep -Fxq -- "$bin" "$case_dir/stdout"; }
# The home directory of a case holds nothing before its run: a failed
# install into the default directory must leave it that way.
home_is_empty() { [[ -z "$(find "$case_dir/home" -mindepth 1 -print -quit)" ]]; }
not_installed() {
  local label="$1"
  check "$label: no binary is installed" no_binary
  check "$label: no archive or unpacked file is left" no_staging
  check "$label: no directory is left where there was none" home_is_empty
  check "$label: no install and no path is reported" no_install_reported
}

amd64_asset="$(asset_of linux_amd64)"

run_install api GH_TOKEN=job-token STUB_GH_MODE=serve STUB_GH_SERVE="$TEST_ROOT/linux-amd64.tar.gz"
check "api: the archive comes through the API with the job token" asked_gh_for "$amd64_asset"
check "api: the anonymous URL is not tried" not_called curl
installed api api linux-amd64 linux_amd64 "$amd64_pin"

run_install api-fails GH_TOKEN=job-token STUB_CURL_MODE=serve STUB_CURL_SERVE="$TEST_ROOT/linux-amd64.tar.gz"
check "api-fails: the API was tried three times first" asked_gh_three_times
check "api-fails: then the anonymous release URL, without the token" asked_curl_for "$amd64_asset"
installed api-fails url linux-amd64 linux_amd64 "$amd64_pin"

run_install no-token STUB_CURL_MODE=serve STUB_CURL_SERVE="$TEST_ROOT/linux-amd64.tar.gz" \
  -- --dir "$TEST_ROOT/case-no-token/custom dir"
check "no-token: the API is not asked without a token" not_called gh
check "no-token: the anonymous release URL is" asked_curl_for "$amd64_asset"
check "no-token: nothing lands in the default directory" test ! -e "$TEST_ROOT/case-no-token/home/.cache"
installed no-token url linux-amd64 linux_amd64 "$amd64_pin"

run_install xdg XDG_CACHE_HOME="$TEST_ROOT/case-xdg/xdg cache" STUB_CURL_MODE=serve STUB_CURL_SERVE="$TEST_ROOT/linux-amd64.tar.gz"
check "xdg: the default directory is under XDG_CACHE_HOME" test -x "$TEST_ROOT/case-xdg/xdg cache/meerkat/actionlint/${version}/bin/actionlint"
installed xdg url linux-amd64 linux_amd64 "$amd64_pin"

run_install linux-arm64 STUB_UNAME_M=aarch64 STUB_CURL_MODE=serve STUB_CURL_SERVE="$TEST_ROOT/linux-arm64.tar.gz"
check "linux-arm64: the Linux arm64 archive is the one asked for" asked_curl_for "$(asset_of linux_arm64)"
installed linux-arm64 url linux-arm64 linux_arm64 "$(digest_of linux-arm64)"

CASE_TOOLS="$TOOLS_SHASUM"
run_install darwin-arm64 STUB_UNAME_S=Darwin STUB_UNAME_M=arm64 STUB_CURL_MODE=serve STUB_CURL_SERVE="$TEST_ROOT/darwin-arm64.tar.gz"
check "darwin-arm64: the macOS arm64 archive is the one asked for" asked_curl_for "$(asset_of darwin_arm64)"
check "darwin-arm64: without sha256sum the digest comes from shasum -a 256" \
  log_is shasum "-a 256 $install_dir/staging/$(asset_of darwin_arm64)"
installed darwin-arm64 url darwin-arm64 darwin_arm64 "$(digest_of darwin-arm64)"
CASE_TOOLS="$TOOLS"

run_install darwin-amd64 STUB_UNAME_S=Darwin STUB_CURL_MODE=serve STUB_CURL_SERVE="$TEST_ROOT/darwin-amd64.tar.gz"
check "darwin-amd64: the macOS x86_64 archive is the one asked for" asked_curl_for "$(asset_of darwin_amd64)"
installed darwin-amd64 url darwin-amd64 darwin_amd64 "$(digest_of darwin-amd64)"

run_install download-fails GH_TOKEN=job-token
check "download-fails: the install fails" exit_is 1
check "download-fails: the API was tried first" asked_gh_three_times
check "download-fails: then the anonymous release URL" asked_curl_for "$amd64_asset"
check "download-fails: the error names the cause" errors_with \
  "actionlint ${version} was not downloaded (curl exit 6 for ${release_base}/${amd64_asset}); nothing was installed"
check "download-fails: no binary ran" never_ran
not_installed download-fails

mismatch_error="sha256 mismatch for ${amd64_asset} (%s): pinned ${amd64_pin}, downloaded ${tampered_sha}; the archive was deleted and not unpacked"
run_install mismatch STUB_CURL_MODE=serve STUB_CURL_SERVE="$TEST_ROOT/tampered.tar.gz"
check "mismatch: the install fails" exit_is 1
# shellcheck disable=SC2059  # the format is the message above
check "mismatch: the error names both digests" errors_with "$(printf "$mismatch_error" url)"
check "mismatch: the archive's binary never ran" never_ran
not_installed mismatch

run_install mismatch-api GH_TOKEN=job-token STUB_GH_MODE=serve STUB_GH_SERVE="$TEST_ROOT/tampered.tar.gz" \
  STUB_CURL_MODE=serve STUB_CURL_SERVE="$TEST_ROOT/linux-amd64.tar.gz"
check "mismatch-api: the install fails" exit_is 1
# shellcheck disable=SC2059  # the format is the message above
check "mismatch-api: the error names both digests" errors_with "$(printf "$mismatch_error" api)"
check "mismatch-api: the anonymous URL is not tried after a mismatch" not_called curl
check "mismatch-api: the archive's binary never ran" never_ran
not_installed mismatch-api

# An earlier install: a failed install leaves it as it was, a good one
# replaces it.
seed_earlier_install() {
  mkdir -p "$TEST_ROOT/case-$1/home/.cache/meerkat/actionlint/${version}/bin"
  echo "an earlier install" > "$TEST_ROOT/case-$1/home/.cache/meerkat/actionlint/${version}/bin/actionlint"
}
seed_earlier_install keeps-earlier
run_install keeps-earlier STUB_CURL_MODE=serve STUB_CURL_SERVE="$TEST_ROOT/tampered.tar.gz"
check "keeps-earlier: the install fails" exit_is 1
check "keeps-earlier: the earlier install is untouched" test "$(cat "$bin")" = "an earlier install"
check "keeps-earlier: no archive or unpacked file is left" no_staging

seed_earlier_install replaces-earlier
run_install replaces-earlier STUB_CURL_MODE=serve STUB_CURL_SERVE="$TEST_ROOT/linux-amd64.tar.gz"
installed replaces-earlier url linux-amd64 linux_amd64 "$amd64_pin"

SCRIPTS=other-version
run_install other-version STUB_CURL_MODE=serve STUB_CURL_SERVE="$TEST_ROOT/other-version.tar.gz"
check "other-version: the install fails" exit_is 1
check "other-version: the error names both versions" errors_with \
  "the binary in ${amd64_asset} reports version 0.0.1, not ${version}; it was not installed"
not_installed other-version

SCRIPTS=broken
run_install broken STUB_CURL_MODE=serve STUB_CURL_SERVE="$TEST_ROOT/broken.tar.gz"
check "broken: the install fails" exit_is 1
check "broken: the error says the binary did not run" errors_with \
  "the binary in ${amd64_asset} did not run (\`actionlint -version\` failed); it was not installed"
not_installed broken
SCRIPTS=standin

run_install unknown-arch GH_TOKEN=job-token STUB_UNAME_M=riscv64 STUB_CURL_MODE=serve STUB_CURL_SERVE="$TEST_ROOT/linux-amd64.tar.gz"
check "unknown-arch: the install fails" exit_is 1
check "unknown-arch: the error names the machine and the pinned builds" errors_with \
  "no pinned actionlint ${version} build for Linux/riscv64 (pinned: Linux and macOS, x86_64 and arm64)"
check "unknown-arch: the API is not asked" not_called gh
check "unknown-arch: the release URL is not asked" not_called curl
check "unknown-arch: no binary ran" never_ran
check "unknown-arch: nothing is created" nothing_created

run_install unknown-os STUB_UNAME_S=FreeBSD STUB_UNAME_M=amd64
check "unknown-os: the install fails" exit_is 1
check "unknown-os: the error names the machine" errors_with \
  "no pinned actionlint ${version} build for FreeBSD/amd64 (pinned: Linux and macOS, x86_64 and arm64)"
check "unknown-os: the release URL is not asked" not_called curl

run_install print-path GH_TOKEN=job-token -- --print-path
check "print-path: it succeeds" exit_is 0
check "print-path: it prints the default path and nothing else" test "$(cat "$case_dir/stdout")" = "$bin"
check "print-path: nothing is fetched through the API" not_called gh
check "print-path: nothing is fetched from the release URL" not_called curl
check "print-path: nothing is created" nothing_created

run_install print-path-dir -- --print-path --dir "$TEST_ROOT/case-print-path-dir/elsewhere"
check "print-path-dir: it prints the path under the named directory" \
  test "$(cat "$case_dir/stdout")" = "$TEST_ROOT/case-print-path-dir/elsewhere/bin/actionlint"
check "print-path-dir: nothing is created" nothing_created

run_install no-home HOME= -- --print-path
check "no-home: without HOME and XDG_CACHE_HOME it fails" exit_is 2
check "no-home: and asks for --dir" has_line stderr \
  "install-actionlint: neither XDG_CACHE_HOME nor HOME is set; name the directory with --dir"

run_install bad-argument -- --no-such-option
check "bad-argument: an unknown argument fails" exit_is 2
check "bad-argument: and is named" has_line stderr "install-actionlint: unknown argument: --no-such-option"
check "bad-argument: nothing is fetched" not_called curl

# --- scripts/workflow-lint.sh, as written, in a scratch repository --------

# make_repo <label>: the two scripts beside a configuration file, one
# workflow and the one local action it uses, and what the linter's debug
# output says of that workflow: it read the action's metadata at the step.
make_repo() {
  local repo="$TEST_ROOT/repo-$1"
  mkdir -p "$repo/scripts" "$repo/.github/workflows" "$repo/.github/actions/used-more" "$repo/.stub-debug/.github/workflows"
  cp "$LINT" "$repo/scripts/workflow-lint.sh"
  cp "$INSTALLER" "$repo/scripts/install-actionlint.sh"
  printf 'config-variables: []\n' > "$repo/.github/actionlint.yaml"
  cat > "$repo/.github/workflows/build.yml" <<'EOF'
name: Build
on: push
jobs:
  build:
    runs-on: ubuntu-24.04
    steps:
      - name: Use the local action
        uses: ./.github/actions/used-more # the one use site
EOF
  cat > "$repo/.stub-debug/.github/workflows/build.yml" <<'EOF'
[Visitor] VisitWorkflowPre took 0ms
[LocalActionsCache] New metadata parsed from action %ROOT%/.github/actions/used-more: &{%ROOT%/.github/actions/used-more action.yml Used A local action a workflow uses. map[] map[] false false {composite      [map[run:true shell:bash]]     [] map[]} { }}
[action] Checking metadata of {composite      [map[run:true shell:bash]]     [] map[]} action "Used" at "./.github/actions/used-more"
[Visitor] VisitStep at line:7,col:9 took 0ms
[Linter] action found 0 errors
EOF
  cat > "$repo/.github/actions/used-more/action.yml" <<'EOF'
name: Used
description: A local action a workflow uses.
runs:
  using: composite
  steps:
    - shell: bash
      run: "true"
EOF
}

STANDINS="$TEST_ROOT/standins"
mkdir -p "$STANDINS/pinned" "$STANDINS/other"
make_standin pinned "$version" 0 "$STANDINS/pinned/actionlint"
make_standin other "9.9.9" 0 "$STANDINS/other/actionlint"
# Every file goes to the linter on stdin, under its own name, with the debug
# output on.
OPTIONS="-debug -no-color -shellcheck= -pyflakes= -config-file .github/actionlint.yaml"
on_stdin() { echo "pinned ${OPTIONS} -stdin-filename $1 - token="; }
# The one workflow of the scratch repository.
BUILD="$(on_stdin .github/workflows/build.yml)"
verdict="workflow-lint: the findings above fail the check (actionlint ${version}); the lint ignores none, so each is settled in the file it names"

# run_lint <label> <repository label> <extra PATH entry or -> [VAR=value...] [-- <lint argument>...]
# runs the lint from a directory outside the repository, with a home
# directory of the case's own.
run_lint() {
  local label="$1" repo="$TEST_ROOT/repo-$2" extra_path="$3"
  shift 3
  case_dir="$TEST_ROOT/case-$label"
  mkdir -p "$case_dir/home"
  local assignments=() arguments=()
  while [[ $# -gt 0 && "$1" != "--" ]]; do
    assignments+=("$1")
    shift
  done
  if [[ $# -gt 0 ]]; then
    shift
    arguments=("$@")
  fi
  local path="$TOOLS"
  if [[ "$extra_path" != - ]]; then path="$extra_path:$path"; fi
  local rc=0
  (
    cd "$case_dir"
    env -i PATH="$path" HOME="$case_dir/home" ACTIONLINT_TEST_RAN="$case_dir/ran" "${assignments[@]}" \
      bash --noprofile --norc "$repo/scripts/workflow-lint.sh" "${arguments[@]}" \
      > "$case_dir/stdout" 2> "$case_dir/stderr"
  ) || rc=$?
  echo "$rc" > "$case_dir/rc"
}
not_checked() { has_line stderr "workflow-lint: the workflow files were NOT checked"; }
default_bin_of() { echo "$TEST_ROOT/case-$1/home/.cache/meerkat/actionlint/${version}/bin/actionlint"; }
hint="scripts/install-actionlint.sh installs the pinned release; ACTIONLINT names another binary of that version"

make_repo plain
run_lint lint-no-binary plain -
check "lint-no-binary: the lint refuses with exit 2" exit_is 2
check "lint-no-binary: it says where it looked and how to install" has_line stderr \
  "workflow-lint: actionlint ${version} is not installed (not at $(default_bin_of lint-no-binary), not on PATH). ${hint}"
check "lint-no-binary: it says nothing was checked" not_checked
check "lint-no-binary: it prints no verdict" is_empty stdout

run_lint lint-other-version plain "$STANDINS/other"
check "lint-other-version: the lint refuses with exit 2" exit_is 2
check "lint-other-version: it names both versions" has_line stderr \
  "workflow-lint: $STANDINS/other/actionlint is actionlint 9.9.9, not the pinned ${version}. ${hint}"
check "lint-other-version: it says nothing was checked" not_checked
check "lint-other-version: the binary was asked for its version only" ran_is "other -version token="

run_lint lint-path plain "$STANDINS/pinned"
check "lint-path: with the pinned binary on PATH the lint passes" exit_is 0
check "lint-path: the linter gets the configuration file, with shellcheck and pyflakes off and its debug output on, and the tree's workflow file on stdin under its name" \
  ran_is "pinned -version token=
${BUILD}"
check "lint-path: what it reads there is the file" diff "$TEST_ROOT/repo-plain/.github/workflows/build.yml" "$case_dir/ran.stdin"
check "lint-path: the verdict counts the workflows and the local actions" has_line stdout \
  "workflow-lint: 1 workflow files and the 1 local actions they use pass actionlint ${version}"
check "lint-path: the linter's debug output is not printed" test "$(cat "$case_dir/stdout" "$case_dir/stderr" | grep -c -E '^(\[[A-Za-z]+\]|verbose:) ')" = 0

mkdir -p "$(dirname "$(default_bin_of lint-default-dir)")"
cp "$STANDINS/pinned/actionlint" "$(default_bin_of lint-default-dir)"
run_lint lint-default-dir plain "$STANDINS/other"
check "lint-default-dir: the installer's directory is taken before PATH" exit_is 0
check "lint-default-dir: the binary on PATH never ran" ran_is "pinned -version token=
${BUILD}"

mkdir -p "$(dirname "$(default_bin_of lint-env-first)")"
cp "$STANDINS/other/actionlint" "$(default_bin_of lint-env-first)"
run_lint lint-env-first plain "$STANDINS/other" ACTIONLINT="$STANDINS/pinned/actionlint"
check "lint-env-first: ACTIONLINT is taken before the installer's directory and PATH" exit_is 0
check "lint-env-first: no other binary ran" ran_is "pinned -version token=
${BUILD}"

run_lint lint-env-missing plain "$STANDINS/pinned" ACTIONLINT="$TEST_ROOT/no-such-binary"
check "lint-env-missing: an ACTIONLINT that is no executable is refused" exit_is 2
check "lint-env-missing: and named" has_line stderr "workflow-lint: ACTIONLINT=$TEST_ROOT/no-such-binary is not an executable"
check "lint-env-missing: the binary on PATH is not used instead" never_ran

# The lint reads a workflow file with mapfile, which Bash has had since 4.0
# (macOS ships 3.2 as /bin/bash). A bash without it checks nothing and says
# so: here one with the builtin switched off, by a file bash reads before
# the script.
printf 'enable -n mapfile\n' > "$TEST_ROOT/no-mapfile.bash"
run_lint lint-no-mapfile plain "$STANDINS/pinned" BASH_ENV="$TEST_ROOT/no-mapfile.bash"
check "lint-no-mapfile: a bash without mapfile is refused with exit 2" exit_is 2
check "lint-no-mapfile: it says what is missing and what the lint needs" \
  grep -q -E '^workflow-lint: this bash, .+, has no mapfile: the lint needs Bash 4 or newer$' "$case_dir/stderr"
check "lint-no-mapfile: it says nothing was checked" not_checked
check "lint-no-mapfile: no binary ran" never_ran

# No cache directory to look in (neither XDG_CACHE_HOME nor HOME): the
# binary on PATH is still taken, and without one the refusal says so.
run_lint lint-no-home plain "$STANDINS/pinned" HOME=
check "lint-no-home: without a cache directory the binary on PATH is taken" exit_is 0
check "lint-no-home: it linted" ran_is "pinned -version token=
${BUILD}"

run_lint lint-no-home-no-binary plain - HOME=
check "lint-no-home-no-binary: without a cache directory and a binary the lint refuses" exit_is 2
check "lint-no-home-no-binary: it says where it looked" has_line stderr \
  "workflow-lint: actionlint ${version} is not installed (not at the installer's directory, not on PATH). ${hint}"
check "lint-no-home-no-binary: it says nothing was checked" not_checked

# Named files: each goes to the linter the same way, and a finding in one
# does not stop the next. A name that is no file is a refusal, not a file
# the lint passes over.
for name in one.yml "two files.yml"; do
  printf 'name: Named\non: push\njobs: {}\n' > "$TEST_ROOT/repo-plain/$name"
done
run_lint lint-files plain "$STANDINS/pinned" STUB_ACTIONLINT_EXIT=1 -- one.yml "two files.yml"
check "lint-files: findings in named files are exit 1" exit_is 1
check "lint-files: the files follow the same options, one after the other" ran_is "pinned -version token=
$(on_stdin one.yml)
$(on_stdin "two files.yml")"
check "lint-files: no verdict for the tree is printed" is_empty stdout

run_lint lint-file-missing plain "$STANDINS/pinned" -- one.yml no-such.yml
check "lint-file-missing: a named file that does not exist is exit 2" exit_is 2
check "lint-file-missing: it is named" has_line stderr "workflow-lint: no-such.yml is not a file"
check "lint-file-missing: it says nothing was checked" not_checked
check "lint-file-missing: the linter was not asked to lint" ran_is "pinned -version token="

run_lint lint-findings plain "$STANDINS/pinned" STUB_ACTIONLINT_EXIT=1 \
  STUB_ACTIONLINT_OUTPUT=".github/workflows/build.yml:1:1: a finding [syntax-check]"
check "lint-findings: findings in the tree are exit 1" exit_is 1
check "lint-findings: the finding is printed" has_line stdout ".github/workflows/build.yml:1:1: a finding [syntax-check]"
check "lint-findings: the verdict says the check failed" has_line stderr \
  "${verdict}"

run_lint lint-did-not-lint plain "$STANDINS/pinned" STUB_ACTIONLINT_EXIT=3 \
  STUB_ACTIONLINT_STDERR="actionlint: could not read the file"
check "lint-did-not-lint: a linter that fails to lint is exit 2, not a finding" exit_is 2
check "lint-did-not-lint: the exit status is named" has_line stderr \
  "workflow-lint: $STANDINS/pinned/actionlint exited 3: it did not lint (a file or the configuration could not be read, or an option is unknown to it)"
check "lint-did-not-lint: what the linter said is shown, without its debug output" has_line stderr "  actionlint: could not read the file"
check "lint-did-not-lint: and only that" test "$(grep -c -E '^  ' "$case_dir/stderr")" = 1
check "lint-did-not-lint: it says nothing was checked" not_checked

# The linter reads a file's local actions from the directory it takes for the
# project: the nearest one above the file with a .git beside
# .github/workflows. When that is another tree than this one, or none, the
# actions it read (or did not look up at all) are not this tree's, so the
# lint refuses.
run_lint lint-other-project plain "$STANDINS/pinned" STUB_ACTIONLINT_PROJECT=/somewhere/else
check "lint-other-project: a linter that reads another tree is exit 2" exit_is 2
check "lint-other-project: both trees are named" has_line stderr \
  "workflow-lint: the linter read .github/workflows/build.yml as a file of /somewhere/else, not of this tree ($TEST_ROOT/repo-plain): the local actions it reads are that tree's"
check "lint-other-project: it says nothing was checked" not_checked

run_lint lint-no-project plain "$STANDINS/pinned" STUB_ACTIONLINT_PROJECT=-
check "lint-no-project: a linter that finds no project is exit 2" exit_is 2
check "lint-no-project: it says so" has_line stderr \
  "workflow-lint: the linter found no project for .github/workflows/build.yml (it takes the nearest directory above the file with a .git beside .github/workflows), so it read no local action"
check "lint-no-project: it says nothing was checked" not_checked

make_repo no-config
rm "$TEST_ROOT/repo-no-config/.github/actionlint.yaml"
run_lint lint-no-config no-config "$STANDINS/pinned"
check "lint-no-config: without the configuration file the lint refuses" exit_is 2
check "lint-no-config: the file is named" has_line stderr "workflow-lint: .github/actionlint.yaml is missing"
check "lint-no-config: the linter was not asked to lint" ran_is "pinned -version token="

# A tree with no workflow file has nothing the lint could pass.
make_repo no-workflows
rm "$TEST_ROOT/repo-no-workflows/.github/workflows/build.yml"
run_lint lint-no-workflows no-workflows "$STANDINS/pinned"
check "lint-no-workflows: a tree with no workflow file is exit 2" exit_is 2
check "lint-no-workflows: it says so" has_line stderr "workflow-lint: no workflow file under .github/workflows"
check "lint-no-workflows: it says nothing was checked" not_checked

# A local action no workflow uses: `used` beside `used-more`, which the
# workflow does use and whose name begins with the other's. What counts as a
# use is what the linter read: a line of a script that looks like a step
# with that action is none.
make_repo unused-action
mkdir -p "$TEST_ROOT/repo-unused-action/.github/actions/used"
cp "$TEST_ROOT/repo-unused-action/.github/actions/used-more/action.yml" "$TEST_ROOT/repo-unused-action/.github/actions/used/action.yml"
cat > "$TEST_ROOT/repo-unused-action/.github/workflows/script.yml" <<'EOF'
name: Script
on: push
jobs:
  print:
    runs-on: ubuntu-24.04
    steps:
      - run: |
          cat <<'YAML'
          - uses: ./.github/actions/used
          YAML
EOF
run_lint lint-unused-action unused-action "$STANDINS/pinned"
check "lint-unused-action: a local action no workflow uses is exit 1" exit_is 1
check "lint-unused-action: the action is named, in the form of every finding" has_line stdout \
  ".github/actions/used/action.yml:1:1: no workflow under .github/workflows uses this local action, so the linter read neither its metadata nor a step that passes it inputs [unused-local-action]"
check "lint-unused-action: the action a workflow uses is not" test "$(grep -c 'no workflow under' "$case_dir/stdout")" = 1

# A workflow started by `pull_request_target`, which GitHub blocks by default
# in a public repository: found however YAML names the event under the
# top-level `on:`, at its line and column, and not found where the name
# stands anywhere else.
blocked='event "pull_request_target" starts no workflow here: GitHub blocks it by default in a public repository with no Actions policy that allows it, so each run ends as a startup failure with no job [blocked-event]'
make_repo blocked-event
blocked_workflows="$TEST_ROOT/repo-blocked-event/.github/workflows"
cat > "$blocked_workflows/mapping.yml" <<'EOF'
name: Mapping
on:
  push:
    branches: [main]
  pull_request_target:
    types: [opened]
jobs: {}
EOF
cat > "$blocked_workflows/scalar.yml" <<'EOF'
name: Scalar
on: pull_request_target
jobs: {}
EOF
cat > "$blocked_workflows/flow-sequence.yml" <<'EOF'
name: Flow sequence
on: [push, pull_request_target]
jobs: {}
EOF
cat > "$blocked_workflows/block-sequence.yml" <<'EOF'
name: Block sequence
on:
  - push
  - pull_request_target
jobs: {}
EOF
cat > "$blocked_workflows/unindented-sequence.yml" <<'EOF'
name: Unindented sequence
on:
- push
- pull_request_target
jobs: {}
EOF
cat > "$blocked_workflows/quoted.yml" <<'EOF'
name: Quoted
"on":
  'pull_request_target':
    types: [opened]
jobs: {}
EOF
cat > "$blocked_workflows/flow-mapping.yml" <<'EOF'
name: Flow mapping
on: {push: {}, pull_request_target: {types: [opened]}}
jobs: {}
EOF
cat > "$blocked_workflows/spread-flow.yml" <<'EOF'
name: Spread flow
on: [
  push,
  pull_request_target
  ]
jobs: {}
EOF
cat > "$blocked_workflows/commented.yml" <<'EOF'
name: Commented
on:
      # the events, under a comment indented further than they are
  pull_request_target: # for every pull request
    types: [opened]
jobs: {}
EOF
cat > "$blocked_workflows/indented.yml" <<'EOF'
  name: Indented
  on:
    pull_request_target: {}
  jobs: {}
EOF
cat > "$blocked_workflows/next-line-flow-sequence.yml" <<'EOF'
name: Flow sequence on the line after the key
on:
  [push, pull_request_target]
jobs: {}
EOF
cat > "$blocked_workflows/next-line-flow-mapping.yml" <<'EOF'
name: Flow mapping on the lines after the key
on:
  { push: {},
    pull_request_target: {} }
jobs: {}
EOF
cat > "$blocked_workflows/elsewhere.yml" <<'EOF'
# pull_request_target is not an event of this workflow
name: Elsewhere
on:
  pull_request: # not pull_request_target
    types: [opened]
  workflow_dispatch:
    inputs:
      pull_request_target:
        description: "An input with the event's name # and no more"
        type: string
env:
  pull_request_target: a variable with the event's name
jobs:
  build:
    if: github.event_name != 'pull_request_target'
    runs-on: ubuntu-24.04
    steps:
      - run: echo pull_request_target
EOF
cat > "$blocked_workflows/nested-on.yml" <<'EOF'
name: Nested on
env:
  on: pull_request_target
on:
  push: {}
jobs: {}
EOF
cat > "$blocked_workflows/lookalike.yml" <<'EOF'
name: Lookalike
on: [pull_request, pull_request_targeted, a_pull_request_target]
jobs: {}
EOF
run_lint lint-blocked-event blocked-event "$STANDINS/pinned"
check "lint-blocked-event: a workflow started by the blocked event is exit 1" exit_is 1
for found in "mapping.yml:5:3" "scalar.yml:2:5" "flow-sequence.yml:2:12" "block-sequence.yml:4:5" \
  "unindented-sequence.yml:4:3" "quoted.yml:3:3" "flow-mapping.yml:2:16" "spread-flow.yml:4:3" \
  "commented.yml:4:3" "indented.yml:3:5" "next-line-flow-sequence.yml:3:10" "next-line-flow-mapping.yml:4:5"; do
  check "lint-blocked-event: found at ${found}" has_line stdout ".github/workflows/${found}: ${blocked}"
done
check "lint-blocked-event: and nowhere else (a comment, an input, a variable, a condition, a script, a nested \`on\`, a longer name)" \
  test "$(grep -c -F '[blocked-event]' "$case_dir/stdout")" = 12
check "lint-blocked-event: the verdict says the check failed" has_line stderr \
  "${verdict}"

run_lint lint-blocked-event-files blocked-event "$STANDINS/pinned" -- .github/workflows/scalar.yml .github/workflows/elsewhere.yml
check "lint-blocked-event-files: a named file started by the blocked event is exit 1" exit_is 1
check "lint-blocked-event-files: only that file is reported" test "$(cat "$case_dir/stdout")" = ".github/workflows/scalar.yml:2:5: ${blocked}"

run_lint lint-blocked-event-absent blocked-event "$STANDINS/pinned" -- .github/workflows/elsewhere.yml .github/workflows/nested-on.yml .github/workflows/lookalike.yml
check "lint-blocked-event-absent: named files that only mention the event pass" exit_is 0
check "lint-blocked-event-absent: nothing is reported" is_empty stdout

# A step that uses a local action through the release tooling checkout
# (`./.release-tooling/<path>`, a second checkout of the repository): the
# tree holds no such directory, and the linter skips a step whose action it
# cannot find. Each file goes to the linter with that prefix removed from
# each `uses:`, and nothing else changed. An action used only through the
# checkout counts as used.
used_dump='action.yml Used A local action a workflow uses. map[] map[] false false {composite      [map[run:true shell:bash]]     [] map[]} { }}'
make_repo tooling
mkdir -p "$TEST_ROOT/repo-tooling/.github/actions/tooling-only"
cp "$TEST_ROOT/repo-tooling/.github/actions/used-more/action.yml" "$TEST_ROOT/repo-tooling/.github/actions/tooling-only/action.yml"
cat > "$TEST_ROOT/repo-tooling/.github/workflows/release.yml" <<'EOF'
name: Release
on: push
jobs:
  build:
    runs-on: ubuntu-24.04
    steps:
      - uses: ./.release-tooling/.github/actions/tooling-only # the tooling checkout
        with:
          mode: fast
      - name: Quoted
        uses: "./.release-tooling/.github/actions/used-more"
      - name: A script that names the checkout
        run: ls ./.release-tooling/.github/actions
EOF
cat > "$TEST_ROOT/repo-tooling/.stub-debug/.github/workflows/release.yml" <<EOF
[LocalActionsCache] New metadata parsed from action %ROOT%/.github/actions/tooling-only: &{%ROOT%/.github/actions/tooling-only ${used_dump}
[Visitor] VisitStep at line:7,col:9 took 0ms
[LocalActionsCache] New metadata parsed from action %ROOT%/.github/actions/used-more: &{%ROOT%/.github/actions/used-more ${used_dump}
[Visitor] VisitStep at line:10,col:9 took 0ms
[Visitor] VisitStep at line:12,col:9 took 0ms
EOF
# What the linter reads on stdin over the run: build.yml as it is, then
# release.yml with the prefix removed.
cp "$TEST_ROOT/repo-tooling/.github/workflows/build.yml" "$TEST_ROOT/tooling-as-read.yml"
cat >> "$TEST_ROOT/tooling-as-read.yml" <<'EOF'
name: Release
on: push
jobs:
  build:
    runs-on: ubuntu-24.04
    steps:
      - uses: ./.github/actions/tooling-only # the tooling checkout
        with:
          mode: fast
      - name: Quoted
        uses: "./.github/actions/used-more"
      - name: A script that names the checkout
        run: ls ./.release-tooling/.github/actions
EOF
run_lint lint-tooling tooling "$STANDINS/pinned"
check "lint-tooling: a tree with tooling checkout steps passes" exit_is 0
check "lint-tooling: the linter gets each file on stdin, under its name" ran_is "pinned -version token=
${BUILD}
$(on_stdin .github/workflows/release.yml)"
check "lint-tooling: what it reads is each file with the prefix removed from each \`uses:\`, and nothing else changed" \
  diff "$TEST_ROOT/tooling-as-read.yml" "$case_dir/ran.stdin"
check "lint-tooling: an action used only through the tooling checkout counts as used" has_line stdout \
  "workflow-lint: 2 workflow files and the 2 local actions they use pass actionlint ${version}"

run_lint lint-tooling-files tooling "$STANDINS/pinned" STUB_ACTIONLINT_EXIT=1 -- .github/workflows/release.yml .github/workflows/build.yml
check "lint-tooling-files: findings in named files are exit 1" exit_is 1
check "lint-tooling-files: named files go the same way, and a finding in one does not stop the next" ran_is "pinned -version token=
$(on_stdin .github/workflows/release.yml)
${BUILD}"

run_lint lint-tooling-did-not-lint tooling "$STANDINS/pinned" STUB_ACTIONLINT_STDIN_EXIT=3
check "lint-tooling-did-not-lint: a linter that fails to lint a file is exit 2, not a finding" exit_is 2
check "lint-tooling-did-not-lint: it says nothing was checked" not_checked
check "lint-tooling-did-not-lint: no further file goes to it" ran_is "pinned -version token=
${BUILD}"

# What a step uses is taken from the linter's own reading of the file: its
# debug output names each local action it looked up and did not find,
# followed by the place of the step, however the step is written. The linter
# skips such a step, its inputs included, so each is a finding at the step:
# a misspelled path, a directory with no action metadata, the same one a
# second time (which the linter answers from its cache), and one through the
# tooling checkout. A step that takes the checkout in a form the lint does
# not rewrite (flow style here) is looked up under `.release-tooling` and
# not found: that is a finding of its own, since the action may well exist.
missing_action() {
  echo "this step uses \"$1\", which is no local action of this tree: the linter skips such a step, its inputs included [missing-local-target]"
}
unread_tooling() {
  echo "this step takes \"$1\" through the tooling checkout in a form the lint does not rewrite, so the linter skips the step, its inputs included: only \`uses: ./.release-tooling/<path>\` on one line is rewritten [unread-uses]"
}
make_repo missing-target
mkdir -p "$TEST_ROOT/repo-missing-target/.github/actions/no-metadata"
cat > "$TEST_ROOT/repo-missing-target/.github/workflows/uses.yml" <<'EOF'
name: Uses
on: push
jobs:
  build:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@0123456789012345678901234567890123456789
      - uses: docker://alpine:3
      - uses: ./.github/actions/used-more/
      - uses: ./.github/actions/used-more/
      - uses: ./.github/actions/used-mor
      - name: Through the tooling checkout
        uses: ./.release-tooling/.github/actions/used-mor # misspelled
      - uses: './.github/actions/no-metadata'
      - name: The same one again
        uses: ./.github/actions/used-mor
      - {uses: ./.release-tooling/.github/actions/used-more, with: {no-such-input: x}}
      - id: outputs
        uses: ./.github/actions/with-id
      - &again
        uses: ./.github/actions/anchored
      - *again
EOF
# A step with an `id` is looked up twice, for its outputs and for the action:
# a miss and a miss from the cache before one step line. An anchored step and
# its alias are visited at the anchored step's place, twice.
cat > "$TEST_ROOT/repo-missing-target/.stub-debug/.github/workflows/uses.yml" <<EOF
[Visitor] VisitStep at line:7,col:9 took 0ms
[Visitor] VisitStep at line:8,col:9 took 0ms
[LocalActionsCache] New metadata parsed from action %ROOT%/.github/actions/used-more: &{%ROOT%/.github/actions/used-more ${used_dump}
[Visitor] VisitStep at line:9,col:9 took 0ms
[LocalActionsCache] Cache hit for ./.github/actions/used-more/: &{%ROOT%/.github/actions/used-more ${used_dump}
[Visitor] VisitStep at line:10,col:9 took 0ms
[LocalActionsCache] No action metadata found in %ROOT%/.github/actions/used-mor
[Visitor] VisitStep at line:11,col:9 took 0ms
[LocalActionsCache] Cache hit for ./.github/actions/used-mor: <nil>
[Visitor] VisitStep at line:12,col:9 took 0ms
[LocalActionsCache] No action metadata found in %ROOT%/.github/actions/no-metadata
[Visitor] VisitStep at line:14,col:9 took 0ms
[LocalActionsCache] Cache hit for ./.github/actions/used-mor: <nil>
[Visitor] VisitStep at line:15,col:9 took 0ms
[LocalActionsCache] No action metadata found in %ROOT%/.release-tooling/.github/actions/used-more
[Visitor] VisitStep at line:17,col:9 took 0ms
[LocalActionsCache] No action metadata found in %ROOT%/.github/actions/with-id
[LocalActionsCache] Cache hit for ./.github/actions/with-id: <nil>
[Visitor] VisitStep at line:18,col:9 took 0ms
[LocalActionsCache] No action metadata found in %ROOT%/.github/actions/anchored
[Visitor] VisitStep at line:21,col:9 took 0ms
[LocalActionsCache] Cache hit for ./.github/actions/anchored: <nil>
[Visitor] VisitStep at line:21,col:9 took 0ms
[Visitor] Visiting 12 steps at job "build" took 0ms
EOF
run_lint lint-missing-target missing-target "$STANDINS/pinned"
check "lint-missing-target: a step whose local action the linter did not find is exit 1" exit_is 1
for found in '11:9: ./.github/actions/used-mor' '12:9: ./.github/actions/used-mor' \
  '14:9: ./.github/actions/no-metadata' '15:9: ./.github/actions/used-mor' \
  '18:9: ./.github/actions/with-id' '21:9: ./.github/actions/anchored'; do
  check "lint-missing-target: found at ${found}" has_line stdout \
    ".github/workflows/uses.yml:${found%%: *}: $(missing_action "${found#*: }")"
done
check "lint-missing-target: and nowhere else (another repository's action, an image, an action the linter read, the same one from its cache), each place and path once" \
  test "$(grep -c -F '[missing-local-target]' "$case_dir/stdout")" = 6
check "lint-missing-target: a step through the tooling checkout that the lint did not rewrite is named as that" has_line stdout \
  ".github/workflows/uses.yml:17:9: $(unread_tooling ./.release-tooling/.github/actions/used-more)"
check "lint-missing-target: and only that one" test "$(grep -c -F '[unread-uses]' "$case_dir/stdout")" = 1
check "lint-missing-target: the plain step through the checkout went to the linter rewritten" \
  test "$(grep -c -F 'uses: ./.github/actions/used-mor # misspelled' "$case_dir/ran.stdin")" = 1
check "lint-missing-target: the flow-style one went as it is written" \
  test "$(grep -c -F '{uses: ./.release-tooling/.github/actions/used-more, with: {no-such-input: x}}' "$case_dir/ran.stdin")" = 1
check "lint-missing-target: the verdict says the check failed" has_line stderr "${verdict}"
check "lint-missing-target: the linter's debug output is not printed" test "$(cat "$case_dir/stdout" "$case_dir/stderr" | grep -c -E '^(\[[A-Za-z]+\]|verbose:) ')" = 0

run_lint lint-missing-target-files missing-target "$STANDINS/pinned" -- .github/workflows/uses.yml
check "lint-missing-target-files: a named file is held to the same" exit_is 1
check "lint-missing-target-files: with the same findings" test "$(grep -c -E '\[(missing-local-target|unread-uses)\]$' "$case_dir/stdout")" = 7

# A lookup the linter reports with no step after it, and one for a path
# outside the repository, are findings all the same: at the file's first
# line, with the path as the linter gave it.
make_repo unplaced
cat > "$TEST_ROOT/repo-unplaced/.stub-debug/.github/workflows/build.yml" <<EOF
[LocalActionsCache] New metadata parsed from action %ROOT%/.github/actions/used-more: &{%ROOT%/.github/actions/used-more ${used_dump}
[Visitor] VisitStep at line:7,col:9 took 0ms
[LocalActionsCache] No action metadata found in %ROOT%/.github/actions/somewhere
[LocalActionsCache] No action metadata found in /elsewhere/action
EOF
run_lint lint-unplaced-miss unplaced "$STANDINS/pinned"
check "lint-unplaced-miss: a lookup with no step after it is exit 1" exit_is 1
check "lint-unplaced-miss: it is reported at the file's first line" has_line stdout \
  ".github/workflows/build.yml:1:1: $(missing_action ./.github/actions/somewhere)"
check "lint-unplaced-miss: a path outside the repository is given as the linter gave it" has_line stdout \
  ".github/workflows/build.yml:1:1: $(missing_action /elsewhere/action)"

# One finding for each place and path is a matter of one file: the same
# action missing at the same place of two files is a finding in each.
make_repo same-miss
cp "$TEST_ROOT/repo-same-miss/.github/workflows/build.yml" "$TEST_ROOT/repo-same-miss/.github/workflows/other.yml"
for name in build other; do
  cat > "$TEST_ROOT/repo-same-miss/.stub-debug/.github/workflows/${name}.yml" <<EOF
[LocalActionsCache] No action metadata found in %ROOT%/.github/actions/used-mor
[Visitor] VisitStep at line:7,col:9 took 0ms
EOF
done
run_lint lint-same-miss-two-files same-miss "$STANDINS/pinned"
check "lint-same-miss-two-files: the same action missing at the same place of two files is exit 1" exit_is 1
for name in build other; do
  check "lint-same-miss-two-files: it is reported in ${name}.yml" has_line stdout \
    ".github/workflows/${name}.yml:7:9: $(missing_action ./.github/actions/used-mor)"
done

# A `uses` that holds an expression. GitHub evaluates none there, and the
# linter gives up on such a step without a word: it looks no action up, so
# its debug output says nothing of the step. This one thing is read from the
# file's lines, for a step's `uses` and a job's, behind a plain or a quoted
# key:
# - a key at the start of a line's text, after the dashes of a sequence and
#   an anchor or a tag: `${{` in the rest of that line, or in a line after it
#   that is indented more than the key (the value on the next line, a scalar
#   that goes on over lines, a block scalar and each of its lines);
# - a key inside a flow collection, after `{`, `[` or `,`: `${{` in the
#   quoted scalar after it, behind a tag, an escaped quote or a doubled one.
# None: a comment after the value, another key that ends in the word, a
# script, the `with:` of a step (under a key that follows a dash, and under
# one on a line of its own), and in flow style an expression in another
# value of the line.
uses_expression="a \`uses\` may hold no expression: GitHub evaluates none there, and the linter looks no action up for such a step, so nothing checks it [uses-expression]"
make_repo uses-expression
cat > "$TEST_ROOT/repo-uses-expression/.github/workflows/forms.yml" <<'EOF'
name: Forms
on: push
jobs:
  build:
    runs-on: ubuntu-24.04
    steps:
      - uses: ./.github/actions/${{ 'used-more' }}
      - {uses: "./.github/actions/${{ 'used-more' }}", with: {no-such-input: x}}
      - "uses": ./.github/actions/used-more${{ '' }}
      - name: The value on the next line
        uses:
          ./.github/actions/${{ 'used-more' }}
      - uses: ${{ './.github/actions/used-more' }}
      - uses: actions/checkout@${{ 'main' }}
      - uses: ./.github/actions/used-more # not ${{ here }}
      - name: A script with an expression
        env:
          REUSES: ${{ github.sha }}
        run: echo "${{ github.sha }}"
  call:
    uses: ./.github/workflows/${{ 'build' }}.yml
  more:
    runs-on: ubuntu-24.04
    steps:
      - &anchored uses: ./.github/actions/${{ 'used-more' }}
      - !!str uses: ./.github/actions/used-more${{ '' }}
      - {name: After a comma, 'uses':'./.github/''actions''/${{ ''used-more'' }}'}
      - {uses: !!str "./.github/\"actions\"/${{ 'used-more' }}"}
      - uses: ./.github/actions/used-more
          ${{ 'on a second line' }}
      - uses: >-
          ./.github/actions/

          ${{ 'used-more' }}
      - uses: |-
          #${{ 'a line of a block scalar' }}
      - uses: ./.github/actions/used-more
        with:
          component: ${{ github.sha }}
      - name: The key on a line of its own
        uses: ./.github/actions/used-more
        with:
          component: ${{ github.sha }}
      - {uses: ./.github/actions/used-more, with: {component: "${{ github.sha }}"}}
      - {uses: "./.github/actions/used-more", with: {reuses: "${{ github.sha }}"}}
  pair:
    runs-on: ubuntu-24.04
    steps: [uses: "./.github/actions/${{ 'used-more' }}"]
EOF
run_lint lint-uses-expression uses-expression "$STANDINS/pinned"
check "lint-uses-expression: a \`uses\` that holds an expression is exit 1" exit_is 1
for found in "7:7" "8:7" "9:7" "12:11" "13:7" "14:7" "21:5" "25:7" "26:7" "27:7" "28:7" "30:11" "34:11" "36:11" "48:5"; do
  check "lint-uses-expression: found at ${found}" has_line stdout ".github/workflows/forms.yml:${found}: ${uses_expression}"
done
check "lint-uses-expression: and nowhere else (a comment, another key, a script, a step's with, another value of a flow line)" \
  test "$(grep -c -F '[uses-expression]' "$case_dir/stdout")" = 15

run_lint lint-uses-expression-files uses-expression "$STANDINS/pinned" -- .github/workflows/forms.yml
check "lint-uses-expression-files: a named file is held to the same" test "$(grep -c -F '[uses-expression]' "$case_dir/stdout")" = 15

# The tooling checkout prefix is removed for a step's action only. A job that
# calls a workflow file through it goes to the linter as it is written:
# GitHub reads such a call from the repository's own tree, where no such path
# is, and the linter says that it cannot read the file. A workflow file is a
# target that ends in .yml or .yaml: an action whose directory only holds
# such a name is rewritten.
make_repo tooling-call
cat > "$TEST_ROOT/repo-tooling-call/.github/workflows/release.yml" <<'EOF'
name: Release
on: push
jobs:
  call:
    uses: ./.release-tooling/.github/workflows/build.yml
  quoted:
    uses: "./.release-tooling/.github/workflows/other.yaml" # a workflow file
  build:
    runs-on: ubuntu-24.04
    steps:
      - uses: ./.release-tooling/.github/actions/used-more
      - uses: ./.release-tooling/.github/actions/used.yml-more
EOF
cp "$TEST_ROOT/repo-tooling-call/.github/workflows/build.yml" "$TEST_ROOT/tooling-call-as-read.yml"
cat >> "$TEST_ROOT/tooling-call-as-read.yml" <<'EOF'
name: Release
on: push
jobs:
  call:
    uses: ./.release-tooling/.github/workflows/build.yml
  quoted:
    uses: "./.release-tooling/.github/workflows/other.yaml" # a workflow file
  build:
    runs-on: ubuntu-24.04
    steps:
      - uses: ./.github/actions/used-more
      - uses: ./.github/actions/used.yml-more
EOF
run_lint lint-tooling-call tooling-call "$STANDINS/pinned"
check "lint-tooling-call: the stand-in linter finds nothing" exit_is 0
check "lint-tooling-call: a job's call of a workflow file through the checkout goes to the linter as written, a step's action without the prefix" \
  diff "$TEST_ROOT/tooling-call-as-read.yml" "$case_dir/ran.stdin"

# The configuration may hold no ignore. With one, a defect in the tree passes
# while the fixtures, which sit outside the ignored path, still fail.
no_ignore='the lint ignores no finding, so each is settled in the workflow file it names [no-ignore]'
make_repo ignore
cat > "$TEST_ROOT/repo-ignore/.github/actionlint.yaml" <<'EOF'
# The words paths and ignore in a comment are no entry.
config-variables: []
paths:
  .github/workflows/**/*.yml:
    ignore:
      - '.*'
EOF
run_lint lint-ignore ignore "$STANDINS/pinned"
check "lint-ignore: a configuration that ignores findings is exit 1" exit_is 1
check "lint-ignore: the paths entry is named" has_line stdout \
  ".github/actionlint.yaml:3:1: the configuration may not hold \`paths\`: ${no_ignore}"
check "lint-ignore: and the ignore list under it" has_line stdout \
  ".github/actionlint.yaml:5:5: the configuration may not hold \`ignore\`: ${no_ignore}"
check "lint-ignore: the comment is not" test "$(grep -c -F '[no-ignore]' "$case_dir/stdout")" = 2
check "lint-ignore: the verdict says the check failed" has_line stderr "${verdict}"

run_lint lint-ignore-files ignore "$STANDINS/pinned" -- .github/workflows/build.yml
check "lint-ignore-files: named files are held to the same configuration" exit_is 1

# The reader of `on:` reads lines, so it reads one spelling of an event and
# reports the others as ones it does not read: an event that is no plain
# name (a YAML escape in the key or the name, an alias, an anchor, a tag, a
# block scalar, a merge key) is a finding. Without that a workflow could
# name the blocked event in a spelling the reader passes.
unread_on="\`on:\` is written in a form this check does not read: each event is a plain name [unread-on]"
make_repo unread-on
unread_on_workflows="$TEST_ROOT/repo-unread-on/.github/workflows"
cat > "$unread_on_workflows/escaped-key.yml" <<'EOF'
name: Escaped key
"\x6fn": pull_request_target
jobs: {}
EOF
cat > "$unread_on_workflows/escaped-event.yml" <<'EOF'
name: Escaped event
on:
  "pull_request\x5ftarget":
    types: [opened]
jobs: {}
EOF
cat > "$unread_on_workflows/alias.yml" <<'EOF'
name: Alias
on: *events
jobs: {}
EOF
cat > "$unread_on_workflows/tagged.yml" <<'EOF'
name: Tagged
on: !!seq [push]
jobs: {}
EOF
cat > "$unread_on_workflows/block-scalar.yml" <<'EOF'
name: Block scalar
on: |
  push
jobs: {}
EOF
cat > "$unread_on_workflows/flow-escape.yml" <<'EOF'
name: Flow escape
on: [push, "pull_request\x5ftarget"]
jobs: {}
EOF
cat > "$unread_on_workflows/merge-key.yml" <<'EOF'
name: Merge key
on:
  <<: *defaults
  push: {}
jobs: {}
EOF
cat > "$unread_on_workflows/anchored-item.yml" <<'EOF'
name: Anchored item
on:
  - &first push
jobs: {}
EOF
# Only the first YAML document of a file is the workflow: an `on:` in a
# second one does not make the first one's readable.
cat > "$unread_on_workflows/second-document.yml" <<'EOF'
name: Second document
"\x6fn": pull_request_target
jobs: {}
---
on: push
EOF
cat > "$unread_on_workflows/document-end.yml" <<'EOF'
name: Document end
"\x6fn": pull_request_target
jobs: {}
...
on: push
EOF
cat > "$unread_on_workflows/plain.yml" <<'EOF'
name: Plain
on:
  push:
    branches: ["release/**"]
  pull_request: # every pull request
    types: [opened, "synchronize"]
  'schedule':
    - cron: "0 3 * * *"
  workflow_dispatch: {}
jobs: {}
EOF
cat > "$unread_on_workflows/plain-flow.yml" <<'EOF'
name: Plain flow
on: {push: {branches: ['release/**', "v*"]}, pull_request: {}}
jobs: {}
EOF
cat > "$unread_on_workflows/document-start.yml" <<'EOF'
%YAML 1.2
---
name: Document start
on: push
jobs: {}
EOF
run_lint lint-unread-on unread-on "$STANDINS/pinned"
check "lint-unread-on: an \`on:\` in a form the reader does not read is exit 1" exit_is 1
for found in "escaped-key.yml:1:1" "escaped-event.yml:3:3" "alias.yml:2:5" "tagged.yml:2:5" "block-scalar.yml:2:5" \
  "flow-escape.yml:2:5" "merge-key.yml:3:3" "anchored-item.yml:3:5" "second-document.yml:1:1" "document-end.yml:1:1"; do
  check "lint-unread-on: found at ${found}" has_line stdout ".github/workflows/${found}: ${unread_on}"
done
check "lint-unread-on: and nowhere else (plain names, quoted or not, with their settings; a flow mapping of plain names; a document that starts with its marker)" \
  test "$(grep -c -F '[unread-on]' "$case_dir/stdout")" = 10

# The configuration: a key or an item that is not a plain word (quoted, or
# written with a YAML escape) is a finding, so that `paths` and `ignore`
# cannot be spelled past the check above.
unread_config='a line of the configuration this check does not read: its keys and list items are plain words [unread-config]'
make_repo escaped-config
cat > "$TEST_ROOT/repo-escaped-config/.github/actionlint.yaml" <<'EOF'
config-variables:
  - PLAIN_NAME
"\x70aths":
  ".github/workflows/**/*.yml":
    "\x69gnore":
      - ".*"
EOF
run_lint lint-escaped-config escaped-config "$STANDINS/pinned"
check "lint-escaped-config: an ignore spelled with YAML escapes is exit 1" exit_is 1
for found in 3 4 5 6; do
  check "lint-escaped-config: line ${found} is named" has_line stdout ".github/actionlint.yaml:${found}:1: ${unread_config}"
done
check "lint-escaped-config: the plain lines are not" test "$(grep -c -F '[unread-config]' "$case_dir/stdout")" = 4

make_repo plain-config
cat > "$TEST_ROOT/repo-plain-config/.github/actionlint.yaml" <<'EOF'
# Comments, "quotes" and paths in them, are no entries.
self-hosted-runner:
  labels:
    - big-runner
config-variables:
  - PLAIN_NAME # with a comment
  - ANOTHER_NAME
EOF
run_lint lint-plain-config plain-config "$STANDINS/pinned"
check "lint-plain-config: a configuration of plain keys and items passes" exit_is 0

# A key in quotes and a key with a value after it are no plain keys either,
# although neither spells an ignore: the reader reads a closed list of forms.
make_repo quoted-config
cat > "$TEST_ROOT/repo-quoted-config/.github/actionlint.yaml" <<'EOF'
"config-variables":
  - PLAIN_NAME
self-hosted-runner:
  labels: big-runner
  'labels':
    - big-runner
EOF
run_lint lint-quoted-config quoted-config "$STANDINS/pinned"
check "lint-quoted-config: a quoted key and a key with a value are exit 1" exit_is 1
for found in 1 4 5; do
  check "lint-quoted-config: line ${found} is named" has_line stdout ".github/actionlint.yaml:${found}:1: ${unread_config}"
done
check "lint-quoted-config: the plain lines are not" test "$(grep -c -F '[unread-config]' "$case_dir/stdout")" = 3

# Every file of the tree goes to the linter, not only the first, and each
# with the prefix removed.
make_repo two-tooling
cp "$TEST_ROOT/repo-two-tooling/.github/workflows/build.yml" "$TEST_ROOT/two-tooling-as-read.yml"
for name in release second; do
  cat > "$TEST_ROOT/repo-two-tooling/.github/workflows/${name}.yml" <<EOF
name: ${name}
on: push
jobs:
  build:
    runs-on: ubuntu-24.04
    steps:
      - uses: ./.release-tooling/.github/actions/used-more
EOF
  cat >> "$TEST_ROOT/two-tooling-as-read.yml" <<EOF
name: ${name}
on: push
jobs:
  build:
    runs-on: ubuntu-24.04
    steps:
      - uses: ./.github/actions/used-more
EOF
done
run_lint lint-two-tooling two-tooling "$STANDINS/pinned"
check "lint-two-tooling: a tree with two such files passes" exit_is 0
check "lint-two-tooling: each file of the tree goes to the linter on stdin" ran_is "pinned -version token=
${BUILD}
$(on_stdin .github/workflows/release.yml)
$(on_stdin .github/workflows/second.yml)"
check "lint-two-tooling: and each is read with the prefix removed" diff "$TEST_ROOT/two-tooling-as-read.yml" "$case_dir/ran.stdin"

# Only exit 1 of the linter is findings: any other failure is a refusal.
run_lint lint-exit-2 plain "$STANDINS/pinned" STUB_ACTIONLINT_EXIT=2
check "lint-exit-2: a linter that ends with exit 2 did not lint: exit 2, not a pass and not a finding" exit_is 2
check "lint-exit-2: the exit status is named" has_line stderr \
  "workflow-lint: $STANDINS/pinned/actionlint exited 2: it did not lint (a file or the configuration could not be read, or an option is unknown to it)"
check "lint-exit-2: it says nothing was checked" not_checked

# The lint can name one workflow as the known exception to the blocked event
# (`blocked_event_known`, one assignment): that workflow is reported as a
# note and fails nothing. The same trigger in another file fails, and so does
# the exception once the named workflow no longer needs it. With no exception
# named, the same workflow is a finding like any other. These rows set the
# assignment in their copy of the lint, so they hold whatever the tree's own
# script names today; the wiring check below reads the tree's own.
#
# set_known <repository label> <path, or nothing>
set_known() {
  local script="$TEST_ROOT/repo-$1/scripts/workflow-lint.sh"
  sed -e "s#^blocked_event_known=.*#blocked_event_known=\"$2\"#" "$LINT" > "$script"
  if [[ "$(grep -c -x -F "blocked_event_known=\"$2\"" "$script")" != 1 ]]; then
    echo "scripts/workflow-lint.sh no longer names its known exception in one \`blocked_event_known=\` assignment" >&2
    exit 1
  fi
}
known_note='workflow-lint: .github/workflows/renovate-bazel-lock.yml is started by "pull_request_target", which starts no workflow here: the one known exception, named in scripts/workflow-lint.sh'
make_repo known-exception
set_known known-exception .github/workflows/renovate-bazel-lock.yml
cat > "$TEST_ROOT/repo-known-exception/.github/workflows/renovate-bazel-lock.yml" <<'EOF'
name: Lock sync
on:
  pull_request_target:
    types: [opened]
jobs: {}
EOF
run_lint lint-known-exception known-exception "$STANDINS/pinned"
check "lint-known-exception: the named workflow fails nothing" exit_is 0
check "lint-known-exception: it is reported as a note" has_line stderr "${known_note}"
check "lint-known-exception: and as no finding" test "$(grep -c -F '[blocked-event]' "$case_dir/stdout")" = 0

cp "$TEST_ROOT/repo-known-exception/.github/workflows/renovate-bazel-lock.yml" "$TEST_ROOT/repo-known-exception/.github/workflows/another.yml"
run_lint lint-known-exception-only known-exception "$STANDINS/pinned"
check "lint-known-exception-only: the same trigger in another workflow is exit 1" exit_is 1
check "lint-known-exception-only: that workflow is named" has_line stdout ".github/workflows/another.yml:3:3: ${blocked}"
check "lint-known-exception-only: and only that one" test "$(grep -c -F '[blocked-event]' "$case_dir/stdout")" = 1

make_repo stale-exception
set_known stale-exception .github/workflows/renovate-bazel-lock.yml
cat > "$TEST_ROOT/repo-stale-exception/.github/workflows/renovate-bazel-lock.yml" <<'EOF'
name: Lock sync
on:
  pull_request:
    types: [opened]
jobs: {}
EOF
run_lint lint-stale-exception stale-exception "$STANDINS/pinned"
check "lint-stale-exception: an exception its workflow no longer needs is exit 1" exit_is 1
check "lint-stale-exception: and says so" has_line stdout \
  ".github/workflows/renovate-bazel-lock.yml:1:1: this workflow no longer names \"pull_request_target\": remove its exception from scripts/workflow-lint.sh [blocked-event]"

make_repo no-exception
set_known no-exception ""
cp "$TEST_ROOT/repo-known-exception/.github/workflows/renovate-bazel-lock.yml" "$TEST_ROOT/repo-no-exception/.github/workflows/renovate-bazel-lock.yml"
run_lint lint-no-exception no-exception "$STANDINS/pinned"
check "lint-no-exception: with no exception named, the same workflow is exit 1" exit_is 1
check "lint-no-exception: it is a finding like any other" has_line stdout ".github/workflows/renovate-bazel-lock.yml:3:3: ${blocked}"
check "lint-no-exception: and no note" test "$(grep -c -F 'the one known exception' "$case_dir/stderr")" = 0

# --- The wiring: ci.yml's steps and the Makefile ----------------------------

case_dir="$TEST_ROOT/wiring"
mkdir -p "$case_dir"
echo "-" > "$case_dir/rc"
: > "$case_dir/stderr"
"$PYTHON" - "$REPO_ROOT" > "$case_dir/stdout" <<'PY'
import re
import sys
from pathlib import Path

root = Path(sys.argv[1])
sys.path.insert(0, str(root / "scripts"))
import check_release_workflow_contract as contract

INSTALL = "Install the pinned workflow linter"
LINT = "Workflow files pass the linter"


def lint_steps(workflow, job_name):
    """The job installs the pinned linter with the job's own token and then
    runs `make workflow-lint`, and no condition can skip either step or let
    the job pass without them."""
    text = (root / ".github" / "workflows" / workflow).read_text(encoding="utf-8")
    block = contract.job_block(text, job_name)
    job = contract.parse_mapping(block, 4)
    for key in ("if", "continue-on-error"):
        if key in job:
            print(f"{workflow}: {job_name} has a job-level `{key}`, so the lint does not bind every run")
    steps = contract.job_steps(block)
    names = [step.name for step in steps]
    for name in (INSTALL, LINT):
        if names.count(name) != 1:
            print(f"{workflow}: {job_name} has {names.count(name)} `{name}` steps, not one")
    if names.count(INSTALL) == 1 and names.count(LINT) == 1:
        install = steps[names.index(INSTALL)]
        lint = steps[names.index(LINT)]
        if install.run.strip() != "scripts/install-actionlint.sh":
            print(f"{workflow}: `{INSTALL}` runs `{install.run.strip()}`, not `scripts/install-actionlint.sh`")
        if install.env.get("GH_TOKEN", "") != "${{ github.token }}":
            print(f"{workflow}: `{INSTALL}` does not pass the job's own token as GH_TOKEN")
        if lint.run.strip() != "make workflow-lint":
            print(f"{workflow}: `{LINT}` runs `{lint.run.strip()}`, not `make workflow-lint`")
        if names.index(LINT) < names.index(INSTALL):
            print(f"{workflow}: `{LINT}` runs before `{INSTALL}`")
        for step in (install, lint):
            for key in ("if", "continue-on-error"):
                if key in step.fields:
                    print(f"{workflow}: `{step.name}` has `{key}`, so a failed lint could pass the job")
    return text


lint_steps("ci.yml", "fmt-governance")

# The required name belongs to the unconditional format job on a PR and
# to the aggregate on main. A skipped job with the same name could mask a
# failure. Verify both expressions, including the name of the skipped job.
builder = lint_steps("builder-check.yml", "format")
format_block = contract.job_block(builder, "format")
format_job = contract.parse_mapping(format_block, 4)
compile_job = contract.parse_mapping(contract.job_block(builder, "compile"), 4)
if compile_job.get("if") != "${{ github.event_name == 'push' }}" or "continue-on-error" in compile_job:
    print("builder-check.yml: require the product compiles on pushes only")
gate_block = contract.job_block(builder, "gate")
gate = contract.parse_mapping(gate_block, 4)
if format_job.get("name") != "${{ github.event_name == 'pull_request' && 'Builder check' || 'Format' }}":
    print("builder-check.yml: the PR format job must report Builder check")
if "needs" in format_job:
    print("builder-check.yml: the required PR job must run independently")
fmt = [step for step in contract.job_steps(format_block) if step.run.strip() == "make fmt-check"]
if len(fmt) != 1 or any(key in fmt[0].fields for key in ("if", "continue-on-error")):
    print("builder-check.yml: the format job must require make fmt-check")
if gate.get("name") != "${{ github.event_name == 'push' && 'Builder check' || 'Main build summary' }}":
    print("builder-check.yml: only a push may use Builder check for the summary")
if set(re.findall(r"[A-Za-z_-]+", str(gate.get("needs", "")))) != {"format", "compile"}:
    print("builder-check.yml: the push summary must require format and compile")
gate_steps = contract.job_steps(gate_block)
requires = [
    step
    for step in gate_steps
    if step.env.get("FORMAT") == "${{ needs.format.result }}"
    and step.env.get("COMPILE") == "${{ needs.compile.result }}"
]
if len(requires) != 1:
    print("builder-check.yml: the gate job does not require the result of `format` to be success")
# The push summary must still run after either dependency fails.
COMPARISON = '[[ "${FORMAT}" == "success" && "${COMPILE}" == "success" ]]'
if gate.get("if") != "${{ always() && github.event_name == 'push' }}":
    print("builder-check.yml: the summary must run on every push and only on a push")
if "continue-on-error" in gate:
    print("builder-check.yml: the gate job has `continue-on-error`, so a failed comparison could pass the required check")
for step in requires:
    for key in ("if", "continue-on-error"):
        if key in step.fields:
            print(f"builder-check.yml: the gate's step has `{key}`, so a failed comparison could pass the required check")
    script = [line.strip() for line in step.run.splitlines() if line.strip()]
    if not script or script[-1] != COMPARISON:
        print("builder-check.yml: the gate step's script does not end with the comparison of the results, so the comparison's result is not the step's")
for number, line in enumerate(contract.job_block(builder, "format"), start=1):
    if "secrets." in line:
        print(f"builder-check.yml: the format job reads a secret (line {number} of the job), which a fork's pull request does not get")

# The lint's one known exception to the blocked event names a workflow of
# this tree that is still started by it; without one, it names none.
lint_script = (root / "scripts" / "workflow-lint.sh").read_text(encoding="utf-8")
known = re.findall(r'^blocked_event_known="([^"]*)"$', lint_script, flags=re.M)
if len(known) != 1:
    print(f"scripts/workflow-lint.sh: {len(known)} `blocked_event_known=` lines, not one")
elif known[0]:
    path = root / known[0]
    if not path.is_file():
        print(f"scripts/workflow-lint.sh: the known exception {known[0]} is no file of the tree")
    elif not re.search(r"^  pull_request_target:", path.read_text(encoding="utf-8"), flags=re.M):
        print(f"scripts/workflow-lint.sh: the known exception {known[0]} is not started by pull_request_target")

makefile = (root / "Makefile").read_text(encoding="utf-8").splitlines()
recipe = []
for index, line in enumerate(makefile):
    if re.match(r"^workflow-lint:\s*$", line):
        for body in makefile[index + 1 :]:
            if not body.startswith("\t"):
                break
            recipe.append(body.strip())
        break
else:
    print("Makefile: no `workflow-lint` target")
commands = [line for line in recipe if not line.startswith("@echo")]
if recipe and commands != ["@scripts/test-workflow-lint.sh", "@scripts/workflow-lint.sh"]:
    print(f"Makefile: workflow-lint runs {commands}, not the fixture test and then the lint")
for target in ("ci", "ci-smoke"):
    prerequisites = [word for line in makefile if line.startswith(f"{target}:") for word in line.split()[1:]]
    if "workflow-lint" not in prerequisites:
        print(f"Makefile: `{target}` does not depend on workflow-lint")

for path in sorted((root / ".github").rglob("*")):
    if path.suffix not in (".yml", ".yaml") or not path.is_file():
        continue
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
        if line.lstrip().startswith("#"):
            continue
        if "download-actionlint" in line or "rhysd/actionlint" in line:
            print(f"{path.relative_to(root)}:{number}: fetches actionlint another way than scripts/install-actionlint.sh")
PY
check "ci.yml's Format + governance job and the required Builder check install the linter and run make workflow-lint, make ci runs it too, and the lint's known exception names a workflow that still needs it" is_empty stdout

if ((failures > 0)); then
  printf '%d install-actionlint check(s) failed\n' "$failures" >&2
  exit 1
fi
printf 'install-actionlint: all checks passed\n'
