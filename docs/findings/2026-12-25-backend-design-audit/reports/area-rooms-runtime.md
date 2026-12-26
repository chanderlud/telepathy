# ROOM and Runtime: design audit

Source: `/home/coder/workspaces/telepathy-worktrees/backend-design-audit` at `614213e1`. All 15 files under `rust/telepathy-core/src/internal/room/` and `rust/telepathy-core/src/internal/runtime/` were read line by line (coverage table at the end). Callers outside the area were opened where a claim depended on them and are cited by path.

## How the subsystem works now

### Owners of mutable state

| State | Owner | Lock / type | Who mutates | Who reads |
| --- | --- | --- | --- | --- |
| Call slot (`Idle`…`IdentitySwitch`, owner snapshot) | `CallSlot` (call/slot.rs) | `StdMutex` + `Notify` | rooms take `RoomCall` in `begin_join`, release in `finish`/`PendingRoomJoin::drop`; identity switch takes `IdentitySwitch` | `end_call`, `restart`, every controller |
| Pending room join: `owner`, `cancel`, `admission: Option<Admission>` | `RoomRegistry.pending` (registry.rs:22) | `StdMutex<Option<UnpublishedJoin>>` | `begin_join`, `revoke_admission`, `cancel_unpublished`, `publish` (takes it) | `pending_for`, `cancel_if_match`, `end_call`, `Drop for PendingRoomJoin` |
| Admission: `members`, `identity`, `completion` token | inside the pending entry (registry.rs:35) | moved with the entry | `begin_join` installs, `revoke_admission`/`publish` drop it (its `Drop` cancels `completion`) | `pending_for`, `await_handshake` |
| Published room: `peers`, `sender`, `cancel`, `end_call`, `early_state`, `identity` | `RoomRegistry.active` (registry.rs:23) | `tokio::sync::RwLock<Option<RoomState>>` | `publish` replaces, `reset_active`/`clear_generation` take | every registry query, each one filtering `!state.cancel.is_cancelled()` |
| Room generation counter | `RoomRegistry.next_generation` | `AtomicU64` | `begin_join` | span fields, `RoomIdentity` |
| Reconcile trigger | `RoomRegistry.reconcile` | `Notify` | 7 `request_reconcile()` sites | the manager loop |
| Join handoff flags `controller_spawned`, `published` | `PendingRoomJoin` on `join()`'s stack (registry.rs:346) | none | `join()` | `Drop for PendingRoomJoin` |
| Previous generation between publish and ack | `RoomPublication` on `join()`'s stack | none | `publish` | `stop_previous` |
| Controller teardown signals | `RoomController` (mod.rs:26): `end_sessions`, `operation`, `end_call`, plus `stop_io` created in `run` | two tokens + `Notify` | `join()`, registry, manager drain, cleanup | `drive` (6 paired checks), `teardown_pending` |
| Per-peer legs of a room | `drive()` locals (controller.rs:140-141): `connections: HashMap<usize, RoomConnection>`, `peer_connections: HashMap<PublicKey, usize>` | owned by the controller task | Join/Leave/completion arms | Join/Leave arms, goodbye broadcast |
| Admission to a room per session | `SessionState.room_admission` (session/mod.rs:284) | `AtomicU64` | `room_handshake` | `reconcile_room_dials` (`is_admitted_to_room`) |
| Desired runtime: identity, contacts, revision, revision token, readiness, per-peer intent | `RuntimeIntent.desired_runtime` (intent.rs:36) | `StdMutex<DesiredRuntime>` | `set_identity`, `retire_contact`, `update_contact`, `record_start`, `mark_runtime_applied`, `advance` | every public operation, the manager loop |
| Second identity copy | `RuntimeIntent.identity` (intent.rs:30) | `tokio::sync::RwLock<Option<SecretKey>>` | `set_identity`, `session_manager` | `peer_id()` |
| Start latch, stop signal | `manager_started: AtomicBool`, `stop_manager: CancellationToken` | atomics | `ManagerHandle::start`, `shutdown` | every readiness check |
| Readiness wakeup | `runtime_applied: Notify` | `Notify` with `enable()` before the check | `advance`, `mark_runtime_applied`, `mark_runtime_setup_failed` | `wait_for_runtime_applied` |
| Session-start gate | `identity_session_gate: Arc<Mutex<()>>` | tokio mutex | held by `record_start`, `start_session`'s submit loop and the whole life of a `PreparedIdentitySwitch` | the same three |
| Iteration bookkeeping | `Iteration` (iteration.rs:62): `direct_dials: HashSet`, `in_flight_attempts: HashMap`, `redials: HashMap`, `room_dials: RoomDialScheduler`, `workers: FuturesUnordered` | owned by the manager task | `serve`, `dial`, `reconcile_room_dials`, `drain` | the same |
| Room dial schedule | `RoomDialScheduler.dials` (8 fields per peer) and `rearms` (room_dials.rs:19) | owned by the manager task | `reconcile`, `take_ready`, `complete`, `rearm`, `cancel_all` | the same |
| Live directory for public operations | `CurrentDirectory(StdMutex<Option<DirectoryHandle>>)` | std mutex | `Iteration::new` installs, `drain` withdraws | facade operations |

### Tasks spawned and who joins them

| Task | Spawned by | Joined by | Bounded? |
| --- | --- | --- | --- |
| `Manager::run` (supervisor, survives retries) | `ManagerHandle::start` (manager/mod.rs:55) | `ManagerHandle::join` keeps the handle until it completed (mod.rs:83) | no, shutdown waits |
| Directory task | `Iteration::new` (iteration.rs:102) | `drain` after `directory.close()` | no |
| Incoming accepts, direct dials, room dials | `serve` into `workers` (iteration.rs:195, 275, 336) | `drain` drains `FuturesUnordered` | no |
| Room controller | `join()` via `register_controller` (join.rs:229) | `RoomJoins::join_controllers` (join.rs:70), handle removed only after it completed | no |
| Room input, statistics, one output per peer | `drive` (controller.rs:206, 220, 379) | `cleanup_room_controller` via `join_room_task_bounded` | 5 s per task, sequential |

