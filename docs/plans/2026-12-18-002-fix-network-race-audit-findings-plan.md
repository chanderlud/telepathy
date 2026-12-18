---
title: "fix: Resolve the 2026-12-18 network race audit findings"
type: fix
status: proposed
date: 2026-12-18
---

# Resolve the 2026-12-18 network race audit findings

The [audit](../findings/2026-12-18-network-race-audit/README.md) reports 22 confirmed
IDs on `master` @ `cbbe3e6e`. This plan records an independent review of each finding
and its reproduction, then lays out fixes that remove whole classes of edge case rather
than patching each reported interleaving. Three reviewers on different models (Fable
5.2, Kimi K3 and GLM 5.4) checked the first draft against the code; their corrections
are folded in, and the last section records what changed and what was not adopted.

Every confirmed finding is real, and every reproduction fails before a fix. Four
things need correcting before anyone fixes against the audit as written:

1. **Group A is wider than four paths.** Frontend callbacks are awaited inline by
   tasks that teardown joins at more than fifteen sites, and the audit tests four. The
   `get_contact` lookup in the accept and dial workers has the same shape. Fixing the
   four tested sites leaves the same `shutdown()` hang on the rest.
2. **Several tests assert conflicting or implementation-bound contracts.** `ux-2` (the
   UI refuses deletion) and `facade-1` (core keeps the call) cannot both be kept.
   `directory-3` can only be set up while a two-turn start exists. The facade-2 commit
   test accepts any outcome, including the wrong one.
3. **The runtime-3 test never reaches its assertion.** It panics on an `unwrap()` inside
   its loop, because the scheduler stops after nine drops, not ten.
4. **facade.md misreads the collision test it cites.**
   `race_session_collision_stop_session_lets_parked_incoming_session_survive` guards a
   *bystander's* parked accept during the drain that a contact removal triggers. It
   does not guard the removed contact, and it relies on the revision bump. Any change
   to contact removal has to rewrite it.

## Review of the findings

Verdicts come from reading the cited code on `cbbe3e6e` and from running every Rust,
CLI and Flutter reproduction once with `--retries 0` on the audit branch (`c60d591a`).
All 14 core integration tests, the four CLI tests, the audio test and the seven Flutter
tests failed on their own finding assertions. The runtime-3 unit test failed on an
`unwrap()`. The ten system recreations were reviewed by reading only: they need
`run-privileged.sh`, and each mirrors a core or CLI test that did run.

"Survives the fix" says whether the test, unchanged, still describes the right contract
after the fix this plan recommends.

| ID | Legitimate | Severity | Fails first | Survives the fix | Notes |
|---|---|---|---|---|---|
| session-3 | Yes | High | Yes (core); system by reading | Yes | One of many inline callback sites (phase 1) |
| room-media-1 | Yes | High | Yes | Yes, if the dispatcher still finishes deliveries after shutdown | Its sanity check releases the park after `shutdown()` and expects the callback to complete |
| call-video-1 | Yes | High | Yes | Yes | Holds the slot and the microphone, not only `shutdown()` |
| call-video-2-1 | Yes | High | Yes (both tests) | Yes | Chat delivery blocks the controller's whole `select!` |
| directory-1 | Yes | Medium | Yes | Passes by construction | After phase 2 its interleaving cannot be set up, so it cannot fail on its finding again; add unit tests on the merged turn |
| directory-2 | Yes | Medium | Yes | Passes by construction | Same |
| directory-3 | Yes | Medium | Yes | **No**: its precondition needs the two-turn window | Replace (phase 2) |
| runtime-1 / facade-2 | Yes from the CLI; the app always starts the manager first | Low | Yes (3 surfaces) | The commit test is too weak | It asserts only that `commit()` returns within 5 s, so `Ok(())` after replacing the runtime would pass; assert `Err(RuntimeNotReady)` with the runtime unchanged |
| runtime-2 | Yes | Low | Yes | Yes | |
| runtime-3 | Yes, pre-existing | Medium | Fails, on `unwrap()` at `room_dials.rs:434` | Yes, after a loop fix | The bound trips after **nine** drops: `reconcile` charges the first drop (`room_dials.rs:82`), and `complete` charges it again (`:162`) |
| session-1 | Yes | Medium | Yes | Yes | 12 s per run (real `HELLO_TIMEOUT`); synchronizes on four log event names |
| session-2 | Yes | Medium | Yes | Yes, with the phase 4 fix as written | Writes `ringtone.sea` into the package directory, which every test process in the run shares |
| audio-1 | Yes, broader than described | Low per call, cumulative | Yes | Yes, with a bounded wait | The reader's check-then-wait loses wakeups, and `WebAudioWrapper::drop` has the same notify-before-abandon order |
| ux-1 | Yes | Medium | Yes (3) | Yes | A class of bug: futures discarded at UI call sites |
| ux-2 / facade-1 | Yes | High | Yes (Flutter, core); system by reading | Only one layer's tests can survive | Phase 3 |
| ux-3 | Yes | Medium | Yes | Yes | Verified: a drained session is no longer current, so `emit_inactive` is skipped |
| ux-4 | Yes | Low | Yes (2) | Yes | Also a swapped deafen/undeafen sound |
| cli-1 | Yes | Medium; blocks every scenario that wants an audio test | Yes (2) | Yes | |
| cli-2-1 | Yes | Low | Yes | Yes | |
| sys-1, sys-2-1, sys-2-2 | Yes | Medium for CI; a hang runs to the 40 min job timeout | By reading | Yes | |

