# SEC-001 — Replaying an accepted offer ID after the call ended starts a new call with no prompt and no visible Dart call state

**Final status (2026-12-22): fixed.** The call slot holds an acceptance and it ends with its call. A call the user hung up on is never answered. Every end of a call reaches the frontend once, from whoever released its slot. Branch: `security-1-consent`. Regression test: `a_replayed_offer_asks_again_after_the_caller_hung_up` in `rust/telepathy-core/tests/core_integration_test/call/accepted_offers.rs`, `a_call_moves_to_the_replacement_session_without_ending` in `rust/telepathy-core/tests/core_integration_test/call/accepted_offers.rs`, `a_call_accepted_on_a_lost_session_ends_once_when_nobody_redrives_it` in `rust/telepathy-core/tests/core_integration_test/call/accepted_offers.rs`, `a_session_lost_long_after_the_acceptance_ends_the_call_at_once` in `rust/telepathy-core/tests/core_integration_test/call/accepted_offers.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **high** (likelihood high: Any saved contact can trigger it with two control messages on the session it already has, after one call the user accepted; the 10 s window is renewed by every replay, and since session/3 the offer's own deadline is waived while an answer is held, so it is repeatable indefinitely. It needs a modified caller (the stock app picks a fresh offer id per call), which is exactly the malicious-contact principal the audit assumes.; impact high: It fully defeats the per-call accept prompt, an explicit consent control: the contact obtains an active call with the user's microphone streamed to it while the Flutter UI shows no call and offers no hang-up, and the call's other surfaces follow (peer attachments auto-saved under Downloads/Telepathy, ffplay spawned for a video offer on desktop). Beyond a contact's normal authority this removes the user's decision and visibility for each subsequent call; the blast radius is one local user per malicious contact.) |
| Confidence | high: Every trace and evidence line was checked against the current source at master e6b42c33 (worktree HEAD 77b78a09), and the Rust path was reproduced end to end through the real iroh session transport with a scripted dummy peer in the integration harness after repairing only the scripted peer's ALPN. The failing assertion and the accepted_answer_transferred log line establish the exact branch and result. The Flutter visibility claim is source-only because no Flutter run was performed, but the gating at main.dart:179 and the idle reset at state_controller.dart:433 are unconditional. |
| Fingerprint | `session.accepted-answer.replay-after-call` |
| Review chain | found by GLM 5.4 (h47-fixlens) → reproduced by GLM 5.4 (v34) → final check by Kimi k3.1-pro (f140) |
| Coverage units | `docs%2Fsolutions%2Fruntime-errors%23fix%20record%20of%20the%202026-12-18%20race%20audit%20and%20the%20web%20fixes :: each%20security-relevant%20fix%20is%20complete%20and%20has%20no%20sibling%20site%20left%20unfixed%20%28history%20lens%29` |

## Where the defect is

**Root cause.** AcceptedAnswerRegistry::take_matching (prompts.rs:89-94) accepts any Hello from the same peer carrying the same offer_id within PARKED_ACCEPT_TRANSFER_TIMEOUT (= HELLO_TIMEOUT, 10 s) as proof of a collision re-drive. AcceptedAnswer stores only offer_id and accepted_at (prompts.rs:64-67): no pending generation, session id, or collision state. Nothing consumes the entry when the accepted call installs or when it ends; the only clearing sites are DirectoryState::drain (state.rs:510) and stop_peer (state.rs:490, contact retirement only). session_inner's per-offer deadline (IncomingOffers, idle.rs:268) does not bound the replay either, because the expired-offer discard at idle.rs:279-281 is waived while answers().holds(peer, offered) is true. negotiate_incoming_call therefore takes the no-prompt branch on a replay (answer_transferred at incoming.rs:193-198; accept future Ok(true) at incoming.rs:244), re-records the answer at incoming.rs:364-366 because answer_transferred is true, and continues to HelloAck (incoming.rs:419) and perform_call_handshake_dispatch (incoming.rs:428) -> call_handshake -> activate_direct_call (controller/mod.rs:120) -> start_call_audio (controller/mod.rs:212). The callee side never binds an answer to the offer's pending generation, even though the outgoing side binds offer ids to call generations. On the Dart side callState gates every backend call event on hasLiveCall (main.dart:179), which only acceptCall/setPendingContact (main.dart:160) raises, so a backend call the frontend was never prompted for is invisible.

**Intended behaviour.** A stored accept answer may only be applied to the same still-pending offer re-driven on a replacement session during a dial collision. Once the accepted call has been installed or has ended, a Hello carrying that offer_id is a new offer: it must raise a fresh accept prompt, and the backend must not activate the call slot, open audio devices, or emit Connected until the user accepts. The frontend must also be able to see and terminate every active backend call.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/session/idle.rs` (245) — ProtocolMessage::Hello arm: the saved contact sends a direct Hello carrying the offer_id of the call the user already accepted. The same session is back in this idle loop because session_outer continues after a call ends (idle.rs:145-147).
- **propagation** `rust/telepathy-core/src/internal/session/idle.rs` (279) — The replayed offer keeps the deadline fixed at its first receipt (incoming_offers().receive, line 268); the expired-offer discard at lines 279-281 is waived because io.directory.answers().holds(peer, offered) is true, so the replay proceeds to negotiate_incoming_call (line 338).
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (73) — directory.reserve_incoming (state.rs:544) acquires the idle call slot as a fresh PendingIncoming generation (generation 2 in the reproduction).
- **propagation** `rust/telepathy-core/src/internal/directory/prompts.rs` (89) — Removes the peer's stored answer and returns true: offer_id matches and accepted_at.elapsed() < 10 s (line 93). It checks no pending generation, session identity, or that any collision occurred.
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (193) — take_matching returns true, so answer_transferred = true and the else branch that calls callbacks.get_accept_handle (lines 199-208) is skipped: no accept prompt is shown to the user.
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (244) — With no prompt guard the accept future resolves Ok(true) immediately, as if the user had accepted this offer.
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (364) — `if prompt_guard.is_some() || answer_transferred { answers().record(peer, offer_id) }` re-records the answer with a fresh timestamp, renewing the replay window.
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (419) — HelloAck { audio_header, offer_id } is written and perform_call_handshake_dispatch (line 428) starts the call without any user interaction.
- **propagation** `rust/telepathy-core/src/internal/call/controller/mod.rs` (120) — activate_direct_call moves the call slot to ActiveDirect for the replayed call.
- **propagation** `rust/telepathy-core/src/internal/call/controller/mod.rs` (212) — start_call_audio opens the microphone: call_audio.rs:67 setup_input, then connect (call_audio.rs:115) spawns audio_input (line 116), which streams it to the peer.
- **propagation** `rust/telepathy-core/src/internal/call/controller/mod.rs` (327) — CallState::Connected is delivered to the frontend for the replayed call.
- **sink** `lib/main.dart` (179) — `if (!stateController.hasLiveCall) return;` The replay never ran acceptCall/setPendingContact (main.dart:160) and the first call's endOfCall set the lifecycle to idle (state_controller.dart:433), so Connected and CallEnded for the replayed call are dropped while the backend call and microphone stay active with no on-screen call or hang-up control.

