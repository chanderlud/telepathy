---
title: "fix: Resolve the 2026-12-18 network race audit findings"
type: fix
status: implemented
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
`unwrap()`. The ten system recreations ran through `run-privileged.sh` (artifacts in
`/tmp/telepathy-system-tests-artifacts/review/run-WoCxbI`): all ten failed every
attempt (one run plus two reruns each) on their own `BUG` message, at the step under
test and never in topology setup.

"Survives the fix" says whether the test, unchanged, still describes the right contract
after the fix this plan recommends.

| ID | Legitimate | Severity | Fails first | Survives the fix | Notes |
|---|---|---|---|---|---|
| session-3 | Yes | High | Yes (core and system) | Yes | One of many inline callback sites (phase 1) |
| room-media-1 | Yes | High | Yes | Yes, if the dispatcher still finishes deliveries after shutdown | Its sanity check releases the park after `shutdown()` and expects the callback to complete |
| call-video-1 | Yes | High | Yes (core and system) | Yes | Holds the slot and the microphone, not only `shutdown()` |
| call-video-2-1 | Yes | High | Yes (both core tests and system) | Yes | Chat delivery blocks the controller's whole `select!` |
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
| ux-2 / facade-1 | Yes | High | Yes (Flutter, core and system) | Only one layer's tests can survive | Phase 3 |
| ux-3 | Yes | Medium | Yes | Yes | Verified: a drained session is no longer current, so `emit_inactive` is skipped |
| ux-4 | Yes | Low | Yes (2) | Yes | Also a swapped deafen/undeafen sound |
| cli-1 | Yes | Medium; blocks every scenario that wants an audio test | Yes (2 CLI, 1 system) | Yes | |
| cli-2-1 | Yes | Low | Yes (CLI and 2 system) | Yes | |
| sys-1, sys-2-1, sys-2-2 | Yes | Medium for CI; a hang runs to the 40 min job timeout | Yes (system) | Yes | |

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

### Coverage the fixes must add

The audit's reproductions cover what it confirmed. The review and the three reviewers
found behavior no test guards: sites the audit did not test, contracts the fixes change,
and guarantees the old design gave for free. Each row below is part of the phase that
owns it, and that phase is not done until its rows exist and pass. "Fails first" rows
must be shown failing on the parent commit before the fix, as the audit's tests were. A
"guard" row protects a guarantee the new design must keep; it passes today and must fail
against the naive version of the fix the plan warns about.