Every task in this area is joined by something. The joins use four different hand-written patterns (mutex slot + await + clear, mutex vector + while-let, `FuturesUnordered`, per-handle timeout with classification). The detached `spawn_task` calls elsewhere in the crate (connection monitor at bootstrap.rs:343, control writer, prompt and held-call reapers, statistics forwarder, overlay, screenshare probe) were not audited for a joiner.

### Channels

- `join()` ↔ controller: mpsc `Receiver<RoomMessage>` (capacity 32), `ready: oneshot<bool>`, `publication: oneshot<()>`, `completion: oneshot<()>` (join.rs:112-135).
- Session ↔ room handshake ↔ controller: `RoomMessage::Join { admission_sender: oneshot, terminal_sender: unbounded }`, `RoomMessage::Leave`.
- Inside `drive`: `stream_error` unbounded, `output_completion` unbounded, `input_done` oneshot.
- Public starts: `DialQueue = mpsc<(PublicKey, u64)>` capacity 8, its `Sender` identity doubles as the iteration id (`same_channel`).
- Manager loop: `workers` join results, `starts.recv()`, `rooms.reconcile_requested()`, 1 s `interval`.

### Teardown paths

- **Room, user hang-up**: `end_call` → `rooms.end_call(owner)` → cancels the pending join's token, or `notify_one()` on the published room's `end_call` → `drive` breaks → `cleanup_room_controller` cancels `end_sessions`, `stop_io`, joins workers, `finish` (clear then release slot) → `CallEnded` only when the outcome says so.
- **Room, shutdown**: `stop_manager.cancel()` → `cancel_unpublished()` → manager drain → `reset_active()` (cancel + notify) → `join_controllers()` → flush.
- **Room, replaced by a rejoin**: `publish` returns the previous `RoomState` in `RoomPublication`, the join waits for the publication ack, then `stop_previous()` (cancel + notify).
- **Join abandoned before publication**: `PendingRoomJoin::drop` cancels the join token, clears the pending entry and releases the slot if no controller was spawned. After the spawn, one of 7 branches in `join()` calls `abort_room_generation` (cancel + notify + await completion).
- **Manager iteration**: `Iteration::run` funnels every exit through `drain`: cancel scope, cancel room dials, revoke admission, emit `Stopped`, directory drain, session teardown, `reset_active`, join workers, close directory, withdraw, close endpoint.
- **Manager supervisor**: `Manager::run` loops on failure with `manager_retry_delay_ms` backoff, interrupted by `stop_manager` or a revision change, then flushes events.

---

### ROOM-01: A room generation is split across two registry entries, a join guard, a publication guard and an admission object, so "is this room live" has three answers

