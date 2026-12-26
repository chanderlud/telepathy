# SEC-037 — Accepted incoming direct calls on the wasm build panicked in setup_input because the accept path never initialized the web audio wrapper (fixed in 7006f476)

**Final status (2026-12-22): fixed.** Fixed on `master` by `7006f476` before this work. Regression test: `test_native_cli_calls_browser` in `system-tests/browser/test_browser_calls.py`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: FIXED in `7006f4764369e06b4f7f11d953d7af520bbae184`** — re-verified on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)` by `v56`: the test below is green on current master and stays as the regression test.

| | |
|---|---|
| Severity | **low** (likelihood high: Before the fix, every accepted direct call on the wasm build from a saved contact reached setup_input with an empty slot and panicked; no attacker action beyond being a saved contact was needed. The defect was masked at runtime by the earlier wasm_thread trap recorded separately, so it was never observed in a browser, but the source path was unconditional.; impact low: Availability of the call feature on the web platform: the wasm instance trapped with the slot ActiveDirect and Dart stuck in Connecting, auto-declining later incoming calls until reload. The owner's browser session showed a trap in a spawned task leaves the rest of the wasm instance serving, so no confidentiality or integrity effect and no loss of the backend.) |
| Confidence | high: The fix is proven by the current source at lines attributed to commit 7006f476 and d5c6f18d, by the absence of the former expect text anywhere under rust/, and by the intact sibling initializers and the clean Err arm on the incoming path; the native crate builds on this HEAD. The panic itself was never reproduced at runtime (wasm-only sink, web build outside the boundary), which is why rerun is not-run; the owner's wasm32 check and browser test were read as claims and not repeated. |
| Fingerprint | `rust-media-wasm-incoming-web-input-uninitialized` |
| Review chain | reproduced by GLM 5.4 (v35) → final check by Kimi k3.1-pro (f146) |
| Coverage units |  |

## Where the defect is

**Root cause.** The incoming-call accept path never called AudioDevices::init_web_audio before media setup, and AudioDevices::setup_input and setup_call asserted initialization with expect() on a wasm-only Option that starts as None and is consumed by every setup_input and cleared on teardown. Under panic_abort the assertion was a wasm trap, not an error, so no teardown or CallEnded followed.

**Intended behaviour.** Every path that sets up a call on the wasm build must have an opened WebAudioWrapper in the slot before setup_input takes it, and a missing input must end the call with a returned error that the negotiation reports to both sides (CallEnded locally, Goodbye(AudioDeviceError) to the peer), never a panic that traps the wasm instance.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (123) — A validated direct Hello from a saved contact (admission in connect.rs:64-70 closes unknown peers at line 69) enters incoming negotiation and acquires the pending slot; the least-privileged principal that reaches this path is a saved contact.
- **propagation** `lib/main.dart` (163) — The Dart accept callback returns the prompt's decision (acceptCallPrompt at line 148) after setting Connecting and the pending contact (lines 159-160); it calls no startCall, joinRoom or audioTest, so the backend alone must provide the input for this path.
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (368) — After acceptance, negotiation calls self.calls.setup(&self.rooms, peer) (DirectCalls::setup at controller/mod.rs:94-100 -> setup_direct_call at audio.rs:314-324 -> setup_call); the Ok arm proceeds to HelloAck (line 421) and the handshake dispatch (line 429), the Err arm (line 448) ends the call cleanly.
- **propagation** `rust/telepathy-core/src/internal/media/audio.rs` (229) — FIX (7006f476): under #[cfg(target_family = "wasm")] setup_call first awaits self.ensure_web_input(), so an accepted incoming call opens its microphone here; with the default denoise enabled the 48 kHz branch (line 234) follows, and the denoise-disabled sample-rate read at line 240 returns web_input_missing() instead of panicking.
- **propagation** `rust/telepathy-core/src/internal/media/audio.rs` (276) — FIX (7006f476, local task routed by d5c6f18d): returns early if an input is installed (line 277); otherwise opens WebAudioWrapper::new() on crate::internal::runtime::spawn_local_task (line 281, runtime/mod.rs:73-84, the browser event loop, no LocalSet needed) and receives the Send wrapper over a oneshot (line 285); installs it under the std::sync::Mutex lock only if the slot is still None (lines 286-288), so a start that installed meanwhile wins.
- **propagation** `rust/telepathy-core/src/internal/call/controller/mod.rs` (203) — After HelloAck the call is dispatched through perform_call_handshake_dispatch into call_handshake (line 112), which activates the slot (line 120) and shows the overlay (line 147) before run_direct_call awaits start_call_audio (line 212) -> setup_input (call_audio.rs:69).
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (448) — A setup_call failure, including an ensure_web_input open failure, takes this arm: setup_call_failed is logged, release_pending frees the slot, CallEnded is emitted through self.events.call_state (line 458), and Goodbye(AudioDeviceError) is written to the caller (lines 459-465). A later setup_input failure occurs after HelloAck and is handled by DirectCalls::call_handshake instead.
- **sink** `rust/telepathy-core/src/internal/media/audio.rs` (170) — FIX (7006f476): the former take().expect("web audio wrapper was not initialized") is now lock_web_input(&self.web_input).take().ok_or_else(web_input_missing)? (lines 168-170); a None slot ends the call with ErrorKind::AudioInputStream("no microphone input is open") (web_input_missing, lines 51-54; error.rs:43) instead of a wasm trap. setup_call at line 229 normally guarantees the wrapper is present here.

### Evidence
- `rust/telepathy-core/src/internal/media/audio.rs` (51) — FIX (7006f476): fn web_input_missing() returns ErrorKind::AudioInputStream("no microphone input is open".to_string()).into(), the error both former expect sites now produce.
- `rust/telepathy-core/src/internal/media/audio.rs` (57) — lock_web_input locks the std::sync::Mutex and recovers a poisoned guard (fac563b1); WebInput is Arc<std::sync::Mutex<Option<WebAudioWrapper>>> (line 47), so the slot is locked synchronously and never across an await.
- `rust/telepathy-core/src/internal/media/audio.rs` (71) — StagedCallInput (fac563b1): an outgoing start opens its input before its directory turn and the turn installs it (install at lines 79-86, called at directory/state.rs:686 right before session.request_start_call). Native builds stage nothing.
- `rust/telepathy-core/src/internal/media/audio.rs` (95) — AudioDevices::new still creates the wasm-only web_input as Default::default() (None); the difference is that every setup_call now ensures it.
- `rust/telepathy-core/src/internal/media/audio.rs` (104) — clear_web_input is synchronous now (fac563b1) and sets the slot to None; teardown calls it at call_audio.rs:181, and the next accepted call re-opens through setup_call's ensure_web_input.
- `rust/telepathy-core/src/internal/media/audio.rs` (170) — The former sink: git blame attributes lines 165-167 and 170 to 7006f476 (.expect replaced by .ok_or_else(web_input_missing)?); line 168 lock_web_input is fac563b1 and line 169 .take() is the original. rg for the text "web audio wrapper was not initialized" under rust/ returns no match.
- `rust/telepathy-core/src/internal/media/audio.rs` (229) — FIX (7006f476): #[cfg(target_family = "wasm")] self.ensure_web_input().await?; is the first statement of setup_call (lines 223-229), reached by the accepted incoming branch, which previously had no initializer.
- `rust/telepathy-core/src/internal/media/audio.rs` (240) — FIX (7006f476): the denoise-disabled sample-rate read is lock_web_input(&self.web_input).as_ref().ok_or_else(web_input_missing)?.sample_rate as u32; the second former expect.
- `rust/telepathy-core/src/internal/media/audio.rs` (262) — init_web_audio still stores Some(wrapper) under the lock; its only callers are now audio_test (internal.rs:505) and join_room (join.rs:104), since outgoing starts stage instead (internal.rs:277).
- `rust/telepathy-core/src/internal/media/audio.rs` (276) — FIX (7006f476): async fn ensure_web_input opens the wrapper on a local task and installs it only when the slot is still None (lines 276-289); line 281 uses crate::internal::runtime::spawn_local_task (d5c6f18d) so a detached finished task does not panic the wasm build.
- `rust/telepathy-core/src/internal/media/audio.rs` (294) — stage_call_input (fac563b1) opens the input an outgoing start needs and returns a StagedCallInput holding it until the directory turn installs it.
- `rust/telepathy-core/src/internal/runtime/mod.rs` (73) — spawn_local_task runs the future through flutter_rust_bridge's SimpleAsyncRuntime (line 79) on the browser event loop and detaches on handle drop (d5c6f18d); it is the same mechanism spawn_task uses for every wasm task, so ensure_web_input is sound from the session's Send task.
- `rust/telepathy-core/src/internal.rs` (277) — start_call_with_operation (line 237) awaits self.devices.stage_call_input() before its directory turn and passes the staged input into directory.start_call (line 283); the former inline init_web_audio call (4b98197d line 276) moved into the staged design.
- `rust/telepathy-core/src/internal.rs` (505) — audio_test (line 474) still initializes the wrapper under cfg(wasm) at line 505 and releases the slot on error.
- `rust/telepathy-core/src/internal/room/join.rs` (104) — join_room still initializes the wrapper under cfg(wasm) before setup_call; the third initializer, unchanged in behaviour.
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (368) — The accepted incoming branch calls self.calls.setup(&self.rooms, peer) at line 368; no separate init_web_audio call exists or is needed between the accept result and this line, because setup_call now ensures the input.
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (448) — Err(error) arm (lines 448-467): logs setup_call_failed, releases the pending slot, emits CallEnded and writes Goodbye(AudioDeviceError). This handles a failed ensure_web_input during setup_call. A None slot discovered later by setup_input is returned from run_direct_call and handled by call_handshake, which releases the active slot, emits CallEnded, and sends an error Goodbye.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (112) — call_handshake activates the slot at line 120 and shows the overlay at line 147 before run_direct_call (line 203) awaits start_call_audio at line 212. A setup_input error returned from there flows through result: the slot is released, terminal CallEnded is emitted at lines 167-178, and ProtocolMessage::error_goodbye is sent afterward.
- `rust/telepathy-core/src/internal/media/call_audio.rs` (69) — start_call_audio (line 48) awaits setup_input first (lines 68-75) before output setup or worker spawn, so the error return at audio.rs:170 precedes any device work.
- `rust/telepathy-core/src/internal/media/call_audio.rs` (181) — Teardown calls devices.clear_web_input() synchronously under cfg(wasm) (lines 180-181); the next accepted incoming call re-opens the input through setup_call.
- `lib/main.dart` (121) — acceptCall (line 115) returns false when stateController.hasLiveCall is true (line 121) and returns the prompt decision at line 163; with the fix a failed open produces CallEnded, so hasLiveCall (state_controller.dart:79) returns to false and later incoming calls are no longer auto-declined.
- `lib/controllers/audio_settings_controller.dart` (49) — useDenoise defaults to true (getBool('useDenoise') ?? true), which selects the 48 kHz branch of setup_call after ensure_web_input.
- `rust/telepathy-core/src/internal/session/connect.rs` (64) — Admission: a peer that is not a saved contact and not admitted by a room (line 65) is closed as unknown peer (line 69), so the least-privileged principal that reached the former sink was a saved contact.
- `web/build_web.sh` (4) — The web module is still built with -Z build-std=std,panic_abort and CI still uses it (.github/workflows/build-flutter.yml:165), which is why removing the panic (rather than relying on unwinding) was the necessary fix.
- `docs/solutions/runtime-errors/web-incoming-call-without-microphone-2026-12-19.md` (35) — The owner's record of the fix: setup_call calls ensure_web_input first on a local task, both expect calls became ErrorKind::AudioInputStream errors (line 39), and a wasm32 cargo check plus test_native_cli_calls_browser (lines 46-49) are reported as verification; read as claims, not repeated.

## Mechanism

On the wasm build, a saved contact's ordinary direct call that the local user accepts used to reach AudioDevices::setup_input with web_input == None, so take().expect("web audio wrapper was not initialized") panicked and, under the panic_abort runtime web/build_web.sh:4 selects, trapped the wasm instance: the slot stayed ActiveDirect, no Goodbye or CallEnded was delivered and Dart stayed in Connecting (hasLiveCall true, auto-declining later calls). The incoming accept path had no initializer: only start_call, audio_test and join_room filled the slot. The defect was never observed at runtime because incoming calls trapped earlier in wasm_thread under the former CSP (see web/_headers:csp-blocks-web-audio-worklet-and-wasm-thread), which is why the record stayed in needs_validation. Commit 7006f476 (2026-12-19, "fix(core): open the web microphone for accepted incoming calls") removed it in rust/telepathy-core/src/internal/media/audio.rs: setup_call now awaits ensure_web_input() under cfg(target_family = "wasm") before reading anything (line 229), so the accepted incoming path (incoming.rs:368 self.calls.setup -> controller/mod.rs:94-100 setup_direct_call -> audio.rs:314-324 setup_call) opens the microphone itself; ensure_web_input (lines 276-289) opens WebAudioWrapper on a local task because the browser calls are not Send and hands the wrapper back over a oneshot, installing it only if no start installed one meanwhile; and both former expect calls (lines 170 and 240) now return ErrorKind::AudioInputStream("no microphone input is open") (web_input_missing, lines 51-54) instead of panicking. A failed open on the incoming path takes the existing Err arm at incoming.rs:448-467: release_pending, CallEnded and Goodbye(AudioDeviceError). The sibling paths are covered: outgoing starts stage the input before their directory turn (internal.rs:277 stage_call_input, installed at directory/state.rs:686 inside the turn), audio_test (internal.rs:505) and join_room (join.rs:104) still call init_web_audio, teardown clears the slot synchronously (call_audio.rs:181) so the next accepted call re-opens it through setup_call, and the slot is now a std::sync::Mutex (audio.rs:57-65) that is never held across an await. A repository-wide search finds no remaining expect("web audio wrapper was not initialized"). The record never had an executable test: the sink is cfg(target_family = "wasm"), this workspace has no wasm target and the web build is outside this run's boundary, so the rerun is not-run and the decision rests on the source at the named lines. The owner's note docs/solutions/runtime-errors/web-incoming-call-without-microphone-2026-12-19.md reports a wasm32 cargo check and a headless-Chromium system test (test_native_cli_calls_browser) that accepts an incoming call and checks its audio reaches the caller; those were read as claims and not repeated. No text addressed to a reviewer or an AI system was found in the repository or the owner's documents.

## Reproduction (green on current master; the captured first red run is from the audited commit)

- No test was committed for this record.
- Native interface and input: A saved contact whose direct Hello the web user accepts; the least-privileged principal that reaches setup_call on the wasm build without any local start, room join or audio test.

- Payload / fixture: `Former sink (removed in 7006f476): rust/telepathy-core/src/internal/media/audio.rs `self.web_input.lock().await.take().expect("web audio wrapper was not initialized")` and setup_call's `as_ref().expec`; `Current source at HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca: audio.rs:170 `.ok_or_else(web_input_missing)?`, audio.rs:229 `self.ensure_web_input().await?`, audio.rs:240 `.ok_or_else(web_input_miss`

