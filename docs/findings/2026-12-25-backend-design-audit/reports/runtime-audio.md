# Reproductions for the review of phase1/audio.md

Worktree: /home/coder/workspaces/telepathy-worktrees/backend-audit-audio (detached at 614213e1, nothing committed).
Apply with `git apply repro-audio.patch` on 614213e1. Every test passes on that commit and asserts the behaviour it names.

| File | What it is |
|---|---|
| repro-audio.patch | All added tests, examples and exploration code (no `src/` change) |
| audio-tests.log | `cargo nextest run --manifest-path rust/Cargo.toml -p telepathy-audio --test audio_integration_test audit_repro` (7 tests) |
| core-tests.log | `cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing media::audit_audio_repro --no-fail-fast --stress-count 3` (6 tests, 3 iterations) |
| exploration.log | `cargo test -p telepathy-audio --test audio_integration_test audit_explore -- --nocapture --test-threads=1`: frames delivered per second for device and remote rate pairs, resampler request sizes, resampler build time by remote rate |
| fix-sketch-zero-length-read.patch / .log | Four-line change to `input_processor` and the full telepathy-audio suite with it: 192 pass, the two tests that assert the bug fail |
| alloc.log | `cargo run --release -p telepathy-audio --example audit_alloc` (AUDIO-04) |
| simd-x86_64-exhaustive.log | `target/release/examples/audit_simd exhaustive`: every f32 bit pattern through each kernel (AUDIO-07) |
| simd-x86_64-timing.log | `target/release/examples/audit_simd timing`, three runs |
| scalar-probe/ | Standalone crate with the scalar bodies and wasm kernels copied verbatim, for targets where telepathy-audio's own examples do not link here |
| aarch64-probe.sh / .log | aarch64 codegen of the scalar bodies and a sampled comparison under qemu-aarch64 |
| wasm-probe.sh / wasm-probe.mjs / .log | wasm32 codegen with and without simd128, timing and an exhaustive comparison in node v24 |
| wasm-build.sh / .log | `telepathy-audio` built for wasm32-unknown-unknown with the flags from web/build_web.sh |
| remote-rate-cost.log | Resampler build time for remote rates above the wire limit |
| superseded/ | Earlier runs of the core tests, before the two noise-suppression tests were added |
