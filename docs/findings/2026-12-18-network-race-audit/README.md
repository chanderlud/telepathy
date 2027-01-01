---
title: Network race audit — 2026-12-18
date: 2026-12-18
module: telepathy
tags: [race-hunt, networking, core-actors, flutter, cli, system-tests]
problem_type: race-condition
---

# Network race audit — 2026-12-18

Four-hour hunt for networking races and other bugs, run on the day the core
actors refactor (PRs #134 to #136) merged. Audited `master` @ `cbbe3e6e`.
Seven parallel subagent scopes plus one orchestrator scope ran first, then a
second wave of three scopes (the audio crate, a second pass on call-video, and
a second pass on the CLI and harness), then a short third wave of two passes
(room registry and connections, and the app again). Every confirmed finding has a
deterministic test that **fails on the audited code** and passes with the
candidate fix recorded in its scope doc. No production behaviour change is
committed: the candidate fixes were applied only to validate the tests. The
one product-code change is in the system-test CLI, which gained three stall
kinds so scenarios can park the callbacks behind group A.

Branch: `codex/network-race-audit`.

Fix plan and an independent review of these findings, with corrections to some test
assessments below: [2026-12-18-002-fix-network-race-audit-findings-plan.md](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md).

## Resolution

All nine phases of the [fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md)
are implemented on this branch, each merged from its own branch with its reproductions
and the plan's coverage rows (C1 to C24). Every reproduction below now passes and stays
as a regression test, except three the plan retired: the Flutter ux-2 test (phase 3 fixes
the bug in core), the directory-3 test (phase 2 removes the two-turn start its setup needs;
C8 replaces it) and one of the two overlapping cli-2-1 system tests.

| Phase | Findings | Change | Solution notes |
|---|---|---|---|
| 1 | session-3, room-media-1, call-video-1, call-video-2-1, the `get_contact` lookup | One `FrontendEvents` dispatcher owned by the handle delivers every frontend observation; no session worker, controller, collector or accept worker waits for the frontend. A frontend that leaves a call's chat unanswered past a bound ends that call with `FrontendUnresponsive` | [frontend-callbacks-pin-resource-owners](../../solutions/runtime-errors/frontend-callbacks-pin-resource-owners-2026-12-18.md) |
| 2 | directory-1, directory-2, directory-3, stale start permits | A public start validates, acquires or matches the slot and notifies the session in one directory turn; the start permit carries its slot generation | [public-call-start-in-one-directory-turn](../../solutions/runtime-errors/public-call-start-in-one-directory-turn-2026-12-18.md), [start-permit-carries-its-slot-generation](../../solutions/runtime-errors/start-permit-carries-its-slot-generation-2026-12-18.md) |
| 3 | ux-2 / facade-1 | Removing a contact bumps that peer's revision and cancels its token; the runtime and every other session keep running | see [facade.md](facade.md#resolution-facade-1) |
| 4 | session-1, session-2 | `telepathy/session/3`: answers name their offer, a caller that gives up sends `Withdraw`, and each side keeps one deadline per offer | [offer-answers-not-scoped-to-their-offer](../../solutions/runtime-errors/offer-answers-not-scoped-to-their-offer-2026-12-18.md), [offer-deadline-restarted-per-session](../../solutions/runtime-errors/offer-deadline-restarted-per-session-2026-12-18.md) |
| 5 | runtime-1 / facade-2, runtime-2 | One bounded readiness wait at the facade, which refuses an unstarted manager before it changes the desired runtime | see [runtime.md](runtime.md) |
| 6 | runtime-3 | A dial that publishes a session resets the member's retries once and retires its attempt | see [runtime.md](runtime.md) |
| 7 | audio-1, audio-3 | The input reader's wait is bounded and re-checks end of stream; both drop paths abandon the producer before notifying; the cancel fade ends in silence | [input-reader-lost-wakeup-at-stream-drop](../../solutions/runtime-errors/input-reader-lost-wakeup-at-stream-drop-2026-12-18.md) |
| 8 | cli-1, cli-2-1, sys-1, sys-2-1, sys-2-2 | `audio_test` runs in the background, SIGINT interrupts any command, malformed commands are answered by id, the harness exits on stdout EOF, and pytest has a per-test timeout | see [cli-system.md](cli-system.md) and [cli-system-2.md](cli-system-2.md) |
| 9 | ux-1, ux-3, ux-4 | Backend errors reach the user, sessions are cleared when the manager leaves `Active`, and mute and deafen apply before their sound loads; `discarded_futures` and `unawaited_futures` are enforced | see [flutter-ux.md](flutter-ux.md) |

The plan's [implementation record](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md#implementation-record)
lists the commits, the deviations from the plan and the verification.

## Status: every confirmed finding fixed, reproductions kept as regression tests

| ID | Layer | Status | One line | Reproduction |
|---|---|---|---|---|
| directory-1 | core, directory | Fixed (phase 2) | the hand-off of a public start notifies the current session without revalidating the reservation, so a displaced reservation leaves a stale `start_call` permit that places a new call after the peer hung up | `race_audit_directory_hand_off_after_matched_offer_connects_places_a_stale_start` |
| directory-2 | core, directory | Fixed (phase 2) | a second start that matches a still provisional reservation is answered `InProgress`, so `start_call` returns `Ok(())` and no call exists once the first start is cancelled | `race_audit_directory_concurrent_start_matches_a_provisional_reservation_and_never_calls` |
| directory-3 | core, directory | Fixed (phase 2) | a cancelled start releases the generation an incoming offer already matched, orphaning the user's prompt: accepting it fails with no `Connected` and no `CallEnded` | `race_audit_directory_start_cancelled_while_the_peer_calls_leaves_no_prompt_on_an_idle_slot` (replaces the original reproduction, whose setup needs the two-turn start) |
| runtime-1 | core, manager | Fixed (phase 5) | `restart_manager` and the prepared identity switch `commit` wait for readiness with no bound; with no manager running they never return, and in the CLI every later command queues behind the stuck restart | `race_audit_runtime_restart_manager_never_returns_without_a_started_manager`; `race_audit_facade_identity_switch_commit_before_first_start_never_returns`; `race_audit_cli_restart_manager_before_first_start_never_answers` |
| runtime-2 | core, facade | Fixed (phase 5) | a room join whose operation is cancelled during its readiness wait still enters `begin_join` and reports `CallAlreadyActive` instead of the promised no-op | `race_audit_runtime_cancelled_join_reports_call_already_active_after_readiness_wait` |
| runtime-3 | core, room dials | Fixed (phase 6) | the room dial retry bound counts dials that connected; a member whose leg drops ten times in one room generation is never dialled again | `internal::runtime::room_dials::tests::keeps_redialing_a_member_whose_every_dial_published_a_session` |
| session-1 | core, session | Fixed (phase 4) | a `Hello` that reaches a parked collision candidate is buffered for as long as the predecessor lives and negotiated as fresh on promotion, so the user is prompted for an offer the caller abandoned | `race_audit_session_promoted_candidate_prompts_for_offer_abandoned_while_parked` |
| session-2 | core, session | Fixed (phase 4) | the callee's accept prompt expires silently at 10 s while a ringtone-sending caller waits 20 s, so the caller keeps ringing ten seconds after the prompt closed | `race_audit_session_caller_keeps_ringing_after_callee_prompt_expired` |
| session-3 | core, session | Fixed (phase 1) | session workers deliver frontend callbacks inline and the manager drain joins them, so a frontend that stops answering `CallEnded` pins `shutdown()` forever | `race_audit_session_shutdown_waits_for_parked_call_ended_callback`; system `test_race_audit_shutdown_acked_while_call_ended_callback_is_parked` |
| room-media-1 | core, room | Fixed (phase 1) | the room controller awaits its terminal `CallEnded` inline and `shutdown()` joins that task: same invariant as session-3 on the room path | `race_audit_room_media_shutdown_pinned_by_parked_room_call_ended` |
| call-video-1 | core, call | Fixed (phase 1) | the statistics collector awaits the frontend's `post` without racing cancellation and `CallAudio::stop` joins it: a parked post leaves the slot held, no `CallEnded`, device streams open, later calls `CallAlreadyActive`, and `shutdown()` stuck | `race_audit_call_video_parked_statistics_post_pins_call_teardown`; system `test_race_audit_call_teardown_not_pinned_by_parked_statistics_post` |
| call-video-2-1 | core, call | Fixed (phase 1) | the call controller awaits chat delivery inline in its own `select!` loop: while the frontend answers one message the peer's `Goodbye` and `end_call` are never read, the slot stays held and `shutdown()` pins | `race_audit_call_video_parked_message_received_pins_call_controller`; `race_audit_call_video_parked_message_received_pins_end_call`; system `test_race_audit_call_controller_not_pinned_by_parked_chat_delivery` |
| audio-1 | `telepathy-audio` | Fixed (phase 7) | the ring-buffer reader checks for an abandoned producer only before an unbounded wait, and the sender notifies before it drops that producer; a reader woken in that window re-parks forever and the call's processor thread is leaked | `internal::traits::tests::ring_buffer_input_reader_woken_before_abandon_still_reaches_eof` (`telepathy-audio` lib test) |
| ux-1 | Flutter | Fixed (phase 9) | `startSession` and `restartManager` futures are discarded at three call sites, so the backend's error escapes unhandled and the button looks dead | three tests in `test/network_race_audit_test.dart` |
| ux-2 (= facade-1) | Flutter and core | Fixed (phase 3) | the contact delete lock only covers the call's own contact, and `stopSession` on any contact replaces the whole runtime, which ends a call with a different peer | `race_audit_facade_removing_bystander_contact_ends_active_call`; system `test_race_audit_removing_bystander_contact_keeps_active_call` |
| ux-3 | Flutter | Fixed (phase 9) | session statuses outlive the manager iteration that created them: after any restart, contacts stay "connected" with call buttons that cannot work | `ux-3: a manager restart retires the session statuses the rows show` |
| ux-4 | Flutter | Fixed (phase 9) | mute and deafen reach the state and the backend only after their sound asset loads, so a second press cancels the first and the mic stays open meanwhile | two tests in `test/network_race_audit_test.dart` |
| cli-1 | `telepathy-cli` | Fixed (phase 8) | `audio_test` runs inside the sequential command loop until an `end_call` reaches the backend, so the `end_call`, `shutdown` and Ctrl-C sent while it runs are never handled | `race_audit_cli_audio_test_blocks_end_call_and_shutdown`; `race_audit_cli_sigint_is_ignored_while_audio_test_runs`; system `test_race_audit_end_call_stops_audio_test_and_shutdown_exits` |
| sys-1 | system-test harness | Fixed (phase 8) | a CLI that exits with a command outstanding leaves that command's sender pending forever, so a test awaiting `send()` hangs until the job timeout | `test_race_audit_command_unanswered_when_cli_exits_settles` |
| cli-2-1 | `telepathy-cli` | Fixed (phase 8) | a command that carries an id but fails to deserialize is answered only by an `error` event with a null id, so a frontend waiting for the reply by id never gets one | `race_audit_cli_2_malformed_command_is_never_answered_by_id`; system `test_race_audit_scenario_malformed_command_is_answered_by_id` |
| sys-2-1 | system-test harness | Fixed (phase 8) | `expect_event` gives up as soon as the exit code is set, before stdout is drained, so an event the CLI wrote before exiting cannot be observed after `wait_exit` | `test_race_audit_events_emitted_before_exit_stay_observable` |
| sys-2-2 | system-test harness | Fixed (phase 8) | `send` with a request id that is still in flight replaces the first sender's future, which is then never settled, not even by `terminate()` | `test_race_audit_duplicate_request_id_settles_both_senders` |

Nineteen root causes, twenty-four IDs (`facade-2` is `runtime-1`, `facade-1` is
`ux-2`). Suspected and not reproduced: room-media-2 (a contact's saved output
volume is dropped when its session is retired), ux-S1 to ux-S3 (wired only in
`main.dart`'s local callback closures), audio-3, the unbiased
accept-handle select recorded in cli-system-2.md, and flutter-2-S1 to S3. The
third wave confirmed nothing: its one attempt at a test never reached its
assertion and is not kept. Its room-2-1 and room-2-2 were confirmed on
2026-12-27, and room-2-2 is fixed. Details, fix
directions and the lists of what each scope investigated and ruled out are in
the scope docs.

## Suggested order of fixes

> **Superseded (2026-12-18).** The [fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md) reviews every finding, corrects
> some test assessments, and replaces the order and fix directions below with nine
> phases that remove the underlying designs (one frontend event dispatcher, a
> single-turn call start, peer-scoped contact removal, offer-scoped answers in
> `telepathy/session/3`). The directions below are kept as the audit wrote them.

Ordered by what a user loses, and by how much one change buys.

1. **Group A** (session-3, room-media-1, call-video-1, call-video-2-1). Four
   paths with one shape: a frontend callback awaited inline by a task that owns
   or gates resources. Together they can wedge a call for good and hang the
   app on exit.
2. **ux-2 / facade-1.** Decide the layer first: the UI lock is a few lines and
   ends the symptom today; the core change keeps the call alive but must also
   keep the parked-accept guarantee of
   `race_session_collision_stop_session_lets_parked_incoming_session_survive`.
3. **runtime-3.** A long room call silently loses a member whose connection
   keeps dropping; the fix is one line in the scheduler.
4. **cli-1.** The CLI stops answering anything once `audio_test` runs; trivial for anyone
   driving it by hand, and it blocks every scenario that wants an audio test.
5. **session-1 and session-2.** Prompts for calls that no longer exist, and ten
   seconds of ringing after the callee's prompt closed.
6. **directory-1 to directory-3.** Wrong calls out of the provisional window of
   a public start. Microseconds on native; the whole `init_web_audio().await` on the
   web build.
7. **The rest.** runtime-1 and runtime-2 (unbounded or wrong outcomes at the
   facade), ux-1, ux-3 and ux-4 (errors dropped, stale rows, lagging mute),
   cli-2-1 and sys-1 to sys-2-2 (CLI protocol and harness).

## How to run the reproductions

From the repository root. The repo nextest profile (`rust/.config/nextest.toml`)
sets `retries = 4`, so a test must fail five consecutive attempts to be reported
FAILED: that is the determinism bar every test below meets.

```sh
# every Rust integration reproduction (14 tests)
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test \
  --features integration-testing -E 'test(race_audit_)' --no-fail-fast

# the scheduler reproduction, with an injected clock (runtime-3)
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core -E 'test(keeps_redialing_a_member)'

# the audio crate reproduction (1 test)
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy-audio --lib -E 'test(ring_buffer_input_reader_woken_before_abandon)'

# the CLI process reproductions (4 tests)
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy-cli --test cli_integration_test \
  -E 'test(race_audit_cli)' --no-fail-fast

# the Flutter widget reproductions (7 tests)
flutter test test/widgets/contacts/session_errors_test.dart test/widgets/call/mute_deafen_sounds_test.dart

# the system recreations (10 tests), through the system-tests skill
bash system-tests/build.sh
SYSTEM_TEST_ARTIFACTS_DIR=/tmp/telepathy-system-tests-artifacts/audit \
  system-tests/run-in-user-namespace.sh <venv>/bin/python -m pytest \
  system-tests/tests/test_teardown_scenarios.py system-tests/tests/test_cli_process.py -k race_audit \
  --test-iterations 1 --save-artifacts failures
```

Expected on `master` @ `cbbe3e6e`: every one of them fails. With the fixes on this
branch every one passes and stays as the regression test.

`ux-2` and `facade-1` are one bug with two possible fix layers. Phase 3 fixed it in
core and deleted the Flutter recreation; see [facade.md](facade.md#resolution-facade-1).

## Test files

| Scope | Tests | Findings |
|---|---|---|
| directory: the peer-map actor, reservations, availability, drain | `call/public_start.rs` | [directory.md](directory.md) |
| runtime: manager handle, intent and readiness, room dial scheduler | `runtime/start_and_restart.rs`; unit test in `runtime/room_dials.rs` | [runtime.md](runtime.md) |
| session: bootstrap, deferred candidates, negotiation, room handshake | `call/offer_protocol.rs`, `frontend/parked_callbacks.rs` | [session.md](session.md) |
| room-media: room registry, join, controller; audio controls | `frontend/parked_callbacks.rs` | [room-media.md](room-media.md) |
| call-video: call slot, controller, ports; video sessions | `frontend/parked_callbacks.rs` | [call-video.md](call-video.md) |
| call-video, second wave: the controller's chat arm and the paths the first pass could not reach | `frontend/parked_callbacks.rs` | [call-video-2.md](call-video-2.md) |
| facade: operations that cross owners through `TelepathyHandle` | `contact_removal.rs`, `runtime/identity_switch.rs` | [facade.md](facade.md) |
| flutter-ux: controllers, screens, widgets | `test/widgets/contacts/session_errors_test.dart`, `test/widgets/call/mute_deafen_sounds_test.dart` | [flutter-ux.md](flutter-ux.md) |
| audio: the `telepathy-audio` crate (second wave) | unit test in `telepathy-audio/src/internal/traits.rs` | [audio.md](audio.md) |
| cli-system: the CLI protocol and the system-test harness | `telepathy-cli/tests/cli_integration_test/` (`commands.rs`, `shutdown.rs`); `test_teardown_scenarios.py`, `test_cli_process.py` and five scenarios | [cli-system.md](cli-system.md) |
| cli-system, second wave: malformed commands and the harness's sender and event paths | `telepathy-cli/tests/cli_integration_test/commands.rs`; `test_cli_process.py` and the `cli_malformed_command_answered.yaml` scenario | [cli-system-2.md](cli-system-2.md) |
| room, third wave: registry, controller reconcile, connection registry and audio tasks | no reproduction kept (two suspected, both confirmed later) | [room-2.md](room-2.md) |
| flutter, third wave: screens, call and chat widgets, room and settings flows | no reproduction kept (three suspected) | [flutter-2.md](flutter-2.md) |

Integration test files live in `rust/telepathy-core/tests/core_integration_test/`.

## Consolidated findings

Several findings share one root cause; they are grouped so a fix agent can fix
the cause once and flip every test in the group.

### A. A frontend that stops answering a callback pins teardown

The December 1 hunt fixed this for `manager_state(Stopped)`
(`manager-stopped-callback-pins-teardown`). Four paths still await a
frontend callback inline from a task that shutdown joins.

| ID | Where | What the user sees | Tests |
|---|---|---|---|
| session-3 | `call/controller/mod.rs` `call_handshake`, `session/bootstrap.rs` `emit_inactive` | `shutdown()` never returns after a call while the app is frozen | core, system |
| room-media-1 | `room/controller.rs` `RoomController::run` | `shutdown()` never returns after a room call | core |
| call-video-1 | `media/statistics.rs` `statistics_collector`, `media/call_audio.rs` `stop` | the call never ends on one side: no `CallEnded`, microphone open, every later call fails with `CallAlreadyActive` | core, system |
| call-video-2-1 | `call/controller/mod.rs` `call_controller`, the `Chat` arm | a chat message the app does not answer freezes the call: hang-up is ignored and `shutdown()` never returns | core, system |

Fix direction: deliver those observations from a task no teardown joins, after
the resources are released, the way manager states already are; make the
statistics collector's `post` abandonable on cancellation.

### B. The provisional window of a public call start

`start_call` reserves the slot in one directory turn and hands off in a later
one. The plan requires the reservation to stay provisional until handoff. Three
interleavings in that window produce a wrong call.

| ID | Interleaving | Outcome | Test |
|---|---|---|---|
| directory-1 | the peer's matched offer connects, then the displaced start hands off | a stale `start_call` permit places a new call after the peer hung up | `race_audit_directory_hand_off_after_matched_offer_connects_places_a_stale_start` |
| directory-2 | a second start matches the provisional generation | `start_call` returns `Ok(())`; the first start is cancelled; no call exists | `race_audit_directory_concurrent_start_matches_a_provisional_reservation_and_never_calls` |
| directory-3 | the first start is cancelled after an incoming offer matched it | the user's prompt is orphaned; accepting fails silently | `race_audit_directory_cancelled_provisional_start_orphans_the_matched_offer_prompt` |

The window is microseconds on native and an `init_web_audio().await` on the
web build. Fix direction: revalidate the slot at hand-off, answer `Busy` for a
match against a provisional reservation, and let a cancelled start release only
a marker it still owns.

### C. Readiness and cancellation at the facade

| ID | What happens | Fix direction |
|---|---|---|
| runtime-1 | `restart_manager` and identity switch `commit` wait with no bound and never return when no manager applies the revision; `commit` holds the session gate and the call slot while it waits | reject with `RuntimeNotReady` like `start_session`, or bound the wait |
| runtime-2 | a cancelled room join still enters `begin_join` and reports `CallAlreadyActive` | treat the `None` from `await_runtime_applied` as the no-op it is |
| runtime-3 | room dial retries never reset on success, so a long room call silently loses a member whose leg keeps dropping | reset `retries` when a dial's session is admitted |

### D. Session negotiation timing

| ID | What happens | Fix direction |
|---|---|---|
| session-1 | a buffered `Hello` is negotiated as fresh after a parked candidate is promoted, prompting for an offer the caller abandoned | stamp the buffered offer and discard it once the caller's deadline passed |
| session-2 | the callee's prompt expires silently at 10 s; a ringtone-sending caller waits 20 s | send a `Reject` on expiry and align the two windows |

### E. The CLI and its harness

| ID | What happens | Fix direction |
|---|---|---|
| cli-1 | `audio_test` blocks the sequential command loop; `end_call`, `shutdown` and Ctrl-C are never handled | dispatch it like `join_room` with `wait: false`, or answer `end_call` and `shutdown` in the dispatcher |
| sys-1 | a command the CLI exits without answering leaves its sender pending forever | fail pending senders at EOF and add a per-test timeout |
| cli-2-1 | a malformed command gets no reply that names its id | parse the id first and answer a failed `ack` with it |
| sys-2-1 | events written before a process exit become unobservable | drain stdout, then the queue, before raising on the exit |
| sys-2-2 | a duplicate request id orphans the earlier sender | settle the replaced sender with an error, or reject the duplicate |

To recreate group A end to end, `telepathy-cli` gained three stall kinds,
`call_ended`, `statistics` and `message_received` (`docs/CLI.md`). Nothing
is stalled unless a scenario arms one.

### F. The app

| ID | What the user sees | Fix direction |
|---|---|---|
| ux-1 | Retry, Add Contact and the header's restart button do nothing when the backend rejects the request | await the futures and show the error where the user is looking |
| ux-2 / facade-1 | deleting any contact hangs up the call | lock deletion during a call (UI), or stop only the removed peer's session (core) |
| ux-3 | after a restart every contact still shows as connected; the call button then fails after a 30 s wait | retire session statuses when the manager leaves `Active` |
| ux-4 | mute and deafen lag behind their sound effect | apply the state and the backend call before loading the sound |

### G. The audio crate

| ID | What happens | Fix direction |
|---|---|---|
| audio-1 | `RingBufferInput::read_into` can miss the end of its stream and wait forever, so the call's processor thread (with its denoise state, encoder and buffer pool) is never joined | re-check abandonment after every wake, for example with a bounded wait |
| audio-2 | withdrawn: the room controller does set the overlay's `CONNECTED` once every member leg is up | nothing |
| audio-3 (suspected) | the ringtone cancel fade barely attenuates before the hard cut to silence, and a volume change never reaches a sound that is already playing | fade over a fixed duration and read the volume per buffer |

## Determinism evidence

Every test below failed on every attempt on `cbbe3e6e`. "Under load" means the
run was made with every core busy.

| Test | Attempts failed | Notes |
|---|---|---|
| `race_audit_directory_hand_off_after_matched_offer_connects_places_a_stale_start` | 15/15, 5/5 under load | |
| `race_audit_directory_concurrent_start_matches_a_provisional_reservation_and_never_calls` | 15/15, 5/5 under load | |
| `race_audit_directory_cancelled_provisional_start_orphans_the_matched_offer_prompt` | 15/15, 5/5 under load | |
| `race_audit_runtime_restart_manager_never_returns_without_a_started_manager` | 15/15, 5/5 under load | |
| `race_audit_runtime_cancelled_join_reports_call_already_active_after_readiness_wait` | 15/15, 5/5 under load | |
| `keeps_redialing_a_member_whose_every_dial_published_a_session` | 5/5 | 30 ms per attempt, injected clock |
| `ring_buffer_input_reader_woken_before_abandon_still_reaches_eof` (audio) | 25/25 over five runs | about 3.2 s per attempt |
| `race_audit_session_promoted_candidate_prompts_for_offer_abandoned_while_parked` | 19/19, one run under load | |
| `race_audit_session_caller_keeps_ringing_after_callee_prompt_expired` | 22/22, two runs under load | |
| `race_audit_session_shutdown_waits_for_parked_call_ended_callback` | 20/20, one run under load | |
| `race_audit_room_media_shutdown_pinned_by_parked_room_call_ended` | 20/20, one run under load | |
| `race_audit_call_video_parked_message_received_pins_call_controller` | 20/20 over four runs | |
| `race_audit_call_video_parked_message_received_pins_end_call` | 20/20 over four runs | |
| `race_audit_call_video_parked_statistics_post_pins_call_teardown` | 20/20, one run under load | |
| `race_audit_facade_removing_bystander_contact_ends_active_call` | 15/15 | |
| `race_audit_facade_identity_switch_commit_before_first_start_never_returns` | 10/10 | |
| `race_audit_cli_audio_test_blocks_end_call_and_shutdown` | 13/13 over three runs | 5/5 in the final run |
| `race_audit_cli_sigint_is_ignored_while_audio_test_runs` | 13/13 over three runs | 5/5 in the final run |
| `race_audit_cli_restart_manager_before_first_start_never_answers` | 14/14 over three runs | 5/5 in the final run |
| `race_audit_cli_2_malformed_command_is_never_answered_by_id` | 15/15 over three runs | 5/5 in the final run |
| `test_race_audit_removing_bystander_contact_keeps_active_call` (system) | 3/3 | passed with the candidate fix |
| `test_race_audit_end_call_stops_audio_test_and_shutdown_exits` (system) | 3/3 | passed with the candidate fix |
| `test_race_audit_command_unanswered_when_cli_exits_settles` (system) | 3/3 | passed with the candidate fix |
| `test_race_audit_shutdown_acked_while_call_ended_callback_is_parked` (system) | 3/3 | passed with the candidate fix |
| `test_race_audit_call_teardown_not_pinned_by_parked_statistics_post` (system) | 3/3 | passed with the candidate fix |
| `test_race_audit_call_controller_not_pinned_by_parked_chat_delivery` (system) | 3/3 | passed with the candidate fix |
| `test_race_audit_malformed_command_is_answered_by_id` (system) | 3/3 | passed with the candidate fix |
| `test_race_audit_scenario_malformed_command_is_answered_by_id` (system) | 3/3 | passed with the candidate fix |
| `test_race_audit_events_emitted_before_exit_stay_observable` (system) | 3/3 | passed with the candidate fix |
| `test_race_audit_duplicate_request_id_settles_both_senders` (system) | 3/3 | passed with the candidate fix |
| `test/network_race_audit_test.dart` (7 tests) | 7/7 each, one run under load | one test per surface |

The system suite reruns a failed attempt twice (`SYSTEM_TEST_RERUNS = 2`), so
3/3 there is every attempt of the run.

Final run on the committed tree, default nextest profile:

```
core integration suite    169 tests run: 155 passed, 14 failed            (the 14 are the race_audit_ tests, 5/5 each)
main suite                404 tests run: 398 passed, 6 failed, 2 skipped  (the 6 are the audit tests, 5/5 each)
telepathy-cli crate        22 tests run:  18 passed,  4 failed            (the 4 are race_audit_cli and race_audit_cli_2, 5/5 each)
flutter test (audit file + architecture)                    +29 -7        (the 7 are the audit tests)
system suite, final run   10 audit tests failed 3/3; the control test test_call_stop_session_during_active_call passed
race_audit_ integration tests with 20 busy loops on every core   14 tests run: 0 passed, 14 failed (5/5 each)
```

Every test that passed before the audit still passes. Each of the 14 integration
reproductions fails on its own named assertion on every attempt; none fails by
timeout or through a harness error.


## Method

- Each scope read all of its production code against the December 1 checklist
  (state read then await then act, lost wakeups, stale generation and revision
  tokens, cancellation-unsafe `select!` arms, guards held across awaits,
  unjoined tasks, maps outliving their session, acquire/release on error paths,
  bounded channel saturation) plus the actor plan's boundary rules: no await
  inside a directory turn, revision and iteration re-checked after every wait,
  provisional reservations, who may release a pending call, and the shutdown
  ordering.
- A candidate became a finding only when its interleaving could be forced
  through the public API with the harness gates and probes, without sleep as
  positive synchronization. The one exception is runtime-3, whose scheduler
  takes every timestamp as an argument, so its reproduction is a unit test on
  an injected clock.
- Every test was checked against a minimal candidate fix, confirmed green,
  and the fix reverted.
- The orchestrator repeated that check independently for every finding in the
  core and in `telepathy-audio`: directory-1 to directory-3, runtime-1 to
  runtime-3, session-1 to session-3, facade-1 and facade-2, audio-1, each with
  the per-finding candidate its scope doc records, plus session-3,
  call-video-1 and call-video-2-1 through their system recreations. cli-1 and
  sys-1 are the orchestrator's own findings. (The directory scope
  validated its three together with one combined candidate and re-ran 92
  existing tests with it; a hand-off change without the rest of that candidate
  did not turn directory-1 green.) The four Flutter candidates (ux-1 to ux-4)
  were validated by their own scope only, as were cli-2-1 and sys-2-1 to
  sys-2-2 (the CLI second-wave scope ran its four system tests green with both
  candidate fixes applied).
- Previously fixed bugs (`docs/solutions/runtime-errors/*`) and the open items
  of the December 1 hunt were treated as background and not re-reported.

## Environment notes

- The unprivileged system-test runner cannot start in a Coder workspace on this
  host: the kernel refuses every uid mapping for a nested user namespace
  (`unshare --map-root-user` fails with `EPERM`), so
  `system-tests/run-in-user-namespace.sh` stops before pytest. Compose itself
  starts. The system recreations were run through
  `system-tests/run-privileged.sh`, which the engineer authorized for this
  workspace.
- `cargo clippy -p telepathy-cli --tests -- -D warnings` fails on this
  toolchain (1.100) before reaching the CLI's own code, and `cargo clippy -p telepathy-audio --tests -- -D warnings` fails in the audio crate's existing integration tests. Both are pre-existing lints unrelated to this audit: `clippy::manual_clear` at `telepathy-core/src/types.rs:196`, and `clippy::chunks_exact_to_as_chunks` and `clippy::type_complexity` in `telepathy-audio/tests/`. With those allowed, every test added by this audit is lint-clean.

A baseline run of the pre-existing system suite (102 tests, one iteration) was
started on this tree and cut off at 36 minutes without finishing, so it says
nothing about pass or fail. Its first 41 seconds recorded 17 failed attempts:
10 were setup failures with `EAGAIN` on thread creation under 16 xdist workers
on this host, and 2 were call failures whose reruns were not observed. The
artifacts are in `/tmp/telepathy-system-tests-artifacts/baseline/run-zSMwX7`.
A wrapper killed with SIGTERM leaves the CLI processes of the running tests
alive as root; they were terminated by hand afterwards.

Two smaller slices of the existing suite did finish on this tree, with eight or
fewer workers, and show the CLI's new stall kinds disturb nothing:

```
-k "call_end_while_ringing or call_hello_ack_timeout or session_simultaneous_dial or chat_without_call or stop_session or glare or call_repeated_without_restart or room_end_releases" -n 6
  16 passed in 25 s
every existing test file except room_twenty and the two audit files, -n 8
  104 passed, 1 skipped, 2 rerun in 2 min
```

Both reruns were `TimeoutError` in topology setup during the first
minute of parallel start-up, and both passed on their rerun.
