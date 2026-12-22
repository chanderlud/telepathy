# SEC-013 — Accepted offer IDs can authorize later calls without a new prompt

**Final status (2026-12-22): fixed.** Same change as SEC-001. A setup that fails ends the acceptance too. Branch: `security-1-consent`. Regression test: `a_replayed_offer_asks_again_on_a_new_session_after_the_call_ended` in `rust/telepathy-core/tests/core_integration_test/call/accepted_offers.rs`, `accepting_a_replayed_offer_does_not_answer_the_next_replay` in `rust/telepathy-core/tests/core_integration_test/call/accepted_offers.rs`, `a_replayed_offer_asks_again_after_the_call_setup_failed` in `rust/telepathy-core/tests/core_integration_test/call/accepted_offers.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: The attacker must be a saved contact and the user must first accept a call, but the contact can then reuse one offer_id without a collision and repeat the bypass inside each refreshed ten-second window.; impact medium: The defect bypasses the explicit fresh-consent decision and starts the normal direct-call/audio path for one saved contact. The demonstrated impact is confined to that call and its timing preconditions; no additional data access was demonstrated.) |
| Confidence | high: Every source step was checked against master e6b42c33 (worktree HEAD 77b78a09), and both real-transport tests reproduced prompt bypass and consent refresh after repairing only the scripted peer's ALPN, with dummy peers, in-memory lookup, and mock audio. |
| Fingerprint | `session.negotiation:accepted-offer-replay` |
| Review chain | also reported by h16-lifecycle (kimi-code/k3.1-pro); h19-session2 (zai/glm-5.4), second pass → reproduced by Kimi k3.1-pro (v13) → final check by Kimi k3.1-pro (f140) |
| Coverage units |  |

## Where the defect is

**Root cause.** AcceptedAnswerRegistry stores only peer, offer_id, and acceptance time (prompts.rs:64-67). negotiate_incoming_call consumes a matching answer (prompts.rs:89-94, incoming.rs:193) without proving that the Hello is the collision re-drive of the still-pending negotiation for which consent was recorded. Ordinary direct-call completion releases the call slot (controller/mod.rs:155) without invalidating the answer, and the answer_transferred path records the answer again with a fresh timestamp (incoming.rs:364-366). The per-offer deadline introduced with telepathy/session/3 (IncomingOffers, idle.rs:268) does not retire an answered offer, and its expired-offer discard is waived while an answer is held (idle.rs:279-281).

**Intended behaviour.** A recorded accept decision must authorize only the same in-flight offer re-driven for its collision replacement. Once that negotiation has entered or completed a direct call, a later Hello is a new call and must obtain a fresh accept decision before HelloAck. Applying a transferred answer must not renew consent for subsequent calls.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/session/idle.rs` (245) — An admitted contact supplies a direct Hello and its offer_id on the existing session control stream; the replayed offer keeps the deadline of its first receipt (line 268) and is not discarded (lines 279-292), so it reaches negotiate_incoming_call (line 338).
- **propagation** `rust/telepathy-core/src/internal/directory/prompts.rs` (89) — The registry removes and accepts an answer using only peer identity, offer_id equality (line 93), and elapsed time; it has no session generation, pending-negotiation state, or replacement proof.
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (193) — A match sets answer_transferred, so the else branch that invokes the user accept callback (lines 199-208, get_accept_handle at line 202) is skipped.
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (364) — The transferred answer is recorded again after the bypass, refreshing accepted_at for another replay window.
- **sink** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (419) — After sending HelloAck { audio_header, offer_id }, negotiation dispatches perform_call_handshake_dispatch (line 428), the ordinary direct-call handshake, without a fresh accept decision.