- Kind: bug class, over-engineering
- Evidence:
  - registry.rs:20-26 `RoomRegistry { slot, pending: Mutex<Option<UnpublishedJoin>>, active: RwLock<Option<RoomState>>, next_generation, reconcile }`.
  - registry.rs:28-46 `UnpublishedJoin { owner, cancel, admission: Option<Admission> }` and `Admission` with a `Drop` that cancels `completion` "Both publication and revocation wake handshakes".
  - registry.rs:238, 275, 284, 300, 309: five separate queries each re-derive liveness as `active.is_some() && !state.cancel.is_cancelled()`.
  - registry.rs:280-281 `incoming_for`: "Publication takes these locks in the same order. No gap between looking up the live generation and checking pending admission."
  - registry.rs:380-383 `publish` acquires the write lock inside a `select!` against cancellation because the tokio lock can wait.
  - registry.rs:385-390 `publish` then re-validates `cancel`, pending owner and slot owner under the second lock.
  - registry.rs:346-354, 408-427 `PendingRoomJoin` carries `controller_spawned` and `published` flags that `Drop` interprets.
  - join.rs:114-116 a third token (`cancel`, later `RoomState.cancel` and the controller's `end_sessions`) and an `end_call` `Notify` are created per join, while the controller also watches the registry's `join_cancel` as `operation` (mod.rs:32-34, controller.rs:590-594 `teardown_pending` checks all three).
  - controller.rs:615 cancels `end_sessions` as the first cleanup step, controller.rs:637-640 clears `active` only after every worker joined, so for up to 5 s per worker the room is present in `active` with a cancelled token.
- Cost today: the 2026-12-01 race hunt (room_controller-1/2/3, `unpublished-room-join-cancellation-2026-12-01.md`) fixed "shutdown sweeps the pending join and finds nothing" by adding a second storage slot (`UnpublishedJoin.cancel`) beside the admission, and documented the registry mutex as the thing that makes the two sides see each other. The 2026-12-19 fix (`cancelled-shutdown-detached-room-controllers`) and the 2026-12-18 runtime-2 fix each added another field or branch to the same handoff. Every reader must remember the `!cancel.is_cancelled()` filter, and `early_state()` (registry.rs:185) already forgot it (see ROOM-04). Thirteen call sites `.await` a registry query only because `active` is a tokio lock.
- Proposal: one generation, one struct, one lock.

```rust
pub(crate) struct RoomRegistry {
    slot: CallSlot,
    room: Mutex<Option<Room>>,          // std::sync::Mutex, like `pending` today
    next_generation: AtomicU64,
    reconcile: Notify,                  // every phase change calls notify_waiters()
}

struct Room {
    identity: RoomIdentity,
    owner: CallSlotSnapshot,
    members: HashSet<PublicKey>,
    /// Ends the generation: end_call, shutdown, a replacement, or the controller's teardown.
    lifetime: CancellationToken,
    phase: Phase,
}

enum Phase {
    /// The caller owns the slot. `admit` is false after a manager restart revoked admission.
    Preparing { controller_spawned: bool, admit: bool },
    /// Handshakes and the dial scheduler may use it.
    Live { sender: Sender<RoomMessage>, end_call: Arc<Notify> },
    /// The controller is tearing down. Refused like an absent room until `finish` takes it.
    Retiring,
}
```

  - Every query becomes a sync function on `&Mutex<Option<Room>>` matching on `phase`. `admits`, `contains`, `active_for`, `incoming_for`, `handshake_for_peer`, `is_current_dial`, `dial_targets`, `current_generation` collapse into one `fn live(&self) -> Option<Guard<Room>>` plus small filters.
  - `publish(owner, sender, end_call)` does `mem::replace` under the one lock and returns the previous `Room` for `stop_previous`. No `select!`, no second lock, no owner re-validation beyond `phase == Preparing && owner == self.owner`.
  - `revoke_admission` sets `admit = false` instead of taking the `Admission`. The join token is therefore never removed by a revocation, which is the invariant the Dec-1 fix bought with a second slot.
  - `await_handshake` loops: lock, match `Live && member && identity == expected` → return, `Preparing && admit && member && identity == expected` → wait, otherwise `None`. Wait on `changed.notified()` with `enable()` before the check (the pattern `wait_for_runtime_applied` already uses). `Admission`, its `Drop`, `completion`, `pending_for`, `pending_identity` go away.
  - `PendingRoomJoin<'a> { registry: &'a RoomRegistry, owner }` with `Drop → registry.abandon(owner)`: `Preparing { controller_spawned: false }` → take and release the slot, `controller_spawned: true` → cancel `lifetime`, `Live`/`Retiring` → nothing.
  - `cleanup_room_controller` calls `rooms.retire(generation)` (set `Retiring`, cancel `lifetime`, notify `end_call`) before its first await. Readers check `phase`, the token is only a signal. If the minimal version is preferred, keep `lifetime.is_cancelled()` as the retiring predicate and drop the `Retiring` variant; the single lock alone removes the ordering and cancel-safety hazards.
  - Make `lifetime` a child of `stop_manager` (ROOM-02) so `shutdown` does not need `cancel_unpublished` and `reset_active` to reach rooms.
- Invariants to keep:
  - "Observers that see `RoomCall` must find the exact admission and cancellation handle in the same turn" (registry.rs:101-102): one lock covers slot snapshot and room lookup; `begin_join` already locks before taking the slot.
  - "Only authorized members can wait for the exact pending hash" (test at registry.rs:471): `members` and `identity` live on the one `Room`.
  - "A manager restart can revoke admission without ending the caller's join" (registry.rs:31): `admit` flag, token untouched.
  - "Stale-generation handshakes cannot reach a replacement's channel" (`same_members_rejoin_rejects_old_handshake_leave_and_cleanup`): identity equality on the one struct.
  - Retiring rooms refuse new legs while `finish` still finds the generation: `Retiring` is refused like `None`, `finish` takes by generation.
- Bug classes closed: two-lock ordering between pending and active; tokio-lock acquisition racing cancellation; readers forgetting the cancelled filter; admission revocation removing the cancellation handle.
- Size: registry.rs production 440 → about 365 lines (−60 to −80). Thirteen `.await` removals at callers (internal.rs:201, 331; bootstrap.rs:76; connect.rs:67, 137; room_handshake.rs:87; iteration.rs:284, 362; idle.rs:126, 171, 373, 398, 419; audio.rs:302 goes with ROOM-04). `await_handshake` and `reconcile_requested` stay async. Tests: the six registry tests keep their assertions and lose their `.await`s.
- Risk: medium. No wire or storage change. `pub(crate)` only. The compiler rejects any guard held across an `.await`, so the lock-type change is mechanically checkable.
- Verification: registry.rs tests (6), `room/join_races.rs` (4 race tests), `room/lifecycle.rs`, system tests `test_room_end_call_during_join_setup_leaves_room`, `test_room_shutdown_during_join_setup_exits`, `test_room_cancelled_join_releases_slot_for_retry`. Gap: no test drives `revoke_admission` then `publish` through the real manager drain and a join at once (the registry unit test at :524 covers the registry alone).
- Confidence: high that the two-lock and flag structure can collapse (no guard is held across an await anywhere in registry.rs today). Medium on the `Phase` enum shape; a prototype would settle it in an hour.

### ROOM-02: Teardown signals are a forest of independent tokens, and every owner re-checks each root by hand

- Kind: bug class, redundancy
- Evidence:
  - Roots: `RuntimeIntent.stop_manager` (intent.rs:32), `DesiredRuntime.snapshot.cancellation` recreated by `advance` with `CancellationToken::new()` (intent.rs:206, 252), `join()`'s `cancel` (join.rs:114), `RoomDialState.cancel` (room_dials.rs:34), `drive`'s `stop_io` (controller.rs:98). Children: `PeerIntent.token` and `Iteration.scope` hang off the revision token only, `join_cancel` hangs off the caller's operation only.
  - Paired checks: iteration.rs:149, 155, 233 (`scope.is_cancelled() || stop_manager.is_cancelled()`), connect.rs:45-46, endpoint.rs:44-45, 51-52, 70-71 (three `select!`s each selecting both roots), intent.rs:393-394, 517.
  - 18 `stop_manager` checks and 20 iteration-scope checks across `internal/` (rg count, tests excluded).
  - `open_room_session` (connect.rs:121-131) selects on three tokens for one worker.
  - The room controller watches `end_sessions`, `operation` and `end_call` (controller.rs:125-127), checks the first two together at lines 128, 158-159, 187-188, 230, 243-246, 282-283, 317-326.
  - mod.rs:78-84 `abort_room_task` aborts only under `cfg(all(feature = "native", not(feature = "flutter")))`. The default feature set is `flutter` (Cargo.toml `default = ["flutter"]`), so the production app and the default `cargo test` never abort, while the `PeerLocal` doc (mod.rs:43-46) states "the task itself is aborted before this verdict is returned". The gate is a cargo feature where the capability is a target property: `flutter_rust_bridge::JoinHandle` is `tokio::task::JoinHandle` off wasm (rust_async/io.rs:6) and a oneshot receiver on wasm.
- Cost today: two recorded findings are exactly "a worker did not watch the right root": `manager-iteration-scope-for-dials-and-accepts-2026-12-01` (dials kept publishing after drain) and `manager-stopped-callback-pins-teardown-2026-12-01`'s sibling in `room_controller-3` (the controller did not watch `stop_manager`). Each fix added one more `select!` arm. The feature-gated abort shows the same pattern in the task abstraction: three `spawn_task` backends behind one alias, differences papered over with cfg.
- Proposal:
  - Root the tree at `stop_manager`: `snapshot.cancellation = stop_manager.child_token()` in `RuntimeIntent::new` and in `advance`. `Iteration.scope`, `PeerIntent.token` and every dial's `peer_scope` then cascade from shutdown. Workers select on the one token that names their scope: `scope` for a dial or accept, `peer_scope` additionally where a single contact's removal matters.
  - Root each room generation at `stop_manager` too (via `RoomJoins.stopped`, already a clone). The caller's `operation` token matters only before publication, where `join()` bridges it (today's `PendingRoomJoin::drop` plus one `select!` on `operation.cancelled()` before `register_controller`). After publication the app never cancels that token: `state_controller.dart:418-431` keeps it only until the start future settles, and `joinRoom()` settles at publication. The controller drops its `operation` field; `teardown_pending` checks `lifetime` and `end_call`.
  - `RoomDialState.cancel` becomes a child of the room's `lifetime`; the scheduler keeps cancelling it for per-dial replacement, and `drain`'s `cancel_all` becomes redundant with `scope`.
  - Replace `abort_room_task` with `#[cfg(not(target_family = "wasm"))] handle.abort()` and a `#[cfg(target_family = "wasm")]` no-op whose comment says the web handle cannot abort. Better, give `runtime::JoinHandle` an `abort()` that is a no-op on wasm so callers stop writing cfg.