### Evidence
- `rust/telepathy-core/src/internal/directory/prompts.rs` (64) — AcceptedAnswer holds only offer_id and accepted_at; there is no call generation, session id, or collision proof.
- `rust/telepathy-core/src/internal/directory/prompts.rs` (93) — take_matching returns `answer.offer_id == offer_id && answer.accepted_at.elapsed() < PARKED_ACCEPT_TRANSFER_TIMEOUT`.
- `rust/telepathy-core/src/internal/directory/prompts.rs` (20) — PARKED_ACCEPT_TRANSFER_TIMEOUT = HELLO_TIMEOUT.
- `rust/telepathy-core/src/internal.rs` (64) — const HELLO_TIMEOUT: Duration = Duration::from_secs(10): the replay window is ten seconds from the last record.
- `rust/telepathy-core/src/internal.rs` (77) — const ALPN: &[u8] = b"telepathy/session/3" (commit 4f260045): the protocol change that refused the recorded session/2 scripted peers until their ALPN was repaired.
- `rust/telepathy-core/src/internal/session/idle.rs` (279) — The expired-offer discard (`Instant::now() >= offer_deadline_on_arrival && !io.directory.answers().holds(peer, offered)`) is waived while a stored answer exists, so the per-offer deadline added in session/3 does not bound a replay.
- `rust/telepathy-core/src/internal/directory/state.rs` (510) — `self.answers.clear()` is the only bulk clearing site and runs only inside DirectoryState::drain (manager drain / identity switch). stop_peer (line 490) clears one peer's answer only when the contact is retired (commit ff310d41); call teardown never clears it.
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (364) — The record condition `prompt_guard.is_some() || answer_transferred` renews the stored answer on every replay.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (155) — After run_direct_call returns, the slot is released with release_if_match; a peer Goodbye (line 385) ended the call with Notify{remote: true}, CallEnded is delivered at line 178 and call_handshake returns Ok, so the negotiation ends as HandshakeComplete without touching the answer registry.
- `rust/telepathy-core/src/internal/session/idle.rs` (145) — `(Ok(true), false) => session_continuing_after_call`: the loop at line 133 runs session_inner again and reads the replayed Hello.
- `rust/telepathy-core/src/internal/media/call_audio.rs` (116) — connect spawns `audio_input(...)` on the microphone opened by setup_input (line 67) and streams it to the peer connection.
- `lib/controllers/state_controller.dart` (433) — endOfCall sets `_callLifecycle = CallLifecycle.idle`, after which hasLiveCall (line 79) is false.
- `lib/main.dart` (160) — `stateController.setPendingContact(contact)` runs only inside acceptCall, the accept-prompt callback that the replay never triggers.
- `lib/main.dart` (257) — `messageReceived: chatStateController.messageReceived` is wired with no call-state gate.
- `lib/controllers/chat_controller.dart` (122) — messageReceived saves every attachment through saveToDownloads without consulting StateController.
- `lib/core/utils/file_utils_native.dart` (58) — Attachment bytes are written under Downloads/Telepathy/<sanitized basename> (subdirectory created at line 48).
- `rust/telepathy-core/src/internal/video/call/mod.rs` (434) — receive_offer: a valid incoming video offer on the active call is admitted for receiver preparation.
- `rust/telepathy-core/src/internal/video/platform/desktop_ffmpeg.rs` (495) — Desktop playback spawns ffplay via `config.make_command()...spawn()` ("Starting screen playback", line 488).
- `rust/telepathy-core/tests/core_integration_test/sec/sec_accepted_answer_replay.rs` (291) — Fail-first test sec_replayed_accepted_offer_requires_new_prompt: `assert_eq!(prompts_after_replay, 2)` fails on current code (worktree HEAD 77b78a09) with connected_count=2, open_input_count=2, slot ActiveDirect (generation 2), states [Connected, CallEnded("", true), Connected] and prompt count 1; the log shows accepted_answer_transferred right after the replayed Hello.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_accepted_answer_replay.rs` (27) — The scripted peer's ALPN, repaired to telepathy/session/3 in commit 77b78a09. As recorded (telepathy/session/2) the handshake was refused and the test timed out at line 90 ("open a scripted control stream: Elapsed(())") before reaching the property.

## Mechanism

A saved contact calls the user, the user accepts, and the contact hangs up (Goodbye None). Within 10 s of that accept the contact sends the identical Hello (same peer-chosen offer_id) on the same session. Core treats the stored answer as a collision re-drive (log event accepted_answer_transferred), skips the accept prompt, re-records the answer (renewing the 10 s window), sends HelloAck { offer_id }, activates the direct-call slot, opens the microphone, spawns the audio input worker that streams it to the peer, and delivers Connected. Flutter never saw a prompt for this call (no acceptCall, so no pending contact), and the first call's endOfCall returned the lifecycle to idle, so main.callState drops the replayed call's Connected and CallEnded events: the user has no call screen and no hang-up control while the microphone is live. Because every replay re-records the answer, the contact can repeat this every few seconds indefinitely. On the replay-created call the normal call surfaces apply: Chat messages reach messageReceived (attachments auto-saved to Downloads/Telepathy) and a valid Video offer auto-starts ffplay on desktop, none of it consented to for this call.

Current code (master e6b42c33, audited at worktree HEAD 77b78a09): the protocol moved to telepathy/session/3 (internal.rs:77, commit 4f260045) and every answer now names its offer, but the callee's accepted-answer handling is unchanged in substance. AcceptedAnswer still holds only offer_id and accepted_at (prompts.rs:64). session_inner gives a replayed offer_id the deadline fixed at its first receipt through IncomingOffers (idle.rs:268) and discards an expired offer only when no answer is held (idle.rs:279-281, `&& !io.directory.answers().holds(peer, offered)`), so a stored answer also waives the offer's own deadline. negotiate_incoming_call then takes the no-prompt branch (incoming.rs:193-198), resolves the accept future as Ok(true) (incoming.rs:244), re-records the answer because answer_transferred is true (incoming.rs:364-366), writes HelloAck { audio_header, offer_id } (incoming.rs:419-426) and dispatches call_handshake (incoming.rs:428-436), which activates the slot (controller/mod.rs:120), starts call audio (controller/mod.rs:212; call_audio.rs:67 and 115-116) and emits Connected (controller/mod.rs:327). Nothing clears the answer when the call installs or ends: the only clearing sites are DirectoryState::drain (state.rs:510) and stop_peer (state.rs:490, only when the contact is retired). The Dart gate is unchanged: callState returns while hasLiveCall is false (main.dart:179), setPendingContact runs only in acceptCall (main.dart:160), and endOfCall resets the lifecycle to idle (state_controller.dart:433). The recorded test needed only its scripted peer's ALPN updated to telepathy/session/3 (test commit 77b78a09, sec_accepted_answer_replay.rs:27); repaired, it still fails at line 291 with connected_count=2, open_input_count=2, slot ActiveDirect generation 2, states [Connected, CallEnded("", true), Connected] and one prompt.

## Reproduction (fails on current master)

- Test: `sec::sec_accepted_answer_replay::sec_replayed_accepted_offer_requires_new_prompt`
- Files: `rust/telepathy-core/tests/core_integration_test/sec/sec_accepted_answer_replay.rs`, `rust/telepathy-core/tests/core_integration_test.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_replayed_accepted_offer_requires_new_prompt)'
```

- Native interface and input: A saved contact (remote iroh peer authenticated only by endpoint id) whose previous call the local user accepted.

- Payload / fixture: `Hello { ringtone: None, audio_header: AudioHeader { sample_rate: 48000, codec_enabled: true, vbr: true, residual_bits: 5.0 }, room_hash: None, offer_id: 0x5f3a9c1ed2b48e07 } (speedy ProtocolMessage, u`; `Goodbye { reason: GoodbyeReason::None } (speedy ProtocolMessage, u32 tag 4, u32 reason 3)`; `Hello { ringtone: None, audio_header: AudioHeader { sample_rate: 48000, codec_enabled: true, vbr: true, residual_bits: 5.0 }, room_hash: None, offer_id: 0x5f3a9c1ed2b48e07 } resent within 10 s of the `

Observed result: Repaired rerun FAIL in 1.983 s: `assertion left == right failed` at sec/sec_accepted_answer_replay.rs:291:5, left 1 right 2: a replayed offer id after the accepted call ended must raise a fresh accept prompt; the backend instead connected a second call without one: connected_count=2, open_input_count=2, slot state ActiveDirect for the dummy peer at generation 2, states=[Connected, CallEnded("", true), Connected]. Nextest: 1 test run, 0 passed, 1 failed, exit 100. The captured log shows event="accepted_answer_transferred" once, then a second call_controller_starting. The harness's teardown check (common.rs:1783, ManagerState::Stopped observed 0 times) panics afterwards only because the test aborted before shutdown(). Full output in SEC-001-run.txt.

## Conditions

- The attacker is the remote party of a saved contact, admitted at the session layer by endpoint id alone. No other privilege is needed; the stock caller would generate a fresh offer id per call, so this is a modified (malicious) contact, which is the audit's stated principal.
- The user must have accepted one call from the contact. Every later replay needs none.
- The contact must end its accepted call and resend the identical Hello within 10 s of the last accept or replay; each replay re-records the answer and renews the window, so the sequence is repeatable indefinitely. Since session/3 an offer also carries its own 10 s deadline from first receipt, but idle.rs:279-281 waives it while an answer is held. The answer is keyed by peer, so it survives a reconnect as well as the same session.
- Microphone opening is observed through the audio host's open_input on every platform. ffplay spawning for a video offer needs the desktop build; the Windows overlay is the only non-Flutter visual cue and is off unless the user enabled it.

## Suggested fix

Make a stored accept answer authorize only the same still-pending offer, and retire it when that offer's call is installed. (1) Stop renewing transferred answers: at incoming.rs:364 record only when prompt_guard.is_some(). This prevents indefinite renewal but is not sufficient alone: the original answer would still authorize one immediate post-call replay. (2) Enforce per-call retirement: AcceptedAnswerRegistry::clear_peer already exists (prompts.rs:109, used by stop_peer at state.rs:490); call io.directory.answers().clear_peer(peer) in DirectCalls::call_handshake immediately after activate_direct_call succeeds (controller/mod.rs:120) or in the generation-matched teardown at controller/mod.rs:155. Clearing on activation makes the regression test green and prevents both same-session and reconnect replays. (3) As defense in depth, bind each answer to the live pending incoming generation captured when its prompt is acquired and require take_matching to match that generation, preserving the generation across collision reserve_incoming so legitimate re-drives still work while fresh generations prompt. (4) Once (2) lands, drop the `!answers().holds()` waiver at idle.rs:280 so an expired offer is discarded regardless of stored answers. (5) In Dart, surface an unexpected Connected event as an active contact with a hang-up control rather than dropping it when hasLiveCall is false (main.dart:179). Combine (1) with (2) or a correctly implemented (3); do not treat (1) alone as a fix for the first replay.

Suggested changes:

- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs`:

```rust
// Keep the user's answer to this offer only when a real prompt produced it: a
// transferred answer is already the answer to the re-driven offer and must not
// renew its own window.
if prompt_guard.is_some() {
    io.directory.answers().record(peer, args.offer_id);
}
```

- `rust/telepathy-core/src/internal/call/controller/mod.rs`:

```rust
let Some(expected_active) = call_slot.activate_direct_call(call_state.peer)? else { /* ... */ };
// The accepted call is now installed; its answer may not authorize another one.
io.directory.answers().clear_peer(call_state.peer);
```

- `rust/telepathy-core/src/internal/session/idle.rs`:

```rust
// Once answers retire with their call, an expired offer is discarded even if an
// answer is still recorded for it.
if Instant::now() >= offer_deadline_on_arrival {
    info!(event = "incoming_offer_expired_discarded", peer.id = %peer, offer.id = offered);
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
