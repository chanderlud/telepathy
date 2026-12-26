# AUDIO: independent verification

Source at `614213e1`, matching the report. Cited lines were opened in the audited checkout. Tests and measurements ran in a separate worktree at the same commit (`telepathy-worktrees/backend-audit-audio`, nothing committed). Patches, scripts and logs are in `phase3/repro-audio/` and `COMMANDS.md` there lists each command with its log.

Paths are relative to `rust/telepathy-audio/src/` unless they start with `core/`, which stands for `rust/telepathy-core/src/internal/`.

## Scope and overall assessment

The report's direction holds for eight of ten findings. Four of its specific claims are wrong and change what should be built.

1. AUDIO-04 calls `BytesMut::clone().freeze()` zero-copy. It allocates and copies on every frame.
2. AUDIO-06 proposes to resample the input to the advertised rate. That path ends the input processor after two to five frames for most rate pairs that involve 44.1 kHz, and the proposal also loosens the wire check so that a peer can size the receiver's FFT.
3. AUDIO-07 says the AVX kernels and the scalar casts agree by definition. They disagree on 830 million bit patterns today, and the proposed scaler rewrite changes the result for NaN on every target.
4. AUDIO-01 proposes a `Drop` that joins the processor thread. Every mock host in the repository keeps its processor running after the handle drops, so that join does not return.

Two defects surfaced that the report does not contain. Both are reachable without injected errors and both end a call's outgoing audio with no report (AUDIOX-01 and AUDIOX-02 below).

## Tests written

All pass on `614213e1`. Core tests ran three times in a row (`core-tests.log`, 6 tests, 3 of 3 iterations pass). Audio tests are in `audio-tests.log` (7 pass).

| Test | Shows |
|---|---|
| `media::audit_audio_repro::audit_audio_01_failed_input_processor_leaves_a_connected_call_silent` (core) | Alice's `read_into` returns `Err` mid-call. Her thread stops reading, Bob's speaker gets no more writes, and for five seconds neither side receives `CallEnded`. Alice's last state is `Connected`. |
| `…audit_audio_01_call_from_a_22050_hz_microphone_with_noise_suppression_is_silent` (core) | No injected error. The processor returns `Ok(())` after three frames and four reads. The call connects and stays connected. |
| `audit_repro::audio_01_failed_input_processor_reports_to_nobody`, `…failed_output_processor_looks_like_a_closed_channel` (audio) | Through the public builders with `MockAudioHost`. `on_error` never fires and the handle stays usable. |
| `audit_repro::audio_01_processor_keeps_running_after_its_handle_drops_on_a_mock_host` (audio) | The processor is still reading 500 ms after `drop(handle)`. |
| `…audit_audio_06_microphone_switched_while_ringing_is_sent_at_a_rate_nobody_advertised` (core) | The host is asked for the default device's rate (48 kHz) before the offer and opens the headset (16 kHz) after the answer. Bob writes 480 samples per frame. The control test, with the headset chosen first, makes Bob write 1440. |
| `…audit_audio_06_noise_suppression_switched_off_while_ringing…` and `…switched_on_while_ringing…` (core) | The noise suppression flag is the second input to the rate rule and is also read twice. Both directions diverge. |
| `audit_repro::audio_06_frames_encoded_at_16000_play_three_times_too_high_when_48000_was_advertised` (audio) | A 440 Hz tone is heard at about 1320 Hz. With `output_sample_rate(48_000)` it is heard at 440 Hz. |
| `audit_repro::audio_06_resampling_a_48000_hz_device_to_an_advertised_44100_ends_after_five_frames` (audio) | The proposed repair path through the production `RingBufferInput`. |
| `audit_repro::audio_07_one_nan_sample_panics_the_denoiser_on_the_scalar_path_only` (audio) | Passes in debug and release. |

## Findings

### AUDIO-01: confirmed with changes