- Invariants to keep:
  - "A token, unlike `notify_waiters()`, is still observed by a dial that was inside its Connecting callback when the teardown started" (connect.rs:224-225): still a token, with more ancestors.
  - "A manager restart can revoke admission without ending the caller's join" (registry.rs:31): revocation touches `admit`, not the token (ROOM-01).
  - Error precedence after shutdown: `record_start` (intent.rs:390-396) and `start_session`'s last `select!` (manager/mod.rs:162-168) are `biased` with the revision token before `stop_manager`. Once the revision token cascades from `stop_manager`, both fire on shutdown and the biased order reports `RuntimeSuperseded`. Put the `stop_manager` arm first in both, as `wait_for_runtime_applied` already does at intent.rs:506.
  - `restart_manager` is refused while a room holds the slot (manager/mod.rs:100), so a revision change never has to end a live room; `reset_active` stays for the shutdown path and becomes a backstop.
  - Caller cancellation before publication is a successful no-op (CONCEPTS, `room-join-cancelled-during-readiness`): unchanged, the bridge is before the spawn.
- Bug classes closed: a worker missing one root; shutdown reaching rooms only through two separate sweeps; feature-vs-target cfg divergence.
- Size: −15 to −25 lines (paired checks and select arms), +3 (`child_token` calls), −1 field and ~8 checks in the controller.
- Risk: low for the token parents (children observe parent cancellation; nothing today depends on a child outliving `stop_manager`, which every worker already checks). Low for the controller field removal given the Dart contract above. Medium only if some caller cancels its operation after publication on purpose; I found none (Flutter clears it, CLI uses a fresh token, tests use `join_room`).
- Verification: `join_races.rs` (4), `race_manager_dials_parked_connecting_dial_survives_manager_teardown`, `a_session_whose_scope_was_cancelled_is_not_published`, `contact_removal_*` (C10, C11), CLI `sigint_*` stress. Gap: no test cancels the caller's operation after publication and asserts what happens, so that semantic change would be untested either way.
- Confidence: high on the pairing and the cfg fix. Medium on removing `operation` from the controller; the Dart reading that justifies it should be confirmed by the Flutter owner.

### ROOM-03: The controller has one teardown sequence for a peer leg, copied four times, and a join↔controller handshake of four channels to move device ownership

- Kind: over-engineering
- Evidence:
  - controller.rs:418-431, 451-464, 488-501, 543-566: four copies of "`remove` from map → `connection_sender.remove` → `cancel.cancel()` → `connection.close(..)` → `join_room_task_bounded(&mut handle, "room_output", <event>)` → match `Terminal { *terminal_error = Some(error); outcome = generic_terminal(); break }`".
  - controller.rs:281-285 and 308-327 `break` out of the outer `loop` from inside a `select!` inside the `Join` arm's `match`. The pre-admission `is_current` check and the `setup_output` wait each carry their own pair of cancellation arms.
  - controller.rs:36-42 `RoomConnection { connection, _output, handle, cancel, terminal_sender }` has no methods; every field is reached into at each copy.
  - controller.rs:140-141 two maps keyed by connection id and by peer that must agree; the Join arm restores `peer_connections` by hand at 407-411 when admission fails.
  - controller.rs:665-702 `PendingRoomJoinGuard` exists only to run `abort_pending_room_joins` on drop, with `Deref`/`DerefMut` so the loop can keep using `receiver.recv()`.
  - join.rs:133-135 three oneshots plus the mpsc; join.rs:166, 172, 183, 188, 197, 205, 207: seven post-spawn exit branches, five of them through `abort_room_generation`.
  - mod.rs:62-76 `join_room_io_tasks_bounded` awaits each handle in turn with a 5 s bound each, so `cleanup_room_controller` (controller.rs:620-635) can spend 5 s × (1 input + N outputs) + 5 s before `finish` releases the slot. `end_call` gives up waiting after `END_CALL_SLOT_RELEASE_TIMEOUT` (internal.rs:367-370).
- Cost today: the four copies already differ in subtle ways (the admission-failure copy restores the peer map, the replacement copy logs, the completion copy classifies the result), which is how the next copy will differ in an unintended way. The sequential per-task bound makes total teardown unbounded in the number of peers exactly when peers are stuck, the case the bound exists for. `drive` is 469 lines in one function; its Join arm alone is 197.
- Proposal:
  - `struct Legs<O> { by_id: HashMap<usize, RoomConnection<O>>, by_peer: HashMap<PublicKey, usize> }` with `insert(peer, connection) -> Option<old id>`, `admission_failed(id) -> RoomConnection`, `remove(id)`, `remove_peer_if(peer, id)`, `ids()` for the goodbye broadcast. The Join arm's manual restoration becomes `admission_failed`.
  - `async fn retire(connection: RoomConnection<O>, from: &SharedConnections, reason: &'static str) -> Result<(), Error>` doing the five steps once and returning `Err` only for `Terminal`. The four copies become `if let Err(error) = Legs::retire(..).await { *terminal_error = Some(error); outcome = RoomControllerOutcome::generic_terminal(); break; }`.
  - Split `drive` at its phase boundaries: `open_input` (157-199), `spawn_workers` (201-227), `serve` (239-581). Each early `Silent` return before `serve` then needs no `PendingRoomJoinGuard` because no `Join` can have arrived before the sender is published; the guard shrinks to a 10-line type without `Deref`.
  - One deadline for all I/O tasks in cleanup: push every handle into a `FuturesUnordered`, `timeout(ROOM_TASK_JOIN_TIMEOUT, drain all)`, classify what finished. Total teardown bound becomes 5 s + 5 s (statistics) regardless of leg count. The per-task verdicts stay (`PeerLocal` on timeout, `Terminal` on panic), so `room-task-outcome-bounded-timeouts-2026-07-28` keeps its meaning.
  - Leave the four-channel handshake alone in this step. Its shape is forced by the invariant below; ROOM-02 removes one of its inputs.
