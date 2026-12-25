# Audio prototype review

**Verdict: approve the production changes, with one test-only correction in `59750686`.** I found no confirmed production regression in `614213e1..c255f154`. The new muted hang-up test can assert before Bob's terminal event arrives. It failed once under the full suite, then passed 20 isolated stress iterations and a clean repeat of the full suite. The finding is therefore classified as artificial-schedule-only, not as a production regression.

Paths below are relative to `rust/`. `audio` means `telepathy-audio`, `core` means `telepathy-core`, and `int` means the corresponding integration-test directory.

## Ownership and data flow

`CapturePlan` is an immutable snapshot of the selected microphone, denoise model, encoder effort and announced `AudioHeader` (`core/src/internal/media/mod.rs:47-85`). Direct negotiations carry an `Arc<CapturePlan>` in `EarlyCallState`. A room registry publishes one plan to present and pending legs. `setup_input` opens from that plan and forces the processor output rate to the announced rate (`core/src/internal/media/audio.rs:93-164`). A changed default device can therefore open at a new rate without changing the negotiated format.

Each input and output owns a processor thread, device handle and channel endpoint. `ProcessorEnd` distinguishes device EOF from channel closure. The thread invokes `on_exit` before dropping the borrowed source or sink. `StreamReporter` sends failures over the owning call's unbounded channel. Its retirement flag is declared before the device handle in each helper, so normal teardown retires the stream before device EOF can look like a failure (`core/src/internal/media/audio.rs:328-445`). Room consumers also check the report's retirement flag when processing it. Direct calls have per-call channels and notification objects, which prevents an old stream from naming a replacement call.

Direct teardown cancels and joins network workers and statistics before dropping the device helpers (`core/src/internal/media/call_audio.rs:153-185`). Room output helpers retire per member. Processor threads remain detached, and a processor that hangs without returning remains outside this reporting mechanism.

`StatisticsPosts` now issues a reporter before spawning a collector. A short synchronous mutex orders the turn and overlay writes. The existing async `posting` mutex serializes frontend callbacks, while a watch slot carries only the latest sample (`core/src/internal/media/statistics.rs:18-179`). Frames are plain `Bytes`. Room uplink constructs one sequenced packet and clones it for members (`core/src/internal/media/connections.rs:137-179`). Allocation happens on processor or network workers, not in the CPAL or AudioWorklet callback. One scalar conversion implementation defines behavior on every target.

## Findings

### AR-01 · Low · The muted hang-up test reads Bob's terminal event too early

- **Classification:** artificial-schedule-only. This is a defect in the new test, with no demonstrated production regression.
- **Evidence:** `core/tests/core_integration_test/media/processor_exit.rs:361-370` waits for Alice and Bob's call slots to become idle, waits for Alice's microphone EOF, then immediately snapshots Bob's frontend states. Those waits do not order Bob's frontend callback. The first full head run failed at line 369 with `Bob is told of a hang-up only: []`, although its log shows Bob's controller finishing the remote hang-up. The same test passed 20 of 20 stress iterations, and the second full head run passed all 275 tests.
- **Cost:** a correct implementation can produce a red CI run. Retrying without fixing the wait would hide the race rather than remove it.
- **Change:** wait for Bob's empty, remote `CallEnded` with `wait_for_call_ended_contains` before taking the exact vector snapshot. Keep the existing assertion that Alice has no device-failure end and the microphone EOF observation. This changes only the test and does not alter the production verdict for commit 3.
- **Base control:** the base does not contain this test or processor-exit API. Its full 256-test integration suite passed. The remote hang-up settlement path was not rewritten by these commits, and the failure log shows settlement occurring before the premature assertion.

No high- or medium-severity findings remain. In particular, I did not reproduce a stale processor exit ending a new call, a retired room member ending the room, a capture-plan pitch mismatch, or finite-sample corruption from the scalar conversions.

## Verdict per commit