Found during review and confirmed by reading: **get_contact pins teardown.**
`session/connect.rs:45` and `session/bootstrap.rs:52` await the frontend's lookup without
racing it against the iteration scope, and the drain joins those workers
(`runtime/manager/iteration.rs:301`). A frontend that never answers a lookup during
shutdown pins it the way group A does. The CLI's existing `get_contact` stall makes a
reproduction cheap.

The suspected items (room-media-2, room-2-1, room-2-2, audio-3, ux-S1 to S3, flutter-2-S1
to S3, the unbiased accept-handle select) stay out of scope. Two fold into fixes below
at no extra cost: audio-3's fade divisor goes with audio-1, and the deafen sound swap
goes with ux-4.

### Test quality

The tests are good. They drive public APIs (`TelepathyHandle`, the CLI binary, and the
production Flutter widgets with a fake only at the `Telepathy` bridge) and synchronize on
observable events and probes instead of sleeps. The directory tests use a sound
technique: poll the public future once with a no-op waker while the runtime workers are
parked, which holds the caller between two directory turns deterministically.

Changes the plan makes to them:

- **runtime-3**: replace `take_ready(..).pop().unwrap()` with an `expect` that carries
  the finding message, or loop until the dial is refused and assert the count. The doc's
  "ten drops" should read "nine".
- **facade-2**: assert `Err(RuntimeNotReady)`, an unchanged desired identity and contact
  list, and a following `start_session` that fails fast, which proves the gate and the
  slot were released.
- **directory-1 to 3**: keep 1 and 2 as end-to-end guards, add unit tests on the merged
  directory turn, and replace 3 (phase 2).
- **ux-2 and facade-1**: keep the core and system tests and delete the Flutter one
  (phase 3).
- **Group A**: add one test that parks every frontend observation at once (call state,
  session status, chat, statistics, contact lookup) through a call, a room and teardown,
  and asserts that the slot releases and `shutdown()` completes. It fails first today and
  guards the sites the audit did not test.
- **The branch is red by design.** Do not merge the reproductions to `master` ahead of
  their fixes. Land each test in the same PR as its fix.

## Plan

Each phase is one PR whose reproductions flip green. Phase 3 depends on phase 1; the
others are independent. The order follows user impact and how many findings one change
resolves.

### Phase 1: no resource owner awaits the frontend

Resolves session-3, room-media-1, call-video-1, call-video-2-1, the get_contact risk
and the untested sites.

**Problem.** Tasks that own resources (session workers, call controllers, room
controllers, the statistics collector, accept and dial workers) await frontend callbacks
inline:

