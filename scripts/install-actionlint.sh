#!/usr/bin/env bash
# Install the pinned actionlint release, the linter `make workflow-lint`
# (scripts/workflow-lint.sh) runs over the GitHub Actions workflow files:
#
#   scripts/install-actionlint.sh [--dir DIR]
#   scripts/install-actionlint.sh --print-path [--dir DIR]
#
# - The release archive for this machine (Linux or macOS, x86_64 or arm64)
#   comes through the GitHub API with the job's own token first, when the step
#   passes one as `GH_TOKEN: ${{ github.token }}`
#   (scripts/ci-release-asset-download), and from the anonymous release URL,
#   with bounded retries, when there is no token or that fails. The token is
#   unset before anything else runs.
# - The archive is unpacked only once its sha256 matches the pin below,
#   whichever way it came. One that does not match is deleted, never unpacked
#   or run, and the install fails with both digests: there is no second
#   source.
# - Only the `actionlint` binary is unpacked, into DIR/bin, and it must report
#   the pinned version. DIR defaults to a directory named for the version
#   under the user's cache directory, where scripts/workflow-lint.sh looks
#   for it, so nothing has to be put on PATH.
# - A machine with no pinned build is an error: nothing is downloaded and
#   nothing is installed.
# - `--print-path` prints where the binary is, or would be, installed, and
#   does nothing else.
#
# The last line of output is the path of the installed binary.
#
# A new ACTIONLINT_VERSION changes the four sha256 values with it: the digests
# the release publishes in actionlint_<version>_checksums.txt. Renovate
# proposes the version (renovate.json); the install fails until the digests
# are that release's.
set -euo pipefail

ACTIONLINT_VERSION="1.7.12"
ACTIONLINT_SHA256_LINUX_AMD64="8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8"
ACTIONLINT_SHA256_LINUX_ARM64="325e971b6ba9bfa504672e29be93c24981eeb1c07576d730e9f7c8805afff0c6"
ACTIONLINT_SHA256_DARWIN_AMD64="5b44c3bc2255115c9b69e30efc0fecdf498fdb63c5d58e17084fd5f16324c644"
ACTIONLINT_SHA256_DARWIN_ARM64="aba9ced2dee8d27fecca3dc7feb1a7f9a52caefa1eb46f3271ea66b6e0e6953f"
ACTIONLINT_REPO="rhysd/actionlint"

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
install_dir=""
print_path=false

usage() {
  echo "usage: install-actionlint.sh [--print-path] [--dir DIR]"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dir)
      if [[ $# -lt 2 || -z "$2" ]]; then
        usage >&2
        exit 2
      fi
      install_dir="$2"
      shift 2
      ;;
    --print-path)
      print_path=true
      shift
      ;;
    --help | -h)
      usage
      exit 0
      ;;
    *)
      echo "install-actionlint: unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [[ -z "${install_dir}" ]]; then
  cache_home="${XDG_CACHE_HOME:-}"
  if [[ -z "${cache_home}" ]]; then
    if [[ -z "${HOME:-}" ]]; then
      echo "install-actionlint: neither XDG_CACHE_HOME nor HOME is set; name the directory with --dir" >&2
      exit 2
    fi
    cache_home="${HOME}/.cache"
  fi
  install_dir="${cache_home}/meerkat/actionlint/${ACTIONLINT_VERSION}"
fi
binary="${install_dir}/bin/actionlint"

if [[ "${print_path}" == true ]]; then
  printf '%s\n' "${binary}"
  exit 0
fi

os="$(uname -s)"
arch="$(uname -m)"
case "${os}/${arch}" in
  Linux/x86_64 | Linux/amd64)
    platform="linux_amd64"
    sha256="${ACTIONLINT_SHA256_LINUX_AMD64}"
    ;;
  Linux/aarch64 | Linux/arm64)
    platform="linux_arm64"
    sha256="${ACTIONLINT_SHA256_LINUX_ARM64}"
    ;;
  Darwin/x86_64 | Darwin/amd64)
    platform="darwin_amd64"
    sha256="${ACTIONLINT_SHA256_DARWIN_AMD64}"
    ;;
  Darwin/arm64 | Darwin/aarch64)
    platform="darwin_arm64"
    sha256="${ACTIONLINT_SHA256_DARWIN_ARM64}"
    ;;
  *)
    echo "::error::install-actionlint: no pinned actionlint ${ACTIONLINT_VERSION} build for ${os}/${arch} (pinned: Linux and macOS, x86_64 and arm64)" >&2
    exit 1
    ;;
esac

asset="actionlint_${ACTIONLINT_VERSION}_${platform}.tar.gz"
url="https://github.com/${ACTIONLINT_REPO}/releases/download/v${ACTIONLINT_VERSION}/${asset}"

sha256_of() {
  if command -v sha256sum > /dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

# The archive and the unpacked binary stay in a staging directory until the
# binary has passed both checks; an install that fails leaves no part of
# itself behind, the directories it had to create included, and an earlier
# install stays as it was.
staging="${install_dir}/staging"
archive="${staging}/${asset}"
staged="${staging}/actionlint"
# The directories this run creates above the staging directory, the deepest
# first.
created=()
missing="${install_dir}"
while [[ ! -d "${missing}" ]]; do
  created+=("${missing}")
  missing="$(dirname "${missing}")"
done
cleanup() {
  rm -f -- "${archive}" "${staged}"
  rmdir -- "${staging}" 2> /dev/null || return 0
  local dir
  for dir in ${created[@]+"${created[@]}"}; do
    rmdir -- "${dir}" 2> /dev/null || break
  done
}
trap cleanup EXIT
mkdir -p "${staging}"
rm -f -- "${archive}" "${staged}"

route=""
if bash "${script_dir}/ci-release-asset-download" \
  "${ACTIONLINT_REPO}" "v${ACTIONLINT_VERSION}" "${asset}" "${archive}"; then
  route="api"
fi
unset GH_TOKEN
if [[ -z "${route}" ]]; then
  curl_status=0
  curl --proto '=https' --tlsv1.2 --fail --silent --show-error --location \
    --connect-timeout 20 --max-time 60 \
    --retry 5 --retry-delay 2 --retry-max-time 120 --retry-all-errors \
    -o "${archive}" "${url}" || curl_status=$?
  if ((curl_status != 0)); then
    echo "::error::install-actionlint: actionlint ${ACTIONLINT_VERSION} was not downloaded (curl exit ${curl_status} for ${url}); nothing was installed" >&2
    exit 1
  fi
  route="url"
fi

actual="$(sha256_of "${archive}")"
if [[ "${actual}" != "${sha256}" ]]; then
  echo "::error::install-actionlint: sha256 mismatch for ${asset} (${route}): pinned ${sha256}, downloaded ${actual}; the archive was deleted and not unpacked" >&2
  exit 1
fi

tar -xzf "${archive}" -C "${staging}" actionlint
if ! reported="$("${staged}" -version)"; then
  echo "::error::install-actionlint: the binary in ${asset} did not run (\`actionlint -version\` failed); it was not installed" >&2
  exit 1
fi
reported="${reported%%$'\n'*}"
if [[ "${reported}" != "${ACTIONLINT_VERSION}" ]]; then
  echo "::error::install-actionlint: the binary in ${asset} reports version ${reported}, not ${ACTIONLINT_VERSION}; it was not installed" >&2
  exit 1
fi
mkdir -p "${install_dir}/bin"
mv -f -- "${staged}" "${binary}"

echo "install-actionlint: actionlint ${ACTIONLINT_VERSION} (${platform}, sha256 ${sha256}, release ${route}) installed"
printf '%s\n' "${binary}"