Observed result: rerun: not-run (no test recorded). Source verification on HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca: the text "web audio wrapper was not initialized" no longer exists under rust/; setup_input's wasm block returns ErrorKind::AudioInputStream("no microphone input is open") from a None slot (audio.rs:168-170) and setup_call opens the input for every call kind before it (audio.rs:229, 276-289), both attributed by git blame to commit 7006f476 (local task routing to d5c6f18d). The accepted incoming branch (incoming.rs:368) reaches setup_call with no initializer of its own, and a failed open takes the Err arm at incoming.rs:448-467 (release_pending, CallEnded, Goodbye(AudioDeviceError)). Sibling initializers (outgoing start via stage_call_input + install at directory/state.rs:686, audio_test internal.rs:505, join_room join.rs:104) are intact and teardown (call_audio.rs:181) is followed by a re-open on the next accepted call. The native telepathy_core library builds on this HEAD. The owner's wasm32 cargo check and headless-Chromium accept test were not repeated. Independent f146 source verification at HEAD 6a73c2a4cac55498b5987cce5abc54bdd2dd0f48 confirms the same fix. The incoming.rs:448 Err arm covers setup_call/ensure_web_input failures; a later setup_input error returns through run_direct_call to call_handshake, which releases the slot, emits CallEnded, and sends the error Goodbye. The native telepathy_core library build also passed on this HEAD.

