#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
target_dir="${CARGO_TARGET_DIR:-${repo_root}/target}"
cd "${repo_root}"

export RUSTFLAGS="${RUSTFLAGS:+${RUSTFLAGS} }--remap-path-prefix=${repo_root}=. --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=.cargo"

"${CARGO:-cargo}" build --locked -j 4 --release --target wasm32-unknown-unknown \
  --manifest-path "${repo_root}/Cargo.toml" -p weft-ffi
mkdir -p "${repo_root}/bindings/go"
source_wasm="${target_dir}/wasm32-unknown-unknown/release/weft_ffi.wasm"
package_wasm="bindings/go/weft.wasm"
if git ls-files --error-unmatch -- "${package_wasm}" >/dev/null 2>&1; then
  built_digest="$(python3 -c 'import hashlib, pathlib, sys; print(hashlib.sha256(pathlib.Path(sys.argv[1]).read_bytes()).hexdigest())' "${source_wasm}")"
  committed_digest="$(python3 -c 'import hashlib, pathlib, sys; print(hashlib.sha256(pathlib.Path(sys.argv[1]).read_bytes()).hexdigest())' "${package_wasm}")"
  if [[ "${built_digest}" != "${committed_digest}" ]]; then
    echo "release WebAssembly digest differs from a fresh build" >&2
    exit 1
  fi
else
  cp "${source_wasm}" "${package_wasm}"
fi
