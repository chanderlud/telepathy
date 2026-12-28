#!/usr/bin/env bash
# Builds the WebAssembly core into web/pkg. Run it from the repository root.
set -euo pipefail

./web/fetch_fallback_fonts.sh
export RUSTUP_TOOLCHAIN=nightly-2026-11-29
rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --component rust-src
export RUSTFLAGS="-Ctarget-feature=+atomics -Ctarget-feature=+bulk-memory -Ctarget-feature=+simd128 -Clink-args=--shared-memory -Clink-args=--max-memory=1073741824 -Clink-args=--import-memory -Clink-args=--export=__heap_base -Clink-args=--export=__wasm_init_tls -Clink-args=--export=__tls_size -Clink-args=--export=__tls_align -Clink-args=--export=__tls_base"
wasm-pack build -t no-modules -d ../../web/pkg \
--no-typescript --out-name telepathy_core rust/telepathy-core -- -Z build-std=std,panic_abort