| Commit | Verdict | Reason and landing dependency |
|---|---|---|
| `a9ca8a1f` zero-input requests, mute and nonfinite samples | **Approve; land first.** | Zero-length resampler requests no longer masquerade as EOF. Mute drains input and resets buffered audio. Bounding protects the resampler and, at this commit, the denoiser. The rate, mute-position, EOF and nonfinite tests exercise the production processor. |
| `a1659c8b` shared capture plan | **Approve after commit 1.** | One immutable plan closes the announced-rate/open-rate gap for direct calls, rooms, cold pending joins and late members. Opening at a changed default rate relies on commit 1's resampler fix. Device-open failures retain the existing setup-error path. |
| `59750686` processor exit reporting | **Approve the implementation; fix AR-01 before landing.** | Exit is reported before channel closure, and retirement suppresses expected teardown. The focused direct, audio-test and room failure tests passed. The exact patch builds on commit 2's capture API and needs commit 1 so low-rate capture does not become a call failure. |
| `c3b03a5d` statistics turns and overlay | **Approve.** | Taking the turn before task spawn closes the never-polled collector case, and synchronous turn/overlay locking closes stale overlay writes. It is logically independent of the audio frame changes. The injected scheduling tests pass. The frontend `posting` mutex held across the callback already existed on the base and is not a regression here. |
| `b8ba4a8b` plain `Bytes` | **Approve after commit 3 in this stack.** | The pool and per-member packet construction disappear without moving allocation into device callbacks. `Bytes` preserves cheap room fan-out. Its purpose is independent, although this patch uses commit 3's processor-exit APIs. No standalone cherry-pick claim is made. |
| `c255f154` scalar conversions | **Approve after commit 5.** | Ordinary finite values are preserved, boundary and nonfinite results are pinned, and the shorter-slice guard remains. The simplification is substantial. ARM, Safari and slow-phone performance remain validation gaps, not measured regressions. |

## Test coverage changes

| Removed or changed coverage | Assessment |
|---|---|
| Nine buffer-pool unit tests | Appropriately removed with the pool. Existing processor, custom-I/O and room tests continue to exercise frame ownership and delivery. |
| Native and wasm kernel comparisons, plus `wide_conversions_match_scalar_at_every_length` | These compared implementations that no longer exist. Five exact-result tests now cover scaling, narrowing, widening, multiplication and RMS over 481 samples, including NaN, infinities, signed zero and limits. |
| `wide_i16_to_f32_stays_inside_the_shorter_slice` (SEC-029) | Renamed with the function and retains its unequal-length assertions and owned guard region. |
| `benches/wasm_processing.rs` and `benches/x86_processing.rs` | These benchmarked removed scalar/SIMD alternatives. The end-to-end `throughput_bench.rs` remains. Their deletion removes comparison tooling, so new platform performance claims need fresh measurements. |
| `room_input_task_panic_clears_ownership_and_notifies_once` | The expected message changes from generic unexpected termination to `Microphone error`, matching the new diagnostic. Exact-once and cleanup assertions remain. |
| New capture-plan and processor-exit integration tests | Useful real-path coverage of pitch, device changes, late room members, processor error/panic/EOF, muted hang-up, room failure and room rejoin. AR-01 is the one timing correction needed. |

## Checks and limits

| Check | Output |
|---|---|
| Audio package, nextest, benchmarks excluded | 178 passed |
| Capture-plan integration group | 10 passed, 265 skipped |
| Processor-exit integration group | 9 passed, 266 skipped |
| Statistics unit group | 3 passed, 254 skipped |
| Muted hang-up stress | 20/20 passed |
| Two initially timed-out tests, isolated together at head | 2 passed, 273 skipped |
| Full head integration, first run | 272 passed, 1 failed, 2 timed out. The failure is AR-01. The other two passed in isolation and in the repeat. |
| Full head integration, repeat | 275 passed in 58.140s |
| Full base integration control | 256 passed in 58.175s |

`devbox-disk check` was healthy before builds. The review worktree is restored to `c255f154`; all three worktrees are clean. No commits or pushes were made.

I did not run real audio devices, browsers, Windows, macOS, mobile targets, Flutter, wasm, Docker system tests, or fresh allocation and timing benchmarks. The prototype report's x86-64 and Node measurements and wasm builds were reviewed as author-supplied evidence, not independently reproduced. In particular, the plain-`Bytes` allocator behavior on the web and scalar conversion cost on ARM, Safari and slow phones are still unchecked. The statistics overlay is process-global, and no Windows overlay run was made.

## Considered and rejected

- **Statistics callback head-of-line blocking as a regression.** Rejected. The async `posting` lock and its await across `callback.post` are present on the base. Commit 4 improves turn placement and overlay ordering without introducing that behavior.
- **A stranded room from cancellation while awaiting a pending capture plan.** Rejected after tracing the handshake. Cancellation fails the wait and sends the existing room goodbye rather than establishing a half-configured call.
- **New `Bytes` allocation on a real-time device callback.** Rejected. CPAL and AudioWorklet write ring buffers; `Bytes` is created later on processor or network workers.
- **Treating the first full-suite timeouts as proven regressions.** Rejected. Both tests passed together in isolation, the repeat head suite was clean, and the base control was clean. One run of each does not establish frequency or a cause.
- **Keeping comparison tests for deleted pool and SIMD implementations.** Rejected. Behavioral conversion and frame-processing tests are the useful replacement. Performance validation is a separate remaining need.

## Coverage

“Full” means the complete final file, plus the relevant base version for deleted or compared code. “Diff” means every changed hunk with surrounding context. All changed production files and all newly added tests were read in full. Line counts are from `614213e1` and `c255f154`.

