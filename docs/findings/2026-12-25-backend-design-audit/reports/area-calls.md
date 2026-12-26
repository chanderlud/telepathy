# CALL: call slot, direct call, errors, frontend events, facade

Paths are relative to `rust/telepathy-core/src/internal/` unless they start with `../`, `lib/`, `docs/` or `tests/` (= `rust/telepathy-core/tests/core_integration_test/`). "By reading" marks a claim that was not executed.

## How it works now

**State owners**

| State | Owner | Guard |
|---|---|---|
| Who holds the one call: state, peer, generation, last acceptance, last hang-up, last connected, web microphone | `CallSlot` (`call/slot.rs:71-96`), cloned into 8 long-lived owners | std mutex and one `Notify` |
| Held call: peer, offer, slot snapshot, end notice, event sender | `HeldCalls` (`directory/held_call.rs:33`) | own std mutex, taken before the slot's |
| Outgoing offer id and deadline, keyed by slot generation | `OutgoingOffers` (`directory/continuity.rs:18-32`) | own std mutex |
| Parked prompt and the slot snapshot it retains | `PendingAcceptTransferRegistry` (`directory/prompts.rs:59`) | own std mutex |
| Offers received and offers withdrawn, per peer | `IncomingOffers`, `WithdrawnOffers` (`directory/continuity.rs`) | own std mutexes |
| Start permit: a `Notify` and a generation | `SessionState` (`session/mod.rs:312-355`) | atomic |
| Chat and video port of the active call, keyed by slot snapshot | `SessionState.call_port` (`session/mod.rs:207-233`) | std mutex |
| Audio test registration | `AudioControls.end_audio_test` (`media/controls.rs:37`) | std mutex |
| Room join and room state | `RoomRegistry` (`room/registry.rs`) | std mutex and RwLock |

**Tasks.** The direct call controller has no task of its own. It runs in the session task because it borrows the session's control stream. The slot area spawns one timer per held call (`held_call.rs:68`) and one per parked prompt (`prompts.rs:197`). `FrontendEvents` is one dispatcher task, spawned by its first emission. The audio test runs in its caller's future.

**Channels.** A bounded chat queue (8) and video queue (8) per call, one unbounded queue into the event dispatcher.

**Teardown of a direct call.** The controller loop ends, the port closes, video joins, audio joins, the slot is either held or released, `CallEnded` is emitted, then a goodbye is queued on error (`call/controller/mod.rs:118-240`).

**Release paths.** Production code releases the slot at 9 kinds of site: `controller:144,198`, `held_call:110,138`, `prompts:50`, `state.rs:479,513,710,743`, `PendingDirectCallSlot::release` (8 call sites in `incoming.rs`, 1 in `outgoing.rs`, 1 in `negotiation/mod.rs`, 1 in `directory/mod.rs:600`), `idle.rs:250`, `registry.rs:210,422`, `intent.rs:570`, `internal.rs:521,531`.

## Direct answers

- **One state machine with one owner?** Yes for the state: slot, held call, outgoing offer, ringing offer, port and audio-test registration are all facts about the one current call (CALL-02). The controller should stay a separate I/O loop, because it borrows the session's stream.
- **Is call ending decided in one place?** No. `CallSlot::end` was meant to be that place, but it returns a `bool` and 11 sites emit `CallEnded` (CALL-03).
- **Does the error type carry distinctions no caller uses?** Yes. 8 of 46 variants are never constructed, and production code branches on 11 of the rest (CALL-06).
- **Does the event queue need its parts?** Ordering, the per-peer supersede rule, the chat backlog and the flush are needed. The two "wait for an answer" uses are not (CALL-05).
- **Is `TelepathyHandle` a sound facade?** The composition is sound. Three methods hold policy that belongs to the call owner, and `end_call` cannot say which call it means (CALL-04, CALL-08).

## Findings