| # | Test | Phase | Guards | Kind |
|---|---|---|---|---|
| C1 | Every frontend observation parked at once (call state, session status, chat, statistics, contact lookup) through a direct call, a room and teardown; the slot releases and `shutdown()` completes | 1 | The group A class at every site, including the eleven the audit did not test | Fails first |
| C2 | A `get_contact` parked in an accept worker during `shutdown()` (core, with `ContactLookupProbe`; system, with the CLI's `get_contact` stall) | 1 | The lookup risk found in review | Fails first |
| C3 | A hang-up during device setup never emits `Connected` | 1 | The suppression that removing `deliver_callback_against_teardown` could lose | Guard (keep an existing test if one covers it) |
| C4 | A setup failure in outgoing negotiation releases the slot before `CallEnded` (`outgoing.rs:315`) | 1 | Terminal state after release | Fails first |
| C5 | A peer floods chat while the frontend is parked: the call ends with `FrontendUnresponsive`, the peer gets the matching goodbye, the slot is idle, and later calls work | 1 | Chat overflow as a graceful error | Fails first (today the controller blocks) |
| C6 | `DirectoryState` unit tests for the merged start turn: acquire, match pending outgoing, match pending incoming, no session, closed directory | 2 | The new turn | New code |
| C7 | A start that matches a prompt already answered does not place a second call after the hang-up | 2 | The stale start permit class | Fails first |
| C8 | Replaces directory-3: A starts a call while B's offer arrives, then A cancels; exactly one call connects or both sides end cleanly, and no prompt stays open on an idle slot | 2 | The user story behind directory-3 | Fails first |
| C9 | A start that records, loses to a contact removal, then submits does not dial the removed contact | 3 | The revision's protection against a start racing a removal | Guard |
| C10 | Removing a contact with a dial in flight, then adding it back, connects | 3 | The coalesced-dial hazard | Guard |
| C11 | The removed contact's own accept, parked at `get_contact`, is refused at `admit` | 3 | Peer-scoped admission | Guard |
| C12 | `race_session_collision_stop_session_lets_parked_incoming_session_survive` rewritten around `restart_manager` | 3 | The bystander guarantee it actually tests | Guard |
| C13 | A re-driven offer and a transferred prompt keep the original deadline | 4 | One deadline per offer | Fails first |
| C14 | A late `HelloAck`, `Reject` or `Busy` for an earlier offer (scripted peer) does not affect the caller's current offer | 4 | Offer-scoped answers | Fails first |
| C15 | A caller that gives up sends `Withdraw`; the callee's prompt closes at once, including when the `Hello` was delayed or buffered on a candidate | 4 | Prompts for abandoned offers | New protocol |
| C16 | A `telepathy/session/2` peer is refused at connection setup and both sides report it as unreachable without a crash or a tight retry loop | 4 | The version change | New protocol |
| C17 | facade-2 tightened: `Err(RuntimeNotReady)`, desired runtime unchanged, gate and slot released | 5 | Refusal before mutation | Fails first |
| C18 | `start_manager_and_wait` with setup stalled by `ManagerStartingGate` returns `RuntimeNotReady` at the bound | 5 | The fifth unbounded wait | Fails first; runs at the real 30 s bound, no test-only knob |
| C19 | runtime-3 loop fixed so a regression reports the finding, plus a unit test that the reset fires once per live transition | 6 | Retry accounting | Fails first (loop); new code (edge) |
| C20 | audio-1 plus a case for the fixed drop order (abandon, then notify); the `wasm_sync` variant builds for the web target | 7 | Lost end of stream | Fails first |
| C21 | SIGINT while `shutdown()` is pinned by a parked callback exits the CLI | 8 | Ctrl-C around the whole command arm | Fails first |
| C22 | Harness: `terminate()` keeps trailing stdout lines; a cancelled sender frees its id; a duplicate id is rejected | 8 | The EOF-driven exit path | Fails first (first case); new code (others) |
| C23 | Add-contact reports a rejected `startSession` after the dialog closes | 9 | ux-1 without holding the dialog open | Fails first |
| C24 | `flutter analyze` with `discarded_futures` and `unawaited_futures` enabled is clean | 9 | The dropped-future class | Lint, enforced in CI |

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
5. A frontend that falls far behind is an error, handled by ending the call cleanly.
   `FrontendEvents` counts the live call's unanswered chat deliveries and their bytes. A
   remote peer controls both, and the actor plan requires bounded queues. When either
   passes its bound, the dispatcher cancels the call's end token with a new
   `ErrorKind::FrontendUnresponsive`. The controller sees it like a hang-up and runs the
   normal teardown: port closed, audio and video joined, slot released, a goodbye with a
   new `GoodbyeReason::FrontendUnresponsive` to the peer (phase 4's protocol version
   carries it), then the terminal `CallEnded` with that error. Log it at error level.
   Nothing is dropped silently, and the manager keeps running. The bounds are generous
   (on the order of a hundred messages or the frame limit's worth of attachments), so a
   healthy frontend never reaches them.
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

**Tests.** Keep the group A reproductions and add C1 to C5. Re-run the full core
integration suite (the `park_connecting` users span `call_lifecycle`, `room_lifecycle`,
`session_lifecycle`, `race_manager_dials` and `race_call_negotiation`) and the Flutter
call-state tests.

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

**Tests.** Add C6 to C8; C8 replaces directory-3. Keep directory-1 and directory-2. Run
`call_lifecycle`, `race_call_negotiation`, `race_state_lifecycle` and the directory unit
tests.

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
system scenario; delete the Flutter ux-2 test. Add C9 to C12; C12 rewrites the
collision test around a real revision bump, which is the guarantee it actually tests.
C9 and C10 must fail against a version of this phase that only skips `advance`. Budget
the rework of the helpers that assume a
removal restarts the runtime: `stop_session_and_wait_for_runtime` (about ten call sites
in `room_lifecycle`, `video_sessions`, `race_state_lifecycle` and
`race_room_controller`), six direct `.stop_session(` waits, and the `RevisionCycles(n)`
mocks in `common.rs`.

### Phase 4: one deadline per offer, and offer-scoped answers in `telepathy/session/3`

Resolves session-1 and session-2.

**Problem.** The caller waits `HELLO_TIMEOUT` (10 s), plus 10 s when it sent a
ringtone, which covers the time to transfer a large `Hello`. The callee's prompt waits
10 s from when it opens, which is after the ringtone arrived. When the prompt expires,
the callee tells the caller nothing. When the prompt moves to a replacement session, or
the offer is re-driven, each side starts a fresh timer: `outgoing.rs:345`, and the fixed
reapers at `directory/prompts.rs:84` and `:191`. A `Hello` buffered on a parked
candidate has no deadline at all.

Underneath both findings, only the `Hello` names its offer (`offer_id`,
`messages.rs:52`). `HelloAck`, `Reject` and `Busy` do not, so the caller accepts any of
them as an answer to its current offer (`outgoing.rs:168`). A caller that gives up writes
nothing, so the callee learns of it only from its own timer.

**Change.**

1. Move the session protocol to `telepathy/session/3` (the `ALPN` constant in
   `internal.rs:64`). Every message that answers or abandons an offer names it:
   `HelloAck { offer_id, .. }`, `Reject { offer_id }`, `Busy { offer_id }`, and a new
   `Withdraw { offer_id }` that the caller sends when it times out or hangs up before an
   answer. `Withdraw` replaces the plain `Goodbye` the withdrawn-offer record writes
   today, and that record becomes a set of withdrawn offer ids. The new goodbye reason
   from phase 1 (`FrontendUnresponsive`) ships in the same version.
2. The caller ignores, and logs, an answer whose `offer_id` is not its live offer. The
   callee closes the prompt for a matching `Withdraw` from any session of that peer, so
   collision transfers need no special case.
3. Each side keeps one deadline per `offer_id`: the caller from its first write, the
   callee from its first receipt. Store it with the offer, and reuse it on re-drive,
   prompt transfer and in the parked-prompt reaper.
4. Keep the callee's window at `HELLO_TIMEOUT` from receipt, and keep the caller's
   window strictly longer: `HELLO_TIMEOUT` plus a margin, plus the ringtone extension.
   Expiry is then normally decided by the callee.
5. On prompt expiry the callee cancels the prompt, releases the exact pending
   generation, and then writes a best-effort `Reject { offer_id }` (session-2).
   Releasing first keeps the slot from waiting on network I/O.
6. A deferred candidate stamps its buffered `Hello` at receipt and drops it on promotion
   once that offer's deadline has passed, or when a `Withdraw` for it is already queued
   behind it (session-1).

Deadlines stay local to each side, so the two clocks never need to agree. A `Hello`
delayed in transit past the caller's timeout is still followed on the same stream by the
caller's `Withdraw`, which closes the callee's prompt as soon as it is read.

**Compatibility.** A `session/2` peer cannot connect to a `session/3` peer, which shows
up as unreachable, as with the earlier move to `session/2`. Ship the app and the CLI
together, and update the protocol references in `docs/`.

**Tests.** Keep both reproductions; session-2's precondition (callee cancelled within
15 s) holds because the callee's window is unchanged. Add C13 to C16. Update the
scripted peers in `race_audit_session.rs` and `race_protocol_transport.rs` for the new
messages.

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

**Tests.** Keep the four reproductions, with the facade-2 commit test tightened (C17),
and add C18.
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
add the edge test (C19). `stops_redialing_a_peer_after_the_retry_bound` must stay green.

### Phase 7: the audio input reader cannot miss end of stream

Resolves audio-1.

**Change.** In `RingBufferInput::read_into`, replace the unbounded `wait` with
`wait_timeout` (about 50 ms) and re-check `is_abandoned()` after every wake, in both the
native and the `wasm_sync` variants (`traits.rs:24`). A lost notification then costs one
poll instead of the thread. No other teardown path wakes the processor, so the reader
has to protect itself. Also drop the producer before notifying, in
`RingBufferSender::drop` and in `WebAudioWrapper::drop` (`web_audio.rs:292`), so the
common case needs no poll. Fix audio-3's fade divisor in the same PR.

**Tests.** The existing test stays as it is and passes with the bounded wait. Add C20.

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

**Tests.** Keep all of them and add C21 and C22. The two system tests for cli-2-1
overlap; keep one.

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

**Tests.** Keep the ux-1, ux-3 and ux-4 tests and add C23 and C24. Run `flutter analyze --fatal-infos
--fatal-warnings` and the full `flutter test test`, and check the call controls and
contact list in `lib/mock_main.dart` with screenshots, per `AGENTS.md`.

## Verification for every phase

- The phase's reproductions fail on the parent commit and pass with the change.
- The phase's coverage rows exist and pass; "fails first" rows were shown failing on
  the parent commit.
- `cargo fmt`, `cargo clippy -p <package>`, and the full core integration and unit
  suites under the repository nextest profile.
- System tests through the system-tests skill for phases 1, 3, 4 and 8, using
  `run-privileged.sh` on Coder workspaces, where the unprivileged runner cannot map user
  namespaces. Phase 4 also runs the full system suite, since every scenario crosses the
  new protocol version.
- A `docs/solutions/` entry per root cause, as earlier hunts did.

## Decisions

Decided on 2026-12-18 by the engineer:

- The actor plan's flawed rules are reversed. That plan is updated to match, with each
  change marked as landing with its phase here.
- A new protocol version is acceptable, so phase 4 closes the stale-answer gap fully.
- A frontend that falls far behind is a rare error that ends the call cleanly, never a
  warning.
- Nothing temporary ships. ux-2 is fixed only by phase 3; there is no interim UI lock and
  no ignored tests.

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

## Implementation record

Implemented on 2026-12-18 on `codex/network-race-audit`. Each phase was built on its
own branch from `72d8b3f6` and merged with `--no-ff`; the merge commits record how
overlapping phases were combined. Every "fails first" row was shown failing on the
unfixed code before its fix, and every reproduction the plan keeps now passes.

| Phase | Branch | Commits |
|---|---|---|
| 1 | `codex/network-race-fix-frontend-events` | `6f3ff1d9` fix(core): never make a resource owner wait for the frontend |
| 2 | `codex/network-race-fix-directory-turn` | `fac563b1`, `d6599b0a`, `95d9713b` |
| 3 | `codex/network-race-fix-frontend-events` | `ff310d41` fix(core): retire only the removed contact |
| 4 | `codex/network-race-fix-session-3` | `4f260045`, `473b0d5a` |
| 5 | `codex/network-race-fix-readiness-room-dials` | `1fffe16f` fix(core): bound facade runtime readiness waits |
| 6 | `codex/network-race-fix-readiness-room-dials` | `e330d08f` fix(core): count failed room dials toward retry limit |
| 7 | `codex/network-race-fix-audio-input` | `ef318010` fix(audio): bound the input reader's wait and end the cancel fade in silence |
| 8 | `codex/network-race-fix-cli-harness` | `0acae5a2`, `eaed1bcc` |
| 9 | `codex/network-race-fix-flutter` | `2513d7a8` (lint pass), `5b4bfbb1` (lints on), `8f01b3ea` (fixes) |

### Coverage rows

| Row | Test |
|---|---|
| C1 | `frontend_events::frontend_events_parked_frontend_holds_no_call_room_or_shutdown` |
| C2 | `frontend_events_shutdown_abandons_contact_lookup_parked_in_accept_worker` and `..._in_dial_worker`; system `test_race_audit_shutdown_during_accept_lookup` |
| C3 | `frontend_events_hang_up_during_device_setup_never_emits_connected` (guard; fails against a fix without the synchronous check) |
| C4 | `frontend_events_outgoing_setup_failure_releases_slot_before_call_ended` |
| C5 | `frontend_events_chat_flood_ends_call_as_frontend_unresponsive` |
| C6 | five `DirectoryState::start_call` unit tests in `directory/state.rs`, plus two dropped-start tests in `directory/tests.rs` |
| C7 | `race_audit_directory_start_matching_an_answered_prompt_places_no_call_after_hang_up` |
| C8 | `race_audit_directory_start_cancelled_while_the_peer_calls_leaves_no_prompt_on_an_idle_slot` (replaces directory-3) |
| C9 to C11 | `contact_removal::contact_removal_supersedes_a_start_recorded_before_it`, `..._with_a_dial_in_flight_then_re_add_connects`, `..._refuses_the_removed_contacts_parked_accept`; all three fail against a phase 3 that only skips `advance` |
| C12 | `race_session_collision_restart_lets_parked_incoming_session_survive` (renamed) |
| C13 to C16 | `offer_protocol.rs`: three deadline tests, the late-answer test, three `Withdraw` tests, and `offer_protocol_session_2_peer_is_refused_in_both_directions` |
| C17 | `race_audit_facade_identity_switch_commit_before_first_start_never_returns` (tightened) and `refused_switch_before_first_start_preserves_desired_runtime` |
| C18 | `race_audit_runtime_start_manager_and_wait_times_out_during_setup` (real 30 s bound) |
| C19 | `keeps_redialing_a_member_whose_every_dial_published_a_session` (loop fixed) and `resets_retries_once_per_live_session_transition` |
| C20 | `dropping_the_input_sender_wakes_a_parked_reader_at_end_of_stream`; the wasm build checked on nightly with `-Z build-std` |
| C21 | `sigint_interrupts_shutdown_while_audio_input_is_parked` |
| C22 | `test_cli_process.py`: `test_terminate_keeps_trailing_stdout`, `test_cancelled_sender_frees_its_request_id`, `test_pending_request_id_is_rejected` |
| C23 | `Add contact closes before reporting a rejected session start` in `test/network_race_audit_test.dart` |
| C24 | `discarded_futures` and `unawaited_futures` in `analysis_options.yaml`; `flutter analyze --fatal-infos --fatal-warnings` clean |

Added beyond the plan: `player::tests::cancel_fade_ramps_monotonically_to_silence_within_fade_frames`
(audio-3, fails against the old ramp), `sigint_while_idle_stops_the_manager_before_exiting`
(fails against the first phase 8 version, which dropped the graceful shutdown on an idle
SIGINT), `offer_protocol_unanswered_prompt_ends_the_callers_offer_as_not_answered`, and
offer-scoping unit tests in `directory/prompts.rs`.

### Verification on the merged branch

Run on the final tree after all nine merges, with `-j 6` because of the workspace
process cap:

```
main suite (all targets but core_integration_test)   418 run: 418 passed, 2 skipped
core integration suite                               189 run: 189 passed (no retries)
telepathy-cli                                         25 run:  25 passed
flutter analyze --fatal-infos --fatal-warnings       no issues (with discarded_futures and unawaited_futures)
flutter test test                                    516 passed, 2 skipped (web only)
dart format, cargo fmt, FRB codegen 2.13.0          no changes
```

The full system suite ran once through `run-privileged.sh` with `-n 6` (120 items):
103 passed and 1 skipped. Its 3 failures and 9 errors all trace to the workspace's
8192-thread cap: `EAGAIN` and "can't start new thread" in setup, two CLIs that
exited 101 when a thread spawn failed, and a twenty-peer room that could not settle
while the cap was exhausted. Rerun with `-n 2`, all 16 affected cases passed, and
`test_room_twenty_partial_contacts_full_mesh` passed alone in 11 s. The core
integration suite under `--stress-count 5 -j 6` passed 5 of 5 iterations with no
flaky test.

Each phase branch also ran its own focused stress runs (`--stress-count 10`) and its
system scenarios through `run-privileged.sh` before merging; the phase reports
recorded every one green apart from failures traced to the process cap.

### Deviations from the plan

- **Phase 1.** Five existing tests held a controller by parking a frontend callback,
  which this phase makes impossible. They now hold it with a device gate or with
  `scripted_peer.rs`, a peer that stops reading so the controller blocks on stream flow
  control. Room observations (`Waiting`, `Connected`, `RoomJoin`, `RoomLeave`) check
  for a pending hang-up the same way direct calls do. The chat bounds are 100
  unanswered messages or four frame limits of bytes. The statistics forwarder is per
  call. C11's accept is refused when its lookup is cancelled, before `admit`, which
  checks the peer token as well.
- **Phase 2.** `CallSlot::try_acquire_or_match_with_owner` is removed as dead code. A
  start dropped after its turn keeps its call, since the session owns it; one dropped
  before its turn is a no-op.
- **Phase 3.** The three room reconnect tests now rely on the room re-dialling the
  removed member, because a removal no longer restarts the client.
- **Phase 4.** `Reject` carries a reason (`Declined` or `Unanswered`), so an expired
  prompt reads as "did not respond" on the caller. The caller's margin is 2 s
  (`HELLO_TIMEOUT` + 2 s, + 10 s with a ringtone). The stale-offer check runs on every
  incoming `Hello`, not only on promotion. A deferred candidate keeps reading after a
  buffered `Hello`, so it sees a queued `Withdraw`. Only `Withdraw` closes a parked
  prompt; a plain `Goodbye` on an idle session no longer does. A `session/2` peer is
  refused at the TLS handshake, but each dialer gives up only at iroh's handshake
  timeout of about 30 s; the contact then shows `Inactive` after two attempts and is
  not retried. The scripted peers lived in `call_lifecycle.rs` and
  `race_audit_session.rs`, not in `race_protocol_transport.rs`; phases 1 and 4 each
  created `scripted_peer.rs`, and the merge combines them on `telepathy/session/3`.
- **Phase 5.** A room join cancelled during the readiness wait returns `Ok(())` before
  it touches the slot, as a cancelled `start_call` already did.
- **Phase 7.** The drop order (abandon, then notify) cannot be forced from outside the
  crate, so C20 guards that the drop wakes a parked reader with the producer gone, and
  the audio-1 reproduction covers a notification that arrives too early.
- **Phase 8.** SIGINT releases the stalls and shuts the manager down so peers get a
  goodbye, even after it interrupted a shutdown; a second SIGINT exits at once. (A
  first version skipped the retry because restarting a cancelled `shutdown()` hung
  once in four stress runs; the follow-up below made `shutdown()` cancel-safe.) The
  per-test timeout is 240 s per attempt.
- **Phase 9.** The existing Retry fixture uses an inactive session in an active manager
  iteration, so it still exercises Retry after ux-3 clears stale statuses.
- **Merge of phases 3 and 4.** `stop_peer` also clears the retired contact's withdrawn
  and received offers (`clear_peer` on `WithdrawnOffers` and `IncomingOffers`).

### Follow-ups outside this plan

Found while implementing the plan, and fixed on this branch afterwards:

- **Web incoming calls had no microphone.** An accepted incoming call reached
  `setup_call` with no `WebAudioWrapper` and panicked. `setup_call` now opens the
  microphone when none is installed, on a local task because the browser calls are not
  `Send`, and a missing input is an error instead of a panic. See
  [web-incoming-call-without-microphone](../solutions/runtime-errors/web-incoming-call-without-microphone-2026-12-19.md).
- **`shutdown()` was not cancel-safe.** A cancelled shutdown detached the room
  controllers it had not joined yet, so a retry returned before they finished. They now
  stay registered until joined. See
  [cancelled-shutdown-detached-room-controllers](../solutions/runtime-errors/cancelled-shutdown-detached-room-controllers-2026-12-19.md).
- **A clean build overflowed rustc's query depth.** The session future embedded the
  whole call; the call and room handshakes are now boxed. See
  [session-future-query-depth](../solutions/workflow-issues/session-future-query-depth-2026-12-19.md).
- **Thread budget.** The limit the runs kept hitting was not the container's 8,192
  tasks but the 1,228-task default of `codex-workspace-maintenance.service`, which
  hosts Codex and everything it starts (coding-vm-iac draft PR #1009). The system-test
  CLI now runs two runtime workers instead of one per core, and the harness stops every
  CLI it started, including after a failed setup or a dead worker. With both, the full
  system suite passes at its default 16 workers in a Coder workspace: 124 passed and 1
  skipped in 73 s, with no reruns.


