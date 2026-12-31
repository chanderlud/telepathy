---
title: "refactor: Decompose Telepathy Core into actors"
type: refactor
status: completed
date: 2026-12-12
---

# Decompose Telepathy Core into actors

The plan is completed. Its links name the files of that time, and many have moved since.

**Protect the existing race tests first.** Then extract the call slot and manager policies and move ownership one lifecycle at a time. Reuse the manager, peer and room tasks. Add one new serialization point per manager iteration for session publication and replacement. This directory is the only new long-lived task on the normal direct-call path.

A developer should be able to test changes to room dial backoff with a sequence of events and a clock, without starting audio, a relay or a Flutter runtime. A change to chat admission should stay in the direct call and its tests. Keep real two-peer and room coverage for the behavior at those boundaries.

The migration proceeds from tests and policy extraction to rooms, then runtime supervision. Move the session map into the directory only after those dependencies are narrow. Finish with peer negotiation, per-call commands and removal of the old shared state. The only downstream Rust consumer in scope is `telepathy-cli`.

## Stage 0 baseline

The table links to the original sources at `3617532` and counts test lines too. See the [domain glossary](../CONCEPTS.md) for the terminology.

| Source | Lines | Responsibilities to separate |
| --- | ---: | --- |
| [internal.rs](https://github.com/chanderlud/telepathy/blob/3617532a6ac1ff4e339f767c81c3db18a37c5bdf/rust/telepathy-core/src/internal.rs) | 1,267 | Both adapters use `TelepathyHandle<C,H>`. It also mutates the session map, acquires slots, publishes rooms, runs audio tests, gates chat and joins tasks. |
| [internal/core.rs](https://github.com/chanderlud/telepathy/blob/3617532a6ac1ff4e339f767c81c3db18a37c5bdf/rust/telepathy-core/src/internal/core.rs) | 6,453 | `TelepathyCore<C,H>` is cloned into workers. Manager setup and scheduling, collision resolution, negotiation, call and room controllers and their registries all live here. Tests start at line 5,671. |
| [internal/state.rs](https://github.com/chanderlud/telepathy/blob/3617532a6ac1ff4e339f767c81c3db18a37c5bdf/rust/telepathy-core/src/internal/state.rs) | 2,416 | A clone of `CoreState` shares runtime, call slot, devices, controls and volumes. `SessionState` combines task identity, signals, statistics, video registration and replacement history. |
| [internal/helpers.rs](https://github.com/chanderlud/telepathy/blob/3617532a6ac1ff4e339f767c81c3db18a37c5bdf/rust/telepathy-core/src/internal/helpers.rs) | 967 | More methods on the same core own endpoint setup, audio construction, stale status filtering, reset barriers and room cleanup. |

At the baseline, a dial or accept task runs through `initialize_session` into `session_outer` and can live for the whole session. A call borrows that session's control stream. A room controller outlives individual member handshakes. `stop_session`, manager reset and worker completion can each remove entries. Splitting the files alone would leave these writers competing.

Keep ManagerStates (since phase 1 of the fix plan, [FrontendEvents](../../rust/telepathy-core/src/internal/frontend_events.rs)), [CallVideo](../../rust/telepathy-core/src/internal/video/call/mod.rs), [VideoSessions](../../rust/telepathy-core/src/internal/video/mod.rs) and the [audio connections](../../rust/telepathy-core/src/internal/media/connections.rs) as existing boundaries. Preserve the Flutter contract, CLI protocol, observable callback ordering, `telepathy/session/2`, frame limits, media formats and platform behavior. No actor framework or feature work is required.

> **Revised 2026-12-18.** The [network race audit](../findings/2026-12-18-network-race-audit/README.md) found that several rules below were flawed. The [fix plan](2026-12-18-002-fix-network-race-audit-findings-plan.md) reverses them; each revised rule names the phase that implements it, and the code follows the earlier rule until that phase lands. The session protocol moves to `telepathy/session/3` (phase 4), and `ManagerStates` grows into one dispatcher for every frontend observation (phase 1). See [Revisions after the 2026-12-18 audit](#revisions-after-the-2026-12-18-audit).

## Module layout from stage 1 onward

Keep [`internal.rs`](../../rust/telepathy-core/src/internal.rs) as the outer `TelepathyHandle` facade. Keep [`internal/`](../../rust/telepathy-core/src/internal) at seven domain folders and three shared files. Each folder uses `mod.rs` as its entry point, including nested modules with children. A leaf can stay a single file. When it gains children, move it into the folder as `mod.rs` in the same change.

| Folder | Code that belongs here |
| --- | --- |
| [`call/`](../../rust/telepathy-core/src/internal/call) | Synchronous slot and leases, active direct controller, per-call commands and chat admission |
| [`directory/`](../../rust/telepathy-core/src/internal/directory) | Peer map, availability, status generations, replacement, collision policy and offer continuity |
| [`media/`](../../rust/telepathy-core/src/internal/media) | Audio controls and devices, stream connections, loopback, codecs and statistics |
| [`room/`](../../rust/telepathy-core/src/internal/room) | Registry, join setup, membership, controller and generation cleanup |
| [`runtime/`](../../rust/telepathy-core/src/internal/runtime) | Intent and readiness, endpoint and peer crypto, manager iterations, scheduling, task spawning and joins |
| [`session/`](../../rust/telepathy-core/src/internal/session) | Per-connection state, control stream framing, idle dispatch, negotiation and room handshake |
| [`video/`](../../rust/telepathy-core/src/internal/video) | Video sessions, per-call video coordinator, stream routing and platform adapters |

The shared files are `callbacks.rs` for frontend contracts and delivery, `error.rs` for errors and `messages.rs` for wire messages. Keep state, helpers and tests with their owner. Extend a cohesive module first. Split it when a separate decision or lifecycle can be understood and tested independently. Use 800 production lines as a review guide. Count tests separately.

Stages 1–5 kept a shared `TelepathyCore` and `CoreState` in `runtime/core/` while each owner took over. Stage 6 removed them. [`TelepathyHandle`](../../rust/telepathy-core/src/internal.rs) now builds each owner's dependencies and forwards to it. Add new behavior directly to its owner. Delete superseded implementations, forwarding methods and empty modules in the change that removes their last caller.

## Target ownership

An actor owns private state and serializes its transitions in a task. The facade constructs handles and forwards operations. The actors never receive the facade.

| Owner and lifetime | Commands or inputs | Sole responsibility and observable result |
| --- | --- | --- |
| `runtime/manager` per started handle | Desired revision, queued direct dial, endpoint accept, room change, worker completion, stop | Own endpoint iterations, retries, direct and room dial scheduling and worker joins. Publish readiness with the live directory handle and emit manager states. |
| `directory` per iteration | Begin or complete attempt, admit candidate, promote, reserve or activate direct, retire, stop peer, drain | Own the current peer map, availability, status generations, deferred replacement decisions and continuity across connections. Return scoped session handles, ownership decisions and cleanup work. |
| `session` per admitted connection | Transport input, start intent, room reconciliation, hang-up and cancellation | Own the framed control stream, keepalive, buffered message and negotiation phase. Run the direct controller or a room handshake in that same task and resume idle reads only when it returns. |
| `room` per join | Ready, publication acknowledgement, member join/leave, media error, end | Own membership, admitted connections, media tasks and terminal outcome for one room generation. Publish a cancellable membership view for negotiation and dial scheduling. |

Keep the following operations synchronous or local.

- **Runtime intent.** A small store owns the desired identity, contacts, revision and cancellation token. A prepared switch holds the origin store, session gate and exact slot lease through commit or abandonment. Setup and backoff must be interruptible even when the manager is not reading commands.
- **Call slot.** Preserve one synchronous `CallSlot` for pending incoming/outgoing, active direct, room, audio test and identity switch. An acquisition returns its exact owner in the same critical section. A matched public start owns no release right. Negotiation can inherit release responsibility under the rules below. Preserve generation through glare. Keep synchronous release for leases that have not been transferred.
- **Room registry.** A handle-scoped registry owns pending admission, the unpublished join's cancellation handle and the published generation. The caller owns setup until handoff. The controller owns live membership and cleanup. The manager can revoke admission without losing the ability to cancel the join.
- **Call and media.** A direct call is a phase of the peer actor. Give it a fresh command port and its own workers. Keep the audio test caller-owned with an exact end signal. Extract device setup, codec configuration, overlay and statistics into focused dependencies. Pass atomic controls and volume handles directly to audio. Keep samples, packets and video frames off the actor queues.

## Rules at the boundaries

### Admission and backpressure

Use the existing `spawn_task` and `JoinHandle` abstraction for Flutter and native, and retain platform clocks and audio setup. Use bounded Tokio mpsc for new work queues, typed oneshot results for decisions, and versioned observations for repeatable reads. Preserve the existing capacities of 8 for session starts, chat and video commands each, and 32 for room messages initially. Give the new directory a named finite capacity and test it at saturation. Deliver every frontend observation through the one ordered dispatcher described under shutdown rule 4; no task that owns a resource awaits the frontend. A frontend that falls far behind on chat is an error that ends the call cleanly with `FrontendUnresponsive` (revised 2026-12-18, landed with [phase 1](2026-12-18-002-fix-network-race-audit-findings-plan.md#phase-1-no-resource-owner-awaits-the-frontend)).

1. A prepared switch retains the session gate through commit and readiness or drop. For ordinary starts, take the gate to record the contact and capture its revision. Release it before waiting for readiness, queue space or a reply. Adding a contact does not bump the revision. Removing one retires only that contact: bump its peer revision and cancel its peer token, which ends its dial, accept and session workers, and check the peer revision in the same turns that check the runtime revision. Removal never replaces the runtime (revised 2026-12-18, landed with [phase 3](2026-12-18-002-fix-network-race-audit-findings-plan.md#phase-3-removing-a-contact-retires-only-that-contact)). Every readiness wait, including `restart_manager`, identity switch `commit` and `start_manager_and_wait`, refuses with `RuntimeNotReady` before changing anything when no manager was started, and keeps the 30-second bound ([phase 5](2026-12-18-002-fix-network-race-audit-findings-plan.md#phase-5-one-bounded-readiness-wait-at-the-facade)).
2. Bind each request to the live iteration, even across retries of the same revision. Recheck after waits. Reserve manager queue capacity before recording an attempt. Pass the permit into a directory turn that tries the gate without waiting, checks the revision and iteration again, coalesces or records the attempt and enqueues its ID synchronously. If the gate is busy, drop the permit, wait outside the actor and revalidate before resubmitting. Reject a changed revision with `RuntimeSuperseded`. Never retain capacity while waiting on a switch. A successful session start acknowledges submission. Connectivity arrives later by callback.
3. A call with no current session waits only while a direct attempt or its associated inbound candidates can still publish. Return a subscribed availability view in the same turn as the decision to wait. Recheck on change or closure, and race operation cancellation. Never hold the slot while waiting. Without a session or viable attempt, return `NoSessionForContact`.
4. In one directory turn, check current UUID, iteration and stop state, then synchronously acquire or match the slot. Use the same authority for incoming, outgoing and activation decisions. A public start acquires or matches the slot **and** notifies the current session in that same turn; there is no provisional reservation and nothing to undo afterwards. A start that observes cancellation, or whose requester is gone, before its turn changes nothing; after its turn the session owns the call and only `end_call` ends it. Any asynchronous setup (the web build's audio input) happens before the turn, and its result is installed inside the turn. The start permit carries the slot generation it was issued for, and the session discards a permit whose generation no longer owns the slot. Keep the existing re-drive of pending outgoing intent on replacement, which issues the same tagged permit (landed 2026-12-18 with [phase 2](2026-12-18-002-fix-network-race-audit-findings-plan.md#phase-2-start-a-call-in-one-directory-turn-with-a-generation-tagged-permit)).
5. No directory turn awaits a callback, task, channel send, lock or network operation. Return effects for workers to run. Keep waits for a predecessor, a candidate, a winning dial or a prompt outside the turn. Return results tagged with the identity that authorized the work. Never wait for the manager from the directory.

Cancellation and completion must make progress even with full mailboxes. Use independent cancellation tokens for stop and per-operation abandonment. For a worker that must report completion on drop, register a oneshot with the owner before starting the worker and poll completions alongside commands. Treat a closed result as abandonment. Do not rely on a best-effort send in Drop. Reject new work during drain, map closure to existing API outcomes and never retry an old request against a new iteration.

Keep API-specific failure semantics. A missing manager, readiness timeout or closed dial queue yields `RuntimeNotReady`. Revision waits distinguish `RuntimeSuperseded`, `RuntimeSetupFailed` and `RuntimeManagerStopped`. Preserve the existing successful no-op result when a start observes cancellation before handoff. Preserve `CallAlreadyActive` on contention. An expired call port yields `NoActiveCall` for chat, `NoSession` for video start and `NotFound` for video stop. Preserve transport errors separately.

### Who may end a pending direct call

Preserve the distinction between `try_acquire_or_match_with_snapshot`, `PendingDirectCallSlot` and `release_pending`. Matching the same generation does not establish that the same session is still responsible, nor a right to release.

| Caller | Release rule |
| --- | --- |
| Cancelled public start | Nothing. A start cancelled before its turn never acquired; after its turn the session owns the call and the user ends it with `end_call` (revised 2026-12-18, phase 2). |
| Incoming negotiation | The acquired or matched incoming generation can be released while current or absent. A match against pending outgoing leaves release to the outgoing side. |
| Outgoing negotiation | May release the exact acquired or matched pending generation only while current. |
| Replaced session | Never release its successor's pending generation. If the successor carries the pending outgoing intent, leave it to re-drive without a spurious terminal callback. |

Decide the current, absent or replaced relationship and release in the same directory turn. Test each case with a stale completion after the same peer reacquires the slot. After activation, the controller owns the captured active snapshot through I/O teardown. Release before exposing [terminal call state](../solutions/runtime-errors/terminal-call-state-before-slot-release-2026-08-05.md).

### Shutdown and failure

1. Public shutdown marks the handle stopped, cancels any unpublished join and wakes readiness waiters. A restart cancels only its old iteration. Seal registration of new tasks before taking their handles.
2. Cancel the iteration and room dials before draining. Withdraw its live directory handle. Emit `Stopped` before waiting for cleanup. In one directory turn, reject publication and reservation, terminalize attempts, detach and signal sessions, cancel parked prompts and candidates, and clear pending direct slots. Wake every predecessor waiting on candidate resolution explicitly. Do not rely on a later lease drop to signal completion. Leave active, room, test and switch leases to their owners.
3. Signal the published room and perform asynchronous teardown outside the directory. Keep a cleanup phase in the directory. Retain enough identity history to distinguish removed and replaced sessions. Continue serving retirement, transfer cancellation, relation queries and release requests until all dependent workers have finished their cleanup. Join the iteration workers even after an error, then close the directory and endpoint. A controller may outlive the iteration only after it has relinquished directory dependencies. An unexpected directory exit cancels the iteration and wakes callers. Create the next directory only after the prior iteration has joined its workers and closed.
4. On manager exit, flush callback **invocations**. Public shutdown also joins registered room controllers, then flushes again as its last step. Preserve cancellable `Starting` acknowledgement, ordered first polls, abandonable `Active` and non-blocking `Stopped`. Do not make shutdown wait for a frontend to answer any callback. Every frontend observation (manager, call and session states, chat, statistics as a latest value) goes through one ordered dispatcher that no teardown joins; the only awaited delivery is `session_status(Connecting)` before a dial, raced against the iteration scope. Frontend queries such as `get_contact` race the iteration scope. Track observer tasks separately from resource-owning tasks (revised 2026-12-18, landed with phase 1; the earlier rule covered manager states only).

## Delivery sequence

Each numbered stage is a checkpoint. Use the lettered steps as separate review units. Forward to the existing owner until the replacement is ready. Keep each change independently revertible and the tests runnable at every step. No parallel writers, shadow maps, runtime toggles or test-only production entry points.

**At each checkpoint** review the diff against the [module layout](#module-layout-from-stage-1-onward). Identify the owner of each new module and the code it replaces. Avoid same-named sibling files and folders, new top-level entries and catch-all modules such as `core`, `state`, `helpers` or `utils`. Keep the layout and live test links current as the temporary core shrinks.

### 0. Establish the baseline and move the tests off shared state

See the [baseline and test migration checklist](2026-12-12-core-actors-stage-0.md) for results and the remaining dependencies by stage.

Run the suites below on the base revision. Capture existing failures, callback sequences, startup and teardown timing, room convergence and module sizes. Inventory multiline accesses to `inner`, aliases and construction of internal types in [core integration tests](../../rust/telepathy-core/tests/core_integration_test). Keep a checklist of the exact interleaving and assertion each affected test protects.

| Existing dependency | Replacement and required evidence |
| --- | --- |
| Direct identity writes and `manager_active.notified()` in `common.rs` | Use `set_identity` and `start_manager_and_wait` for ready fixtures. Keep separate tests for asynchronous startup and revision-specific readiness. |
| Map locks deliberately held in `call_lifecycle`, `room_lifecycle` and `session_lifecycle` | Use existing contact, session status, accept and device gates when they stop the same transition. For cancellation between validation and reservation, drive the real directory decision and reply in a colocated test. Prove a cancelled retry leaves the original offer live. |
| Inserted or removed sessions in `race_call_negotiation` and `session_lifecycle` | Force real competing connections for end-to-end coverage. Exercise precise UUID orderings on the production transition code in crate-local tests. Remove `SessionState::new_for_test` once unused. |
| Slot, room generation and raw sender inspection | Assert call and room events, successful immediate reuse, absence of stale effects and real queue pressure. Test exact generations on the owner itself. |

**Exit** — Record the replacement test for each old assertion. Keep the original test active until its replacement exists, including when a later stage introduces the necessary owner. Never leave a test waiting on a lock the product no longer takes. Use [observable progress](../solutions/conventions/race-free-test-synchronization-probes-2026-07-28.md) and controlled deadlines.

**Rust API scope** — Remove public mutable fields as soon as their in-tree uses have migrated. Keep actor internals private or `pub(crate)`. No compatibility mirror, deprecation period or external release gate is needed.

**CLI migration** — [runner.rs](../../rust/telepathy-cli/src/runner.rs) uses `NativeTelepathy`, [callbacks.rs](../../rust/telepathy-cli/src/callbacks.rs) uses `NativeCallbacks`, and both use shared types. They already avoid the inner map. Update them in the same change as any native API break. If keeping the old wrapper would expose actor state or force an outer lock across waits, rewrite the runner to own cloneable command handles and a callback/event adapter. Keep [the JSON protocol](../CLI.md) as the system-test contract. Verify ordered commands and request IDs, startup acknowledgement before Active, detached room results, cancellation by dropping the join future, callback stall controls and shutdown.

### 1. Extract policies and a room registry without changing tasks

**1a.** Move `CallSlot`, snapshots, acquisition decisions and matching release tests into `call/slot`. Update in-tree imports. Extract the pure `RoomDialScheduler`, retry curve and collision tie-breaker into their owning modules with existing tests. Pass timestamps into policy transitions. Keep this change mechanical.

**1b.** Separate runtime intent/readiness and prepared leases from audio controls and peer volumes. Move endpoint setup to `runtime`, audio construction and statistics to `media`. Retain shared volume synchronization, live device preferences, the global audio sequence and platform-specific behavior. Replace broad state arguments incrementally.

**1c.** Put all pending and active room access behind a per-handle `RoomRegistry`. Keep active storage behind its current lock initially. In one synchronous operation acquire the room slot and install the exact authorized members, hash, completion and cancellation handle. No mailbox or yield between these steps. Preserve the distinction between revoking pending admission and cancelling an unpublished join. When revocation wakes a waiting handshake it must recheck active membership. Teardown must still be able to find the unpublished join.

**Exit** — Slot, scheduler and admission policies can be tested without a host or endpoint. Verify stale release, simultaneous match, prepared-switch drop, retry exhaustion, rearming and the unpublished join surviving admission removal. No actor or channel behavior has changed.

**Stage 1 checkpoint.** The seven folders are in place. Session state and control I/O live in [`session/`](../../rust/telepathy-core/src/internal/session/mod.rs). The old helper methods now live with directory transitions, room cleanup, callback delivery and runtime shutdown. The [slot](../../rust/telepathy-core/src/internal/call/slot.rs), [scheduler](../../rust/telepathy-core/src/internal/runtime/room_dials.rs), [retry curve](../../rust/telepathy-core/src/internal/runtime/retry.rs) and [collision rule](../../rust/telepathy-core/src/internal/directory/collision.rs) have colocated tests. [Runtime intent](../../rust/telepathy-core/src/internal/runtime/intent.rs) retains the prepared switch's session gate and lease. [Audio controls](../../rust/telepathy-core/src/internal/media/controls.rs) share live gains across streams.

The [room registry](../../rust/telepathy-core/src/internal/room/registry.rs) owns pending and published state. Manager teardown revokes admission and wakes handshakes. The unpublished join remains reachable for hang-up and shutdown.

### 2. Isolate the room actor behind the registry

**2a.** Keep `join_room_with_operation` on the facade and move caller-side setup and the tracked controller task into `room/`. The calling future keeps the unpublished drop guard. Before spawn, cancellation releases the exact slot. After spawn, cancellation signals that controller and it owns cleanup. Explicit abort awaits that generation's completion. Drop signals synchronously. Keep the ready → publish → acknowledge barrier for early stream errors. Disarm the guard only on publication.

**2b.** Move `room_controller` and member handling out of the shared core into `room/`, alongside the existing registry and `cleanup_room_controller`. Use narrow operations to notify current sessions and wake manager reconciliation. The manager reads a published snapshot without a room mailbox round trip and owns scheduling. A room never waits for a manager command to finish. Match local generation as well as member hash on rejoin, preserve goodbye grace, and keep connection tombstones and bounded per-peer task outcomes. Clear only the matching room, request reconciliation, then release its slot. Complete cleanup before reporting a terminal callback.

**Exit** — Cover drop on both sides of spawn, hang-up during a device query, shutdown waiting to register a controller, rejected restart while the room slot is held, iteration cancellation during setup, stream error before publication, immediate rejoin, reconciliation while a join awaits a dial and a late leave from an older generation. Run `room_lifecycle`, `race_room_controller`, `device_failures` and the room system scenarios. See [unpublished room cancellation](../solutions/runtime-errors/unpublished-room-join-cancellation-2026-12-01.md).

**Stage 2 checkpoint.** The facade waits for readiness and delegates to [room setup](../../rust/telepathy-core/src/internal/room/join.rs). The caller holds the drop guard through publication. The tracked [room controller](../../rust/telepathy-core/src/internal/room/controller.rs) owns membership, media workers and cleanup. It uses [audio devices](../../rust/telepathy-core/src/internal/media/audio.rs) and [two session operations](../../rust/telepathy-core/src/internal/directory/mod.rs) to signal members and check the joining session UUID. The manager still schedules dials from the published snapshot.

The [registry tests](../../rust/telepathy-core/src/internal/room/registry.rs) cover a delayed handshake, leave and cleanup after the same members rejoin. The local generation travels with negotiation and only the hash goes on the wire. [Controller races](../../rust/telepathy-core/tests/core_integration_test/race_room_controller.rs) exercise both sides of spawn and manager turnover. [Room lifecycle](../../rust/telepathy-core/tests/core_integration_test/room_lifecycle.rs) retains the session-map barriers until the directory takes ownership. [Device failures](../../rust/telepathy-core/tests/core_integration_test/device_failures.rs) cover errors during publication and immediate reuse.

### 3. Extract the runtime manager and its iteration

**3a.** Move `start_manager`, `session_manager`, readiness and `ManagerStates` wiring behind a handle in `runtime/`. Keep room dial scheduling here so the manager retains ownership of dial capacity. Preserve one non-blocking start and the separate waiting API. Keep setup failure, retry backoff, contact preload before readiness and revision supersession. A prepared switch commits on its origin and retains exclusivity through readiness. Restart while the slot is occupied still fails.

**3b.** Give each iteration a cancellation scope and task owner. Keep accept handshakes, contact lookup, dial I/O and asynchronous teardown off the manager loop. Preserve coalescing between direct and room dials and revalidate after callbacks. Retain the current locked session store in this step. Explicitly track which workers run until session exit and when their completion releases dial capacity.

**3c.** Isolate the gate change described above in its own review. Before this change, `try_start_session` holds the gate through readiness and a send to a bounded channel. First reproduce contention with a stalled setup and, separately, a full start queue. For the locked store use a reserved permit and synchronous gate-protected submission. Stage 4 transfers this final decision to the directory. Verify prepare progresses, abandonment resumes a waiting start, commit supersedes stale submissions, and no contact leaks into a new identity. Do not shorten the prepared token's lease.

**Exit** — `runtime_readiness`, `identity_switch`, `race_state_lifecycle` and `race_manager_dials` prove startup, retry, stopped or superseded waits, late dial/accept rejection and stalled callback handling. Run the manager acknowledgement and stalled-stop system cases. See [iteration scope](../solutions/runtime-errors/manager-iteration-scope-for-dials-and-accepts-2026-12-01.md) and [manager callback ordering](../solutions/runtime-errors/manager-stopped-callback-pins-teardown-2026-12-01.md).

**Stage 3 checkpoint.** The [manager handle](../../rust/telepathy-core/src/internal/runtime/manager/mod.rs) owns startup, revision waits and the manager join. The supervisor retries endpoint setup and flushes callback invocations on exit. Each [iteration](../../rust/telepathy-core/src/internal/runtime/manager/iteration.rs) owns its endpoint, cancellation scope, eight-entry start queue, dial scheduling and worker joins. Accepted connections and both kinds of dial can run until session exit. Direct attempts complete on worker exit. Room capacity becomes available when the session is visible or the worker exits. Teardown withdraws the queue, cancels the scope, drains sessions and joins workers before closing the endpoint.

[Runtime intent](../../rust/telepathy-core/src/internal/runtime/intent.rs) publishes the queue with readiness after contact preload. Ordinary starts release the gate while waiting, reserve capacity, then recheck the revision and queue under the gate before recording and submitting the attempt. The [readiness tests](../../rust/telepathy-core/tests/core_integration_test/runtime_readiness.rs) exercise both switch outcomes during stalled setup and queue saturation. The [room shutdown test](../../rust/telepathy-core/tests/core_integration_test/race_room_controller.rs) awaits manager exit before releasing the controller. Stage 4 will move the final submission decision and the locked session map into the directory.

### 4. Transfer session ownership to the directory

This stage carries the most risk because reservation and session replacement must stay atomic. Keep peer, availability, collision and offer continuity policies in `directory/` so the directory loop only routes commands and drives completions.

**4a.** Migrate lookups to narrow queries backed by the current map. Return immutable observations or scoped handles. An observation alone never authorizes a write. Migrate the remaining lock-dependent tests before their barriers disappear.

**4b.** With the original lock still enforcing exclusion, funnel publication, promotion, reservation, release, stop and reset through the same transitions. Move one operation at a time, including the existing methods in `directory/mod.rs` and callers in `runtime/core/` and `internal.rs`. Separate synchronous decisions from async effects. Preserve these cases explicitly.

- Direct attempt ID, availability version, outbound status generation, session UUID, offer ID and call generation have different lifetimes. A late completion can apply only to its original owner. Keep the direct attempt viable until the dial and associated inbound candidates resolve. Stale retirement cannot reset replacement volume, emit inactive or terminate its call.
- On glare the lower public key keeps its client connection. A deferred candidate can bootstrap and retain one message. It cannot negotiate until promoted. Cancellation must interrupt each network wait. Resolve sequential aborted or superseding candidates before deciding whether to end a pending call.
- A room replacement keeps its predecessor alive through admission. Restore it on abort only if viable and the aborting session still owns the entry. A third winner or a finished predecessor prevents restoration. See [deferred teardown](../solutions/runtime-errors/deferred-room-predecessor-teardown-2026-07-28.md).
- Keep connection collision policy in the directory and simultaneous `Hello` resolution in negotiation. Publish the winner before signalling its predecessor. Mark outbound replacement before stopping the old session. Park its live prompt before the replacement goodbye. Keep the synchronous `AcceptPromptGuard` handoff through a narrow per-iteration registry until replacement and adoption are ordered by the directory. Never depend on queue space in the guard's destructor.
- Re-arm pending outgoing intent with the same offer ID. Adopt an open prompt by peer and matching pending owner, including the simultaneous-dial case. Reuse an already accepted answer only for the same peer and offer ID. After device setup, a stale acceptance exits without sending another goodbye. Preserve the bounded wait for a winning dial before acknowledgement.
- On hang-up retain a withdrawal for the replacement to deliver before re-drive. Expiry is keyed by transfer ID. Adoption, withdrawal, prompt crash, expiry and reset must leave exactly one final disposition. Test reset while the replacement is blocked.

**4c.** Replace the storage lock with the directory task, preserving the transition functions. Start it before preload. Bind every worker and request to that iteration's address. Check the live iteration, expected predecessor and candidate ID on promotion, and validate any inherited call ownership in the same turn as publication. During drain that address still accepts cleanup requests. Reject new admissions immediately. Remove the old map and reset barrier only once every reservation and publication uses the directory.

**Exit** — Run `session_lifecycle`, `race_manager_dials`, `race_session_collision`, `race_call_negotiation`, `race_state_lifecycle` and `peer_crypto`. Exercise a dropped reservation reply under queue saturation, shutdown with a predecessor waiting on a parked candidate, a closed directory and a late completion from the previous iteration. Prove one current session, no stranded slot or waiter, no stale status and prompt continuity. Keep `redriven_offer_reaches_callee_before_callers_goodbye`, `accepted_prompt_on_stale_session_aborts_before_hello_ack`, `parked_accept_prompt_expires_when_caller_hangs_up_before_adoption` and `reset_sessions_cancels_parked_accept_prompt` as explicit gates. Run simultaneous-dial, parked-dial and parked-accept system cases.

**Stage 4 checkpoint.** Each manager iteration runs one [directory task](../../rust/telepathy-core/src/internal/directory/mod.rs) with a 64-entry mailbox. Readiness publishes it with the dial queue, and every dial and accept worker holds that iteration's handle. [Directory state](../../rust/telepathy-core/src/internal/directory/state.rs) applies admission, deferral, promotion, room predecessor restoration, retirement, start reservation, pending release and stop as synchronous turns. Availability, candidates, parked prompts and offer continuity live beside it. A reservation whose requester has gone is released in its own turn. An inbound candidate's drop reaches the task through a registered completion. A drain turn detaches and signals every session, cancels candidates and prompts and clears pending direct ownership. It then serves cleanup until the workers join, after which the iteration closes the directory before the endpoint. A panicking turn ends the task and fails the iteration.

The [directory tests](../../rust/telepathy-core/src/internal/directory/tests.rs) cover a dropped reply under a full mailbox, a closed directory, a late completion from the previous iteration and shutdown waking a predecessor behind a parked candidate. The state tests reproduce the exact UUID and generation orderings the removed map barriers forced. The full-queue readiness cases moved into [manager tests](../../rust/telepathy-core/src/internal/runtime/manager/tests.rs) that own the queue receiver. Integration tests use gated lookups, parked prompts, scripted predecessors and real competing connections. `SessionState::new_for_test` is gone.

### 5. Narrow the peer actor and scope commands to a call

**5a.** Move transport bootstrap, idle dispatch and incoming and outgoing negotiation into `session/`. Move the direct controller into `call/` and add its command port there in 5b. Keep the per-call video coordinator in `video/call/` and audio workers in `media/`. Keep one reader and writer for `SessionIo`. Preserve first buffered message delivery, keepalive timing, ringtone limits, call-end reasons and handling of a crossing goodbye. A generation-scoped local hang-up stays distinct from session teardown. Preserve the five-second `end_call` fallback without force-releasing another owner.

**5b.** Give each call a fresh port with separate bounded chat and video senders. This removes the dependency of `send_chat` on the video registration and the session-long chat queue. Validate the receiver, live session and exact active owner. Preserve frame checks before taking attachment bytes and the current enqueue and typed video outcomes. While the legacy channel exists, drain stale chat before opening the new registration. Race capacity against closure so a blocked send returns `NoActiveCall`. Queued chat must never reach the next call.

**5c.** On controller exit close admission immediately. Settle pending command replies, cancel outstanding offers and receiver preparation, then stop and join video workers. Keep stopping entries until join and emit one terminal event per video session. Stop and join audio and statistics, release the exact active slot and then deliver any `CallEnded`. Verify blocked preparation and concurrent stop. Keep `race_protocol_transport_chat_queued_at_hang_up_is_not_flushed_into_the_next_call` as a regression gate.

**Exit** — Run `call_lifecycle`, `call_end_copy`, `audio_streams`, `device_failures`, `race_call_negotiation`, `race_protocol_transport`, `video_sessions` and video unit/transport tests. Verify local silence versus remote terminal events, slot release before terminal callbacks, immediate redial, a blocked chat send during hang-up and teardown during video startup. The Linux `race_video_transport` module has no runnable reproducer. Use supported capture hardware for end-to-end sender coverage and report any gap.

**Stage 5 checkpoint.** [`runtime/core/`](https://github.com/chanderlud/telepathy/blob/b6d15ab332742b0282955942e7436e159d9b1186/rust/telepathy-core/src/internal/runtime/core/mod.rs) keeps only `CoreState` and the shared `TelepathyCore` fields, 111 lines down from 2,956. [Connection workers](../../rust/telepathy-core/src/internal/session/connect.rs) dial and accept. [Bootstrap](../../rust/telepathy-core/src/internal/session/bootstrap.rs) admits, promotes and retires sessions, and the [idle loop](../../rust/telepathy-core/src/internal/session/idle.rs) dispatches into [negotiation](../../rust/telepathy-core/src/internal/session/negotiation/mod.rs) or the [room handshake](../../rust/telepathy-core/src/internal/session/room_handshake.rs). The [direct controller](../../rust/telepathy-core/src/internal/call/controller/mod.rs) runs in the session task. [Call audio](../../rust/telepathy-core/src/internal/media/call_audio.rs) gives direct calls and the audio test one device, network worker and statistics lifecycle.

Each call opens a [port](../../rust/telepathy-core/src/internal/call/port.rs) with eight-entry chat and video queues, keyed by the exact slot owner. [Chat admission](../../rust/telepathy-core/src/internal/call/chat.rs) checks the frame size, then the receiver, live session and owner before it takes the attachment bytes. On exit the controller closes the port and answers queued video commands. `CallVideo::shut_down` drops playback preparation, ends unanswered offers and joins every worker, then audio and statistics stop and join. Only then does the handshake release the exact slot and deliver `CallEnded`. [Coordinator tests](../../rust/telepathy-core/src/internal/video/call/tests.rs) cover abandoned preparation, settled commands and a stop racing session teardown. A [scripted direct call](../../rust/telepathy-core/src/internal/call/controller/tests.rs) covers a blocked video start and refused chat after hang-up.

### 6. Remove the obsolete core and verify the result

Remove the last `TelepathyCore` clones and `CoreState` references, then delete `runtime/core/` and its re-exports. Move any remaining tests to the owner of the behavior they exercise and update the layout above and the [video skill](../../.agents/skills/video-sessions/SKILL.md). Keep `TelepathyHandle` as composition and delegation. Verify that no actor imports the facade, no mutable map escapes, and no new actor receives every service. Confirm each resource-owning task has a cancellation and join path, including error and panic paths.

Report production and test lines separately for the original four files and their replacements. Show that scheduler and collision policy tests run without a relay or audio host. Compare the same startup, teardown and room scenarios against stage 0. Investigate regressions before deleting the last adapter.

**Stage 6 checkpoint.** `runtime/core/` and its re-exports are gone. The facade holds the runtime intent, call slot, audio controls, devices, room registry and live directory slot, and gives each owner only what it uses:

- [`Sessions`](../../rust/telepathy-core/src/internal/session/mod.rs) is what a connection worker carries: runtime intent, call slot, audio controls, room registry, callbacks and the direct-call dependencies. A worker reaches only its own iteration's directory, so it never holds the live directory slot.
- [`DirectCalls`](../../rust/telepathy-core/src/internal/call/controller/mod.rs) holds the slot, local identity, callbacks, devices, overlay and screenshare configuration.
- [`CallPorts`](../../rust/telepathy-core/src/internal/call/port.rs) holds the slot and live directory slot for public chat and video requests.
- [`RoomJoins`](../../rust/telepathy-core/src/internal/room/join.rs) runs joins and owns the controllers that shutdown joins.
- The manager holds `Sessions` and the live directory slot.

No owner refers to the facade. The facade's former public `inner` field is replaced by observers for the call slot, a peer's current session and the room generation. `CallSlot` keeps `current`, `snapshot` and `wait_for_release` public, and its acquisition and release methods are crate-private. The peer map stays inside the directory task. Its only copy out is a crate-private session snapshot for room-dial reconciliation.

Two room tests inject a latched start into a live room leg, and one checks that replaced sessions are freed. Both kinds of test still read a session through `TelepathyHandle::session`. A public call start during a room fails with `CallAlreadyActive` before it can notify a session, so the public path cannot reproduce the latched start. The video, controller and manager unit tests now use the facade's owners directly. The manager tests only need the runtime intent, slot and audio controls, so they no longer require the `native` feature.

Resource-owning tasks each have a cancellation and join path:

- **Manager iteration workers and the directory task:** the iteration scope cancels them and the drain joins them. A worker panic or a panicking directory turn fails the iteration, which drains before it retries.
- **Room controllers:** shutdown cancels them and joins them through `RoomJoins::join_controllers`.
- **Call audio, statistics and video workers:** they stop and join before the call releases its slot.

The remaining detached tasks are observers or bounded timers: the connection monitor, video lifecycle forwarder, manager state dispatcher and parked prompt expiry. Each ends on session stop, connection closure, sender drop or its deadline. After phase 1 of the [fix plan](2026-12-18-002-fix-network-race-audit-findings-plan.md), the manager state dispatcher becomes the frontend event dispatcher, which ends when the handle drops, and each call's statistics go through a forwarder that ends after the call's final sample is posted.

Line counts use the stage 0 method. The original four files plus `utils.rs` (276 production lines), whose helpers moved into `media/`, `session/` and `runtime/`, compare with the folders that replaced them. Modules that already existed at the base (`callbacks.rs`, `error.rs`, `messages.rs`, `media/connections.rs`, `runtime/manager_states.rs`, `runtime/peer_crypto/` and `video/`) are excluded.

| Base | Production | Tests | Replacement | Production | Tests |
| --- | ---: | ---: | --- | ---: | ---: |
| `internal.rs` | 1,174 | 93 | `internal.rs` | 641 | 17 |
| `internal/core.rs` | 5,670 | 783 | `call/` | 1,241 | 1,428 |
| `internal/state.rs` | 1,361 | 1,055 | `directory/` | 2,164 | 1,266 |
| `internal/helpers.rs` | 967 | 0 | `room/` | 1,499 | 319 |
| `internal/utils.rs` | 276 | 0 | `session/` | 3,044 | 80 |
| | | | `runtime/` | 1,432 | 513 |
| | | | `media/` | 987 | 45 |
| **Total** | **9,448** | **1,931** | | **11,008** | **3,668** |

Production code grew by 1,560 lines. The growth is the directory task and its typed turns, the per-call port and the owner structs with their documentation. The largest production file is now [directory state](../../rust/telepathy-core/src/internal/directory/state.rs) at 728 lines, against 5,670 for the old core. The room-dial scheduler, retry curve and collision tie-breaker tests run in the default library build without an endpoint, relay or audio host: 12 tests in 21 ms.

Medians of ten stress passes match stage 0 within the run-to-run spread:

| Case | Stage 0 | Stage 6 |
| --- | ---: | ---: |
| `start_manager_and_waits_for_runtime_application` | 0.305 | 0.296 |
| `race_state_lifecycle_shutdown_does_not_wait_for_stalled_stopped_callback` | 0.257 | 0.289 |
| `race_state_lifecycle_restart_invokes_manager_states_in_order_past_stalled_stopped` | 0.527 | 0.538 |
| `six_peer_room_builds_the_canonical_mesh` | 2.893 | 2.766 |
| `room_peer_leave_and_rejoin_reestablishes_mesh` | 16.021 | 15.967 |
| `audio_frames_play_in_order` | 1.988 | 1.917 |
| `reset_sessions_cancels_parked_accept_prompt` | 0.822 | 0.782 |

The shutdown case rose from 0.257 to 0.289 seconds, so I ran it ten times alone on master and on this change. The medians were 0.289 and 0.271 seconds, with the same range of about 0.25 to 0.29 seconds, so the change is not a regression.

The main suite passed 398 tests with the two existing player tests skipped. The core integration suite passed 155 tests with retries disabled. Ten stress passes ran 1,550 executions with no flaky or failed tests. The local system-test runner still cannot map user namespaces on this host, so CI runs the CLI scenarios.

CI on the stage 6 merge passed every check, including three system-test sweeps, the platform builds and the launch checks. The final review removed comments that still named `reset_sessions` and fixed the last Clippy warnings in core tests. Three items remain by design:

- `SessionState::start_call` stays public because two room tests inject a latched start into a live room leg, which the public call path cannot reach.
- The `accept_prompt_transferred` and `accept_prompt_offer_expired` log events stay. The directory tests prove parking, but expiry runs in incoming negotiation, and `transferred_accept_prompt_timeout_cancels_without_reparking` observes adoption and expiry through them.
- Race tests from the [2026-12-01 race hunt](../findings/2026-12-01-core-race-hunt/README.md) keep their finding narratives. Those describe each bug's mechanism before its fix and still name the old session map and `core.rs` lines.

## Revisions after the 2026-12-18 audit

The [network race audit](../findings/2026-12-18-network-race-audit/README.md) reproduced bugs that follow from four rules of this plan as first written. The [fix plan](2026-12-18-002-fix-network-race-audit-findings-plan.md) replaces them. The rules above are already rewritten; this table records what changed and why.

| Rule | Was | Now | Why | Lands with |
| --- | --- | --- | --- | --- |
| Admission rule 1 | Removing a contact can replace the runtime | Removal retires only that contact through a peer revision and token | Deleting any contact ended an unrelated call and re-dialed every contact (ux-2, facade-1) | Phase 3 (landed) |
| Admission rule 4 and the release table | A public start reserves provisionally, then hands off in a later turn | Reserve and hand off in one turn, with a generation-tagged start permit | Three interleavings in the provisional window placed wrong calls or orphaned prompts (directory-1 to 3) | Phase 2 |
| Shutdown rule 4 and backpressure | Only manager states avoid blocking teardown; other callbacks keep their delivery | Every frontend observation goes through one ordered dispatcher; chat overflow ends the call | A parked call state, chat or statistics callback pinned the slot or `shutdown()` (session-3, room-media-1, call-video-1, call-video-2-1) | Phase 1 (landed) |
| Protocol | Preserve `telepathy/session/2` | `telepathy/session/3`: every answer and the caller's withdrawal name their offer | Unscoped answers and silent expiry left prompts and rings for dead offers (session-1, session-2) | Phase 4 |

## Review decisions

| Review | Change to the initial design | Where to verify |
| --- | --- | --- |
| Claude Opus 5.5 | Preserve synchronous pending room admission and caller drop ownership. Move the room registry and test migration ahead of the directory. | Stages 0–2 |
| GLM 5.4 | Keep ordinary start waits outside the identity gate. Use snapshots for reconciliation. Resolve parked candidates during drain. | Stages 2–4 |
| Kimi K3.1 Pro | Keep cleanup requests live during drain, preserve negotiation-specific release rights and close chat admission before media joins. | Stages 4–5 |

## Verification for implementation

Run from the repository root. For each Rust change run formatting, package Clippy, the main suite, focused integration modules and the applicable system scenarios. Check native through the CLI independently of the default Flutter feature. Follow the repository's FRB bindings workflow for any public member change and verify that no actor types leak into Dart. Preserve platform build coverage in CI.

```sh
cargo fmt --manifest-path rust/Cargo.toml --all
cargo clippy --manifest-path rust/Cargo.toml -p telepathy_core
cargo check --manifest-path rust/Cargo.toml -p telepathy-cli --all-targets
rtk cargo nextest run --manifest-path rust/Cargo.toml --all-targets -E 'not kind(=bench) and not binary(=core_integration_test)'
rtk cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing
```

Append a module filter such as `race_manager_dials::` to the final command for focused feedback. For lifecycle changes run the full integration command with `--stress-count 10`. Use the [system test procedure](../SYSTEM-TESTS.md) and [scenario names](../../system-tests/tests/test_scenarios.py) for real CLI, relay and DNS coverage. Run the full system suite at the final checkpoint. Record failures, flakes, unsupported platforms and skipped checks. A longer timeout or extra retry does not establish correctness.