### CALL-01: A ringing slot does not know which offer it rings for, so it can be orphaned
- Kind: bug class (reproduced)
- Evidence:
  - `PendingDirectCallSlot::try_acquire_incoming(call_slot, peer)` (`call/slot.rs:736`) takes no offer id or deadline. `CallSlotInner` (`slot.rs:81-96`) learns the offer only in `accept`.
  - When a session is replaced, its negotiation leaves the slot for the successor: `SessionRelation::Replaced => false` (`directory/state.rs:687-700`). Nothing checks that a successor will claim it.
  - An outbound replacement parks the prompt, which carries a reaper. An inbound one does not: `mark_replaced_by_outbound` runs only if `connection.side().is_client()` (`session/bootstrap.rs:118-124`), so `AcceptPromptGuard::drop` just cancels the prompt (`prompts.rs:131-150`). No timer remains.
  - `Withdraw` on an idle session closes held calls and parked prompts only (`session/idle.rs:344-355`, `directory/mod.rs:167-170`). It never looks at the slot.
- Cost today: **reproduced 3 of 3 times** on a scratch copy of the base commit.
  1. The peer calls and the prompt opens on session A.
  2. The peer's own dial, which wins the tie-break, replaces A with session B. The prompt is cancelled and the slot stays `PendingIncoming`.
  3. The peer sends `Withdraw` on B, as the app does when its user hung up between sessions (`idle.rs:113-122`).
  4. 20 s later, 10 s past the offer's deadline, the slot is still `PendingIncoming`. No prompt is shown and no event was sent. `start_call` to that peer returns `Ok(())` and sends no offer.
  - By reading: calls to others and `join_room` get `CallAlreadyActive`, and manager restart and profile switch get `ManagerRestartDuringCall`, until session B ends or the peer calls again.
  - The control (same withdrawal without a replacement) frees the slot.
  - The same hole was closed by hand for hang-up and for withdrawal on the old session (`incoming.rs:282-305, 361-380`). By reading, decline (`:411-429`), expiry (`:306-328`) and prompt crash (`:394-409`) still leave the slot behind if the session is replaced before they release.
  - Related fixes: `glare-hang-up-leaves-prompt-parked` (two orderings), `crashed-accept-prompt-leaks-pending-slot`, `accept-prompt-expiry-collision-leaks`.
- Proposal:
  1. `reserve_incoming` passes `offer_id` and `deadline` into the slot, stored as `Ringing { peer, offer_id, deadline }`.
  2. The slot owner arms one timer per ringing call, keyed by generation. At the deadline an unanswered call ends, whichever session or registry holds its prompt.
  3. `withdraw_incoming(peer, offer_id)` also ends an unanswered ringing call for that offer.
  4. The parked-prompt registry then keeps only the prompt handle. Its reaper, its `generation` field and `close(slot)` go.
- Invariants to keep: a replaced session never ends its successor's call (the generation key); an accepted offer outlives the prompt deadline (the timer checks "unanswered" under the lock); a re-drive keeps the first deadline (matching keeps the stored value); an expiry still counts for the Prompt Pause; the caller still gets `Reject(Unanswered)` when a session is live.
- Bug classes closed: a pending incoming slot with no owner. The slot cannot outlast its offer, whatever path forgets it.
- Size: +50 to +80, -40 to -70. `slot.rs`, `state.rs`, `directory/mod.rs`, `prompts.rs`, `incoming.rs`.
- Risk: low to medium. No wire, storage or FRB change.
- Verification: add the scratch test (`/home/coder/.quarantine/backend-design-audit/scratch-call/orphan_tests.rs`). `accepted_offers.rs`, `offer_protocol.rs` and `lifecycle.rs` cover the neighbours. Gap: decline and expiry racing an inbound replacement.
- Confidence: high for the bug and its cause. The caller was scripted; two real apps were not driven through this ordering.

### CALL-02: One call's facts are spread over six stores joined by generation numbers
- Kind: over-engineering, bug class
- Evidence, the same fact held more than once:

