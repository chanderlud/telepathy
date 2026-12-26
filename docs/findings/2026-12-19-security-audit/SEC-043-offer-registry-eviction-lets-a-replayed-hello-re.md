# SEC-043 — Offer-registry eviction lets a replayed Hello revive a withdrawn, accepted call without a new accept prompt

**Final status (2026-12-22): fixed.** An acceptance lives with its call, so neither a withdrawal nor the eviction of the offer leaves one behind, and a replay can only ask again. Branch: `security-1-consent`. Regression test: `a_withdrawn_offer_is_never_answered_even_after_the_callee_forgot_it` in `rust/telepathy-core/tests/core_integration_test/call/accepted_offers.rs`, `an_acceptance_ends_with_its_call_a_hang_up_or_a_withdrawal` in `rust/telepathy-core/src/internal/call/slot.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: Any saved contact can run it with seven ordered control frames and no special position; the only preconditions are that the user accepted the attacker's call within the last ten seconds and that no other offer id is answered in between. Both are fully under the peer's control once the user has accepted.; impact medium: The accept prompt is an explicit consent control and the defect defeats it for a withdrawn offer: the callee's device answers, reports Connected and starts call audio (microphone capture on a real device) for a call the user has already seen end, and the peer can repeat the cycle. The blast radius is confined to that one callee and one call the user had accepted moments earlier, visible in the UI and endable by hanging up; no data, account or other resource is exposed.) |
| Confidence | high: Reproduced end to end with a scripted caller against a real callee through the public integration harness: the fail-first test fails on exactly the reused answer (second HelloAck, accepted_answer_transferred, ActiveDirect) and the identical sequence without the evicting withdrawals passes as the control. Every trace line was read in the worktree source at commit bfb4078a and the only registry mutations are the ones cited. |
| Fingerprint | `session.negotiation:withdrawn-accepted-offer-tombstone-eviction` |
| Review chain | found by Kimi k3.1-pro (h38-session) → reproduced by GLM 5.4 (v71) → final check by Kimi k3.1-pro (f160) |
| Coverage units | `rust%2Ftelepathy-core%2Fsrc%2Finternal%2Fsession%2Fidle.rs%23Hello%7Bringtone%2Caudio_header%2Croom_hash%2Coffer_id%7D :: rust%2Ftelepathy-core%2Fsrc%2Finternal%2Fmessages.rs%23offer_id%2Bsession_id%20freshness`, `rust%2Ftelepathy-core%2Fsrc%2Finternal%2Fsession%2Fnegotiation%2Fincoming.rs%23accepted-answer%20transfer%20path%20composed%20with%20the%20downstream%20surfaces%20of%20the%20unprompted%20call%20%28microphone%2C%20chat%20auto-save%2C%20video%20playback%2C%20Dart%20call%20state%29 :: lib%2Fmain.dart%23callState%20returns%20while%20no%20live%20call%20is%20installed%20%28the%20hidden%20call%29%3A%20consent%20bypass%20x%20peer-driven%20file%20writes%2C%20process%20spawn%20and%20audio%20capture`, `rust%2Ftelepathy-core%2Fsrc%2Finternal%2Fsession%2Fnegotiation%2Fincoming.rs%23negotiate_incoming_call :: rust%2Ftelepathy-core%2Fsrc%2Finternal%2Fmessages.rs%23offer_id%2Bsession_id%20freshness`, `telepathy%2Fsession%2F3%23offer-scoped%20answers%2C%20Withdraw%20and%20per-offer%20deadlines :: wire%20compatibility%20and%20stale%2C%20replayed%20or%20out-of-order%20acceptance%20across%20the%20protocol%20change` |

## Where the defect is

**Root cause.** A withdrawal is recorded only in IncomingOffers: the active-call handler (controller/mod.rs:412), the idle-loop handler (idle.rs:307) and the prompt-interruption handler (incoming.rs:503) all call incoming_offers().withdraw and never touch AcceptedAnswerRegistry, whose entry for the accepted offer (incoming.rs:365) lives for PARKED_ACCEPT_TRANSFER_TIMEOUT. IncomingOffers::upsert (continuity.rs:186-196) pops the oldest of four records when a fifth unique id arrives, without regard for whether that record's withdrawal is still security-relevant, and a later receive of the evicted id creates a record with withdrawn false and a new HELLO_TIMEOUT deadline. The replay guards in idle.rs:275-292 depend entirely on that flag, and take_matching (prompts.rs:89-94) has no withdrawn check of its own.

**Intended behaviour.** A withdrawal terminally retires its offer id for as long as an answer to it could be replayed: a Hello for a withdrawn offer must be discarded (or rejected) and must never reach answer_transferred, however many other offer ids the peer sends in between. Only a never-withdrawn offer re-driven after a session collision may reuse the acceptance the user recorded for it, and an offer evicted from the bounded registry must not come back with a fresh deadline.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/call/controller/mod.rs` (410) — The saved contact sends Withdraw(A) while the call it had accepted is active. The controller marks A withdrawn in IncomingOffers (line 412) and ends the call as a remote hang-up; the accepted answer recorded for A stays in AcceptedAnswerRegistry.
- **propagation** `rust/telepathy-core/src/internal/session/idle.rs` (306) — Back in the idle loop, each of the peer's four later unique Withdraw(B..E) frames is recorded by incoming_offers().withdraw (line 307), which upserts one record per new id; no prompt is open, so nothing else changes.
- **propagation** `rust/telepathy-core/src/internal/directory/continuity.rs` (186) — With four records held, Withdraw(E) pops the oldest record, A, withdrawal flag included. The replayed Hello(A) then finds no record and pushes a new one with withdrawn false and a fresh HELLO_TIMEOUT deadline (lines 189-196).
- **propagation** `rust/telepathy-core/src/internal/session/idle.rs` (268) — The replayed Hello(A) receives the recreated record; the withdrawn guard (line 275) and the expiry guard (line 279) both pass, so the Hello proceeds to incoming negotiation.
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (193) — After the idle slot is reserved, answers().take_matching(peer, A) returns true because the acceptance recorded at line 365 is still inside its ten-second window; answer_transferred is set and get_accept_handle is never called.
- **propagation** `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (419) — The answer is recorded again (line 365) and the callee writes HelloAck(A), then enters direct-call dispatch with accepted_offer Some(A).
- **sink** `rust/telepathy-core/src/internal/call/controller/mod.rs` (210) — call_handshake activates the slot and run_direct_call starts call audio for the withdrawn offer; the controller emits Connected without a fresh accept decision.

### Evidence
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (365) — Every accepted direct offer, prompted or transferred, is recorded in AcceptedAnswerRegistry before call setup; no withdrawal path removes it.
- `rust/telepathy-core/src/internal/directory/prompts.rs` (89) — take_matching removes the recorded answer for the peer and returns true for the same offer id within PARKED_ACCEPT_TRANSFER_TIMEOUT; it never consults the offer's withdrawn state.
- `rust/telepathy-core/src/internal/directory/prompts.rs` (20) — PARKED_ACCEPT_TRANSFER_TIMEOUT equals HELLO_TIMEOUT, which internal.rs:64 sets to ten seconds.
- `rust/telepathy-core/src/internal/call/controller/mod.rs` (412) — The active-call Withdraw handler only calls incoming_offers().withdraw before ending the call.
- `rust/telepathy-core/src/internal/session/idle.rs` (307) — The idle-loop Withdraw handler likewise only marks IncomingOffers (and closes a parked prompt for that id); it is the path the four evicting withdrawals take.
- `rust/telepathy-core/src/internal/directory/continuity.rs` (186) — At four retained records a fifth unique id pops the oldest; the new record is created with withdrawn false and deadline now + HELLO_TIMEOUT (lines 189-196).
- `rust/telepathy-core/src/internal/session/idle.rs` (275) — offer.withdrawn from IncomingOffers is the only guard that discards a replayed withdrawn offer before negotiation.
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (197) — accepted_answer_transferred is logged when the cached answer is taken; this branch creates no accept prompt.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_withdrawn_accepted_offer.rs` (289) — Red test sec_withdrawn_accepted_offer_cannot_revive_after_registry_eviction: Hello(A), accept, HelloAck(A), ActiveDirect, Withdraw(A), Idle with remote CallEnded, Withdraw(B..E), replayed Hello(A), sentinel Hello(F).
- `rust/telepathy-core/tests/core_integration_test/sec/sec_withdrawn_accepted_offer.rs` (247) — Failing assertion: the callee answered the replayed withdrawn offer with a second HelloAck; call slot ActiveDirect and still one accept prompt.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_withdrawn_accepted_offer.rs` (315) — Control sec_withdrawn_accepted_offer_replay_discarded_without_eviction passes: without the four evicting withdrawals the replay is discarded and the fresh offer opens the second prompt.

## Mechanism

A remote peer the callee has saved as a contact calls with offer A and the user accepts it. While the recorded acceptance is still inside its ten-second window the peer sends Withdraw(A); the callee ends the call as a remote hang-up but keeps the accepted answer cached. The peer then sends four more Withdraw frames for unique ids it never offered. The callee keeps four offer records per peer, so the fourth pushes A's record, withdrawn flag included, out of IncomingOffers. The peer replays Hello(A): the recreated record has withdrawn false and a fresh deadline, so both idle-loop guards pass, and AcceptedAnswerRegistry::take_matching still holds the answer recorded at accept time, so negotiation takes the answer_transferred branch. No accept prompt is opened; the callee writes HelloAck(A), activates the call slot and starts call audio for an offer the user has already seen withdrawn. A fresh sentinel offer queued behind the replay is then consumed by the revived controller as an unexpected message. The same eviction is source-visible to hand a fresh prompt deadline to an expired, evicted offer; that secondary effect was not reproduced. Without the four evicting withdrawals the identical replay is discarded as withdrawn, which the passing control test shows.

## Reproduction (fails on current master)

- Tests: `sec::sec_withdrawn_accepted_offer::sec_withdrawn_accepted_offer_cannot_revive_after_registry_eviction`, `sec::sec_withdrawn_accepted_offer::sec_withdrawn_accepted_offer_replay_discarded_without_eviction`
- Files: `rust/telepathy-core/tests/core_integration_test/main.rs`, `rust/telepathy-core/tests/core_integration_test/sec/mod.rs`, `rust/telepathy-core/tests/core_integration_test/sec/sec_withdrawn_accepted_offer.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_withdrawn_accepted_offer_cannot_revive_after_registry_eviction) | test(sec_withdrawn_accepted_offer_replay_discarded_without_eviction)'
```

- Native interface and input: A remote peer the callee has saved as a contact, speaking telepathy/session/3 over the session control stream, who wants the callee's device to answer and start a call after the callee's user has already seen that call end.

- Payload / fixture: `Hello { offer_id: 0x5eca11d00000001, ringtone: None, audio_header: 48 kHz, codec_enabled, vbr, residual_bits 5.0, room_hash: None }`; `Withdraw { offer_id: 0x5eca11d00000001 } (while the accepted call is active)`; `Withdraw { offer_id: 0x5eca11d00000002 }`; `Withdraw { offer_id: 0x5eca11d00000003 }`; `Withdraw { offer_id: 0x5eca11d00000004 }`; `Withdraw { offer_id: 0x5eca11d00000005 }`; `Hello { offer_id: 0x5eca11d00000001 } (replay of the withdrawn offer)`; `Hello { offer_id: 0x5eca11d00000006 } (fresh sentinel offer)`

Observed result: Nextest: 2 tests run, 1 passed, 1 failed. The red test failed at sec_withdrawn_accepted_offer.rs:247 with: the callee answered the replayed, withdrawn offer 0x5eca11d00000001 with Some(HelloAck { sample_rate: 48000, codec_enabled: true, vbr: true, residual_bits: 5.0, offer_id: 426893210619478017 }), reusing the acceptance the user gave before the withdrawal (after four later withdrawals evicted its record); call slot ActiveDirect, 1 prompts. Its captured log shows call_offer_withdrawn for A, four session_message_received Ok(Withdraw) frames, the replayed Hello, then accepted_answer_transferred, call_controller_starting, and the sentinel Hello(F) as call_controller_unexpected_message. The control passed in 6.4 s: the replay was discarded, F opened the second prompt and the slot stayed PendingIncoming.

## Conditions

- The attacker is a remote peer the callee has admitted: a saved contact or a member of an active room. No identity beyond the endpoint id is needed; the contact already holds the authority to call.
- The callee's user accepted the attacker's offer within the last ten seconds. The revival itself needs no further user action; the user only sees the call end and the device go Connected again.
- Withdraw(A), the four evicting withdrawals and the replayed Hello(A) must be processed within PARKED_ACCEPT_TRANSFER_TIMEOUT (10 s) of the user's acceptance, while A's record is still in the registry (received less than 30 s earlier). The scripted sequence completes in about one second.
- The callee remembers four offers per peer, so exactly four later unique ids evict A; bare Withdraw frames suffice because upsert creates a record for an id it has not seen. The recorded answer must still be the one held for A: a Hello for any other offer before the replay would consume it through take_matching.

## Suggested fix

Make a withdrawal revoke everything that could let the offer answer again, and make registry eviction unable to resurrect a withdrawn offer. Minimal fix for the confirmed path: add AcceptedAnswerRegistry::revoke(peer, offer_id) and call it from all four Withdraw handlers that mutate IncomingOffers next to incoming_offers().withdraw, including the session-candidate bootstrap handler, so take_matching can no longer match a withdrawn offer even after its registry record is evicted. Hardening for the fresh-deadline variant: in IncomingOffers::upsert never evict the record of a withdrawal younger than PARKED_ACCEPT_TRANSFER_TIMEOUT (evict the oldest non-withdrawn or expired record instead), and have take_matching refuse an offer whose registry record is withdrawn. Both sec tests must stay green after the fix.

Suggested changes:

- `rust/telepathy-core/src/internal/directory/prompts.rs`:

```rust
    /// Forgets the answer for `offer_id` when the caller withdrew that offer: a
    /// withdrawn offer must never reuse an earlier acceptance.
    pub(crate) fn revoke(&self, peer: PublicKey, offer_id: u64) {
        let mut answers = self.inner.lock().unwrap();
        if answers
            .get(&peer)
            .is_some_and(|answer| answer.offer_id == offer_id)
        {
            answers.remove(&peer);
        }
    }