| Callback | Sites |
|---|---|
| `call_state` | `call/controller/mod.rs:164` (terminal); `room/controller.rs:112` (terminal), `:240`, `:488`, `:509`; `session/negotiation/outgoing.rs:286`, `:295`, `:316`, `:424`, `:503`; `incoming.rs:424`; `session/idle.rs:197`; `session/bootstrap.rs:378` |
| `session_status` | `session/mod.rs:393`, `session/bootstrap.rs:406`, `session/connect.rs:240` |
| `message_received` | `call/controller/mod.rs:364` |
| `post` (statistics) | `media/statistics.rs:46`, `:64` |
| `get_contact` (a query) | `session/connect.rs:45`, `session/bootstrap.rs:52` |

`video_lifecycle` already runs on a detached forwarder (`video/call/mod.rs:45`).

`ManagerStates` (`runtime/manager_states.rs`) already solves this for manager states.
One task invokes each callback in emission order and tracks completion separately, so a
parked callback delays neither later callbacks nor the emitter. It has three modes:
fire-and-forget, abandon on a token, and wait for the answer.

**Change.**

1. Generalize `ManagerStates` into `FrontendEvents`, owned by the handle, over an enum
   of observations (`ManagerState`, `CallState`, `SessionStatus`, `ChatMessage`). Keep
   all three modes.
2. Every site in the table emits without waiting, with one exception. `open_session`
   waits for `session_status(Connecting)` before it connects (`connect.rs:157`), and 22
   `park_connecting()` call sites, plus the `session_connecting` system stalls, use that
   wait as their hold point. Keep that one as wait-for-answer, raced against the
   iteration scope, so it can delay a dial but never a drain.
3. Keep the suppression part of the `Connected` special case. Today a hang-up that lands
   during device setup means `Connected` is never emitted (`call/controller/mod.rs:296`).
   Replace the race with a synchronous check, as `room/controller.rs:229` does, so the
   frontend never gets a `Connected` with no `CallEnded` after it. Then delete
   `deliver_callback_against_teardown(_with)`.
4. Fix the one ordering violation: `outgoing.rs:315` emits `CallEnded` before
   `release_pending`. Release first, as `terminal-call-state-before-slot-release`
   requires.
5. Chat goes through a bounded per-call queue. When the frontend falls that far behind,
   drop the message with a warning rather than block the controller. A remote peer
   controls chat volume and attachment size, and the actor plan requires bounded queues.
6. Statistics are a level. Deliver them through a `watch` slot read by one forwarder, so
   a parked `post` drops stale samples instead of blocking the collector.
7. Race both `get_contact` lookups against the iteration scope. They return a value, so
   they cannot be fire-and-forget.
8. `shutdown()` flushes invocations as its last step, after `join_controllers`, because
   room controllers emit their terminal state after cleanup. The dispatcher is never
   aborted: deliveries already invoked run until the frontend answers (room-media-1's
   test relies on this).

**Flutter behavior.** `flutter.rs:361` holds a per-callback mutex across the Dart future.
Calls to the *same* callback still reach Dart one at a time, in order, each after the
previous one was answered. Keep the lock, because it is what keeps Dart-side order. Core
no longer waits on it. A flush proves invocation, not delivery.

**Behavior change to record.** Without the `Connected` race, a stream error queued at
hang-up is handled by the controller loop's `biased` select first, and reports
`Notify { remote: false }` instead of the silent outcome.

**Tests.** Keep the group A reproductions. Add the all-callbacks-parked test and a
`get_contact` shutdown test. Re-run the full core integration suite (the
`park_connecting` users span `call_lifecycle`, `room_lifecycle`, `session_lifecycle`,
`race_manager_dials` and `race_call_negotiation`) and the Flutter call-state tests.

### Phase 2: start a call in one directory turn, with a generation-tagged permit

Resolves directory-1, directory-2 and directory-3, and the stale start permit class.