| Fact | Copies |
|---|---|
| Which call | `inner.generation`; `Acceptance.generation`, `hung_up`, `connected` (`slot.rs:71-96`); `OutgoingOffer.generation`; `start_call_generation`; `HeldCall.owner`; `CallPort.owner`; the parked prompt's `generation` |
| Peer | `direct_peer`, `HeldCall.peer`, and the generation, which already fixes it |
| Accepted offer | `Acceptance.offer_id`, `HeldCall.offer_id`, `ControlledCall.accepted_offer` |
| A call is held | `AwaitingRedrive` and `HeldCalls.held.is_some()`, kept equal by a documented lock order (`held_call.rs:52-53`) |
| How long it is held | `Acceptance.until` and the hold timer's own `until` |
| Which pending state matched | the `Matched*` variant and the snapshot's `state`; hence the impossible `(_, None)` arm in `state.rs` `start_call` |
| May release if the session is absent | `release_if_session_absent` is true exactly for owned incoming slots (`slot.rs:736-786`) |

  - `direct_peer: Option` allows `RoomCall` with a peer and `ActiveDirect` without one. The test-only `try_acquire` builds the first (`slot.rs:1118-1137`).
  - Three hand-written `Notify` loops wait on the slot (`slot.rs:523, 568, 591`).
  - `CallPorts::open_port` reads the slot, takes an async directory turn, then locks the session to find the port of the call the slot already names (`port.rs:146-152`).
- Cost today: each of these was added after a race. `git log -- call/slot.rs` lists 11 commits, 6 of them `fix(core)`. `acceptance-outlives-its-call` records the lesson: acceptance moved into the slot because a separate registry had missed an exit.
- Proposal: a `Calls` owner that replaces `CallSlot`, `HeldCalls`, `OutgoingOffers`, `CallPorts`' lookup and the audio-test registration.

```rust
struct Calls { state: Arc<Mutex<State>>, changed: Arc<Notify>, events: FrontendEvents }
struct State { last_id: u64, current: Option<Call> }
struct Call { id: CallId, hung_up: bool, kind: CallKind, /* wasm: web_input */ }
enum CallKind {
    Direct { peer: PublicKey, connected_reported: bool, phase: DirectPhase },
    Room, AudioTest { end: Arc<Notify> }, IdentitySwitch,
}
enum DirectPhase {
    Dialing { offer: Option<OwnOffer>, crossed: Option<Acceptance> },
    Ringing { offer_id: u64, deadline: Instant },
    Accepted(Acceptance),                       // answered, still connecting
    Active { port: CallPort, acceptance: Option<Acceptance> },
    Held { acceptance: Acceptance, notice: CallEnd },
}
```

  Callers hold a `CallId`. Transitions are methods that take it and check the phase they need. One `wait_until(predicate)` replaces the three loops. `open_port(peer)` becomes a synchronous lookup.
- Invariants to keep:
  - A stale owner cannot release a newer call: `CallId` is unique per acquisition.
  - A pending owner cannot release a call that became active: `end_pending(id)` requires a pending phase. Today the `state` field of the snapshot does this.
  - Hold and hang-up cannot miss each other: one lock instead of two in a fixed order.
  - Chat never reaches the next call: the port lives in `Active` and still closes first in teardown. `open_port` must also refuse once the session is stopped, as `session/mod.rs:214` does.
  - Session relation checks stay in the directory turn, which calls into `Calls`.
- Bug classes closed: state that outlives its call, disagreement between the slot and a side registry, impossible state and peer pairs.
- Size: production -350 to -500, +250 to +350. This is the sum of `slot.rs` 805, `held_call.rs` 158, the `OutgoingOffers` part of `continuity.rs` (about 80) and `port.rs` lookup code (about 30) against an estimate of the types above. The gain is fewer states more than fewer lines.
- Risk: high. It touches negotiation, directory, media, rooms and the identity switch. No wire change. `CallSlot` is public and tests read `call_slot().snapshot()`, so keep a read-only view.
- Verification: `accepted_offers.rs`, `negotiation_races.rs`, `offer_protocol.rs`, `lifecycle.rs`, `public_start.rs`. The browser suite is needed for the microphone.
- Confidence: high on the duplication, medium on size. Do CALL-01 and CALL-03 first; both are steps toward it.

