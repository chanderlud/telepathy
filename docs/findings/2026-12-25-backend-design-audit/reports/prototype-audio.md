# Audio recommendations: prototype results

Source: 614213e1, in the throwaway worktree /home/coder/workspaces/telepathy-worktrees/backend-audit-proto-audio. Six local commits on a detached HEAD, nothing pushed. The patches in proto-audio/ apply in order with "git am".

## Result

All six work. Items 1 to 4 fix behaviour and add 373 production lines net. Items 5 and 6 remove 930. The total is 557 fewer production lines and 977 more test lines.

Lines include comments. Unit tests inside src/ count as tests (proto-audio/measure/count_lines.py).

| Item | Commit | Production | Tests | Other | Worth it |
|---|---|---|---|---|---|
| 1. Zero-sample requests, mute, bad samples | a9ca8a1f | +35 −8 | +208 −1 | | Yes, first |
| 2. One capture plan | a1659c8b | +251 −94 | +511 −9 | | Yes |
| 3. Processor exit report | 59750686 | +242 −94 | +608 −35 | +2 −2 | Yes, the largest behaviour change |
| 4. Statistics turn and overlay | c3b03a5d | +86 −45 | +86 −3 | | Yes, small. The fault has only been seen with an injected pause |
| 5. Plain Bytes | b8ba4a8b | +59 −445 | +22 −218 | +7 −10 | Yes, for the code removed |
| 6. Scalar conversions | c255f154 | +59 −603 | +112 −304 | +1 −332 | Yes |

## Checks

Run on the final code unless stated. Logs are in proto-audio/logs/.

| Check | Result |
|---|---|
| cargo fmt --check | clean |
| clippy, workspace, all targets | exit 0. The remaining warnings are style lints in tests and one example |
| Main suite, retries off | 475 passed, 2 skipped |
| telepathy-audio doc tests | 16 passed, 2 ignored |
| Core integration, retries off | 275 passed |
| Core integration, 10 stress iterations, retries off | 10 of 10 passed |
| telepathy_audio for wasm32, flags from web/build_web.sh, release | builds |
| telepathy_core for wasm32, same flags, cargo check | passes |
| clippy on each commit alone | exit 0 |
| The audit's six core tests on the final code | The control passes. The five that assert the old bugs fail, as they should |

After the fmt, clippy, main suite and single integration runs, one type alias in a test was folded into item 3. The stress run came after it.

## 1. Resampler requests for zero samples

A read of 0 counts as the end of the stream only when samples were asked for. While muted, each pass resets the resampler. That makes the next request ask for input, so the processor keeps reading, notices the end of the stream, and never sends audio captured before the unmute.

The four-line sketch was tested too. Both mute tests time out on it, because it spins.

**Design correction.** The NaN panic is wider than the audit says. rubato unwraps its inverse FFT, so one NaN sample panics the input thread on every target whenever the microphone is resampled, with or without noise suppression. The tests reproduce it on x86. The audit had it only for the denoiser on builds without AVX. Samples are therefore bounded before the resampler. An extreme finite value overflows the FFT the same way, so values are limited to 16 times full scale.

## 2. One capture plan

CapturePlan holds the device, the noise suppression model if it is on, the encoder effort and the announced header. It is immutable and shared by Arc. It replaces the local header in EarlyCallState and the early state in RoomState. The controller opens its input from the plan it was given, and every leg announces that same plan.

- A leg that negotiates before the room is published waits for the plan. It used to query the device by itself. The wait ends when the session stops or the join is dropped.
- The stream always encodes at the announced rate. If the system default microphone changes while the call rings, its audio is resampled. This needs item 1, which is why the audit was right that it failed before.
- The stale-input test still passes unchanged, with one rate query and no open.

**Design corrections.**

- The device lock must stay held through the rate query. My first version released it early, and a_failed_setup_on_a_replaced_session_leaves_the_call_to_the_new_one then failed in 6 of 15 runs. With the lock held it passed 30 of 30. The setups of a replaced session and its replacement rely on taking turns.
- A room now announces the codec it uses (on, variable bitrate, 5 bits). It used to announce the user's direct-call settings. Receivers in a room ignore those fields, so nothing changes for old peers.

## 3. Processor exit report

Both builders take on_exit, which receives Ok(DeviceEnded), Ok(ChannelClosed) or the error. A panic arrives as an error. Threads stay detached.

| Ending | Reported as a failure |
|---|---|
| Error or panic | Yes |
| Microphone stream ended while in use | Yes |
| Sink or source closed (hang-up, peer left) | No |
| Any ending after the stream was given up | No |

