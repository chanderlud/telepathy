# SEC-033 — A declined saved contact can immediately raise another incoming-call prompt on the same session (no cooldown)

**Final status (2026-12-22): fixed.** A decline pauses the contact for two seconds, doubling to a minute. The pause ends when the contact is removed. Branch: `security-1-consent`. Regression test: `a_declined_contact_cannot_raise_the_next_prompt_at_once` in `rust/telepathy-core/tests/core_integration_test/call/accepted_offers.rs`, `a_removed_contact_starts_without_its_prompt_pause` in `rust/telepathy-core/src/internal/directory/state.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood high: Any saved contact can trigger it with two consecutive Hello frames on a session it already holds; no race and no precondition beyond the victim declining or ignoring the prompt, and the attacker is authenticated only by its endpoint id.; impact low: The effect is repeated modal accept prompts and ringtone playback from a contact the user can remove; no confidentiality, integrity or availability loss beyond the dialog, and each prompt is dismissible.) |
| Confidence | high: Every trace and evidence line was verified against source at master e6b42c33 (worktree HEAD 77b78a09), and the core-side path was reproduced end to end over the real iroh transport with the integration harness after repairing only the scripted peer's ALPN, failing on the defect assertion in two consistent runs (before and after the test commit). The Flutter sink was verified by source only (each callback maps one-to-one to a modal route push) and was not executed. |
| Fingerprint | `session.incoming-call.decline-without-cooldown` |
| Review chain | reproduced by GLM 5.4 (v33) → final check by Kimi k3.1-pro (f140) |
| Coverage units |  |

## Where the defect is

**Root cause.** In Sessions::negotiate_incoming_call (rust/telepathy-core/src/internal/session/negotiation/incoming.rs:340-359) the !accepted branch writes Reject, calls release_pending and returns ContinueSession without recording the decline. IncomingNegotiationOutcome::to_outcome (incoming.rs:594) maps that to Ok(true), so session_outer (idle.rs:145) immediately runs session_inner again and reads the peer's next frame. The only per-peer offer state is PendingAcceptTransferRegistry (prompts parked for collision adoption, prompts.rs:59), AcceptedAnswerRegistry, whose record (prompts.rs:76) is called only on accept (incoming.rs:365), and IncomingOffers (continuity.rs:153), which stores only each offer's deadline and withdrawn flag; none stores a decline or a next-allowed-offer time. acquire_incoming_call_slot -> directory.reserve_incoming (state.rs:544) checks only session currency and slot availability, so the slot released by the decline is re-acquired at once and the else branch at incoming.rs:199-208 invokes get_accept_handle for every fresh direct offer.

**Intended behaviour.** After the local user declines a direct-call offer from a peer (or lets the prompt time out), the core should suppress further accept prompts for that peer for a bounded window, ideally with an escalating backoff for repeated declines, and answer repeated offers itself (Reject or Busy) without consulting the user again. The repository already applies this kind of control to a comparable peer-paced re-arm: room-dial re-arms are gated by a next_attempt_at backoff curve (rust/telepathy-core/src/internal/runtime/room_dials.rs:142, constants at lines 11-12).

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/session/idle.rs` (245) — A saved contact's Hello is read from the session control stream; session_inner validates only the audio header and ringtone size (lines 250-263) and the offer's deadline (lines 268-292), and passes the peer-chosen offer_id to incoming negotiation (line 338).
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (202) — After reserve_incoming (line 73) acquires the idle slot, prompts().take_valid (line 181) finds no parked prompt and answers().take_matching (line 193) finds no accepted answer, so the else branch (lines 199-208) calls callbacks.get_accept_handle: the platform accept prompt.
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (340) — if !accepted: the user's Deny writes Reject { offer_id, Declined } (line 352), calls release_pending (lines 353-357) and returns ContinueSession (line 358); no decline timestamp, cooldown or budget is recorded.
- **propagation** `rust/telepathy-core/src/internal/session/idle.rs` (145) — to_outcome maps ContinueSession to Ok(true), so the loop (line 133) immediately calls session_inner again, which reads the peer's next frame (the second Hello) with no delay.
- **propagation** `lib/main.dart` (121) — The Flutter callback's only relevant gate is hasLiveCall (lib/controllers/state_controller.dart:79), false after a decline, so the second callback plays the ringtone (playSoundEffect, line 136) and reaches acceptCallPrompt (line 148).
- **sink** `lib/core/utils/dialog_utils.dart` (172) — navigator.push(promptRoute) pushes another modal incoming-call route right after the user denied the previous one; each repetition consumes the user's attention and consent.