- Invariants to keep:
  - "The owning connection is already removed by the caller and the task itself is aborted before this verdict is returned" (mod.rs:43-46): `retire` removes before it joins. The abort half is false in the Flutter build today (ROOM-02).
  - "Terminal observation is delivered from the outer controller task after cleanup has released room_state and the slot" (controller.rs:171-173): unchanged, `retire` only records.
  - "Resource-owning tasks registered before each cancellable wait" (controller.rs:44): handles stay in `RoomWorkers` until cleanup joins them.
  - "A dropped join future must not orphan an input device" (`room_controller-2`): the controller must be a task before `setup_input` runs, which is why the handshake exists. Keep it.
- Bug classes closed: copy divergence in leg retirement; total teardown time growing with stuck legs; a `break` aimed at the wrong loop in a future edit.
- Size: −50 to −70 lines in controller.rs (four copies → one method, guard without Deref). No line change from the split. Concurrent join in cleanup: ±0.
- Risk: low. Behavior-preserving except the total-bound change, which only shortens teardown.
- Verification: `room/lifecycle.rs`, `media/device_failures.rs` (5 room tests), `media/audio_streams.rs`, `frontend/parked_callbacks.rs` (room teardown under a stalled frontend), `race_room_controller_shutdown_never_returns_while_join_controller_is_in_setup`. Gap: no test has two stuck output tasks at once, so the sequential bound is not what any test measures today.
- Confidence: high.

### ROOM-04: The room's `EarlyCallState` is produced by a device query, stored in the registry, and read only on paths that cannot run while a room is live

- Kind: redundancy
- Evidence:
  - registry.rs:185-191 `early_state()` returns `active.as_ref().early_state` without the cancelled filter. Its one read is media/audio.rs:302 in `setup_direct_call`, reached from `DirectCalls::setup` (call/controller/mod.rs:96-102) and the audio test (internal.rs:545).
  - Both readers require the call slot to be free of the room: a direct negotiation runs only with a pending direct slot (`IncomingSlotDecision`, `CallStart`), the audio test takes it with `try_acquire_with_snapshot(AudioTest)` from `Idle` (internal.rs:516).
  - `active.is_some()` implies the slot is `RoomCall`: `publish` requires `slot.snapshot() == owner` whose state is `RoomCall` (registry.rs:385-390), `finish` clears `active` before `release_if_match` (registry.rs:208-212), `reset_active` takes before cancelling, and no other path releases a `RoomCall` slot (rg over `release(`/`release_if_match(`/`end(` in `internal/`).
  - The value is produced by join.rs:118-123 `setup_call(SecretKey::generate().public(), Some(room_owner))` with the comment "the same early call state is used throughout the room, the real peer ids are set later". The controller does not use it: `setup_input` takes hard-coded codec options (controller.rs:162) and `setup_output` takes the peer's sample rate from the wire (controller.rs:311).
  - On wasm `setup_call` is load-bearing for a different reason: it opens the microphone for the owner (audio.rs:220-223, `take_web_input` in `setup_input` at audio.rs:152-157).
- Cost today: a device query on every room join (native) whose result is discarded, the `yield_now()` + re-check that exists because that query blocks (join.rs:124-131 and `room-join-cancelled-during-readiness`), `EarlyCallState` plumbing through `publish`, `RoomState`, `setup_direct_call`'s `rooms` parameter, `DirectCalls::setup`'s `rooms` parameter and two negotiation call sites (negotiation/incoming.rs:460, outgoing.rs:375), and `run_audio_test`'s `rooms` parameter (internal.rs:537-545).
- Proposal: delete `RoomRegistry::early_state`, `RoomState.early_state`, the `early_state` parameter of `publish`, the `rooms` parameters of `AudioDevices::setup_direct_call`, `DirectCalls::setup` and `run_audio_test`, and the `Arc::clone(&self.rooms)` in `audio_test`. Replace `setup_call(..)` in `join()` with a `devices.open_room_input(room_owner).await?` that is `ensure_web_input(Some(owner))` on wasm and `Ok(())` elsewhere. The join then has no blocking query, so the `yield_now()` and its comment go too.
- Invariants to keep: "`setup_call` opens the input for every call kind, so it is present here; a call that reaches this without it ends with an input error" (audio.rs:152-154): the wasm branch of the new function opens it before the controller's `setup_input`.
- Bug classes closed: none. Removes a read that silently disagrees with the other five queries about what "live" means.
- Size: −40 to −45 lines across registry.rs (fn, field, test fixture), join.rs, audio.rs, call/controller/mod.rs, negotiation ×2, internal.rs. +6 for `open_room_input`.
- Risk: low. `pub(crate)` only.
- Verification: `join_races.rs` (the dropped-join test depends on where the join first yields, so re-run it), `media/*` room tests, and a wasm build (`cargo check --target wasm32-unknown-unknown --features flutter`) plus the browser system test `system-tests/browser` that covers an incoming call's microphone. Gap: the wasm room-join path has no Rust test; the browser suite is the check.
- Confidence: high on reachability. The one thing that would falsify it is a path that releases a `RoomCall` slot while `active` is still `Some`; I found none.

### ROOM-05: Direct-dial bookkeeping is three parallel maps and fifty lines of branching with no test that runs without an endpoint

