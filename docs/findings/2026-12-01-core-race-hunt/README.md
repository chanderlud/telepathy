# Core networking race hunt — 2026-12-01

Time-boxed (2 h) hunt for race conditions and other concurrency bugs in the
`telepathy-core` networking code. Six parallel subagent scopes plus one
orchestrator scope were investigated; every confirmed finding ships with a
deterministic integration test that **fails on the current code** (`master` @
82e8612) so a future agent can implement the fix and flip it green.

Branch: `codex/core-network-race-hunts`.

## Status: all confirmed findings fixed

Every confirmed finding is fixed on this branch, and its reproduction is kept as
the regression test (all `race_*` tests pass). The fix pass also confirmed and
fixed four of the suspected candidates. The sections below describe the bugs as
found on `master` @ 82e8612; the scope docs carry a per-finding status, and
each root cause has a solution doc.

| Finding(s) | Status | Solution |
|---|---|---|
| manager_dials-1, manager_dials-2, session_collision-1, session_collision-2 | Fixed: dials and accepts carry their manager iteration's token and re-check it under the session-map lock before publishing | [manager-iteration-scope-for-dials-and-accepts](../../solutions/runtime-errors/manager-iteration-scope-for-dials-and-accepts-2026-12-01.md) |
| state_lifecycle-1 | Fixed: one ordered dispatcher invokes every `manager_state` callback in emission order; teardown never waits for `Stopped`/`Failed` to be answered | [manager-stopped-callback-pins-teardown](../../solutions/runtime-errors/manager-stopped-callback-pins-teardown-2026-12-01.md) |
| manager_dials (unnumbered, `handle.await?`) | Fixed (suspected; no test): teardown joins every handle and closes the endpoint before returning the first error | same as above |
| call_negotiation-1, call_negotiation-2 | Fixed: hang-ups carry the call-slot generation they target; `end_call` on a ringing offer declines it | [end-call-permit-outlives-its-call](../../solutions/runtime-errors/end-call-permit-outlives-its-call-2026-12-01.md) |
| state_lifecycle-2 | Fixed: a call torn down by the backend reports `CallEnded("The session was stopped")` unless a collision replacement took it over | [session-teardown-ends-active-call-silently](../../solutions/runtime-errors/session-teardown-ends-active-call-silently-2026-12-01.md) |
| call_negotiation-3 | Fixed: a failed prompt task releases the pending slot, closes the prompt and rejects the caller | [crashed-accept-prompt-leaks-pending-slot](../../solutions/runtime-errors/crashed-accept-prompt-leaks-pending-slot-2026-12-01.md) |
| call_negotiation-4 | Fixed (was suspected; new deterministic test) | [stale-session-reports-replacement-call-ended](../../solutions/runtime-errors/stale-session-reports-replacement-call-ended-2026-12-01.md) |
| call_negotiation-5 (found later by the system test) | Fixed: a session that ended its call with its own goodbye ignores the peer's crossing goodbye for that call while redialing | [stale-call-goodbye-ends-next-outgoing-call](../../solutions/runtime-errors/stale-call-goodbye-ends-next-outgoing-call-2026-12-01.md) |
| room_controller-1, room_controller-2, room_controller-3 (both variants) | Fixed: each join has its own cancellation token reachable from `end_call`, `shutdown` and a drop guard until `RoomState` is published (pre-spawn variant was suspected; new test) | [unpublished-room-join-cancellation](../../solutions/runtime-errors/unpublished-room-join-cancellation-2026-12-01.md) |
| protocol_transport-3 | Fixed (suspected; no test, allocator reuse cannot be forced): removal markers hold the removed `Connection` until the uplink applies them | [room-connection-tombstone-address-reuse](../../solutions/runtime-errors/room-connection-tombstone-address-reuse-2026-12-01.md) |
| protocol_transport-1, protocol_transport-2 | Fixed: `send_chat` returns `NoActiveCall` unless a live direct call with the receiver exists; the call controller drains stale chat when it starts | [chat-outside-active-call-parked](../../solutions/runtime-errors/chat-outside-active-call-parked-2026-12-01.md) |
| room_controller-4 | Fixed 2026-12-27: a session that leaves a room drops only that room's own trigger. The backoff step that hid the loss could be 30 seconds | [room-leg-drops-the-next-rooms-trigger](../../solutions/runtime-errors/room-leg-drops-the-next-rooms-trigger-2026-12-27.md) |
| room_controller-5 | Not a bug for the controller maps: every id compared there belongs to a live connection | [room_controller.md](room_controller.md) |
| video_transport-1 | Fixed as MEDIA-01 | [write-up](../../solutions/runtime-errors/stopping-a-share-held-up-the-call-2026-12-26.md) |
| video_transport-2 … -4 | Accepted after a second assessment | [video_transport.md](video_transport.md) |