**Problem.** A public start reserves the slot in one directory turn and hands off in a
later one. Everything that can happen between those turns (another start, an incoming
offer, a cancellation) needs special handling: `provisional_start`, `clear_provisional`,
`cancel_call`, an undo on the reservation, and the three bugs. On native nothing useful
happens between the turns. On the web build the gap holds `init_web_audio().await`.
Separately, `start_call` is a bare `Notify`: a start that matches `PendingIncoming`
after the prompt was answered (`directory/state.rs:667`) stores a permit that the idle
loop consumes after the hang-up (`session/idle.rs:303`), which is directory-1's symptom
by another route.

**Change.**

1. Merge `reserve_call` and `hand_off_call` into one `start_call` turn that validates
   the session, acquires or matches the slot, and notifies the session, with no await.
   Use a plain turn: once the session is notified there is nothing to undo, so delete the
   `turn_or_undo` undo (`directory/mod.rs:501`) and the closed-directory fallbacks
   (`:531` to `:551`), along with `provisional_start`, `clear_provisional` and
   `cancel_call`.
2. Tag the start permit with the slot generation it was issued for, as
   `request_end_call` already does (`session/mod.rs:281`). The session discards a permit
   whose generation no longer owns the slot. That also retires the special case at
   `room_handshake.rs:196`.
3. A cancellation observed before the turn stays a no-op. After the turn the start
   belongs to the session. That is safe, because the UI already calls `endCall()` after
   `cancelCurrentStartOperation()` (`contact_widget.dart:311`).
4. Web: install the audio input inside the turn, before the notify, so the session never
   reaches `media/audio.rs:190` without it. Make the install slot synchronous so the turn
   stays await-free. Check the slot before constructing the wrapper, so an obviously
   busy start never opens the microphone.
5. Update rule 4 of the [actor plan](2026-12-12-001-refactor-telepathy-core-actors-plan.md)
   ("Until handoff, keep a new public start reservation provisional") to describe the
   single turn.

**Tests.** Add `DirectoryState` unit tests for the merged turn (acquire, match a pending
outgoing, match a pending incoming, no session) and for the generation-tagged permit (a
permit from an answered prompt is discarded). Keep directory-1 and directory-2. Replace
directory-3 with an outcome test: A starts a call while B's offer arrives, then A
cancels; exactly one call connects or both sides end cleanly, and no prompt is left open
on an idle slot. Run `call_lifecycle`, `race_call_negotiation`, `race_state_lifecycle`
and the directory unit tests.

### Phase 3: removing a contact retires only that contact

Resolves ux-2 / facade-1 and removes the most common trigger of ux-3. Depends on phase 1.

**Decision.** Fix it in core and delete the Flutter ux-2 test. The UI lock is smaller,
but it leaves the CLI and other frontends exposed and keeps the deeper problem: deleting
one contact restarts every session and re-dials every contact. All three reviewers
agreed.

**Problem with a naive fix.** The revision bump does real work today. `submit_if_current`
rejects a start that raced the removal (`directory/mod.rs:277`), and the iteration's
cancellation ends the removed contact's in-flight dial. Without the bump, a start that
records, then loses to the removal, then submits, dials a deleted contact. A dial still
in flight keeps its attempt, so a re-add coalesces into the old worker
(`iteration.rs:195`), whose exit completes only the old attempt id, and `reserve_call`
answers `Wait` indefinitely.

**Change.** Scope the existing revision mechanism to one peer.

1. Give each desired contact a peer revision and a child cancellation token under the
   iteration scope. `stop_session` bumps the peer revision, cancels the peer token, and
   removes the contact from the desired list in place, without calling `advance`.
2. `record_start` captures the peer revision. `submit_start` and `admit` check it inside
   their turns, exactly as they check the global revision today. Direct dial and accept
   workers race the peer token, so an in-flight dial for the removed peer ends and
   completes its own attempt.
3. Room dials are not keyed by the contact list (rooms admit non-contacts,
   `connect.rs:50`), so they capture the peer revision at launch and are unaffected by
   a removal that happened earlier.
4. `stop_peer` keeps removing the session and releasing a pending slot for the peer in
   one turn, and also clears that peer's candidates, prompts, answers, withdrawn record
   and availability.