- Kind: testability, redundancy
- Evidence:
  - iteration.rs:77-83 `direct_dials: HashSet<PublicKey>`, `in_flight_attempts: HashMap<PublicKey, u64>`, `redials: HashMap<PublicKey, u64>` with the comment on `redials` explaining it is launched "once that worker exits". `redials.keys() ⊆ direct_dials` and `in_flight_attempts.keys() == direct_dials` by construction (insert at 255-261, remove together at 178-181).
  - iteration.rs:219-268 `dial()`: five outcomes (stale attempt, self, existing session, room dial in flight, scope cancelled, direct dial in flight → coalesced or deferred, contact removed, launch), each with its own `complete_direct_attempt` call at 251 or 266.
  - No `#[cfg(test)]` in iteration.rs. The deferred-redial path is covered only by `contact_removal_with_a_dial_in_flight_then_re_add_connects` (C10) with real endpoints.
  - Contrast room_dials.rs: the scheduler takes `desired`, `admitted_sessions`, `active_sessions` and `now` as arguments and has ten unit tests on an injected clock, including the one that found runtime-3.
- Cost today: the room half of the loop is unit-tested and was audited on a synthetic clock; the direct half is only reachable through the integration harness.
- Proposal: `struct DirectDials { dials: HashMap<PublicKey, Running { attempt: u64, redial: Option<u64> }> }` with `fn launch(&mut self, peer, submitted: Option<u64>, now_current: impl Fn(PublicKey, u64) -> bool, has_session: bool, room_in_flight: bool, desired: bool) -> Decision` returning `Launch { attempt, fresh: bool } | Complete(id) | Defer | Ignore(&'static str)`, and `fn exited(&mut self, peer) -> Option<redial>`. `Iteration::dial` becomes the `Decision` match (spawn or complete). `take_ready`'s `&HashSet<PublicKey>` becomes `impl Fn(PublicKey) -> bool` or the book's `contains`.
- Invariants to keep: "Preload supplies no ID. A queued request already owns an attempt" (iteration.rs:217-218); "a start queued for a room peer does not spawn a redundant direct dial" (`room-dial-reconciliation`); "the iteration defers that start and launches it when the old worker exits" (`contact-removal-replaced-the-runtime`). All three become unit-testable on the book alone.
- Bug classes closed: none known. Makes the next one in this book a unit test rather than a C-style integration reproduction.
- Size: production ±0 (three maps → one struct, the match moves). Adds ~80 lines of unit tests.
- Risk: low.
- Verification: new unit tests mirroring C10/C11 interleavings with a scripted `Decision`. Existing: C10, C11, `race_audit_runtime_*`.
- Confidence: high that it is mechanically extractable; the `dial()` body has no dependency on the endpoint except through the decisions named above.

### ROOM-06: `RuntimeIntent` keeps a second copy of the identity and a numeric peer revision that token identity already encodes

- Kind: redundancy
- Evidence:
  - intent.rs:30 `identity: RwLock<Option<SecretKey>>` and intent.rs:59 `snapshot.identity`, written together by `set_identity` (594-597). `session_manager` writes the `RwLock` again from the snapshot after the endpoint is up (manager/mod.rs:270). `peer_id()` (586-592) reads the `RwLock` and falls back to `SecretKey::generate().public()`, a value that differs on every call.
  - All three `peer_id()` callers run inside an iteration (bootstrap.rs:75, negotiation/mod.rs:93, call/controller/mod.rs:367), so the `RwLock` copy is the snapshot's copy whenever it is read, except during the drain of a replaced revision where `admit` refuses anyway.
  - intent.rs:119, 122-127, 163-173, 341-372, 401-409, 538-540: `last_peer_revision`, `PeerIntent.revision`, `PeerScope.revision` and the two comparisons exist to tell "the entry this start recorded" from "the entry that exists now". `CancellationToken` already implements `PartialEq` by identity (tokio-util 0.7.20 cancellation_token.rs:125) and the crate already relies on identity for channels (`same_channel`, intent.rs:191).
- Cost today: one async lock where a sync field read suffices, a random fallback in a glare decision, and a counter that must be kept in lockstep with the token it names.
- Proposal: delete the `RwLock`; `peer_id()` reads `desired()?.identity` (still `async` if callers prefer, but it takes no lock of its own). Replace `revision: u64` with the token: `RecordedStart.peer_token: CancellationToken`, `submit_if_current(.., peer_token: &CancellationToken, ..)` checks `runtime.peers.get(&peer).is_some_and(|intent| &intent.token == peer_token)`, `release_peer_scope` filters on `self.token == intent.token`. `DirectoryHandle::submit_start`'s `peer_revision: u64` becomes the token. The `holders` count stays (see rejected ideas).
- Invariants to keep: "an entry created after a removal or eviction never repeats a revision a start recorded earlier" (intent.rs:117-118): a new entry is a new token. "a stale release must not drop a newer entry" (test at intent.rs:983): token identity, not counter equality.
- Bug classes closed: a counter and a token that name the same thing drifting apart.
- Size: −20 to −25 lines in intent.rs, −2 in directory/mod.rs, signature churn in two tests.
- Risk: low. `pub(crate)` only.
- Verification: intent.rs tests (`retiring_a_contact_supersedes_only_its_own_recorded_start`, `peer_entries_outlive_only_their_holders_and_desired_contacts`, `removing_a_contact_while_its_start_waits_on_a_switch_supersedes_the_start`).
- Confidence: high on the token identity. Medium on the `RwLock` removal only because `peer_id()`'s random fallback may be masking a test path that never calls `set_identity`; if so that test should set one.

### ROOM-07: The two-phase prepared identity switch is what forces the session gate, and the Dart side does not get the rollback it was designed for