| File | Base | Head | Review |
|---|---:|---:|---|
| `audio/Cargo.toml` | 90 | 82 | Diff |
| `audio/README.md` | 302 | 301 | Diff |
| `audio/benches/throughput_bench.rs` | 365 | 364 | Full |
| `audio/benches/wasm_processing.rs` | 97 | 0 | Full |
| `audio/benches/x86_processing.rs` | 225 | 0 | Full |
| `audio/examples/custom_channel.rs` | 60 | 59 | Diff |
| `audio/examples/mpsc_channel.rs` | 38 | 37 | Diff |
| `audio/src/adapters.rs` | 87 | 86 | Full |
| `audio/src/error.rs` | 598 | 603 | Full |
| `audio/src/internal/buffer_pool.rs` | 455 | 0 | Full |
| `audio/src/internal/mod.rs` | 26 | 25 | Full |
| `audio/src/internal/processing.rs` | 922 | 82 | Full |
| `audio/src/internal/processor.rs` | 345 | 365 | Full |
| `audio/src/internal/state.rs` | 354 | 314 | Full |
| `audio/src/internal/thread.rs` | 56 | 92 | Full |
| `audio/src/io/input.rs` | 730 | 733 | Full |
| `audio/src/io/mod.rs` | 59 | 74 | Full |
| `audio/src/io/output.rs` | 349 | 360 | Full |
| `audio/src/io/traits.rs` | 51 | 50 | Full |
| `audio/src/lib.rs` | 266 | 262 | Full |
| `audio/src/player.rs` | 2038 | 2038 | Full |
| `audio/tests/audio_integration_test/common.rs` | 429 | 422 | Full |
| `audio/tests/audio_integration_test/custom_io.rs` | 108 | 238 | Full |
| `audio/tests/audio_integration_test/processing.rs` | 42 | 151 | Full |
| `audio/tests/audio_integration_test/processors.rs` | 983 | 1189 | Full |
| `core/src/internal.rs` | 739 | 738 | Full |
| `core/src/internal/call/controller/mod.rs` | 610 | 607 | Full |
| `core/src/internal/error.rs` | 660 | 675 | Full |
| `core/src/internal/media/audio.rs` | 506 | 582 | Full |
| `core/src/internal/media/call_audio.rs` | 182 | 187 | Full |
| `core/src/internal/media/connections.rs` | 584 | 520 | Full |
| `core/src/internal/media/controls.rs` | 333 | 333 | Full |
| `core/src/internal/media/mod.rs` | 67 | 122 | Full |
| `core/src/internal/media/statistics.rs` | 269 | 391 | Full |
| `core/src/internal/room/controller.rs` | 702 | 708 | Full |
| `core/src/internal/room/join.rs` | 284 | 282 | Full |
| `core/src/internal/room/mod.rs` | 109 | 110 | Full |
| `core/src/internal/room/registry.rs` | 729 | 833 | Full |
| `core/src/internal/session/negotiation/incoming.rs` | 653 | 661 | Full |
| `core/src/internal/session/negotiation/mod.rs` | 186 | 205 | Full |
| `core/src/internal/session/negotiation/outgoing.rs` | 583 | 586 | Full |
| `core/src/internal/session/negotiation/room_handshake.rs` | 183 | 183 | Full |
| `core/tests/core_integration_test/media/capture_plan.rs` | 0 | 454 | Full |
| `core/tests/core_integration_test/media/mod.rs` | 5 | 7 | Full |
| `core/tests/core_integration_test/media/processor_exit.rs` | 0 | 434 | Full |
| `core/tests/core_integration_test/room/lifecycle.rs` | 4132 | 4132 | Diff |

## Summary

The six production changes are approved. No production regression was confirmed. `a9ca8a1f` should land first, followed by the capture plan and processor-exit reporting. The remaining commits are sound in purpose, with the literal stack dependencies described above.

The sole finding is AR-01, low severity and artificial-schedule-only. In `59750686`, the new muted hang-up test must wait for Bob's remote terminal callback before asserting its exact contents. Its first full-suite failure observed an empty vector too early. It subsequently passed 20 stress runs and the repeated full suite. No production code needs to change for this finding.

Verification passed 178 audio tests, 10 capture-plan tests, 9 processor-exit tests and 3 statistics tests. The repeated head integration suite passed all 275 tests, and the base control passed all 256. The first head run's other two timeouts passed in isolation and on repeat, so they are not reported as regressions.

The main residual risks are unmeasured ARM, Safari and slow-device performance, web allocator behavior, and real-device/browser/Windows validation. Removed pool and SIMD tests were implementation-specific. Behavioral conversion, processor and lifecycle assertions remain or were expanded.
