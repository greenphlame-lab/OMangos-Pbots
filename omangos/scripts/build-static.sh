#!/usr/bin/env bash
# Build the static (musl) binaries — realmd, vanilla-world and the mangos-admin client — inside the
# messense/rust-musl-cross image, which ships a complete musl toolchain. This is the supported way
# to static-link the remaining C native deps (jemalloc and the compression `-sys` crates) against
# musl; the workspace itself is FFI-free (ADR 0013) and compiles no C++.
#
# mangos-admin is here so a maintainer can build the client locally and scp it to a server that has
# no Rust toolchain. It needs none of the heavy native deps (`ring` is its only one), so on a host
# that already has a musl gcc it builds without Docker — `just admin-static`. This script is the
# fallback for hosts that don't.
#
# The host cargo registry is mounted so deps are not re-downloaded inside the container.
# Output: target/x86_64-unknown-linux-musl/release/{realmd,vanilla-world,mangos-admin}
set -euo pipefail

IMAGE="mangos-musl-builder"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# Build the toolchain image (musl-cross + protoc) once; Docker caches it after the first run.
docker build -t "${IMAGE}" -f "${REPO_ROOT}/scripts/Dockerfile.static" "${REPO_ROOT}/scripts"

exec docker run --rm \
  -v "${REPO_ROOT}:/home/rust/src" \
  -v "${CARGO_HOME:-$HOME/.cargo}/registry:/root/.cargo/registry" \
  -w /home/rust/src \
  "${IMAGE}" \
  cargo build --release --target x86_64-unknown-linux-musl -p realmd -p vanilla-world -p mangos-admin