System tests in `system-tests/tests/test_scenarios.py` cover the same
behaviour end to end. `telepathy-cli` can stall chosen frontend callbacks and
audio-device calls, and dispatch `join_room` without waiting, so each scenario
forces the race window. All of these scenarios fail on `master`.

## How to run the reproductions

```sh
cd rust
# every race-hunt test (regression tests; green once the fixes landed)
cargo nextest run -p telepathy_core --test core_integration_test --features integration-testing \
  -E 'test(race_)'
# one scope
cargo nextest run -p telepathy_core --test core_integration_test --features integration-testing \
  -E 'test(race_<scope>)'
```

The repo nextest profile (`rust/.config/nextest.toml`) sets `retries = 4`; a test
must fail on all five attempts to be reported FAILED, which is the determinism
evidence for each confirmed finding on `master` @ 82e8612. With the fixes in
place every `race_*` test passes and stays as a regression test.

## Test files

| Scope | Tests | Findings |
|---|---|---|
| manager_dials — session manager loop, direct/room dial scheduler, in-flight dial + availability tracking | `runtime/manager_teardown.rs` | [manager_dials.md](manager_dials.md) |
| session_collision — session initialization, collision resolution, candidate registry, teardown | `session/collision_races.rs` | [session_collision.md](session_collision.md) |
| call_negotiation — glare, accept prompt transfers, slot acquire/release, call controller | `call/negotiation_races.rs` | [call_negotiation.md](call_negotiation.md) |
| room_controller — room handshake/admission, controller teardown, rejoin races | `room/join_races.rs` | [room_controller.md](room_controller.md) |
| state_lifecycle — CallSlot, identity switch, manager lifecycle, SessionState Drop, Notify pairs | `runtime/manager_states.rs` | [state_lifecycle.md](state_lifecycle.md) |
| video_transport — video control envelope, offers, media task teardown | none: the path is unreachable on Linux, see the doc | [video_transport.md](video_transport.md) |
| protocol_transport — chat channel, framing/decoding, room audio registry | `chat.rs` | [protocol_transport.md](protocol_transport.md) |

## Consolidated findings

Fourteen bugs are confirmed by sixteen deterministic failing tests (one finding,
state_lifecycle-1, has three public surfaces); nine more candidates are recorded
as *suspected* in the scope docs (mechanism verified by reading, interleaving not
forceable through the public API in the time box). Several findings
share one root cause; they are grouped below so a fix agent can fix the cause
once and flip every test in the group.

### A. Manager-iteration cancellation is not re-validated, and teardown waits on the frontend

| ID | Where | What happens | Reproducing test |
|---|---|---|---|
| manager_dials-1 | `core.rs` `open_session` | `Connecting` callback is awaited *before* the dial registers on `cancel_outbound_connections`; `notify_waiters()` stores no permit, so a dial parked in that callback misses teardown, connects, and installs a session on the torn-down iteration. `restart_manager()`/`shutdown()` then block forever on `handle.await` | `race_manager_dials_parked_connecting_dial_survives_manager_teardown` |
| manager_dials-2 | `core.rs` `accept_incoming_session` | cancellation is only raced during the QUIC handshake; an accept parked in `get_contact` resumes after `reset_sessions` drained the map and installs a ghost session the teardown then waits on forever | `race_manager_dials_parked_incoming_accept_survives_manager_teardown` |
| session_collision-1 | same, via `restart_manager` (three clients) | the ghost session is published after a *live* peer session was torn down by the same drain | `race_session_collision_incoming_accept_publishes_ghost_session_after_iteration_cancel` |
| session_collision-2 | same, via `stop_session` (contact deleted) | a live session is published for the contact the user just deleted; the removal's runtime revision is never applied | `race_session_collision_stop_session_lets_parked_incoming_session_survive` |
| state_lifecycle-1 | `core.rs` `session_manager` teardown | `manager_state(Stopped).await` runs inline before `notify_waiters()`, `reset_sessions()` and the handle joins; a frontend that stops servicing callbacks pins `shutdown()` and `restart_manager()` | `race_state_lifecycle_shutdown_does_not_wait_for_stalled_stopped_callback`, `race_state_lifecycle_restart_manager_is_not_pinned_by_stalled_stopped_callback` |