### Evidence
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (352) — write_message(Reject { offer_id, Declined }) followed only by release_pending (lines 353-357) and return Ok(ContinueSession) (line 358); this is the entire decline bookkeeping.
- `rust/telepathy-core/src/internal/directory/prompts.rs` (64) — AcceptedAnswer { offer_id, accepted_at } is the only per-offer answer record; record (line 76) is called only on accept (incoming.rs:365); neither this module nor IncomingOffers (continuity.rs:135-140: deadline and withdrawn flag only) has a declined-offer or cooldown structure.
- `rust/telepathy-core/src/internal/directory/state.rs` (544) — reserve_incoming checks only the session relation (lines 549-556) and slot availability (lines 558-560), so a slot released by the decline is re-acquired at once for the next Hello.
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (594) — to_outcome returns true for ContinueSession, keeping the session loop alive for the next frame.
- `rust/telepathy-core/src/internal/session/mod.rs` (264) — observe_peer_message tracks only a crossing goodbye; there is no per-peer message or offer rate accounting anywhere on the path.
- `rust/telepathy-core/src/internal/runtime/room_dials.rs` (142) — Comparable baseline inside the repository: room-dial re-arms are gated by next_attempt_at with a backoff curve (ROOM_DIAL_BACKOFF_BASE_MS / ROOM_DIAL_BACKOFF_MAX_MS, lines 11-12); no equivalent control exists for post-decline direct-call prompts.
- `rust/telepathy-core/src/internal.rs` (77) — const ALPN: &[u8] = b"telepathy/session/3" (commit 4f260045): the protocol change that refused the recorded session/2 scripted peers until their ALPN was repaired.
- `lib/main.dart` (121) — hasLiveCall (connecting/active/ending only, lib/controllers/state_controller.dart:79) is the only relevant gate in acceptCall; nothing records a recent denial.
- `lib/core/utils/dialog_utils.dart` (148) — The ten-second timer (timeout at line 121) closes one prompt and returns false; it imposes no interval before the next prompt, and a timed-out prompt follows the same !accepted path.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_incoming_call_decline_cooldown.rs` (172) — The scripted victim's accept callback counts each get_accept_handle call and answers false (Deny), modelling the Flutter Deny button.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_incoming_call_decline_cooldown.rs` (279) — Red test final assertion fails on current code (worktree HEAD 77b78a09) with 'prompt count is 2 instead of 1' (SEC-033-run.txt); the core wrote the second Reject only after the second prompt resolved.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_incoming_call_decline_cooldown.rs` (36) — The scripted peer's ALPN, repaired to telepathy/session/3 in commit 77b78a09; as recorded (telepathy/session/2) the handshake was refused and the test timed out at line 106 ("open a scripted control stream: Elapsed(())") before reaching the property.

## Mechanism

A saved contact whose direct-call Hello the local user declined can send another Hello with a fresh offer id on the same session stream as soon as the Reject completes, and the core calls the platform accept callback (get_accept_handle) again; the Flutter app maps each call to a new modal accept dialog and ringtone playback. Nothing records the decline: there is no per-peer decline timestamp, cooldown or re-prompt budget, so the contact can repeat this at wire speed for as long as the user keeps the contact. The one-pending-slot control and the ten-second dialog timeout bound concurrent state only; a prompt the user ignores for ten seconds resolves false and follows the same path. Reproduced over the real iroh transport with the integration harness: two sequential offers produced two accept prompts (expected one).

Current code (master e6b42c33, worktree HEAD 77b78a09): the protocol is telepathy/session/3 (internal.rs:77) and Reject now carries the offer_id (messages.rs:76-79), and the callee keeps one deadline per offer (IncomingOffers, continuity.rs:153), but the decline path is unchanged. After acquire_incoming_call_slot (incoming.rs:73) finds no parked prompt (prompts().take_valid, line 181) and no accepted answer (answers().take_matching, line 193), the else branch at lines 199-208 calls get_accept_handle for every fresh direct offer. On Deny the !accepted branch (incoming.rs:340-359) writes Reject { offer_id, Declined } (line 352), calls release_pending (lines 353-357) and returns ContinueSession (line 358) without recording the decline; to_outcome (incoming.rs:594) maps that to Ok(true) and session_outer (idle.rs:133-147) runs session_inner again at once. reserve_incoming (state.rs:544-563) checks only the session relation and slot availability, so the slot released by the decline is re-acquired for the next Hello. The Dart sink is unchanged (main.dart:121-148, dialog_utils.dart:148 and 172). The recorded test needed only its scripted peer's ALPN updated to telepathy/session/3 (commit 77b78a09, sec_incoming_call_decline_cooldown.rs:36); repaired, it still fails with prompt count 2 instead of 1.

## Reproduction (fails on current master)

- Test: `sec::sec_incoming_call_decline_cooldown::sec_declined_contact_hello_does_not_immediately_reprompt`
- Files: `rust/telepathy-core/tests/core_integration_test/sec/sec_incoming_call_decline_cooldown.rs`, `rust/telepathy-core/tests/core_integration_test.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_declined_contact_hello_does_not_immediately_reprompt)'
```

- Native interface and input: A saved contact (remote iroh peer authenticated only by its endpoint id) that wants to keep the victim's screen in an incoming-call prompt after being declined; it holds no authority beyond placing calls.

- Payload / fixture: `Hello{ringtone: None, audio_header{sample_rate: 48000, codec_enabled: true, vbr: true, residual_bits: 5.0}, room_hash: None, offer_id: 0x1111} (speedy tag 0, u64 length-delimited frame on the session `; `Hello{ringtone: None, audio_header{sample_rate: 48000, codec_enabled: true, vbr: true, residual_bits: 5.0}, room_hash: None, offer_id: 0x2222} sent on the same stream immediately after the first Rejec`

Observed result: Repaired rerun FAIL at sec/sec_incoming_call_decline_cooldown.rs:279:5 in 1.337 s: assertion `left == right` failed: a contact whose offer the user just declined raised another accept prompt: prompt count is 2 instead of 1 (left: 2, right: 1). The core invoked get_accept_handle for both offers and wrote the second Reject only after the second prompt resolved; the event log shows incoming_connection followed by three session_message_received frames (KeepAlive, Hello, Hello). Nextest: 1 test run, 0 passed, 1 failed, exit 100; the harness's ManagerState::Stopped teardown check (common.rs:1783) panics afterwards only because the test aborted before shutdown(). Output in SEC-033-run.txt.

## Conditions

- The attacker is an admitted saved contact, i.e. a remote iroh peer authenticated only by its endpoint id; unknown endpoints are closed at admission (rust/telepathy-core/src/internal/session/connect.rs:68-69) and cannot reach this path.
- The contact holds only the design's 'may call' authority; the defect adds re-prompting at wire speed after each decline, which the design does not grant.
- The local user declines the accept prompt (Deny, or lets it auto-dismiss after ten seconds); the test models the Deny result.
- The second Hello is sent on the same session stream right after the first Reject; no race is involved: the decline bookkeeping (Reject, release_pending) completes before the loop reads the next frame, which the test confirms by waiting for the call slot to go idle.

## Suggested fix

Record declines per peer and suppress re-prompts for a bounded window. In rust/telepathy-core/src/internal/directory/prompts.rs add a DeclinedOfferRegistry next to AcceptedAnswerRegistry (peer -> last decline Instant plus a repeat count, with record, is_within_cooldown and clear; clear it wherever answers().clear() runs at state.rs:510 and clear_peer at state.rs:490). In rust/telepathy-core/src/internal/session/negotiation/incoming.rs record the decline on every local decline or expiry path that continues the session: the !accepted branch (lines 340-359), the end_call_requested local-hangup branch (lines 266-288), and the offer-deadline expiry branch (lines 289-316). Before the else branch at line 199 calls get_accept_handle (line 202) for a fresh direct offer, if the peer decline is younger than the cooldown, release the negotiation pending generation with io.directory.release_pending (preserving its current stale/replaced-session semantics at state.rs:568-585), write Reject { offer_id, Declined } (or Busy), emit an info event, and return ContinueSession without consulting the user. Use an escalating backoff for repeated declines, mirroring the room-dial throttle in rust/telepathy-core/src/internal/runtime/room_dials.rs (line 142, constants at lines 11-12). The committed red test turns green once the second offer no longer invokes the accept callback.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