### CALL-03: Eleven places report the end of a call, each repeating the rule
- Kind: bug class
- Evidence:
  - `CallEnded` is emitted at `controller/mod.rs:224`, `held_call.rs:142`, `idle.rs:222`, `bootstrap.rs:424`, `incoming.rs:455, 482, 513`, `outgoing.rs:348`, `iteration.rs:360`, `../internal.rs:484` and `room/controller.rs:112`.
  - `CallSlot::end` returns "whether the caller has to tell the frontend" as a plain `bool` (`slot.rs:666-671`). It crosses up to four layers, and `slot.release()?;` drops it without a warning (`incoming.rs:298, 378`, `directory/mod.rs:600`).
  - The controller does not use `end`. It repeats release plus `is_hung_up` (`controller/mod.rs:198-225`).
  - `incoming.rs:448-457` reports a call that it did not release, an exception to "whoever releases reports".
  - `end` releases under one lock and reads `hung_up` under another. By reading, a newer call hung up between the two overwrites `hung_up` and the old call reports a false end. The window is a few instructions.
  - The outcome of one call passes through `CallControllerOutcome`, `CallEnding`, `CallClose`, `HandshakeDispatch`, then `IncomingNegotiationOutcome` or `HelloResponse` and `OutgoingNegotiationOutcome`, and ends as a `bool`.
- Cost today: four solution documents and three commits, which overlap, concern a missing, doubled, early or wrong end: `terminal-call-state-before-slot-release` (whose first fix missed a branch), `session-teardown-ends-active-call-silently`, `stale-session-reports-replacement-call-ended`, `accepted-call-ends-during-collision`, and commits `9481aff1`, `4efb3ee1`, `e56004f9`.
- Proposal: `Calls::end(id, reason: EndReason)` releases, decides and emits under one lock. Emission is a non-blocking channel send, so it is safe there. It returns nothing that a caller must act on.
  - `EndReason` is an enum (`PeerHungUp`, `Declined`, `Unanswered`, `Busy`, `SessionStopped`, `Failed(ErrorKind)` and so on). One function renders it to text, replacing `(String, bool)` tuples and the five `peer_*_message` helpers' scattered callers.
  - The rule is one `match`: hung up is silent, unanswered ringing is silent, anything else is one event.
  - `accept` on a call that is already over emits the end itself, which removes the exception above.
  - `call_handshake` returns `CallClose` only. `CallControllerOutcome` and `CallEnding` merge into `CallEnd { reason, close }`, and `HandshakeDispatch` goes.
- Invariants to keep: release before report (one method, that order); exactly one report (taking the call out of `current` is the claim); no report after a hang-up (same lock); audio and video joined before release (the controller still calls `end` last).
- Bug classes closed: silent ends, doubled ends, ends reported before release, ends reported for another owner's call.
- Size: -150 to -230, +80 to +120, about 10 files.
- Risk: medium. No wire or FRB change if `CallState::CallEnded(String, bool)` stays.
- Verification: `end_messages.rs`, the `ends_once` tests in `accepted_offers.rs`, `parked_callbacks.rs`.
- Confidence: high.

### CALL-04: `end_call` and call events do not say which call they mean
- Kind: API shape, bug class
- Evidence:
  - `end_call()` snapshots whatever call is current when it runs (`../internal.rs:310-345`). It also serves as "stop the audio test" (`lib/screens/settings/sections/audio_settings.dart:277`).
  - `CallState` carries no call identity, so Dart keeps its own: `_callAttempt`, `_nextCallAttempt`, `isCurrentCallAttempt`, `_startRequestPending` (`lib/controllers/state_controller.dart`). `main.dart:180` reads the current attempt when the event arrives, which assumes the event belongs to it.
  - `isForUnseenCall` ends a call that connects while the app shows none (`lib/core/utils/unseen_call.dart:12-25`), a documented last resort.
- Cost today: by reading, the peer hangs up as the user presses the button, the slot frees, another contact's offer starts ringing, and the late `end_call` declines that new offer, which the user may not have seen. The decline starts a Prompt Pause for that contact.
- Proposal: `start_call` and `join_room` return a `CallId`, the accept prompt and every `CallState` carry it, and `end_call(id)` ignores a call that is over. Add `end_audio_test()`. In Dart the id replaces the attempt counter and its checks.
- Invariants to keep: cancelling a start before its directory turn changes nothing (`StartOperation` stays); `end_call` returns after release, with the 5 s bound.
- Bug classes closed: a late request or event applied to the next call.
- Size: Rust +40 to +60, -20 to -30. Dart -40 to -80, +20 to +40.
- Risk: medium. Breaking FRB change, and the CLI protocol needs the id or a "current call" default.
- Verification: `state_controller_test.dart`, `contacts_call_target_test.dart`, `unseen_call_test.dart`, CLI system tests. Gap: no test for a late `end_call` against a new offer.
- Confidence: high on the missing identity, medium on how often the race happens.

