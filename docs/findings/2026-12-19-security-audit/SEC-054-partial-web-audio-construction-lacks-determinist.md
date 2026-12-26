# SEC-054 — Partial web audio construction lacks deterministic microphone-track cleanup

**Final status (2026-12-22): fixed.** The stream, the audio context and the worklet's URL release themselves when setup fails. Branch: `security-9-web-mic`. Regression test: `test_failed_audio_worklet_releases_the_microphone` in `system-tests/browser/test_browser_calls.py`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: needs validation** — a fact outside this repository decides it. No severity is assigned.

| | |
|---|---|
| Confidence | - |
| Fingerprint | `web-audio:partial-constructor-skips-track-cleanup` |
| Review chain | found by Kimi k3.1-pro (h42-web) → reproduced by Kimi k3.1-pro (v64) → final check by GLM 5.4 (f153) |
| Coverage units | `rust%2Ftelepathy-core%2Fsrc%2Finternal%2Fmedia%2Faudio.rs%23ensure_web_input :: web%20microphone%20opened%20for%20accepted%20incoming%20calls%3A%20opened%20once%2C%20released%20on%20decline%2C%20hang-up%20and%20teardown` |

## The lead

After the browser grants microphone access for an accepted incoming call, WebAudioWrapper.new can fail during worklet or graph initialization before the wrapper is constructed. The explicit MediaStreamTrack.stop cleanup in WebAudioWrapper.Drop therefore does not run on that error path. Source establishes the missing deterministic cleanup, but a browser must establish whether the acquired track remains live or is released through garbage collection after the error.

**Claimed root cause.** WebAudioWrapper.new acquires a MediaStream and then uses fallible early returns before constructing the WebAudioWrapper that owns the stream. Track stopping exists only in WebAudioWrapper.Drop, so errors such as a rejected audioWorklet.add_module promise bypass every explicit MediaStreamTrack.stop call.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (368) — A saved contact's incoming offer, after the local user accepts it, enters DirectCalls.setup and web audio initialization.
- **propagation** `rust/telepathy-core/src/internal/media/audio.rs` (284) — The local task returns WebAudioWrapper.new's result to the session, and the question-mark operator propagates an initialization error without a wrapper to clean up.
- **propagation** `rust/telepathy-audio/src/platform/web_audio.rs` (166) — The browser grants a MediaStream before worklet initialization.
- **propagation** `rust/telepathy-audio/src/platform/web_audio.rs` (212) — The fixed blob worklet is loaded through a fallible asynchronous browser API after the stream and source node have been created.
- **sink** `rust/telepathy-audio/src/platform/web_audio.rs` (214) — Awaiting add_module with the question-mark operator returns an error before WebAudioWrapper exists and without explicitly stopping the acquired stream's tracks; the resulting browser capture state remains unobserved.

### Evidence
- `rust/telepathy-audio/src/platform/web_audio.rs` (167) — getUserMedia has completed successfully before the later fallible operations.
- `rust/telepathy-audio/src/platform/web_audio.rs` (214) — A rejected add_module promise returns immediately and provides no partial-initialization cleanup guard.
- `rust/telepathy-audio/src/platform/web_audio.rs` (268) — The WebAudioWrapper that owns the stream is constructed only after all initialization steps succeed.
- `rust/telepathy-audio/src/platform/web_audio.rs` (294) — Explicit track cleanup is implemented in Drop and does not cover returns before wrapper construction.
- `rust/telepathy-audio/src/platform/web_audio.rs` (305) — The destructor iterates the owned stream's tracks and stops each one, the operation missing from the partial-initialization error path.
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (447) — The setup-error branch releases call ownership and reports the failure, but it has no MediaStream or WebAudioWrapper on which to perform track cleanup.

## What blocks it

- No fail-first browser test has observed MediaStreamTrack.readyState after a rejected worklet initialization. Source alone does not establish whether the track remains live or browser garbage collection releases it.
- This run expressly prohibits system tests and web builds. The wasm-only WebAudioWrapper constructor and browser microphone lifecycle cannot be exercised by the permitted native Rust or Flutter test paths.

## How to settle it

Bounded local check: Add test_failed_worklet_initialization_stops_microphone beside test_native_cli_calls_browser in system-tests/browser/test_browser_calls.py, using the existing open_app, start_cli, and discovery fixtures with a fresh dummy contact. After pairing and before start_call, use app.page.evaluate to wrap navigator.mediaDevices.getUserMedia. Record only WeakRef instances for the granted tracks and count MediaStreamTrack.stop calls without retaining track objects. Wrap AudioWorklet.prototype.addModule to return Promise.reject(new DOMException('local test failure', 'NotSupportedError')). Have the dummy CLI issue start_call, accept through app.accept_call_from, and wait for app.wait_for_call_ended. Evaluate the weak references once and assert that at least one track was acquired and every observed readyState is ended, with a failure listing any live states. Treat a collected weak reference as inconclusive rather than as proof of cleanup. Keep the patched failure and dummy media local, and do not retain a strong JavaScript reference that could itself keep capture alive.

Owner-observed check (no audit traffic is sent to any deployment): On an owner-controlled, already provisioned browser runner, run system-tests/browser/run.sh python -m pytest system-tests/browser/test_browser_calls.py::test_failed_worklet_initialization_stops_microphone with its existing timeout, loopback discovery, and Chromium fake microphone. Confirm the failure was the injected addModule rejection and record each weakly observed readyState immediately after call teardown. A live track after the failed call is the minimum confirming observation; an ended track refutes the claimed capture leak, and a collected reference leaves it unresolved. Do not use production discovery, deployed relays, real identities, or a real microphone.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