5. Keep the UI's lock on deleting the call target. Deleting the peer you are calling
   ends that call through the peer-scoped path.
6. Update rule 1 of the actor plan ("Removing an existing one can replace the runtime").

**Tests.** Keep `race_audit_facade_removing_bystander_contact_ends_active_call` and the
system scenario; delete the Flutter ux-2 test. Rewrite
`race_session_collision_stop_session_lets_parked_incoming_session_survive` around a real
revision bump (`restart_manager`), which is the guarantee it actually tests. Add tests for
the two races above: a start that loses to a removal does not dial, and a re-add after a
removal with a dial in flight connects. Budget the rework of the helpers that assume a
removal restarts the runtime: `stop_session_and_wait_for_runtime` (about ten call sites
in `room_lifecycle`, `video_sessions`, `race_state_lifecycle` and
`race_room_controller`), six direct `.stop_session(` waits, and the `RevisionCycles(n)`
mocks in `common.rs`.

### Phase 4: one deadline per offer

Resolves session-1 and session-2.

**Problem.** The caller waits `HELLO_TIMEOUT` (10 s), plus 10 s when it sent a
ringtone, which covers the time to transfer a large `Hello`. The callee's prompt waits
10 s from when it opens, which is after the ringtone arrived. When the prompt expires,
the callee tells the caller nothing. When the prompt moves to a replacement session, or
the offer is re-driven, each side starts a fresh timer: `outgoing.rs:345`, and the fixed
reapers at `directory/prompts.rs:84` and `:191`. A `Hello` buffered on a parked
candidate has no deadline at all.

**Change.**

1. Each side keeps one deadline per `offer_id`: the caller from its first write, the
   callee from its first receipt. Store it with the offer, and reuse it on re-drive,
   prompt transfer and in the parked-prompt reaper.
2. Keep the callee's window at `HELLO_TIMEOUT` from receipt, and keep the caller's
   window strictly longer: `HELLO_TIMEOUT` plus a margin, plus the ringtone extension.
   Expiry is then normally decided by the callee.
3. On prompt expiry the callee cancels the prompt, releases the exact pending
   generation, and then writes a best-effort `Reject` while its session is still current
   (session-2). Releasing first keeps the slot from waiting on network I/O.
4. A deferred candidate stamps its buffered `Hello` at receipt and drops it on promotion
   once that offer's deadline has passed (session-1).

**Limits.** Deadlines are measured locally, so a `Hello` delayed in transit beyond the
caller's timeout still gets a fresh callee window. `Reject` carries no `offer_id`
(`messages.rs:57`), so a `Reject` delayed past the caller's own timeout could land on the
caller's next offer on the same stream. The margin in step 2 makes that rare. Closing it
fully needs an offer-scoped reject in a new session protocol version (see open
decisions).

**Tests.** Keep both reproductions; session-2's precondition (callee cancelled within
15 s) holds because the callee's window is unchanged. Add a test that a re-driven offer
keeps its original deadline.

### Phase 5: one bounded readiness wait at the facade

Resolves runtime-1 / facade-2 and runtime-2.

**Change.**

1. Route `start_manager_and_wait`, `restart_manager`, `PreparedIdentitySwitch::commit`,
   `start_session`, `start_call`, `join_room` and `audio_test` through one helper. It
   rejects with `RuntimeNotReady` when no manager was started, checks that **before**
   changing the desired runtime, and bounds the wait with
   `START_SESSION_RUNTIME_TIMEOUT`. `commit` must refuse before it replaces the runtime;
   timing out afterwards, as the audit's candidate fix does, would tell the app the
   switch failed after it took effect. `started` moves to `RuntimeIntent` so `commit`
   can read it.
2. The helper returns `Ready(ReadyRuntime) | Cancelled`. `start_session` needs the live
   queue, not only the directory, and a caller cannot then ignore cancellation the way
   `join_room_with_operation` does today.

**Tests.** Keep the four reproductions, with the facade-2 commit test tightened as above.
This phase, not phase 8, flips `race_audit_cli_restart_manager_before_first_start_never_answers`.
`runtime_readiness` and `identity_switch` must stay green.