**Evidence.** Every cited line supports the claim. `io/input.rs:491-504` and `io/output.rs:273-285` log and drop the result, the handles have no `Drop`, and `io/output.rs:306-307` documents a join that does not exist. One supporting example does not hold. The report says a rubato rejection for a device rate ends the thread before the first frame. `resampler_factory` accepted every one of 20 device rates from 8 kHz to 768 kHz and 12 remote rates across four device rates (`exploration.log`). Core's `KanalSink` maps every send failure to `Closed` (`core/media/audio.rs:387`), so `DataSinkFailed` is unreachable from core as well. I found no production path that takes the `Err` branch.

**The class is reachable through two other exits.** The processor returns `Ok(())` on a zero-length read (AUDIOX-01), and it panics on a NaN sample on targets that run the scalar scaler (AUDIOX-02). The proposal's `Exited` event therefore carries more weight than `Processor(Error)`, and core must treat `Exited` before its own stop as a failure. The report does not say that.

**Breaking the proposal.**

- Join in `Drop`. `MockAudioHost::open_input` returns a clone of its input and `()` as the stream (`devices/mock_host.rs:80`), and `MockAudioInput`, the CLI's `SequencedInput` and the core tests' `ControlledInput` never return 0. Dropping the stream signals nothing. While muted the processor never reaches the sink either (`internal/processor.rs:125-128`), so the join waits forever. The test above shows the thread alive after the drop.
- Field order. `InputHelper` and `OutputHelper` declare `_handle` before their channel end (`core/media/audio.rs:334-337, 353-356`). A call that ends before `connect` drops the handle while its own `kanal::Sender` is alive, and the output processor is parked in `recv()`. `RoomConnection` drops `_output` before `handle` (`core/room/controller.rs:36-42`), and dropping a `JoinHandle` leaves the network task holding the sender.
- The joins would run on a tokio worker inside `CallAudio::stop`.
- A panic produces no event in the proposed thread closure. On wasm the build is `panic=abort` (`wasm-build.log` prints `panic="abort"` for the flags in `web/build_web.sh`), so the worker traps and the exit slot is never written.

**Smaller version.** Keep the threads detached. Give both builders one exit callback, `on_exit(impl FnOnce(Result<(), Error>) + Send)`, called from the thread closure around `catch_unwind`. Core forwards an exit that arrives before its own stop as an `AudioStreamError`, through the sender it already holds. About 25 lines in the crate and 15 in core, with no change to `Drop`, and it closes all three exits on native. Fix the two doc comments.

**Size.** The report's +40 to +60 in the crate is plausible for its design. The smaller version adds about 40 lines in total.

### AUDIO-02: confirmed with changes

**Evidence.** All cited lines support the claims. The player's callback notifies inside the per-frame loop (`player.rs:823-851`). On Linux `std::sync::Condvar::notify_one` always calls `futex_wake` (`library/std/src/sys/sync/condvar/futex.rs:22-25`), so the real-time thread makes one system call per frame, 48,000 per second at 48 kHz, while a sound plays. The player's writer still waits without a bound (`player.rs:604`).

**Breaking the proposal.**

- `Reader::read_exact` is the only read the proposal lists, and it blocks. Two of the five ring consumers are device callbacks (`devices/cpal_host.rs:576-662` and `player.rs:821-864`). They need a non-blocking read and must never reach the timed wait.
- `write_best_effort` returning `Err(Closed)`, combined with AUDIO-01's reporting, turns an ordinary teardown into an error whenever the stream drops before the source closes. `RoomConnection`'s field order does exactly that. The writer needs to know that its owner closed it.
- The `closed` flag repeats what `is_abandoned()` already reports.
- The two fades share less than the report implies. The call callback fades in and out, re-arms on every underrun and fills all channels with one mono sample (`cpal_host.rs:598-661`). The player holds the last interleaved frame while its processor runs, fades once and then signals `output_finished` (`player.rs:824-861`). `Fade { last, remaining }` covers the fade-out half.

**What the proposal gets right.** `read_exact -> Result<usize, Closed>` removes the "0 means end-of-stream" contract, which is a live bug (AUDIOX-01).

**Smaller version.** Move the player's `notify_one` out of the frame loop, give its writer the 50 ms bound, and make end-of-stream explicit in `AudioInput`. Leave the fades alone.