### CALL-05: The event queue waits for answers only tests need, and the Flutter binding undoes its concurrency
- Kind: over-engineering, testability
- Evidence:
  - `emit_and_wait` has two production uses: `Connecting` before a dial (`session/connect.rs:183-193, 280-298`) and `Starting` before binding the endpoint (`runtime/endpoint.rs:41-47`). The first says it ensures the frontend "never learns of a session before its attempt". The dispatcher's invocation order already ensures that. `frontend-callbacks-pin-resource-owners` calls the `Connecting` wait one "which tests use as a hold point".
  - Effect in production: a frontend that does not answer delays every dial and the manager start.
  - The module says an unanswered callback "delays neither later observations nor the task that emitted it" (`frontend_events.rs:62-66`). In Flutter, `notify` evaluates `(void.lock().await)(args).await` (`../flutter.rs:372-379`), which holds that callback's mutex until Dart answers. A `CallEnded` behind an unanswered `Connected` is therefore not posted. The solution document admits the lock but still claims a flush "proves invocation". Only native callbacks, which have no such lock, are tested.
  - `emit_until` (`iteration.rs:160`, `room/controller.rs:600`) frees that lock by dropping the older future.
  - Each delivery carries three options: `answered`, `cancellation`, `charge` (`frontend_events.rs:84-90`).
- Proposal:
  1. In `notify`, create the future while holding the lock and await it after releasing it. The dispatcher polls each delivery once in order, so invocation order holds.
  2. Emit `Connecting` and `Starting` without waiting. Remove `emit_and_wait`, `answered` and the `abandoned` branch.
  3. Keep the supersede rule, `ChatBacklog`, `emit_until` for rooms and `flush_invocations`.
- Invariants to keep: emission order (one queue, one poll each); a peer cannot grow memory through a stalled frontend (backlog, supersede, room abandonment); a Dart exception costs one observation (`Result` callbacks, SEC-048).
- Bug classes closed: a stalled frontend delaying networking; events stuck behind an earlier one of the same kind.
- Size: production -50 to -70, +5 to +10. Tests grow or move: about 21 waits on `Connecting` in 7 test files, and the tests in 4 files that park `Starting`, need another hold point, such as a stalled address lookup through `NetworkConfig`.
- Risk: low for step 1 in Rust. Dart handlers for one callback can then overlap at their awaits; `main.dart` already re-checks the attempt after each await, but chat and session handlers need review. Medium for step 2 because of the tests.
- Verification: `stalled_frontend.rs`, `manager_states.rs`. Gap: no test drives `FlutterCallbacks`.
- Confidence: high on the code, medium on step 2's test cost.

### CALL-06: The error type has dead variants, and mutex poisoning makes the slot fallible
- Kind: redundancy
- Evidence:
  - Never constructed: `KanalSend`, `KanalReceive`, `KanalClose`, `AddrParse`, `KeyParsing`, `RoomStateMissing`, `NoEncoderAvailable`, `MpscSend`. Removing all eight with their `From` impls compiles with `--features native` and with `--features flutter` on Linux. No use exists under another `cfg` by search. `is_session_critical` still tests `KanalReceive` (`error.rs:307-312`).
  - Dart sees only the text (`../types.rs:985-999`), and no Dart code branches on it.
  - Tests keep dead variants alive: `error.rs:535-558` and `tests/call/end_messages.rs:282-345`.
  - `ErrorKind::Poison` is built 16 times in `slot.rs`. Five other slot methods, `frontend_events.rs` and `media/controls.rs:281` recover with `into_inner`. No critical section in `slot.rs` can leave a half-written state.
  - The `Result` spreads: `.snapshot().ok()`, `unwrap_or_else(warn)` (`state.rs:512-517`), an error arm in `end_call`, an error loop in `start_call_requested`, and `end_unplaced_calls` "returns only when the call slot fails" (`idle.rs:244-246`).
  - `AudioStreamError::remote_reason(&self)` ignores `self`. `CallEndMessage` is a string wrapper that every caller unwraps at once.