- Kind: API shape
- Evidence:
  - intent.rs:41 `identity_session_gate`, held by `record_start` (390-396) around contact registration, re-acquired by `start_session`'s hand-written two-resource loop (manager/mod.rs:132-150: reserve queue capacity, `try_lock` the gate, drop the permit, await the gate, `try_reserve` again), and held for the whole life of a `PreparedIdentitySwitch` (intent.rs:609, `_session_gate: OwnedMutexGuard`).
  - `record_start` captures revision, peer revision, supersession token and ready queue before the gate and re-validates after it (intent.rs:380-412) purely because the gate can be held across an FFI boundary for as long as Dart takes to persist.
  - manager/tests.rs (181 lines) tests only the gate-versus-queue interplay. intent.rs tests `readiness_rejects_stale_revisions_and_queues_from_same_revision_retries` (703-798) and `removing_a_contact_while_its_start_waits_on_a_switch_supersedes_the_start` (892-940) exercise the same gate.
  - flutter.rs:38-49 `#[frb(opaque)] PreparedIdentitySwitch { prepared: Option<..> }` with a `commit(&mut self)` that tolerates a second call; lib/core/rust/flutter.dart:41-43 the opaque interface; mock_backend.dart:324 and profiles_controller_test.dart:607 the test doubles.
  - profiles_controller.dart:481-495: persistence failure disposes the token (the case the design doc names). A `commit()` failure after `_setStringOption` and `_activeProfile = id` has no rollback, so when `require_manager_started` refuses (facade-2, `race_audit_cli_restart_manager_before_first_start`), Dart shows and persists profile B while the core keeps running profile A.
  - `prepared-identity-switch-runtime-readiness.md` states the intent: "Capability ownership matches lifecycle ownership... A persistence failure disposes the token before commit, releasing its owned lease without replacing the desired Rust runtime."