### Evidence
- `rust/telepathy-core/src/internal/directory/prompts.rs` (64) — AcceptedAnswer contains only offer_id and accepted_at; the enclosing map key is the peer identity.
- `rust/telepathy-core/src/internal/directory/prompts.rs` (93) — The only freshness predicate is offer_id equality and elapsed time below PARKED_ACCEPT_TRANSFER_TIMEOUT.
- `rust/telepathy-core/src/internal.rs` (64) — HELLO_TIMEOUT, reused as the accepted-answer lifetime, is ten seconds.
- `rust/telepathy-core/src/internal.rs` (77) — const ALPN: &[u8] = b"telepathy/session/3" (commit 4f260045): the protocol change that refused the recorded session/2 scripted peers until their ALPN was repaired.
- `rust/telepathy-core/src/internal/session/idle.rs` (279) — The expired-offer discard is waived while io.directory.answers().holds(peer, offered) is true, so the per-offer deadline does not bound a replay of an answered offer.
- `rust/telepathy-core/src/internal/directory/state.rs` (510) — The answer registry is cleared on directory drain (and per peer by stop_peer at line 490, only when the contact is retired); ordinary direct-call teardown does not drain the directory.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (155) — Normal call completion releases the matching call-slot owner with release_if_match but does not invalidate AcceptedAnswer.
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (202) — Only the non-transferred branch calls get_accept_handle; a matching transferred answer (line 193) bypasses this callback.
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (364) — Both a newly accepted prompt and an answer_transferred negotiation record the accepted answer.
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (419) — The transferred path emits HelloAck { offer_id } before perform_call_handshake_dispatch (line 428).
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (212) — The direct-call path starts call audio (run_direct_call -> start_call_audio) and connects it to the peer connection.
- `lib/main.dart` (160) — The normal Flutter accept path sets Connecting and the pending contact after the user accepts; the replay bypass does not execute this path.
- `lib/main.dart` (179) — Flutter discards callState callbacks while hasLiveCall is false.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_accepted_offer_replay.rs` (356) — The real-transport regression test requires a fresh prompt after the accepted call ends; current code (worktree HEAD 77b78a09) fails with Answered(1), one prompt, two Connected callbacks, and ActiveDirect.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_accepted_offer_replay.rs` (428) — The second regression test requires a fresh prompt after a replayed call ends; current code instead auto-answers a third call.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_accepted_offer_replay.rs` (24) — The scripted peer's ALPN, repaired to telepathy/session/3 in commit 77b78a09. As recorded (telepathy/session/2) the handshake was refused and both tests timed out at line 104 ("open a scripted control stream: Elapsed(())") before reaching the property.

## Mechanism

A saved contact can reuse the offer_id from a direct call the local user accepted, after that call has ended, to start another direct call without a new accept prompt. On the same live session with an idle call slot, a replay within ten seconds takes the accepted-answer transfer path, sends HelloAck, and enters the normal direct-call/audio handshake. The transferred answer is recorded again, so another replay inside the refreshed window also bypasses the prompt. In the Flutter frontend, the skipped acceptCall path is also where pending-call state is installed, and callState returns while no live call exists.

Current code (master e6b42c33, worktree HEAD 77b78a09): the session protocol is telepathy/session/3 (internal.rs:77, commit 4f260045) and HelloAck now carries the offer_id, but the accepted-answer path is unchanged. take_matching (prompts.rs:89) still matches on peer, offer_id and elapsed time; the replay is admitted by session_inner (idle.rs:245; the per-offer deadline at idle.rs:268 does not discard it, and the expired-offer discard at idle.rs:279-281 is waived while answers().holds is true); negotiate_incoming_call sets answer_transferred (incoming.rs:193-198), resolves Ok(true) without a prompt (incoming.rs:244), re-records the answer (incoming.rs:364-366) and writes HelloAck { offer_id } (incoming.rs:419) before perform_call_handshake_dispatch (incoming.rs:428). The answer is cleared only by DirectoryState::drain (state.rs:510) or stop_peer (state.rs:490); call teardown at controller/mod.rs:155 does not touch it. The Dart side is unchanged (main.dart:160, 179). The recorded tests needed only their scripted peer's ALPN updated to telepathy/session/3 (commit 77b78a09, sec_accepted_offer_replay.rs:24); repaired, both still fail: the replay is answered with HelloAck (Answered(1)) after one prompt and two Connected callbacks, and the replay's answer is recorded again, authorizing a third call.

## Reproduction (fails on current master)

- Tests: `sec::sec_accepted_offer_replay::sec_accepted_offer_replay_prompts_again_after_call_ends`, `sec::sec_accepted_offer_replay::sec_accepted_offer_replay_does_not_refresh_consent`
- Files: `rust/telepathy-core/tests/core_integration_test/sec/sec_accepted_offer_replay.rs`, `rust/telepathy-core/tests/core_integration_test.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_accepted_offer_replay_prompts_again_after_call_ends) | test(sec_accepted_offer_replay_does_not_refresh_consent)'
```

- Native interface and input: A saved remote contact controls its endpoint and session-control messages after the local user accepted and ended one direct call.

- Payload / fixture: `ProtocolMessage::Hello { ringtone: None, audio_header: { sample_rate: 48000, codec_enabled: true, vbr: true, residual_bits: 5.0 }, room_hash: None, offer_id: 0x6b1f7d2e4a9cb305 } (ALPN telepathy/sessi`; `The identical Hello sent again after each local hang-up, while the call slot is Idle and less than ten seconds has elapsed since the latest accepted-answer record.`

Observed result: Repaired rerun: Nextest ran 2 tests: 0 passed, 2 failed (1.395 s). The first failed at sec/sec_accepted_offer_replay.rs:356:5 with: "the replayed offer id 0x6b1f7d2e4a9cb305 was answered with Answered(1) instead of a new accept prompt after its accepted call ended (prompts opened=1, Connected callbacks=2, slot=ActiveDirect)". The second failed at :428:5 with: "the answer applied to the first replay was recorded again and authorized a third call with Answered(1) instead of a new accept prompt (prompts opened=1)". Answered(1) is the HelloAck tag, which in session/3 names the replayed offer_id. The log shows three accepted_answer_transferred events across the two tests. The harness's ManagerState::Stopped teardown check (common.rs:1783) panics after each only because the test aborted before shutdown(). Output in SEC-013-run.txt.

## Conditions

- The attacker is a saved contact admitted by its endpoint identity; an unknown peer cannot reach this direct-call path.
- The local user previously accepted a direct offer from that contact with the reused offer_id.
- The accepted negotiation has ended, the direct-call slot is idle, and the attacker sends a valid direct Hello with the same offer_id.
- The replay arrives within ten seconds of the latest accepted-answer record; each auto-accepted replay records a fresh timestamp. The offer's own ten-second deadline from first receipt does not discard it, because the expired-offer discard is waived while an answer is held.

## Suggested fix

Tie an accepted answer to the pending negotiation and its collision-replacement lifecycle, rather than treating peer plus offer_id plus time as sufficient authority. Invalidate the answer when the accepted negotiation is handed off to the direct-call controller: AcceptedAnswerRegistry::clear_peer (prompts.rs:109) already exists, so call it in DirectCalls::call_handshake after activate_direct_call (controller/mod.rs:120) or in the generation-matched teardown at controller/mod.rs:155. Do not re-record an answer merely because it was transferred (incoming.rs:364: record only when prompt_guard.is_some()), and drop the answers().holds waiver on the expired-offer discard at idle.rs:280 once answers retire with their call. Preserve the generation-checked pending-prompt transfer pattern, and keep both fail-first regression tests to prove that a post-call replay prompts and that consent cannot be refreshed.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