- Proposal: delete the eight variants. Give `CallSlot` one `lock()` that recovers from poisoning and make its methods infallible. Then drop the dead error arms above. Leave `types.rs` poisoning alone, since `NetworkConfigField::BackendError` documents it.
- Invariants to keep: transport errors still end the session; user-facing copy never shows internal text (`CallEndMessage::from_error` keeps its catch-all).
- Bug classes closed: none.
- Size: `error.rs` -55 (53 lines measured, plus imports), slot and callers -70 to -110, tests -20 to -40, +10.
- Risk: low. `ErrorKind` is public to the crate's Rust users. Check wasm, Windows, macOS, iOS and Android builds.
- Verification: compiler, plus `end_messages.rs` after its edits.
- Confidence: high.

### CALL-07: The audio test registers outside the slot and releases it by hand
- Kind: bug class, redundancy
- Evidence:
  - Registration is a `Notify` in `AudioControls` with its own guard (`media/controls.rs:37, 94-120, 262-290`), separate from the `AudioTest` slot state.
  - `end_call` combines the two: `matches!(owner.state, Idle | AudioTest) && self.audio.end_audio_test()` (`../internal.rs:321-327`).
  - `audio_test` calls the unconditional `call_slot.release()` twice (`../internal.rs:521, 531`), the only production callers of it. Room joins and identity switches use guards that release on drop (`registry.rs:417-425`, `intent.rs:568-574`).
- Cost today: by reading, dropping the test future after it took the slot clears the registration but leaves the slot in `AudioTest`. `end_call` then finds no registration, no room and no peer, and logs "failed to end anything". Nothing in the process can free the slot. The CLI aborts tests only while exiting (`telepathy-cli/src/runner.rs:177`) and the Dart bridge does not cancel, so users do not reach it now.
- Proposal: a small `CallLease { slot, owner }` whose `Drop` calls `release_if_match`, used by the audio test, the identity switch (replacing `PreparedSwitchLease`) and the unpublished room join. Remove `CallSlot::release`. With CALL-02 the `Notify` moves into `CallKind::AudioTest`. To keep the promise that a hang-up works before the runtime is ready, take the slot at request time.
- Invariants to keep: an `end_call` right after the request stops the test; a test ended early opens no device (`audio_test_ended_before_it_runs_never_opens_a_device`).
- Bug classes closed: a non-call owner leaking the slot on cancellation or panic.
- Size: -70 to -90, +30 to +40.
- Risk: low to medium. Taking the slot at request time makes a test waiting for the runtime block calls, which it does not do now.
- Verification: `media/audio_streams.rs`, `media/device_failures.rs`, `call/end_messages.rs`. Gap: no test drops a running test.
- Confidence: high on the leak by reading, medium on the timing change.

### CALL-08: The facade holds call policy and is mirrored twice
- Kind: over-engineering
- Evidence:
  - `../native.rs:54-247` forwards 33 methods to `TelepathyHandle` and turns errors into strings. `../flutter.rs` does the same with `DartError`. FRB needs the second. The only users of the first are the CLI and its tests; the core tests use `TelepathyHandle` directly.
  - Pairs that differ by one argument or by swallowing an error: `start_call` and `start_call_with_operation`, `join_room` and `join_room_with_operation`, `start_session` and `try_start_session`. `start_session` has only test callers.
  - Policy in the facade: the `start_call` wait loop with its own wasm slot check (`../internal.rs:237-306`), `end_call` (`:310-388`), `audio_test` and `run_audio_test` (`:495-572`).
  - `start_manager(&mut self)` makes the CLI wrap the client in `RwLock` (`runner.rs:25`).