Fix direction: give direct dials and accepts the per-iteration `CancellationToken`
room dials already carry and re-validate it (plus `is_current_direct_attempt`)
after every await that precedes `initialize_session`; deliver `Stopped`/`Failed`
the way `Active` is delivered (selected against cancellation).

### B. The call's terminal state is lost or misattributed

| ID | Where | What happens | Reproducing test |
|---|---|---|---|
| call_negotiation-1 | `internal.rs` `end_call`, `negotiate_outgoing_call` | `SessionState::end_call` is a `Notify`; a hang-up that lands after the controller exited but before the slot is released (double hang-up) stores a permit that silently ends the *next* call on that session — no `Connected`, no `CallEnded` | `race_call_negotiation_end_call_during_remote_hangup_teardown_ends_next_call_silently` |
| call_negotiation-2 | `core.rs` `negotiate_incoming_call` | the accept-prompt `select!` never polls `end_call`, so hanging up on a ringing offer does nothing, then the stored permit kills the call the user accepts | `race_call_negotiation_end_call_during_accept_prompt_ends_accepted_call_silently` |
| state_lifecycle-2 | `core.rs` `call_controller` → `call_handshake` | a call ended by `reset_sessions` (`stop_session`, `set_identity`) takes the user-hang-up `Silent` path: slot released and audio stopped, but the frontend never gets `CallEnded` and stays on the call screen | `race_state_lifecycle_stop_session_during_active_call_emits_no_call_ended` |

Fix direction: drain the `end_call` permit when a call starts (or replace the
`Notify` with a per-call token checked against the slot generation); poll
`end_call` in the accept prompt; emit `CallEnded` when a call is torn down by
something other than the local user.

### C. Call-slot ownership leaks

| ID | Where | What happens | Reproducing test |
|---|---|---|---|
| call_negotiation-3 | `core.rs` `negotiate_incoming_call` (`accept_result?`) | an `Err(JoinError)` from the platform accept task returns with `PendingIncoming` still held and nothing parked; every later call on that peer fails with `CallAlreadyActive` | `race_call_negotiation_crashed_accept_prompt_leaks_pending_incoming_slot` |
| room_controller-2 | `internal.rs` `join_room_with_operation` | a dropped (aborted/timed-out) `join_room` future orphans its controller inside `setup_input`; the slot stays `RoomCall` with no room and an immediate retry gets `CallAlreadyActive` | `race_room_controller_dropped_pre_spawn_join_leaks_room_call_slot` |

Fix direction: release or park the pending slot on every exit of the accept path
(`Drop` on `PendingDirectCallSlot`); cancel the controller from a `Drop` guard in
`join_room_with_operation` unless ownership was handed off.

### D. `end_call` and `shutdown` cannot reach a room join before `RoomState` is published

| ID | Where | What happens | Reproducing test |
|---|---|---|---|
| room_controller-1 | `internal.rs` `end_call` + `join_room_with_operation` | slot is `RoomCall` but `room_state` is `None`, so the hang-up logs `end_call failed to end anything` and returns; the join then completes and puts the user in the room they left | `race_room_controller_end_call_during_pre_publication_join_is_dropped` |
| room_controller-3 | `internal.rs` `shutdown` vs `join_room_with_operation` | the manager teardown takes `room_state` (still `None`) and finishes, then shutdown awaits the room controller, which is never signalled: it publishes a room after shutdown began and runs until the user hangs up, so `shutdown()` never returns and the input device stays open | `race_room_controller_shutdown_never_returns_while_join_controller_is_in_setup` |

Fix direction: carry a per-join cancellation token in the pending admission,
have `end_call` cancel it when the snapshot matches, and select on it and on
`stop_manager` at every pre-publication await of the join and of the controller.

### E. Chat is not gated on an active call

| ID | Where | What happens | Reproducing test |
|---|---|---|---|
| protocol_transport-1 | `internal.rs` `send_chat` | awaits the bounded (8) per-session `message_channel` that only `call_controller` drains; with a connected session and no call the ninth `send_chat` blocks forever | `race_protocol_transport_send_chat_blocks_forever_without_active_call` |
| protocol_transport-2 | same | chat accepted outside a call is flushed to the peer by the next call's controller and appears inside an unrelated later call | `race_protocol_transport_stale_chat_is_flushed_on_the_next_call` |