Two rules make this safe.

- **Order.** The report is sent before the processor lets go of its channel. Otherwise the controller can see a closed channel, retire the leg as a normal departure and discard the failure. The processors now borrow their sink or source for this reason.
- **Identity.** Each stream has a retirement mark, set when its helper drops. The room checks it again when it reads a report. With the mark disabled, a member who leaves while their output is failing ends the room for everyone locally, and the new test catches it.

**Limits.** A web build aborts on a panic, so it reports only the other endings. A processor that hangs without ending is not detected. The log events input_stream_error and output_stream_error in core became audio_stream_failed with a direction field.

## 4. Statistics

StatisticsPosts::begin returns a reporter, called before the collector is spawned. All overlay writes go through it under one short lock that also holds the turn. Beginning a turn clears the overlay, because the old call's own clear is then ignored.

The test in which the old collector first runs after the next call has started fails on the old code. Adding a turn check to each write would not have fixed it. The overlay values are still process-wide, so two handles in one process still share them. src/overlay/windows.rs is unchanged, and no Windows build was made.

## 5. Plain Bytes

Measured through the real input_processor, with a copy of core's packet code and a simulated transport that keeps four datagrams. Release build, best of 7, three runs.

| Per frame | Allocations | Bytes requested | Time |
|---|---|---|---|
| Raw, before | 2 | 988 | 306 to 341 ns |
| Raw, after | 2 | 1,924 | 232 to 237 ns |
| Encoded CBR, before | 3 | 1,012 | 21.0 to 22.2 µs |
| Encoded CBR, after | 2 | 668 | 20.8 to 21.6 µs |
| Playback, before and after | 0 | 0 | unchanged |

A room now builds one packet per frame and shares it between members. It used to build one per member. No live connection was measured, and neither was the allocator lock on the web.

## 6. Scalar conversions

| 480 samples, x86-64 (ns) | Before | After |
|---|---|---|
| Scale and truncate | 20 to 22 | 331 to 334 |
| f32 to i16 | 23 to 26 | 290 to 293 |
| i16 to f32 | 24 to 25 | 75 to 78 |
| RMS | 33 | 72 to 73 |
| Multiply (sound player) | 14 to 19 | 42 to 44 |
| **Conversions per input frame** | **76 to 79** | **694 to 701** |
| **Conversions per output frame** | **57 to 58** | **148 to 152** |

| For scale, whole input frame | Time |
|---|---|
| Encoding, CBR | 21 µs |
| Encoding, VBR | 31 µs |
| Noise suppression | 30 µs |
| Noise suppression and CBR | 42 µs |

A frame lasts 10,000 µs, so the added 0.6 µs is 0.006 % of one core. In V8 (node 24, x86) the web build gets faster. An input frame goes from about 463 to 370 ns and an output frame from 260 to 171 ns. ARM and Safari were not measured.

| Input | Scale | f32 to i16 | i16 to f32, multiply | RMS |
|---|---|---|---|---|
| NaN sample or factor | 0 | 0 | 0 | NaN |
| Infinity, out of range | limit of i16 | limit of i16 | ±1 | infinity |
| Zero | always +0 | 0 | sign follows the multiplication | +0 |
| Empty | | | | 0 (was NaN) |

**Design correction.** With these results the denoiser no longer needs the bound from item 1, so it now runs only before the resampler.

## Existing tests changed

| Test | Change | Reason |
|---|---|---|
| room_input_task_panic_clears_ownership_and_notifies_once | Expects "Microphone error", was "The call ended unexpectedly" | Deliberate. The cause is now known |
| 9 buffer_pool unit tests | Removed | The module is gone |
| 5 native and 5 wasm kernel comparison tests, wide_conversions_match_scalar_at_every_length | Removed | There is one implementation. Five new tests pin exact results over 481 samples |
| wide_i16_to_f32_stays_inside_the_shorter_slice (SEC-029) | Renamed with its function | Same assertions |
| Processor tests, registry tests, the statistics test | Call sites only | New signatures |

benches/x86_processing.rs and benches/wasm_processing.rs compared the kernels with each other and were removed.

## Not covered

- Real audio devices, a browser, Windows, macOS, iOS and Android.
- The Docker system tests.
- The Flutter app. No public telepathy_core function changed, so the bindings were not regenerated.

## Suggested order

1, then 2, then 3. Item 2 needs item 1 for resampling to the announced rate. Without item 1, item 3 would end calls from 22.05 kHz microphones that are silent today. Items 4, 5 and 6 are independent in purpose, though the patches here apply in sequence.