- Proposal: move `end_call` and `audio_test` into the call owner so the facade forwards one line each. Let the CLI use `TelepathyHandle<NativeCallbacks, H>`, and keep `NativeCallbacks`. Make `start_manager` take `&self`.
- Invariants to keep: the facade remains the composition root and no owner receives it; error text in the CLI protocol is `Error::to_string()`, as now.
- Bug classes closed: none.
- Size: -190 to -230 in `native.rs`, +15 to +30 in the CLI. The moves are neutral. About 200 test calls use `start_session`, so rename rather than delete it.
- Risk: low. No FRB change except `&mut self` on `start_manager`.
- Verification: CLI tests, core integration tests.
- Confidence: medium. Whether any outside Rust consumer uses `NativeTelepathy` is unknown; the actor plan names the CLI as the only one.

### CALL-09: The chat size check reimplements the wire encoding
- Kind: redundancy
- Evidence: `call/chat.rs:64-136` has a counting `Writer`, a borrowed copy of the `Chat` layout and a hard-coded variant tag (`writer.write_u32(5)`). `context_mut` panics by design.
- Cost today: a reordered `ProtocolMessage` leaves the tag silently wrong. The size stays right, so the tag serves no purpose.
- Proposal: compute it. Tag, text length and attachment count are 4 bytes each, plus the text, plus 8 bytes, name and data per attachment. Sum in `u64` and compare with `SESSION_MAX_FRAME_LENGTH`. Keep one test that compares the sum with `write_to_vec().len()` for several messages.
- Invariants to keep: the check runs before attachment bytes are taken, so a refused message keeps them.
- Bug classes closed: none.
- Size: -65 to -75 production, +10 to +12. Tests -20 to -35.
- Risk: low.
- Verification: `chat_frame_accepts_exact_limit_attachment_metadata` already compares with the real encoding at the limit.
- Confidence: high.

### CALL-10: The slot tests repeat one assertion and start from states production cannot reach
- Kind: testability
- Evidence:
  - `slot.rs` has about 1,100 test lines for 805 production lines, 35 tests.
  - `release_if_match_never_releases_newer_call`, `stale_teardown_does_not_release_newer_direct_call`, `..._room_call` and the three `generation_token_*` tests all assert that a stale snapshot does not release a newer owner. Several spawn a thread and wait for it before asserting, so nothing runs concurrently.
  - Two test-only methods, `try_acquire` and `try_transition` (`slot.rs:820-848`), enter `ActiveDirect` from idle and give a room a peer.
- Proposal: with CALL-02, use a table test over (phase, operation) with the expected phase and events, plus the existing hold and hang-up race test. Until then, fold the six stale-release tests into one table.
- Invariants to keep: each distinct rule keeps a case, including "a pending snapshot does not release the call once active".
- Bug classes closed: none.
- Size: tests -400 to -600, +120 to +180.
- Risk: low.
- Verification: mutate `release_if_match` to ignore the generation, then the state, and check that the table fails both times.
- Confidence: high.

## Suggested order

CALL-01 (fixes a live bug), CALL-06 and CALL-09 (independent), CALL-03, CALL-07, then CALL-02 with CALL-10. CALL-04, CALL-05 and CALL-08 can go in any order.

## Considered and rejected

- **Make the direct controller an actor that owns the slot.** It borrows the session's reader and writer. A separate task would need the stream handed over and back, which adds states.
- **Put the slot inside the directory task.** Rooms, the audio test and the identity switch need it without a live iteration, and the directory is replaced on every manager restart.
- **Release pending slots from a plain `Drop` on `PendingDirectCallSlot`.** A replaced session must leave the generation to its successor, so an unconditional `Drop` would end good calls. It works only after CALL-01 gives the slot its own deadline.
- **Always release when a replaced session exits its prompt.** The caller's re-drive would then open a second prompt, or lose to another caller.
- **Drop the generation and compare state and peer.** Two calls with the same peer would look alike, the bug behind `end-call-permit-outlives-its-call`.
- **Remove `AwaitingRedrive`.** SEC-001's collision fix needs other callers to get `Busy` while the call is held.
- **Clear the acceptance once the call is active.** The solution document records that this breaks re-drives of an active call.
- **Replace the Dart callbacks with one `StreamSink`.** It would give one ordered stream, but no answer from Dart, and the chat backlog limit depends on that answer.
- **Poll each callback once and drop it.** CLI callback futures do real work after the first poll, and Dart exceptions would no longer be logged.
- **Remove `ChatBacklog` or chat's second limit check on receipt.** Both bound what a peer can send (SEC-006, SEC-049).
- **Merge `GoodbyeReason` and `RejectReason`.** Both are wire types with different meanings. A merge would need a protocol version.
- **Replace `ErrorKind` with `anyhow`.** 11 live kinds drive behaviour or user copy.

