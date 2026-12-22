# SEC-053 — Accepted incoming call on the web build keeps the microphone open when negotiation exits early

**Final status (2026-12-22): fixed.** The call slot closes the microphone. Branch: `security-9-web-mic`. Regression test: `test_caller_leaving_during_setup_releases_the_microphone` in `system-tests/browser/test_browser_calls.py`, `test_declined_call_releases_the_microphone` in `system-tests/browser/test_browser_calls.py`, `test_hanging_up_while_ringing_releases_the_microphone` in `system-tests/browser/test_browser_calls.py`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: needs validation** — a fact outside this repository decides it. No severity is assigned.

| | |
|---|---|
| Confidence | - |
| Fingerprint | `web-audio:accepted-call-early-exit-retains-input` |
| Review chain | found by Kimi k3.1-pro (h42-web) → reproduced by GLM 5.4 (v63) → final check by Kimi k3.1-pro (f152) |
| Coverage units | `rust%2Ftelepathy-core%2Fsrc%2Finternal%2Fmedia%2Faudio.rs%23ensure_web_input :: web%20microphone%20opened%20for%20accepted%20incoming%20calls%3A%20opened%20once%2C%20released%20on%20decline%2C%20hang-up%20and%20teardown` |

## The lead

On the wasm build, after the local user accepts a saved contact's incoming direct call, negotiate_incoming_call awaits DirectCalls::setup before it checks anything else. The wasm branch of AudioDevices::setup_call opens the microphone (WebAudioWrapper::new: getUserMedia, AudioContext, AudioWorklet) and stores the wrapper in the runtime-wide web_input mutex. Only then does negotiation test whether its session is still current. If the contact's second connection replaced the session during that open (the tiebreaker keeps the contact's new client connection when its key sorts above the local key; teardown only cancels stop_session, so the accept branch runs on), or the contact closed the connection so the HelloAck write fails, negotiation returns without taking or clearing web_input. The wrapper stays strongly referenced for the life of the TelepathyHandle: its getUserMedia tracks stay live (browser microphone indicator on, worklet capturing into a ring that fills and discards) until a later call, room join or audio test consumes it, an outgoing start overwrites it, the profile switches or the page unloads. No audio leaves the device (no network worker is attached to the stored wrapper) and the SessionStopped return emits no CallEnded, so the user gets no signal that the microphone is still open. The same missing cleanup covers the second currency check, the HelloAck write error and call_handshake's slot-activation failures. The adjacent WebAudioWrapper::new early returns after getUserMedia are a different root cause in telepathy-audio and are not part of this record.

**Claimed root cause.** AudioDevices::setup_call (audio.rs:228-229) calls ensure_web_input on wasm, which stores a live WebAudioWrapper in the Arc-shared web_input slot (audio.rs:285-288) before the negotiation owns anything. EarlyCallState carries no handle or guard. The only taker is setup_input (audio.rs:168-170), reached from direct-call and audio-test start_call_audio and from room setup (room/controller.rs:160), and the only other release is clear_web_input (audio.rs:104-106, called only from CallAudio::stop and room teardown). Every exit between the store and one of those consumers therefore abandons an open microphone: incoming.rs:388, 416 and 426, and call_handshake before run_direct_call (controller/mod.rs:120, 133, 144).

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/session/idle.rs` (245) — The admitted contact's Hello (direct call offer) is parsed and routed to negotiate_incoming_call; the local user must accept before any microphone opens.
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (368) — After the accept answer is recorded, negotiation awaits DirectCalls::setup before session currency or call-slot ownership is committed.
- **propagation** `rust/telepathy-core/src/internal/media/audio.rs` (229) — The wasm branch awaits ensure_web_input, which opens the microphone through WebAudioWrapper::new on a local task and hands it back over a oneshot channel.
- **propagation** `rust/telepathy-core/src/internal/media/audio.rs` (287) — The opened WebAudioWrapper is stored in the Arc-shared web_input mutex that every AudioDevices clone in the runtime sees.
- **propagation** `rust/telepathy-core/src/internal/session/bootstrap.rs` (139) — A second connection from the same contact that wins the tiebreaker is published as current and old_state.teardown() only cancels stop_session; the replaced session's accept branch keeps running and stores its wrapper.
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (378) — is_current is evaluated only now and is false for the replaced session.
- **sink** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (388) — Negotiation returns without taking or clearing web_input; the live microphone wrapper stays referenced by the runtime-wide AudioDevices.

### Evidence
- `rust/telepathy-core/src/internal/media/audio.rs` (47) — WebInput is Arc<Mutex<Option<WebAudioWrapper>>>; AudioDevices derives Clone (line 36), is created once in TelepathyHandle::new (internal.rs:127) and cloned into DirectCalls (internal.rs:137), so the slot outlives any session or negotiation future.
- `rust/telepathy-core/src/internal/media/audio.rs` (287) — ensure_web_input installs the newly opened wrapper into the shared slot; the losing wrapper of a concurrent open is dropped, but a wrapper stored here is never dropped by negotiation exiting.
- `rust/telepathy-core/src/internal/media/audio.rs` (168) — setup_input is the only taker of web_input. It runs inside start_call_audio, reached from run_direct_call (controller/mod.rs:210-218) and the audio test, and directly from room setup (room/controller.rs:160).
- `rust/telepathy-core/src/internal/media/audio.rs` (104) — clear_web_input has exactly two callers: CallAudio::stop (call_audio.rs:181) and room worker teardown (room/controller.rs:619); no session or negotiation path calls it.
- `rust/telepathy-core/src/internal/media/audio.rs` (243) — The native branch of setup_call only queries the host input sample rate and retains nothing, so the defect is unreachable from the native integration harness.
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (416) — The second currency check, after waiting for a winning dial, returns SessionStopped with the same missing cleanup.
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (426) — A failed HelloAck write (the contact closed the connection during the open) returns Err through ? with the wrapper still stored.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (120) — call_handshake can fail slot activation (Err at 120, SessionStopped at 133, CallAlreadyActive at 144) before run_direct_call creates CallAudio: another post-setup exit with no cleanup.
- `rust/telepathy-core/src/internal/media/call_audio.rs` (181) — The normal direct-call cleanup happens in CallAudio::stop, which none of the early exits reach.
- `rust/telepathy-core/src/internal/session/mod.rs` (403) — teardown cancels stop_session only; the session task is never aborted, so the accept branch runs to its return and its currency check fails instead of the future being dropped mid-open.
- `rust/telepathy-core/src/internal/directory/collision.rs` (10) — The contact's second (client) connection replaces the session only when local < peer; with the other key order the contact can still close the first connection inside the window to fail the HelloAck write.
- `rust/telepathy-audio/src/platform/web_audio.rs` (305) — MediaStreamTrack::stop runs only in WebAudioWrapper::drop (line 308); the retained wrapper keeps the getUserMedia tracks (line 166) live and the AudioContext and worklet running.

## What blocks it

- The retained resource exists only under #[cfg(target_family = "wasm")] (audio.rs:40-47, 103-106, 163-173, 228-229, 261-290). The native integration harness compiles none of it and native setup_call retains nothing (audio.rs:243), so a native red test cannot observe the defect and a green native test would not refute it.
- wasm32-unknown-unknown is not an installed rustup target in this workspace (rustup target list --installed shows aarch64-unknown-linux-gnu, x86_64-pc-windows-msvc and x86_64-unknown-linux-gnu) and the authorized execution boundary forbids installing or fetching, so not even a wasm cargo check was possible.
- Reproduction needs a browser getUserMedia and AudioWorklet (web_audio.rs:141-266); the only harness is system-tests/browser (Chromium with the fake microphone), which the execution boundary forbids running.
- The decisive facts are browser-side: a strongly retained WebAudioWrapper keeps its tracks live and Chromium's microphone indicator on until drop, and the natural width of the setup_call window decides whether a contact can land a replacement inside it without an artificial AudioWorklet.addModule hold.

## How to settle it

Bounded local check: In the owner's environment, extend the system-tests/browser harness without changing production code. Let open_app pass an extra context.add_init_script before page load, and let start_cli accept a caller-supplied dummy identity. The init script must record every MediaStream returned by navigator.mediaDevices.getUserMedia on window and, once the first stream has resolved, hold the next AudioWorklet.addModule promise with a resolver exposed to the test. Add test_accepted_call_replacement_stops_microphone to system-tests/browser/test_browser_calls.py. Open the browser, read its peer ID, generate a dummy Ed25519 identity with new_identity() until its public key sorts above the browser's, and start CLI A with that identity. Pair them as in test_native_cli_calls_browser, have CLI A start_call, and click Accept in the browser. Wait with page.wait_for_function until one getUserMedia stream has resolved and addModule is held. Start CLI B with the same identity and start_manager but do not start_call. Wait for the browser console's session_collision_kept_new event and record its old_session.id, then release addModule. Wait for session_cleaned_up with that same session ID (bootstrap.rs:453), which proves the replaced accept branch has returned, and assert that every recorded audio track has readyState === 'ended'. Current source leaves the accepted call's track live, which is the minimum failing observation. Do not wait for the call UI to become idle: accepting sets it to Connecting and this SessionStopped path emits no CallEnded. As a control, run the same track assertion after a normal accept and hang up, using wait_for_call_ended as the synchronization point. Run through system-tests/browser/run.sh under pytest's existing 300-second timeout with the in-process relay, loopback only, Chromium's fake microphone and dummy identities.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