Fix direction: reject or drop chat when the peer has no active call; drain
`message_channel` when a call controller starts.

### Suspected (documented, not deterministically reproducible today)

| ID | Where | Mechanism | Why no test |
|---|---|---|---|
| protocol_transport-3, room_controller-5 | `connections.rs` `RoomConnectionRegistry`, room controller id maps | `Connection::stable_id()` is the heap address of the connection state; removed ids are never pruned, so a reconnect allocated at a recycled address is treated as removed (no audio / Join aborted) | allocator address reuse cannot be forced through the API |
| room_controller-3 (pre-spawn variant) | `internal.rs` `shutdown` vs `join_room` inside `setup_call` | shutdown returns while the join is still in `setup_call`; the join then spawns a controller after shutdown returned and publishes a room no manager will ever reconcile | not forced within the time box (the post-spawn variant is confirmed above) |
| room_controller-4 | `core.rs` `discard_stale_room_start_call` | the `start_call` drain is not generation-scoped; a rejoin trigger can be eaten by the previous generation's handshake | masked by the 1 s reconcile tick |
| call_negotiation-4 | `core.rs` `OutgoingSlotDecision::StaleSession` | a stale `start_call` permit makes the replaced session emit a spurious `CallEnded("already active")` | window is synchronous |
| manager_dials (unnumbered) | `core.rs` teardown `handle.await?` | a `JoinError` skips the remaining joins and `endpoint.close()` | not shown to be user-visible |
| video_transport-1 | `core/video_call.rs` `VideoCommand::Stop` | the worker join is awaited inside the single controller task; Goodbye/chat/`end_call` starve until ffmpeg exits | see below |
| video_transport-2 | `core.rs` `call`, `core/video_call.rs` `session_video` | nothing orders `video_lifecycle(Terminal)` before `call_state(CallEnded)` | see below |
| video_transport-3 | `core.rs` `call_controller`, `video/transport.rs` | owner-mismatch guard drops an accepted `RecvStream`; quinn's `Drop` sends `STOP_SENDING(0)` which equals `VIDEO_STREAM_CLOSED`, so the sender misreads a local drop as a clean close | see below |
| video_transport-4 | `video/transport.rs` `run_receiver` | waits on cancellation with no deadline of its own; bounded only because `stop_all` always follows | see below |

The video transport could not be exercised at all: `RecordingConfig::capture_input`
only implements Windows capture devices, so on Linux `request_video_source` is
always `Unavailable` and no offer is ever sent. That is a platform gap in its own
right; [video_transport.md](video_transport.md) has the harness recipe to unlock
the path.

### Unified run

Final run of the committed tree on `master` @ 82e8612 plus this
branch's tests, default nextest profile (`retries = 4`, five attempts per
test), from `rust/`:

    Summary [  58.823s] 16 tests run: 0 passed, 16 failed, 125 skipped

Every test failed on all five attempts with its own assertion; there were no
nextest slow-timeouts. Further determinism evidence: the manager_dials tests
failed 10/10 attempts each, room_controller-2 and room_controller-1 20/20 each
(the second run with every CPU saturated), and room_controller-3 10/10.