**Size.** The removed ranges add up as stated (113 + 43 + 83 lines plus fade state). The added side needs the non-blocking read and the owner-closed state, so net removal is closer to 60 to 100 than 110 to 140. I did not write the replacement.

### AUDIO-03: confirmed with changes

**Evidence.** `lib.rs:240-245`, the seven `pub unsafe fn` and the dead `test-internals` feature are as described. Two statements are wrong. The three scalar functions are what `wide_*` call on every target without AVX (`internal/processing.rs:98, 130, 170`), so they are the production path on aarch64. Core imports no `SeaEncoder`, `SeaDecoder`, `EncoderSettings` or `SeaFileHeader` (the only `sea` import is `rust/telepathy-core/src/types.rs:20`).

**Breaking the proposal.** Moving 2,350 lines of integration tests into `src/` contradicts the repository's own layout rule (the rust-testing skill names one integration binary per crate) and the AGENTS.md preference for integration tests. `telepathy_core` exposes `pub mod internal` for the same reason (`rust/telepathy-core/src/lib.rs:14`), so this is a workspace convention. A throughput bench on `MockAudioInput` would time `thread::sleep` (`devices/mock_host.rs:128-131`), so it needs its own input type.

**Smaller version.** Re-export the five names core uses at stable paths, make `internal::processing` private so no dependent can call a kernel, and delete `test-internals`. Decide on feature-gated visibility for the rest together with core's `integration-testing`.

### AUDIO-04: confirmed with changes

Measured with a counting allocator, steady state over 200,000 frames, release build with the workspace profile (`alloc.log`).

| Path, per frame | Allocations | Bytes requested | Copies of the payload | ns |
|---|---|---|---|---|
| Today, input: pool acquire, fill, freeze, drop | 0 | 0 | 1 copy and 1 zero-fill of 960 B on return | 56 |
| Today, audio test: `clone_inner().freeze()` | 1 | 960 | 2 copies and 1 zero-fill | 59 |
| Report's wording: kept `BytesMut`, `.clone().freeze()` | 1 | 960 | 2 copies | 35 |
| `Bytes::copy_from_slice` | 1 | 960 | 1 copy | 23 |
| 64 KiB `BytesMut` arena, `split().freeze()` | 0.03 | 964 | 1 copy | 28 |
| Today, core packet (pool, `prepare_packet`, clone) | 2 | 988 | 1 zero-fill of 964 B and 1 copy | 69 to 93 |
| Report's packet, `Vec::with_capacity(964)`, raw 960 B payload | 1 | 964 | 1 copy | 40 |
| Report's packet, same call, encoded 362 B payload | 2 | 988 | 1 copy | 27 |
| `Vec::with_capacity(4 + len)` | 1 | 366 or 964 | 1 copy | 22 to 35 |

**What this establishes.**

- `BytesMut::clone()` is a deep copy. The replacement as worded costs one allocation and one extra copy per frame.
- Core's packet pool serves 8 of 1000 packets, as the report says. Each later packet costs two allocations, the 964-byte buffer and the `Shared` header that the first clone of a frozen buffer allocates. The transport is simulated here. `noq-1.5.0/src/connection.rs:691-697` pushes the datagram onto `outgoing` under the connection lock, so the clone is alive when the sender's handle drops.
- `Bytes::from(Vec)` allocates a second block whenever length and capacity differ. A fixed capacity of 964 therefore costs two allocations for every encoded frame. Use the exact length.
- A correct replacement (`Bytes::copy_from_slice` in the processor, exact-capacity `Vec` in core) makes two allocations per frame end to end. Today's path also makes two. The arena makes about 0.06.
- Every variant costs under 100 ns per frame. The case for removal is the 455 lines and the sink signature.

**Breaking the proposal.** The processor thread is a parked worker, so allocating there breaks no real-time rule. The encoder already keeps a scratch `Vec` and copies it out (`sea/encoder.rs:126-133`). On wasm one more allocation per 10 ms goes through the allocator lock shared with the main thread, which I did not measure. "Use-after-free-class bugs" is too strong, because `freeze(self)` consumes the buffer and the four `expect` calls cannot fire.

