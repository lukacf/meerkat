#!/usr/bin/env bash
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
out_dir="${1:-${root}/dist/web-sdk-package}"
version="${VERSION:-${RELEASE_TAG:-}}"

if [[ -n "${version}" ]]; then
  case "${version}" in
    v*) version="${version#v}" ;;
  esac
fi

cd "${root}/sdks/web"

package_name="$(node -p "const p = require('./package.json'); p.name")"
package_version="$(node -p "const p = require('./package.json'); p.version")"
package_spec="${package_name}@${package_version}"

if [[ -n "${version}" && "${package_version}" != "${version}" ]]; then
  echo "Web SDK package version ${package_version} does not match release version ${version}" >&2
  exit 1
fi

# A release job may supply the linked runtime from its separate compile.
# Keep npm's input directory fixed and fail before installing anything if the
# handoff is missing. Only an unset variable selects the normal Cargo build.
if [[ -n "${MEERKAT_WEB_RELEASE_WASM+x}" ]]; then
  if [[ "${MEERKAT_WEB_RELEASE_WASM}" != /* || ! -f "${MEERKAT_WEB_RELEASE_WASM}" ||
        -L "${MEERKAT_WEB_RELEASE_WASM}" || ! -s "${MEERKAT_WEB_RELEASE_WASM}" ]]; then
    echo "MEERKAT_WEB_RELEASE_WASM must name an absolute, nonempty regular file" >&2
    exit 1
  fi
  export MEERKAT_WEB_WASM_PACK_MODE=no-install
  export MEERKAT_WEB_WASM_OUT_DIR="${root}/sdks/web/wasm"
fi

npm install --ignore-scripts

npm run build &
build_pid=$!
elapsed=0
while kill -0 "${build_pid}" 2>/dev/null; do
  sleep 5
  elapsed=$((elapsed + 5))
  if ((elapsed % 60 == 0)) && kill -0 "${build_pid}" 2>/dev/null; then
    echo "Web SDK package build still running..."
  fi
done
wait "${build_pid}"

rm -rf "${out_dir}"
mkdir -p "${out_dir}"

pack_output="$(npm pack --ignore-scripts)"
printf '%s\n' "${pack_output}"
packfile="$(printf '%s\n' "${pack_output}" | awk 'NF { line = $0 } END { print line }')"
if [[ -z "${packfile}" ]]; then
  echo "npm pack did not report an output tarball" >&2
  exit 1
fi
tarball="${out_dir}/${packfile}"
mv "${packfile}" "${tarball}"

# The packed tarball is what npm publishes: check its contents, refuse a wasm
# stack below 8 MiB (typed parse), and run one turn from it in Node.
node scripts/smoke-packed-package.mjs "${tarball}"

echo "Built ${package_spec} package at ${tarball}"