| Group | Test | Attempts failed | Finding | Assertion (abridged) |
|---|---|---|---|---|
| A | `race_manager_dials_parked_connecting_dial_survives_manager_teardown` | 5/5 (2.363 s) | manager_dials-1 | manager_dials-1: stale task installed a session for dbe632b87c415cc41184a25f26673bc4b2e24c8e5b1d6588db73c54790c5a899 after the manager teardown dra... |
| A | `race_manager_dials_parked_incoming_accept_survives_manager_teardown` | 5/5 (2.693 s) | manager_dials-2 | manager_dials-2: stale task installed a session for a16c46d0b06c78081ef8551e76512e60f0aaa0a5d43adf10c359393805778fdd after the manager teardown dra... |
| A | `race_session_collision_incoming_accept_publishes_ghost_session_after_iteration_cancel` | 5/5 (10.852 s) | session_collision-1 | restart_manager must complete once the parked accept resumes; the accept task may not publish a session on a cancelled manager iteration (ghost ses... |
| A | `race_session_collision_stop_session_lets_parked_incoming_session_survive` | 5/5 (11.120 s) | session_collision-2 | stop_session's runtime revision must be applied once the parked accept resumes; the accept task may not publish a session on a cancelled manager it... |
| A | `race_state_lifecycle_shutdown_does_not_wait_for_stalled_stopped_callback` | 5/5 (3.450 s) | state_lifecycle-1 | shutdown waited on the stalled ManagerState::Stopped callback instead of completing teardown: reset_sessions, room teardown, handle joins and endpo... |
| A | `race_state_lifecycle_restart_manager_is_not_pinned_by_stalled_stopped_callback` | 5/5 (3.538 s) | state_lifecycle-1 | restart_manager pinned behind the stalled ManagerState::Stopped callback: the superseded manager iteration cannot finish teardown, so the new runti... |
| A | `race_state_lifecycle_shutdown_interrupting_setup_parks_on_stopped_callback` | 5/5 (3.074 s) | state_lifecycle-1 | shutdown interrupting a gated setup parked on the Stopped callback: the 'setup_endpoint -> Ok(None)' path emits 'Stopped' inline before returning '... |
| B | `race_call_negotiation_end_call_during_remote_hangup_teardown_ends_next_call_silently` | 5/5 (11.548 s) | call_negotiation-1 | timed out waiting for alice must reach Connected on the call after the double hang-up (a stale end_call permit from the previous call must not end... |
| B | `race_call_negotiation_end_call_during_accept_prompt_ends_accepted_call_silently` | 5/5 (11.360 s) | call_negotiation-2 | timed out waiting for bob must reach Connected after accepting (the end_call he pressed while it rang must not silently end the accepted call); sta... |
| B | `race_state_lifecycle_stop_session_during_active_call_emits_no_call_ended` | 5/5 (4.726 s) | state_lifecycle-2 | active call torn down by stop_session emitted no CallEnded: the frontend stays in the call screen while the slot is Idle and audio is stopped |
| C | `race_call_negotiation_crashed_accept_prompt_leaks_pending_incoming_slot` | 5/5 (1.797 s) | call_negotiation-3 | assertion 'left == right' failed: a crashed accept prompt must not leave the PendingIncoming slot owned by nobody |
| C | `race_room_controller_dropped_pre_spawn_join_leaks_room_call_slot` | 5/5 (1.118 s) | room_controller-2 | assertion 'left == right' failed: a dropped pre-spawn join_room must release the RoomCall slot: orphan_parked_in_input_open=true slot=CallSlotSnaps... |
| D | `race_room_controller_end_call_during_pre_publication_join_is_dropped` | 5/5 (0.475 s) | room_controller-1 | end_call during the pre-publication join window must cancel the in-flight join: room_generation=Some(1) slot=CallSlotSnapshot { state: RoomCall, di... |
| D | `race_room_controller_shutdown_never_returns_while_join_controller_is_in_setup` | 5/5 (8.572 s) | room_controller-3 | BUG room_controller-3: shutdown() never returned while a room controller was parked in setup_input; join outcome: Ok: the join completed; room gene... |
| E | `race_protocol_transport_send_chat_blocks_forever_without_active_call` | 5/5 (5.990 s) | protocol_transport-1 | BUG protocol_transport-1: send_chat blocked forever with a connected session and no active call; the bounded session chat channel (capacity 8) is f... |
| E | `race_protocol_transport_stale_chat_is_flushed_on_the_next_call` | 5/5 (2.274 s) | protocol_transport-2 | BUG protocol_transport-2: B received ["typed-before-any-call"] during a call that started after the message was sent; chat queued outside a call mu... |

## Method

- Each scope was read against a checklist: state read → await → act without
  re-validation (TOCTOU), lost `Notify` wakeups, stale generation/attempt tokens,
  cancellation-unsafe `select!` arms, `Drop` racing a concurrent release, guards
  held across awaits, read→write upgrades on `RwLock`, uncancelled spawned tasks,
  `biased;` arm ordering, peer-keyed maps outliving the peer's session, and
  acquire/release ordering on error paths.
- Candidates were turned into tests only when the interleaving could be forced
  deterministically with the harness gates/probes in
  `tests/core_integration_test/common.rs` (parked callbacks, contact-lookup parks,
  accept probes, bounded negative polls). Sleep is never used as a positive
  synchronization.
- Previously fixed bugs (`docs/solutions/runtime-errors/*`) were treated as
  background, not re-reported.