**One more saving the report missed.** `DynamicConnection::send` builds one packet per connection with the same sequence number (`core/media/connections.rs:189-205`). With plain `Bytes` it can build one and clone it.

**Size.** 455 lines for the module plus the plumbing matches the stated 480 to 500.

### AUDIO-05: confirmed with changes, size overstated

**Evidence.** The f32-only stream, the lenient device lookup, the volume read once and the FRB round trip are as cited. One line is wrong. `Telepathy::new` wraps the player's `Arc<Host>` (`rust/telepathy-core/src/flutter.rs:61-73`, `devices/cpal_host.rs:77`), so the Flutter app has one cpal host. The round trip exists to share it.

**Breaking the proposal.** The player writes interleaved frames for every output channel, and the call callback fills every channel from one mono sample (`cpal_host.rs:616, 629`). A shared ring also needs the player's hold-last underrun policy and its end-of-playback signal. What can be shared is the ten-format dispatch and the device lookup. The proposed fallback probe adds a device query per sound. The F32 refusal remains unobserved.

**Smaller version.** Fold `SoundPlayer` into `Telepathy` and drop `ArcHost`, `host()` and the second device setter. That is independent of the stream code and carries the API benefit.

**Size.** The crate removal is closer to 80 to 120 lines than 180 to 220, because the callback bodies stay separate. That figure is my estimate and nothing was built.

### AUDIO-06: confirmed with changes

**Evidence.** The three validation rules and the duplicated rate rule are as cited. The divergence is real and wider than stated. `setup_call` and `setup_input` each read the device id and the noise suppression flag (`core/media/audio.rs:109, 146, 227, 234`), and the window between them lasts as long as the callee's phone rings. The comment on `set_denoise` says the flag does not affect the current call (`rust/telepathy-core/src/internal.rs:649`), which is false for a call that has been offered.

**Breaking the proposal.**

- The repair path does not work. Resampling the input uses `FixedSync::Output`, where the resampler asks for zero frames whenever it holds enough, and the processor reads that as end-of-stream (AUDIOX-01). Frames delivered from one second of input (`exploration.log`): 48000 to 44100 gives 5 of 91, 16000 to 44100 gives 2, 96000 to 44100 gives 5, 44100 to 32000 gives 3 of 66, 44100 to 96000 gives 3 of 200.
- The builder ignores the knob when noise suppression is set (`io/input.rs:343, 470-471`). An offer at the device rate followed by switching suppression on still diverges.
- Replacing the range in `AudioHeader::is_valid` with a non-zero check lets the peer choose any `u32`. The output resampler's FFT is sized by `rate / gcd(rate, device rate)`. Build time is 31 ms at 127,999 Hz, 269 ms at 1,000,003 Hz and 1.19 s at 4,000,037 Hz (`remote-rate-cost.log`), linear in the rate, inside the output processor thread. This is the class SEC-011 and SEC-012 closed for files. Memory was not measured.

**Smaller version.** Store the device id and the suppression flag that `setup_call` read in `EarlyCallState`, and have `setup_input` use those. That is 10 to 15 lines in core, needs no resampling and closes all three windows, including a direct call that reuses a room's early state (`core/media/audio.rs:302-305`). Keep an upper bound on the wire rate.

### AUDIO-07: confirmed with changes

**Count.** There are eleven kernels, seven for x86 and four for wasm. wasm has no RMS kernel, although the module table lists one (`internal/processing.rs:17`).

**Timing at 480 samples**, baseline x86-64 build, Ryzen 9 5900XT, best of 25 batches, three runs within 4 % (`simd-x86_64-timing.log`).

| Per 480-sample frame | Ships today | Current scalar | Report's rewrite |
|---|---|---|---|
| scale, truncate, clamp | 23 ns | 590 ns | 352 ns |
| f32 to i16 | 26 ns | 282 ns | 303 ns |
| i16 to f32 | 25 ns | 61 ns | |
| RMS | 33 ns | 58 ns | |
| multiply and clamp (player) | 16 ns | 37 ns | |
| Input frame total | 80 ns | 925 ns | 705 ns |
| Output frame total | 58 ns | 119 ns | |