## Cross-subsystem observations

- `session_video` (`video/call/mod.rs:36-52`) runs its own task that awaits `video_lifecycle`, outside `FrontendEvents`. The actor plan says every observation uses the one dispatcher. A frontend that stops answering lets that unbounded queue grow with peer offers.
- `IncomingReservation` is translated into `IncomingSlotDecision` (`incoming.rs:40-116`). With the room checks moved to the caller, one type is enough. `slot.rs:692-722` defines two of these session types.
- `release_pending` carries the slot through `Arc<Mutex<Option<_>>>` so that a closed directory can hand it back (`directory/mod.rs:482-510`). With a `CallId` there is nothing to hand back.
- `messages.rs:230-260` holds the room's in-process types (`RoomMessage`, `RoomControl`, `RoomJoinAdmission`) next to wire types. `RoomControl` has one variant. They belong in `room/`.
- `setup_direct_call` reuses a live room's early state (`media/audio.rs`), but the slot allows one owner, so a direct call and a room should not overlap. The room or media auditor should check whether the branch is reachable.

## Good designs worth copying elsewhere

- `CallPort`: a fresh pair of bounded queues per call, closed before teardown, so queued work cannot reach the next call.
- `start_call` in one directory turn: decide, acquire and notify together, with nothing to undo.
- `RoomRegistry::begin_join` and `PreparedSwitchLease`: ownership held by a guard that releases on drop.
- The hand-written `Debug` for `ProtocolMessage`: it names every field, so a new one forces a decision about logging.
- `FrontendEvents`' core rule that no resource owner awaits the frontend.
- `accepted_offers.rs`: a scripted peer against the real core. It made CALL-01 reproducible in about 20 lines.

## Coverage

| File | Lines | Fully read |
|---|---|---|
| `call/slot.rs` | 1907 | yes |
| `call/port.rs` | 203 | yes |
| `call/chat.rs` | 223 | yes |
| `call/mod.rs` | 7 | yes |
| `call/controller/mod.rs` | 610 | yes |
| `call/controller/tests.rs` | 482 | yes |
| `messages.rs` | 369 | yes |
| `error.rs` | 660 | yes |
| `callbacks.rs` | 39 | yes |
| `frontend_events.rs` | 497 | yes |
| `../internal.rs` | 739 | yes |

Also read in full: `directory/held_call.rs`, `directory/continuity.rs`, `../native.rs`, `../flutter.rs`, `../flutter/callbacks.rs`, `lib/controllers/state_controller.dart`. Read in part to trace callers: `directory/{state,prompts,mod}.rs`, `session/{mod,idle,bootstrap,connect}.rs`, `session/negotiation/*`, `media/{audio,controls}.rs`, `room/{controller,registry}.rs`, `runtime/{intent,endpoint}.rs`, `runtime/manager/iteration.rs`.

**Method notes**

- Callers were traced with `rg` and by reading. CodeGraph was used only to cross-check the callers of five functions: `emit_and_wait`, `end_unanswered`, `mark_replaced_by_outbound`, `into_error_kind` and `record_withdrawn_offer`.
- Reproduction: base commit exported with `git archive` to `/home/coder/.quarantine/backend-design-audit/scratch-call/src`. Logs are `orphan-run-{1,2,3}.txt`. `orphan-run.txt` is an earlier run whose failure came from two tests sharing one process, so ignore it.
- Not run: wasm, Windows, macOS, iOS and Android builds, the browser and system tests, and anything through Flutter.
- Line estimates come from counting the code named in each finding, except where a measured number is given.