```

- `rust/telepathy-core/src/internal/call/controller/mod.rs`:

```rust
                        ProtocolMessage::Withdraw { offer_id } if Some(offer_id) == accepted_offer => {
                            info!(event = "call_offer_withdrawn", peer.id = %peer, offer.id = offer_id);
                            directory.incoming_offers().withdraw(peer, offer_id);
                            directory.answers().revoke(peer, offer_id);
```

- `rust/telepathy-core/src/internal/session/idle.rs`:

```rust
                    ProtocolMessage::Withdraw { offer_id } => {
                        io.directory.incoming_offers().withdraw(peer, offer_id);
                        io.directory.answers().revoke(peer, offer_id);
```

- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs`:

```rust
                        if withdrawn {
                            info!(event = "accept_prompt_offer_withdrawn", peer.id = %peer, offer.id = args.offer_id);
                            io.directory.incoming_offers().withdraw(peer, args.offer_id);
                            io.directory.answers().revoke(peer, args.offer_id);
                        }
```

- `rust/telepathy-core/src/internal/session/bootstrap.rs`:

```rust
                                    ProtocolMessage::Withdraw { offer_id } => {
                                        directory.incoming_offers().withdraw(peer, offer_id);
                                        directory.answers().revoke(peer, offer_id);
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