For scale, RNNoise takes 30 µs per frame and SEA encoding takes 25 µs (CBR), 38 µs (VBR) or 142 µs (VBR at the recommended effort). The report's microbenchmark holds. Removing the x86 kernels costs under 0.9 µs per input frame, 0.009 % of a core.

**Edge values**, every f32 bit pattern (`simd-x86_64-exhaustive.log`).

| Comparison | Patterns that differ | Where |
|---|---|---|
| Rewritten scaler and `scalar_float_scaler` | 16,777,214 by value, about 950 million by bit pattern | NaN becomes 0 where scalar keeps NaN. Results in (-1, 0] become +0.0 where scalar gives -0.0 |
| `avx_float_scaler` and scalar | 16,777,214 | NaN becomes -32768 |
| Rewritten scaler and `avx_float_scaler` | 16,777,214 | 0 and -32768 for NaN |
| Rewritten f32 to i16 and `f as i16` | 0 | |
| `f32_to_i16_simd` (AVX2) and `f as i16` | 830,472,191 | Values of 2^31 and above and +inf give -32768 where scalar gives 32767. NaN gives -32768 where scalar gives 0 |
| `wide_i16_to_f32` with a NaN scale | every sample | AVX2 gives 1.0, scalar gives NaN |
| `calculate_rms` and the scalar sum | 6,878 of 20,000 random frames | last bits, relative error up to 2.3e-7 |

The statement that the AVX rounding and the `as i32` cast "agree by definition" is false, and so is the comment at `internal/processing.rs:447`. The existing equality tests use values inside ±0.5 with a factor of 2 and compare RMS within a tolerance, so they cover none of this. The AVX-512 kernels did not run on this CPU. By the instruction's definition `_mm512_cvt_roundps_epi32` returns `0x80000000` for out-of-range input, so `avx512_float_scaler` should give -32768 for values of 2^31 and above.

**aarch64 today.** No kernel is compiled there. The scalar bodies become one-sample loops with inline `frintz` and `fcvtzs`, no library calls and no NEON vector code (`aarch64-probe.log`). Phones and Apple Silicon already run what the report proposes for x86. On that path one NaN sample panics RNNoise (AUDIOX-02), and the rewritten scaler removes that. Timing under qemu would mean nothing, so there is none.

**wasm.** `telepathy-audio` builds for `wasm32-unknown-unknown` with the web flags. `f32::trunc` compiles to the `f32.trunc` instruction with and without `simd128`, so the report's "libm call" is wrong, and `as i32` compiles to `i32.trunc_sat_f32_s` as it says. In node v24 (`wasm-probe.log`) three of the four hand-written kernels are slower than the scalar bodies.

| Per 480-sample frame, V8 on x86 | v128 kernel today | Current scalar | Report's rewrite |
|---|---|---|---|
| scale, truncate, clamp | 274 ns | 97 ns | 142 ns |
| f32 to i16 | 175 ns | 713 ns | 192 ns |
| i16 to f32 | 223 ns | 106 ns | |
| multiply and clamp | 177 ns | 85 ns | |

With the scalar scaler and the rewritten narrowing an input frame costs about 350 ns against 508 ns today, and an output frame 165 ns against 281 ns. The wasm kernels can go in the same change. This is one engine on x86. ARM browsers and Safari were not measured. On wasm the rewritten scaler matches the v128 kernel on all 2^32 patterns.

**Changes to the proposal.** State the NaN behaviour change (0 on every target) and add tests for NaN, both infinities, values beyond 2^31 and -0.0, because the current tests would not notice. The f32 to i16 rewrite is worth keeping only if the wasm kernel goes, since it is 20 ns slower on x86 and 520 ns faster on wasm. Removal reaches about 900 lines with the wasm kernels and `benches/wasm_processing.rs`.

### AUDIO-08: confirmed with changes