### Phase 6: room dial retries count failures only

Resolves runtime-3.

**Change.** On the rising edge of `has_live_session` in `reconcile` (not on every
reconcile tick), finish that attempt: reset `retries` to zero and advance `attempt_id`,
so the worker's later `complete` is ignored as stale. A later drop takes the
existing-session path like any first drop. Only dials that never publish a session count
toward `ROOM_DIAL_MAX_RETRIES`.

**Tests.** Fix the loop in `keeps_redialing_a_member_whose_every_dial_published_a_session`;
`stops_redialing_a_peer_after_the_retry_bound` must stay green.

### Phase 7: the audio input reader cannot miss end of stream

Resolves audio-1.

**Change.** In `RingBufferInput::read_into`, replace the unbounded `wait` with
`wait_timeout` (about 50 ms) and re-check `is_abandoned()` after every wake, in both the
native and the `wasm_sync` variants (`traits.rs:24`). A lost notification then costs one
poll instead of the thread. No other teardown path wakes the processor, so the reader
has to protect itself. Also drop the producer before notifying, in
`RingBufferSender::drop` and in `WebAudioWrapper::drop` (`web_audio.rs:292`), so the
common case needs no poll. Fix audio-3's fade divisor in the same PR.

**Tests.** The existing test stays as it is and passes with the bounded wait. Add a case
for the fixed drop order (abandon, then notify).

### Phase 8: CLI and harness

Resolves cli-1, cli-2-1, sys-1, sys-2-1 and sys-2-2.

1. **cli-1.** Run `audio_test` as a background task, like `join_room` with
   `wait: false`. It acks at dispatch, emits its outcome when it ends, holds
   `read_owned()` for its lifetime as `join_room` does (`runner.rs:319`), so a
   `start_manager` queues behind it, and is aborted on exit. Update `docs/CLI.md` for the
   ack timing. Separately, race `ctrl_c()` around each whole command arm, including the
   `Shutdown` branch's `telepathy.shutdown().await` (`runner.rs:142`), so no command
   can make the CLI ignore SIGINT.
2. **cli-2-1.** Parse the line as `serde_json::Value`, take a string `id`, then
   deserialize. A failure with an id is answered with `ack { ok: false }`. Update
   `docs/CLI.md`.
3. **sys-1, sys-2-1 and sys-2-2.** Give `harness/process.py` one exit path, driven by
   stdout EOF and never by `returncode`: when `_drain_stdout` reaches EOF, it fails every
   pending sender and marks the stream closed. `expect_event` serves queued events first
   and raises only once the stream is closed. `wait_exit` and `terminate()` await the
   stdout task instead of cancelling it, so trailing lines are kept. `send` rejects an id
   that is still pending, and pops its entry in `finally` so a cancelled sender does not
   block that id forever.
4. **A per-test timeout.** Add `pytest-timeout` to `requirements.txt` and its
   configuration in the same PR, because an addopts flag without the plugin aborts
   collection. Use `timeout_method = signal`, and size the bound knowing that reruns
   (`flaky(reruns=2)`) and `--test-iterations` multiply it.

**Tests.** Keep all of them. The two system tests for cli-2-1 overlap; keep one.

### Phase 9: Flutter

Resolves ux-1, ux-3 and ux-4.

1. **ux-1.** Add one helper that awaits a backend call and shows its `DartError` with
   `showErrorDialog`, and use it at the three sites. In the add-contact dialog, pop first
   and report the error from a context that outlives the dialog. Awaiting `startSession`
   before the pop would hold the dialog for up to 30 s while a manager starts.
2. **Guard the class with lints.** Enable `discarded_futures` (58 existing violations: 56
   in `lib/`, led by `audio_settings.dart` with 16 and overlay settings with 10, and 2 in
   `test/`) and `unawaited_futures` (about 24 more, covering async bodies such as
   `main.dart:271` and `contact_widget.dart:108`, which `discarded_futures` does not see).
   Land the mechanical pass, `await` or an explicit `unawaited(..)` per site, as a prep
   PR, then turn the lints on.