- Cost today: about 175 production lines (gate, `record_start`'s pre/post validation, `PreparedSwitchLease`, `PreparedIdentitySwitch`, the submit loop) and about 350 test lines exist to keep session starts and uncommitted switches apart, and the one failure the design did not cover is the one the Dart side cannot undo.
- Proposal: one call.

```rust
// TelepathyHandle
pub async fn switch_identity(&self, key: [u8; 32], contacts: Vec<Contact>) -> Result<()> {
    let identity = SecretKey::from_bytes(&key);
    validate_identity_switch_contacts(&contacts)?;
    self.runtime.require_manager_started()?;
    // Refuse while any call, room or audio test owns the slot, before touching the desired runtime.
    let lease = PreparedSwitchLease::acquire(&self.call_slot)?;
    let revision = self.runtime.replace_desired_runtime_infallible(identity, contacts);
    let applied = self.runtime.await_runtime_applied(Some(revision), None).await;
    drop(lease);
    applied.map(drop)
}
```

  Dart `_switchActiveProfile` becomes: persist, set `_activeProfile`, `await telepathy.switchIdentity(..)`, and on `DartError` restore the previous persisted id and `_activeProfile` (the pattern `_setActiveProfile` at profiles_controller.dart:499-516 already uses for its own persistence failure). `set_identity` (today's startup path, which already replaces the runtime without a lease) and `switch_identity` differ only by the slot check and the readiness wait, so the latter is the former plus two lines. The gate, `record_start`, `RecordedStart`, the submit loop, `PreparedIdentitySwitch` (Rust and Dart), `manager_started` on `RuntimeIntent` (the latch can return to `ManagerHandle`, which `switch_identity` can see) all go. `start_session` becomes `await_runtime_applied(None)?` then one `directory.submit_start(..)` that records the contact and the attempt in the same turn.
- Invariants to keep and what changes:
  - "Commit refuses an unstarted manager before replacing the desired identity and contacts" (facade C17): the check runs before `replace_desired_runtime_infallible`.
  - "No session start may register a contact under the old identity once a switch is prepared": a start that races the single call registers under the old identity and is superseded at its directory turn by `submit_if_current` (revision mismatch), which the existing unit test already pins. It never reaches the replacement because `replace_desired_runtime_infallible` replaces the whole contact map.
  - "A caller must not report success until a replacement runtime is active": the call awaits its own revision.
  - What changes: today an incoming call is refused with `Busy` from `prepare` until `commit` finishes, because the lease is held across Dart persistence. With one call the lease is held for the Rust call only, so a call that arrives while Dart is persisting proceeds and the switch is refused with `ManagerRestartDuringCall`; Dart then reverts its persisted choice. This trades "a profile switch blocks calls for the persistence window" for "a call can veto a profile switch", which is the behaviour the UI already has for an active call.
- Bug classes closed: Dart and the core disagreeing on the active identity after a refused commit; every start-path interleaving with a prepared switch (the gate was the only thing standing between them).
- Size: Rust −120 to −160 production (intent.rs ~95, manager/mod.rs ~40, flutter.rs ~15), −200 to −280 tests that exercise the gate itself (manager/tests.rs, parts of intent.rs tests, C17/C18 stay in `runtime/readiness.rs`), +10 for `switch_identity`. Dart −40 to −60 (opaque type usage, mock, test double), +8 for the revert branch. FRB regeneration required.
- Risk: medium-high. FRB API change (`prepareIdentitySwitch` and `PreparedIdentitySwitch.commit` removed, `switchIdentity` added), a documented design decision reversed, and the UI team must agree that a call may veto a switch.
- Verification: `runtime/identity_switch.rs` (supersession, setup failure, shutdown during a switch) keep their assertions with `switch_identity` in place of prepare/commit. `runtime/readiness.rs` C17/C18 stay. New Dart test: a switch refused after persistence restores the previous profile. Gap: no test today covers commit-failure-after-persistence, which is the bug this closes.
- Confidence: high on the line count and the Dart asymmetry (both read directly). Medium on acceptance: this is a product decision as much as a design one.

---

## Considered and rejected

- **Replace `RoomJoins.controllers: Mutex<Vec<JoinHandle>>` with `tokio_util::task::TaskTracker`.** `TaskTracker::wait` does not cover a task spawned after `close()`, which is exactly the late-spawn window the Dec-19 fix seals with the registry mutex. `JoinSet` is worse: dropping it aborts, so a dropped `shutdown()` future would abort live controllers.
- **Drop the 1 Hz reconcile timer and rely on `request_reconcile`.** The timer is the safety net for a missed trigger (seven call sites today). Removing it saves one RwLock read per second and risks a member never dialed. Keep.
- **Merge `RoomDialScheduler.rearms` into `dials`.** `rearm` runs for sessions before `reconcile` creates dial entries, so a merged entry would need provisional creation and `reconcile`'s insert would have to tolerate it. Two maps with one key set is cheaper than that coupling.
- **Replace `PeerIntent.holders` with `Arc`/`Weak`.** The entry for a non-contact peer must be removed from the map when its last scope drops, and a `Weak` entry still needs a lock-taking drop to be removed. Same mechanism, more types. The count is the right size for the job.
- **Make `join_room` return the controller's setup error.** The controller already reports that end with `CallEnded` because it released the slot (CONCEPTS, Hang-Up: "reported once, by whoever released the slot"). Returning `Err` too would double-report, and the CLI's `JoinRoomResult.ok` is consistent with that rule even if it reads oddly.
- **`watch` channel instead of `runtime_applied: Notify` + `Readiness`.** Saves the `enable()` dance (~10 lines) but `ReadyRuntime` must be cloned out of the borrow and the per-revision wait still needs a loop. Not worth the churn on its own.
- **Remove `RoomControllerOutcome::Silent` vs `Notify`.** Two variants, one consumer, clear meaning. Fine as is.
- **Fold `end_call: Arc<Notify>` into the room's lifetime token.** The audio helpers watch `end_call` for a graceful stop (audio.rs:325-330, 432) and `cancel` for an abrupt one, and `reset_active`/`stop_previous` fire both on purpose. Unifying them changes device teardown semantics that the media area owns; not audited here.

## Cross-subsystem observations

- Three retry policies for one kind of failure (reaching a peer): direct dial retries four times with no delay (connect.rs:196-222), room dial backs off 100 ms → 30 s with a cap of 10 (room_dials.rs:11-17), manager setup backs off 500 ms → 30 s without a cap (retry.rs). Only the last two share `exponential_backoff_ms`.
- A third in-flight dial registry lives in the directory (`DirectoryHandle.dials: InFlightDials`, continuity.rs:232) and only `open_session` registers in it (connect.rs:181); room dials do not. The manager loop's `direct_dials` set exists because the directory view is a turn away.
- `SessionState` carries three generation-stamped atomics for three `Notify` permits (`room_admission`, `reconcile_room_generation`, `start_call_generation`) and the "drain at branch exit" idiom (`timeout(Duration::ZERO, notified())`, room_handshake.rs:150). Each was added by a separate finding (room-dial-reconciliation, start-permit-carries-its-slot-generation). They are the session-side copy of what ROOM-01 proposes for the registry: one state field read under one lock instead of a permit plus a stamp.
- `CallSlot` is 1,907 lines with eight states. Rooms use two things from it: `try_acquire_with_snapshot(RoomCall)` and `release_if_match`. Every other state is a refusal.
- Detached `spawn_task` calls outside this area (connection monitor bootstrap.rs:343, control writer tasks, prompt and held-call reapers, statistics forwarder, overlay, screenshare probe) have no joiner that I could find from the spawn sites. Whether each is bounded by a token or an `Arc` drop is for the session and directory audits.
- `PeerScope::drop` takes the `desired_runtime` mutex on every accept of a stranger (intent.rs:147-151). With ROOM-06 it would still take it; only the `holders` count makes that necessary.

## Good designs worth copying elsewhere

- `RoomDialScheduler` (room_dials.rs): pure state, every input including the clock injected, ten unit tests, one of which found runtime-3 on a synthetic hour-long session. ROOM-05 proposes copying it for direct dials.
- `Iteration::run` (iteration.rs:120-133): every exit, including a failed preload or readiness update, goes through `drain` with `result.and(cleanup)`. One teardown path, no early return with live work.
- `PendingRoomJoin` (registry.rs:344-427) and `PreparedSwitchLease` (intent.rs:551-574): ownership moves by consuming `self`, and `Drop` on the un-consumed value rolls back exactly what was taken. ROOM-01 keeps the pattern with fewer flags.
- `CallSlotSnapshot` generation-keyed release (`release_if_match`): the room registry's revocation-safe `cancel_if_match` is the same idea applied to a token.
- `exponential_backoff_ms` (retry.rs): a pure function with a table test, used by two callers. The direct dial loop should be the third.

## Coverage

| File | Lines | Fully read |
| --- | --- | --- |
| room/mod.rs | 109 | yes |
| room/join.rs | 284 | yes |
| room/controller.rs | 702 | yes |
| room/registry.rs | 729 | yes |
| runtime/mod.rs | 85 | yes |
| runtime/retry.rs | 37 | yes |
| runtime/intent.rs | 1010 | yes |
| runtime/room_dials.rs | 526 | yes |
| runtime/manager/mod.rs | 275 | yes |
| runtime/manager/iteration.rs | 384 | yes |
| runtime/manager/tests.rs | 181 | yes |
| runtime/endpoint.rs | 223 | yes |
| runtime/endpoint/tests.rs | 137 | yes |
| runtime/peer_crypto/mod.rs | 68 | yes |
| runtime/peer_crypto/tests.rs | 202 | yes |
| **Total** | **4,952** | |

Opened outside the area for caller tracing (not fully read): internal.rs (80-560), call/slot.rs (1-200, 575-700), call/controller/mod.rs (80-115), directory/mod.rs (1-60, 100-330, 380-400, 630-732), directory/state.rs (240-285), directory/continuity.rs (InFlightDials), session/mod.rs (255-320), session/connect.rs (40-260), session/idle.rs (100-200, 355-470), session/bootstrap.rs (55-100, 315-350, 415-445), session/room_handshake.rs (all), session/negotiation/incoming.rs (290-300, 372-381, 454-464), session/negotiation/outgoing.rs (369-379), media/audio.rs (88-340), frontend_events.rs (1-60), flutter.rs (30-175), lib/controllers/state_controller.dart (125-260, 405-436), lib/controllers/profiles_controller.dart (455-520), lib/widgets/contacts/room_widget.dart (125-215), telepathy-cli/src/runner.rs (365-385, 505-520), flutter_rust_bridge-2.13.0/src/rust_async/{io,web}.rs, tokio-util-0.7.20/src/sync/cancellation_token.rs (PartialEq impl). Docs read: CONCEPTS.md, 20 files under docs/solutions (room, runtime, manager, identity-switch, frontend-events, web-task), docs/findings/2026-12-18-network-race-audit/runtime.md, docs/findings/2026-12-01-core-race-hunt/room_controller.md.