Confirmed by search: `try_recv` has no caller in either processor, the four `SeaError` variants are never built, `BitPacker::{push, finish, reset}` are used by one bench and unit tests, and core calls neither the per-direction device lists nor `output_sample_rate`.

Four items need correcting.

- `_stream` is `None` on wasm (`io/input.rs:614`).
- The `position` branch is reachable through the public `AudioInput` trait, whose contract allows short reads, and the crate's own test inputs return a short final read. The same lines hold the zero-length defect. The contract needs fixing before anything is deleted.
- The two config structs are the builders' storage. They can become private, which removes the re-exports and no body lines.
- The handle methods are the API that `README.md:56-58, 105-106` and `lib.rs:97-125` document, so the removal includes those examples.

**Size.** About 230 to 270 lines in the crate, against the stated 300 to 340.

### AUDIO-09: overstated

The four `cfg_attr` lines in `core/media/audio.rs` (59, 77, 94, 213) mark `call_slot` and `owner` as unused on native. They exist because the web microphone is staged in the call slot, and they stay after the change. What goes is four `cfg` lines (`devices/mod.rs:58`, `devices/mock_host.rs:74`, CLI `stalls.rs:254`, core tests `common.rs:797`). In exchange the cpal host gains a method that always fails on wasm, which replaces a compile-time absence with a runtime error. The wasm build confirms the present shape and prints one warning that the mock's `input` field is never read there. The `sample_rate()` accessor is the part worth doing.

### AUDIO-10: confirmed

All six cited passages say what the report says. Three more belong on the list. The table at `internal/processing.rs:17` gives wasm an RMS kernel. The comment at `internal/processing.rs:447` claims the AVX2 conversion matches `as i16`. `internal/thread.rs:14-19` says `safe_spawn` catches a spawn panic on wasm, which a `panic=abort` build cannot do.

## Additional findings

### AUDIOX-01: A resampler request for zero frames ends the input processor with `Ok(())`

`internal/processor.rs:114-122` reads `input_frames_next()` samples and treats a read of 0 as end-of-stream. In `FixedSync::Output` mode rubato returns 0 whenever it already holds a full output frame. For 22,050 Hz to 48,000 Hz the fourth request is for 0 (`exploration.log`). `RingBufferInput::read_into` returns `Ok(0)` for an empty slice, and the processor logs at debug level and returns.

Reachable today with noise suppression on and a 22.05 kHz or 11.025 kHz microphone. The call connects and the peer hears 30 ms. The core test above shows it end to end. Device rates of 8, 16, 24, 32, 44.1, 88.2, 96, 176.4 and 192 kHz are unaffected because 480 output frames are a whole number of resampler blocks for them.

A four-line guard that skips the read when nothing is requested fixes every pair tried (`fix-sketch-zero-length-read.patch`). With it the crate's 194 tests give 192 passes, and the two failures are the tests that assert the defect.

### AUDIOX-02: One NaN sample panics the input processor on targets without the AVX kernel

`scalar_float_scaler` keeps NaN because `f32::clamp` returns NaN. nnnoiseless then fails its inverse FFT and panics at `features.rs:304` (`expect("inverse real FFT failed")`), in debug and release. The thread ends through the panic path that AUDIO-01 describes, with noise suppression on, on aarch64 and on x86 without AVX. The AVX kernel maps NaN to -32768 and the wasm kernel maps it to 0, so desktop x86 and the web build survive. I did not establish how often a capture backend delivers NaN.

### AUDIOX-03: The wire rate rule excludes working devices and admits rates that cannot be played

`AudioHeader::is_valid` is exclusive at both ends (`core/messages.rs:206-211`). With noise suppression off the local header carries the device rate, so an 8 kHz, 176.4 kHz or 192 kHz microphone produces a header the peer rejects. This is read from the code and was not run. Inside the range, a rate coprime to the device rate is accepted and plays badly. At 48,001 Hz the output resampler reports a delay of 24,000 frames, and at 47,999 Hz it writes 48,000 samples at once into a ring of 9,600.

### Corrections outside the numbered findings