3. **ux-3.** In `setSessionManager`, clear `sessions` whenever the state is not `active`.
   Document on `ManagerState` that leaving `Active` ends every session, and regenerate
   the bindings with the frb-bindings skill because the doc comment reaches Dart.
4. **ux-4.** Apply the state change and the backend call before any await, choose the
   sound from the captured state, and fix the swapped deafen sounds.

**Tests.** Keep the ux-1, ux-3 and ux-4 tests. Run `flutter analyze --fatal-infos
--fatal-warnings` and the full `flutter test test`, and check the call controls and
contact list in `lib/mock_main.dart` with screenshots, per `AGENTS.md`.

## Verification for every phase

- The phase's reproductions fail on the parent commit and pass with the change.
- `cargo fmt`, `cargo clippy -p <package>`, and the full core integration and unit
  suites under the repository nextest profile.
- System tests for phases 1, 3 and 8 through the system-tests skill.
- A `docs/solutions/` entry per root cause, as earlier hunts did.

## Open decisions

- **Phase 2 and phase 3 change two rules of the actor plan** (rule 4, the provisional
  start; rule 1, removal replaces the runtime). The owner of that plan should agree.
- **Offer-scoped reject.** Phase 4 narrows session-2's stale `Reject` to rare cases but
  does not close it. Closing it needs a `Reject { offer_id }` in a new session protocol
  version, which the actor plan currently rules out.
- **Chat overflow.** Phase 1 drops chat messages once a frontend falls a full queue
  behind. The alternative, ending the call, is stricter; either is better than blocking
  the controller.
- **A stopgap for ux-2.** If phase 3 cannot ship soon, the UI lock is a safe interim
  fix, with facade-1's core and system tests marked ignored and pointing here.

## Review record

The first draft of this plan went to three reviewers, each checking a different part in
depth against the code. Their findings changed the plan as follows.

- **Fable 5.2 (phases 1 to 3).** Showed that the collision test guards a bystander and
  relies on the revision bump; that 22 existing tests hold on the awaited `Connecting`
  status; that the Flutter binding serializes each callback on a mutex; that
  `outgoing.rs:315` emits `CallEnded` before releasing; that the `Connected` race also
  suppresses; that chat needs a bounded queue; that the merged turn must drop its undo;
  that the bare start `Notify` is its own stale permit class; that peer removal loses
  the revision's protection for start, remove and re-add races; and proposed the
  per-peer revision and token design adopted in phase 3. Confirmed the `get_contact`
  risk and the "nine drops" analysis.
- **Kimi K3 (phases 4 to 7).** Showed that a permit-keeping parker cannot pass the audio
  test's sequence and that `WebAudioWrapper::drop` shares the bug, which led to the
  bounded wait; that extending the callee's window would break session-2's
  precondition; that re-drive and the prompt reapers restart deadlines; that a
  `Reject` without an `offer_id` can hit a newer offer; that `start_manager_and_wait`
  has the same unbounded wait; and that the dial reset must happen on the rising edge.
- **GLM 5.4 (tests, phases 8 and 9; it also ran the original audit).** Independently
  confirmed the collision test and audio test problems; showed the facade-2 test accepts
  the wrong outcome; that the CLI's `Shutdown` branch sits outside `handle_command`;
  that the harness exit path must key on stdout EOF and that `terminate()` discards the
  tail; that a cancelled sender would block its id forever; the `pytest-timeout`
  packaging and rerun pitfalls; that `discarded_futures` misses async bodies; the
  add-contact dialog problem; and that the CLI `restart_manager` test flips with
  phase 5. It agreed with the core layer for ux-2.

Not adopted:

- GLM 5.4 proposed fixing audio-1 by having the producer take the reader's mutex. That
  puts a lock in the real-time audio callback; the bounded wait achieves the same with
  no change on that thread.
- Fable 5.2 proposed emitting session statuses inside the directory turn that decides
  them. It would close a small check-then-emit gap, but it puts frontend emission into
  directory turns; leave it until phase 1 shows the gap matters.