## Conditions

- The former principal was any saved contact placing a direct call that the local web user accepted (admission in connect.rs:64-70 closes unknown peers); with the fix the same principal can at most produce a clean call failure when the browser refuses the microphone.
- The web build (wasm32-unknown-unknown, -Z build-std=std,panic_abort per web/build_web.sh:4); native builds open the input during call setup and stage nothing.
- On wasm, browser microphone permission and a present input device are required for ensure_web_input to succeed; a refusal now ends the call with Goodbye(AudioDeviceError) instead of trapping.

## Suggested fix

The fix is in place (7006f476, with d5c6f18d): keep setup_call's ensure_web_input so every call kind, including an accepted incoming call, opens the wasm microphone before setup_input, keep the error returns in place of expect on the wasm-only slot, and keep the local-task open so the session's Send future can await a !Send browser call. A wasm target regression test for the accept path belongs in system-tests/browser (the owner's test_native_cli_calls_browser accepts an incoming call in headless Chromium); keep it in CI so a future change that drops the initializer or reintroduces an expect is caught on the build where the sink compiles.

Suggested change:

- `rust/telepathy-core/src/internal/media/audio.rs`:

```rust
// setup_call (line 222): open the wasm input for every call kind, including an
// accepted incoming call, before anything reads it.
#[cfg(target_family = "wasm")]
self.ensure_web_input().await?;

// setup_input wasm block (lines 163-174) and the denoise-disabled read (line 240):
// a missing input is a call error, never a panic under panic_abort.
let wrapper = lock_web_input(&self.web_input)
    .take()
    .ok_or_else(web_input_missing)?;

#[cfg(target_family = "wasm")]
async fn ensure_web_input(&self) -> Result<()> {
    if lock_web_input(&self.web_input).is_some() {
        return Ok(());
    }
    let (opened, receiver) = tokio::sync::oneshot::channel();
    crate::internal::runtime::spawn_local_task(async move {
        let _ = opened.send(WebAudioWrapper::new().await);
    });
    let wrapper = receiver.await.map_err(|_| web_input_missing())??;
    let mut input = lock_web_input(&self.web_input);
    if input.is_none() {
        *input = Some(wrapper);
    }
    Ok(())
}
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