- The overview's line counts are off. `src/` is 12,848 lines and `tests/` is 2,350. The total of 17,129 and the coverage table are right.
- `safe_spawn` is listed under good designs. Its `catch_unwind` is inert in the web build for the reason given under AUDIO-10.

## Not checked

- AVX-512 kernels were not executed.
- No aarch64 timing, and no wasm timing outside V8 on x86.
- The F32-only device claim in AUDIO-05.
- Pool recycling against a live QUIC connection. The transport was simulated and the queueing was read in `noq`.
- Memory use of the resampler at large remote rates.
- I read the files the findings cite and their callers. I did not read all 60 files of the crate, so the coverage table was not re-verified beyond its line counts.

## Verdict table

| Finding | Verdict | Main change |
|---|---|---|
| AUDIO-01 | Confirmed with changes | No join in `Drop`. One exit callback, and an exit before stop counts as a failure |
| AUDIO-02 | Confirmed with changes | Callbacks need a non-blocking read, owner-closed must differ from device loss, fades stay separate |
| AUDIO-03 | Confirmed with changes | Re-export five names and hide the kernels. Keep the integration binary |
| AUDIO-04 | Confirmed with changes | `clone().freeze()` copies. Use `copy_from_slice` or an arena and exact-capacity packets |
| AUDIO-05 | Confirmed with changes, size overstated | Do the FRB fold on its own. One host already |
| AUDIO-06 | Confirmed with changes | Snapshot device and suppression flag in `EarlyCallState`. Keep a wire bound |
| AUDIO-07 | Confirmed with changes | Remove x86 and wasm kernels together, state the NaN change, add edge tests |
| AUDIO-08 | Confirmed with changes | Four items corrected, about 250 lines |
| AUDIO-09 | Overstated | Keep only the accessor |
| AUDIO-10 | Confirmed | Three more passages |
| AUDIOX-01 | New, reproduced | Zero-length read ends the input processor |
| AUDIOX-02 | New, reproduced | NaN panics the denoiser on the scalar path |
| AUDIOX-03 | New, partly measured | Wire rate rule |

## Summary

The audit is right about where the audio crate carries weight it does not need, and eight of its ten findings stand once corrected. AUDIO-09 is overstated and AUDIO-10 is a documentation list.

The two claims I was asked to test hold. A processor that fails leaves a connected call silent with no report, shown through the public handle with two real clients. The advertised and encoded rates differ when the input device or the noise suppression flag changes while the callee's phone rings, shown in both directions with a mock host, and a tone is heard three times too high.

The two numbers I was asked to check come out as follows. The buffer pool replacement in AUDIO-04 is described incorrectly, since `BytesMut::clone().freeze()` allocates and copies each frame. Measured, today's send path makes two allocations per frame because core's packet pool recycles 8 packets in 1000, and a correct replacement also makes two, or about 0.06 with an arena. The AUDIO-07 microbenchmark reproduces at 480 samples, with x86 kernels saving under 0.9 µs per frame against 30 µs for RNNoise. The rewrite is not output-identical. It turns NaN into 0 where the scalar code keeps NaN and the AVX code gives -32768, and the existing kernels already disagree with scalar on 830 million bit patterns. aarch64 builds run the scalar loops today. In V8 the wasm kernels are slower than scalar code for three of four operations, so they can be removed in the same change.

Three proposals would cause harm as written. The joining `Drop` in AUDIO-01 hangs with every mock host and with two field orders in core. The resampling repair in AUDIO-06 ends the input processor after a few frames for most pairs involving 44.1 kHz. The relaxed wire check in AUDIO-06 lets a peer choose the size of the receiver's resampler.

Two defects are new. The input processor treats a resampler request for zero frames as end-of-stream, which silences calls from 22.05 kHz microphones with noise suppression on, and a four-line guard fixes it. One NaN sample panics RNNoise on aarch64 and on x86 without AVX.

The smallest set that captures most of the value is an exit callback on both builders, device and suppression flag stored in `EarlyCallState`, plain `Bytes` through the sink, one scalar implementation of the five conversions with edge-value tests, and the FRB fold of `SoundPlayer` into `Telepathy`.
